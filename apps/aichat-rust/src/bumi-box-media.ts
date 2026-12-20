import { Channel, invoke } from "@tauri-apps/api/core";
import { createBumiVoiceInput, type VoiceEvent, type VoicePhase } from "./bumi-voice-input";

export interface BoxMediaDevice {
  camera?: boolean;
  h264?: boolean;
  width?: number | null;
  height?: number | null;
  cameraStreaming?: boolean | null;
  volume?: number | null;
}
interface CameraMessage { jpeg?: string; data?: number[]; ended?: string; }
type Phase = "remote" | "idle" | "starting" | "capturing" | "stopping" | "playing" | "live";
type AudioEvent =
  | { type: "state"; phase: Phase; remote?: boolean; message?: string; fileStreamId?: string }
  | { type: "recording"; wav: string; seconds: number }
  | { type: "progress"; seconds: number }
  | { type: "fileProgress"; streamId: string; samples: number }
  | { type: "fileEnded"; streamId: string; samples: number; completed: boolean }
  | { type: "volume"; percent: number }
  | { type: "danceMusic"; name: string | null };
type AudioRequest =
  | { operation: "start" | "stop" }
  | { operation: "danceMusicSave"; name: string; data: string }
  | { operation: "danceMusicClear" }
  | { operation: "record"; enabled: boolean }
  | { operation: "play"; live: boolean; samples: number[] }
  | { operation: "send"; samples: number[] }
  | { operation: "fileStart" | "fileFinish" | "fileStop"; streamId: string }
  | { operation: "fileChunk"; streamId: string; samples: number[] }
  | { operation: "volume"; percent: number };

interface FilePlayback {
  streamId: string;
  offset: number;
  cancelled: boolean;
  start?: Promise<void>;
}

const PCM_SAMPLE_RATE = 16_000;
const MAX_RECORDING_PLAYBACK_SAMPLES = PCM_SAMPLE_RATE * 120;
const MAX_FILE_PLAYBACK_SAMPLES = PCM_SAMPLE_RATE * 20 * 60;
const MAX_DANCE_MUSIC_SAMPLES = PCM_SAMPLE_RATE * 5 * 60;
const FILE_CHUNK_SAMPLES = 3_200;
const MAX_AUDIO_FILE_BYTES = 64 * 1024 * 1024;

function audioTime(seconds: number) {
  const wholeSeconds = Math.floor(seconds);
  return `${Math.floor(wholeSeconds / 60)}:${String(wholeSeconds % 60).padStart(2, "0")}`;
}

function pcmFromWav(wav: Uint8Array): number[] {
  const view = new DataView(wav.buffer, wav.byteOffset, wav.byteLength);
  const ascii = (start: number, end: number) => new TextDecoder().decode(wav.subarray(start, end));
  if (wav.length < 48 || wav.length % 2 || ascii(0, 4) !== "RIFF" || ascii(8, 12) !== "WAVE"
      || ascii(12, 16) !== "fmt " || ascii(36, 40) !== "data"
      || view.getUint32(4, true) !== wav.length - 8 || view.getUint32(16, true) !== 16
      || view.getUint16(20, true) !== 1 || view.getUint16(22, true) !== 1
      || view.getUint32(24, true) !== PCM_SAMPLE_RATE || view.getUint32(28, true) !== PCM_SAMPLE_RATE * 2
      || view.getUint16(32, true) !== 2 || view.getUint16(34, true) !== 16
      || view.getUint32(40, true) !== wav.length - 44) {
    throw new Error("当前录音不是可播放的 16 kHz 单声道 WAV。");
  }
  if (wav.length - 44 > MAX_RECORDING_PLAYBACK_SAMPLES * 2) throw new Error("盒子单次最多回放 2 分钟，请先保存这段录音。");
  const samples: number[] = [];
  for (let offset = 44; offset < wav.length; offset += 2) samples.push(view.getInt16(offset, true));
  return samples;
}

async function pcmFromAudioFile(file: File): Promise<Float32Array> {
  if (file.size > MAX_AUDIO_FILE_BYTES) throw new Error("音频文件不能超过 64 MB。");
  const bytes = await file.arrayBuffer();
  let decoded: AudioBuffer;
  try {
    // decodeAudioData resamples to the context rate.
    decoded = await new OfflineAudioContext(1, 1, PCM_SAMPLE_RATE).decodeAudioData(bytes);
  } catch {
    throw new Error("无法解码此音频文件，请尝试 MP3、AAC 编码的 M4A 或 WAV。");
  }
  if (decoded.length > MAX_FILE_PLAYBACK_SAMPLES) throw new Error("单个音频文件最长可播放 20 分钟。");
  if (decoded.numberOfChannels > 1) {
    const mono = new OfflineAudioContext(1, decoded.length, PCM_SAMPLE_RATE);
    const source = mono.createBufferSource();
    source.buffer = decoded;
    source.connect(mono.destination);
    source.start();
    decoded = await mono.startRendering();
  }
  return decoded.getChannelData(0);
}

function base64Bytes(value: string) {
  const binary = atob(value);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

function pcmSample(sample: number) {
  const clipped = Math.max(-1, Math.min(1, sample));
  return Math.round(clipped * (clipped < 0 ? 32_768 : 32_767));
}

function encodeDanceMusic(samples: Float32Array) {
  if (!samples.length || samples.length > MAX_DANCE_MUSIC_SAMPLES) {
    throw new Error("请选择最长 5 分钟的音频。");
  }
  const bytes = new Uint8Array(samples.length * 2);
  const pcm = new DataView(bytes.buffer);
  for (let index = 0; index < samples.length; index++) {
    pcm.setInt16(index * 2, pcmSample(samples[index]), true);
  }
  const parts = [];
  for (let offset = 0; offset < bytes.length; offset += 8192) {
    parts.push(String.fromCharCode(...bytes.subarray(offset, offset + 8192)));
  }
  return btoa(parts.join(""));
}

function isKeyFrame(data: Uint8Array) {
  for (let offset = 0; offset + 4 < data.length; offset++) {
    if (data[offset] !== 0 || data[offset + 1] !== 0 || data[offset + 2] !== 1
        && (data[offset + 2] !== 0 || data[offset + 3] !== 1)) continue;
    const start = data[offset + 2] === 1 ? offset + 3 : offset + 4;
    if (start < data.length && (data[start] & 0x1f) === 5) return true;
  }
  return false;
}

export function setupBumiBoxMedia(initial: BoxMediaDevice) {
  const element = <T extends HTMLElement>(name: string) => document.getElementById(`box-media-${name}`) as T;
  const stage = element("stage");
  const mjpeg = element<HTMLImageElement>("mjpeg");
  const canvas = element<HTMLCanvasElement>("canvas");
  const camera = element<HTMLButtonElement>("camera");
  const cameraStatus = element("camera-status");
  const codecLabel = element("codec");
  const record = element<HTMLButtonElement>("record");
  const recordTime = element("record-time");
  const preview = element<HTMLAudioElement>("preview");
  const listen = element<HTMLButtonElement>("listen");
  const save = element<HTMLButtonElement>("save");
  const play = element<HTMLButtonElement>("play");
  const playFile = element<HTMLButtonElement>("play-file");
  const fileInput = element<HTMLInputElement>("file");
  const filePlayer = element("file-player");
  const fileToggle = element<HTMLButtonElement>("file-toggle");
  const fileRange = element<HTMLInputElement>("file-position");
  const fileTime = element("file-time");
  const fileStatus = element("file-status");
  const danceSelect = element<HTMLButtonElement>("dance-select");
  const danceClear = element<HTMLButtonElement>("dance-clear");
  const danceFile = element<HTMLInputElement>("dance-file");
  const danceStatus = element("dance-status");
  const test = element<HTMLButtonElement>("test");
  const liveButton = element<HTMLButtonElement>("live");
  const stop = element<HTMLButtonElement>("stop");
  const volume = element<HTMLInputElement>("volume");
  const volumeValue = element<HTMLOutputElement>("volume-value");
  const status = element("status");
  let playbackStatus = status;
  let device = initial;
  let connected = true;
  let destroyed = false;
  let phase: Phase = "idle";
  let audioSession = 1;
  let events: Channel<AudioEvent>;
  let actionPending = false;
  let actionGeneration = 0;
  let filePickerSession = 0;
  let filePlayback: FilePlayback | null = null;
  let filePcm: Float32Array | null = null;
  let filePosition = 0;
  let fileScrubbing = false;
  let dancePickerSession = 0;
  let danceSaving = false;
  let danceName: string | null = null;
  let saving = false;
  let recordingBase64 = "";
  let recording: Uint8Array | null = null;
  let recordingUrl = "";
  let cameraGeneration = 0;
  let cameraOpening = false;
  let cameraActive = false;
  let cameraFrames: Channel<CameraMessage> | null = null;
  let cameraOwner: string | null = null;
  let decoder: VideoDecoder | null = null;
  let fallingBack: number | null = null;
  let mjpegFallbackNotice = "";
  let volumeBusy = false;
  let volumeGeneration = 0;
  let volumeTarget: number | null = null;
  let volumeTimer: number | undefined;
  let confirmedVolume = typeof device.volume === "number" ? device.volume : null;
  let nativeDrivenCancel = false;
  let endingLink = false;
  let liveInput: ReturnType<typeof createBumiVoiceInput>;

  function updateFilePosition() {
    if (!filePcm) return;
    const seconds = filePosition / PCM_SAMPLE_RATE;
    if (!fileScrubbing) fileRange.value = String(seconds);
    const position = audioTime(fileScrubbing ? Number(fileRange.value) : seconds);
    const duration = audioTime(filePcm.length / PCM_SAMPLE_RATE);
    fileTime.textContent = `${position} / ${duration}`;
    fileRange.setAttribute("aria-valuetext", `${position}，总长 ${duration}`);
  }

  function updateControls() {
    const audioBusy = actionPending || filePlayback !== null;
    camera.disabled = !connected || device.camera === false || cameraOpening;
    camera.textContent = cameraOpening ? "正在开启…" : cameraActive ? "关闭预览" : "开启预览";
    record.disabled = !connected || audioBusy || !["idle", "starting", "capturing"].includes(phase) || liveInput.active();
    record.textContent = phase === "capturing" ? "结束收音" : phase === "starting" && !liveInput.active() ? "取消收音" : "开始收音";
    record.setAttribute("aria-pressed", String(phase === "starting" || phase === "capturing"));
    recordTime.textContent = phase === "stopping" ? "正在生成 WAV…" : recordTime.textContent;
    listen.disabled = !recording;
    listen.textContent = preview.paused ? "电脑试听" : "暂停试听";
    save.disabled = !recording || saving;
    playFile.disabled = !connected || phase !== "idle" || audioBusy || liveInput.active();
    play.disabled = playFile.disabled || !recording;
    test.disabled = playFile.disabled;
    filePlayer.hidden = filePcm === null;
    fileToggle.disabled = !connected || !filePcm
      || (filePlayback ? filePlayback.cancelled : phase !== "idle" || actionPending || liveInput.active());
    fileToggle.textContent = filePlayback ? "暂停" : "播放";
    fileRange.disabled = !connected || !filePcm || filePlayback?.cancelled === true;
    danceSelect.disabled = !connected || danceSaving;
    danceClear.hidden = danceName === null;
    danceClear.disabled = danceSelect.disabled || danceName === null;
    updateFilePosition();
    liveButton.disabled = !connected || phase !== "idle" && !liveInput.active() || audioBusy;
    liveButton.textContent = liveInput.active() ? "停止实时麦克风" : "开始实时麦克风";
    liveButton.setAttribute("aria-pressed", String(liveInput.active()));
    stop.disabled = !connected || (filePlayback
      ? filePlayback.cancelled
      : phase === "remote" || phase === "idle" && !liveInput.active() && filePosition === 0 || phase === "stopping");
    volume.disabled = !connected || volumeBusy;
    volumeValue.textContent = confirmedVolume === null ? "—" : `${confirmedVolume}%`;
  }

  function setPhase(next: Phase, message?: string, fileStreamId?: string) {
    if (message) (fileStreamId ? fileStatus : playbackStatus).textContent = message;
    if (next === "idle" && phase === "playing") {
      playbackStatus = status;
    }
    phase = next;
    if (["idle", "playing", "live"].includes(next) && !liveInput?.active()) recordTime.textContent = "";
    updateControls();
  }

  function testTone(): number[] {
    const pcm: number[] = [];
    for (const frequency of [523.25, 659.25, 783.99, 1046.5]) {
      for (let index = 0; index < 8_000; index++) {
        const envelope = Math.min(index / 160, 1, (7_999 - index) / 240);
        pcm.push(Math.round(Math.sin(2 * Math.PI * frequency * index / 16_000) * 12_000 * envelope));
      }
    }
    return pcm;
  }

  function clearVolumeTimer() {
    if (volumeTimer !== undefined) window.clearTimeout(volumeTimer);
    volumeTimer = undefined;
  }

  function restoreVolume(generation: number, message: string) {
    if (generation !== volumeGeneration || destroyed) return;
    volumeBusy = false;
    volumeTarget = null;
    clearVolumeTimer();
    if (confirmedVolume !== null) volume.value = String(confirmedVolume);
    status.textContent = message;
    updateControls();
  }

  function audio<T = void>(request: AudioRequest) {
    return invoke<T>("bumi_box_audio", { request, events });
  }

  function audioChannel(session: number) {
    const channel = new Channel<AudioEvent>();
    channel.onmessage = event => {
      if (!connected || destroyed || session !== audioSession) return;
      if (event.type === "state") {
        const fileStreamId = event.fileStreamId;
        if (fileStreamId && (filePlayback ? filePlayback.streamId !== fileStreamId : event.phase !== "idle")) return;
        if (event.phase !== "live" && liveInput.active()) {
          nativeDrivenCancel = true;
          liveInput.cancel();
          nativeDrivenCancel = false;
        }
        const message = fileStreamId && (!filePlayback || filePlayback.cancelled) ? undefined : event.message;
        setPhase(event.remote ? "remote" : event.phase, message
          ?? (event.remote ? "遥控器正在收音，松开语音键结束。" : undefined), fileStreamId);
      } else if (event.type === "fileProgress" || event.type === "fileEnded") {
        const playing = filePlayback;
        if (!playing || playing.streamId !== event.streamId || playing.cancelled || !filePcm) return;
        if (Number.isSafeInteger(event.samples) && event.samples >= 0) {
          filePosition = Math.max(filePosition, Math.min(filePcm.length, playing.offset + event.samples));
        }
        if (event.type === "fileEnded") {
          if (event.completed) filePosition = filePcm.length;
          filePlayback = null;
          updateControls();
        } else {
          updateFilePosition();
        }
      } else if (event.type === "progress") {
        const seconds = Math.floor(event.seconds);
        recordTime.textContent = `已收音 ${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
      } else if (event.type === "recording") {
        try {
          const bytes = base64Bytes(event.wav);
          pcmFromWav(bytes);
          recordingBase64 = event.wav;
          recording = bytes;
          if (recordingUrl) URL.revokeObjectURL(recordingUrl);
          recordingUrl = URL.createObjectURL(new Blob([bytes.buffer as ArrayBuffer], { type: "audio/wav" }));
          preview.src = recordingUrl;
          preview.hidden = false;
          status.textContent = `收音完成（${event.seconds.toFixed(1)} 秒），可电脑试听、保存 WAV 或在盒子上回放。`;
        } catch (cause) {
          recording = null;
          recordingBase64 = "";
          status.textContent = String(cause);
        }
        updateControls();
      } else if (event.type === "danceMusic") {
        danceName = event.name;
        danceStatus.textContent = danceName ? `当前配乐：${danceName}` : "未设置配乐";
        updateControls();
      } else if (event.type === "volume") {
        if (!Number.isInteger(event.percent) || event.percent < 0 || event.percent > 100) return;
        if (volumeBusy && event.percent !== volumeTarget) return;
        confirmedVolume = event.percent;
        volume.value = String(event.percent);
        if (volumeBusy && event.percent === volumeTarget) {
          volumeBusy = false;
          volumeTarget = null;
          clearVolumeTimer();
          status.textContent = `盒子音量已设置为 ${event.percent}%。`;
        }
        updateControls();
      }
    };
    return channel;
  }

  async function action(request: AudioRequest) {
    if (actionPending || filePlayback || !connected || destroyed) return;
    const generation = ++actionGeneration;
    actionPending = true;
    updateControls();
    try {
      if (request.operation === "play" && !request.live) {
        if (phase !== "idle" || liveInput.active()) throw new Error("请先结束当前盒子音频操作。");
        if (!preview.paused) preview.pause();
      }
      await audio(request);
    } catch (cause) {
      if (generation === actionGeneration && connected) {
        status.textContent = cause instanceof Error ? cause.message : String(cause);
      }
    } finally {
      if (generation === actionGeneration) {
        actionPending = false;
        updateControls();
      }
    }
  }

  async function cancelFilePlayback(playback: FilePlayback): Promise<number> {
    if (playback.cancelled) return 0;
    playback.cancelled = true;
    updateControls();
    try {
      if (!playback.start) return 0;
      // The host drains this stream before another stream can take its place.
      await playback.start.catch(() => {});
      return await audio<number>({ operation: "fileStop", streamId: playback.streamId });
    } finally {
      if (filePlayback === playback) {
        filePlayback = null;
        updateControls();
      }
    }
  }

  async function changeFilePlayback(playback: FilePlayback, change: "pause" | "stop" | { offset: number }) {
    if (playback.cancelled) return;
    const session = audioSession;
    const track = filePcm;
    fileScrubbing = false;
    fileStatus.textContent = change === "pause" ? "正在暂停…" : change === "stop" ? "正在停止音频文件…" : "正在跳转…";
    try {
      const samples = await cancelFilePlayback(playback);
      if (session !== audioSession || track !== filePcm) return;
      if (change === "pause" && track) {
        if (Number.isSafeInteger(samples) && samples >= 0) {
          filePosition = Math.max(filePosition, Math.min(track.length, playback.offset + samples));
        }
        fileStatus.textContent = "已暂停。";
      } else if (change === "stop") {
        filePosition = 0;
        fileStatus.textContent = "音频文件播放已停止。";
      } else if (typeof change === "object" && track) {
        filePosition = change.offset;
        if (filePosition < track.length) {
          void playAudioFile();
          return;
        }
        fileStatus.textContent = "已到音频末尾。";
      }
      updateControls();
    } catch (cause) {
      if (session === audioSession && track === filePcm) fileStatus.textContent = `停止当前播放失败：${String(cause)}`;
    }
  }

  async function playAudioFile(file?: File) {
    if (!file && !filePcm) return;
    if (file) {
      filePcm = null;
      filePosition = 0;
      fileScrubbing = false;
      fileStatus.textContent = `正在读取「${file.name}」…`;
    } else if (filePcm && filePosition >= filePcm.length) {
      filePosition = 0;
    }
    const streamId = crypto.randomUUID();
    const playback: FilePlayback = { streamId, offset: filePosition, cancelled: false };
    filePlayback = playback;
    updateControls();
    try {
      const pcm = file ? await pcmFromAudioFile(file) : filePcm;
      if (!pcm || filePlayback !== playback || playback.cancelled) return;
      filePcm = pcm;
      fileRange.max = String(pcm.length / PCM_SAMPLE_RATE);
      updateControls();
      if (!preview.paused) preview.pause();
      playbackStatus = fileStatus;
      fileStatus.textContent = "正在开始播放…";
      playback.start = audio({ operation: "fileStart", streamId });
      await playback.start;
      for (let offset = playback.offset; offset < pcm.length; offset += FILE_CHUNK_SAMPLES) {
        if (filePlayback !== playback || playback.cancelled) return;
        const samples = Array.from(pcm.subarray(offset, offset + FILE_CHUNK_SAMPLES), pcmSample);
        await audio({ operation: "fileChunk", streamId, samples });
      }
      if (filePlayback === playback && !playback.cancelled) await audio({ operation: "fileFinish", streamId });
    } catch (cause) {
      if (filePlayback !== playback || playback.cancelled) return;
      playbackStatus = status;
      fileStatus.textContent = cause instanceof Error ? cause.message : String(cause);
      void cancelFilePlayback(playback).catch(() => {});
    }
  }

  async function configureDanceMusic(file?: File) {
    if (!connected || destroyed || danceSaving) return;
    const session = audioSession;
    danceSaving = true;
    danceStatus.textContent = file ? "正在保存跳舞配乐…" : "正在清除跳舞配乐…";
    updateControls();
    try {
      if (file) {
        const samples = await pcmFromAudioFile(file);
        if (destroyed || session !== audioSession) return;
        await audio({ operation: "danceMusicSave", name: file.name, data: encodeDanceMusic(samples) });
      } else {
        await audio({ operation: "danceMusicClear" });
      }
    } catch (cause) {
      if (!destroyed && session === audioSession) {
        danceStatus.textContent = cause instanceof Error ? cause.message : String(cause);
      }
    } finally {
      danceSaving = false;
      if (!destroyed) updateControls();
    }
  }

  function closeDecoder() {
    const previous = decoder;
    decoder = null;
    if (previous && previous.state !== "closed") {
      try { previous.close(); } catch { /* It may already be closed by a decoder error. */ }
    }
  }

  function stopPreview(message = "") {
    ++cameraGeneration;
    cameraActive = false;
    cameraOpening = false;
    fallingBack = null;
    mjpegFallbackNotice = "";
    closeDecoder();
    mjpeg.hidden = true;
    canvas.hidden = true;
    stage.hidden = true;
    mjpeg.removeAttribute("src");
    const frames = cameraFrames;
    const owner = cameraOwner;
    cameraFrames = null;
    cameraOwner = null;
    if (frames && owner) {
      void invoke("bumi_box_camera", {
        enabled: false, frames, options: { streamId: owner },
      }).catch(() => {});
    }
    codecLabel.textContent = "";
    if (message) cameraStatus.textContent = message;
    updateControls();
  }

  async function fallbackToMjpeg(generation: number, reason: string) {
    if (fallingBack !== null || generation !== cameraGeneration || !connected || destroyed) return;
    fallingBack = generation;
    try {
      stopPreview();
      if (!connected || destroyed) return;
      mjpegFallbackNotice = `H.264 不可用，已切换为 MJPEG。${reason}`;
      await openPreview("mjpeg");
      if (connected && cameraActive) cameraStatus.textContent = mjpegFallbackNotice;
    } catch (cause) {
      if (connected) cameraStatus.textContent = `视频预览失败：${String(cause)}`;
    } finally {
      if (fallingBack === generation) fallingBack = null;
    }
  }

  function showCameraError(generation: number, cause: unknown) {
    if (generation !== cameraGeneration) return;
    stopPreview(`视频预览失败：${String(cause)}`);
  }

  async function openPreview(preferred: "h264" | "mjpeg") {
    if (!connected || destroyed || cameraOpening || cameraActive) return;
    const generation = ++cameraGeneration;
    cameraOpening = true;
    cameraActive = false;
    updateControls();
    cameraStatus.textContent = preferred === "h264" ? "正在开启 H.264 预览…" : "正在开启 MJPEG 预览…";
    const frames = new Channel<CameraMessage>();
    const owner = crypto.randomUUID();
    cameraOwner = owner;
    cameraFrames = frames;
    let encoding: "h264" | "mjpeg" = preferred;
    let timestamp = 0;
    const pendingH264: Uint8Array[] = [];
    const decode = (data: Uint8Array) => {
      if (generation !== cameraGeneration || encoding !== "h264" || decoder?.state !== "configured") return;
      if (decoder.decodeQueueSize > 3 && !isKeyFrame(data)) return;
      try {
        decoder.decode(new EncodedVideoChunk({ type: isKeyFrame(data) ? "key" : "delta", timestamp, data }));
        timestamp += 40_000;
      } catch (cause) { void fallbackToMjpeg(generation, String(cause)); }
    };
    frames.onmessage = message => {
      if (generation !== cameraGeneration || !connected) return;
      if (message.ended) {
        stopPreview(message.ended);
      } else if (encoding === "mjpeg" && message.jpeg) {
        mjpeg.src = `data:image/jpeg;base64,${message.jpeg}`;
        stage.hidden = false;
        mjpeg.hidden = false;
        canvas.hidden = true;
        cameraStatus.textContent = mjpegFallbackNotice || "正在显示盒子画面。";
      } else if (encoding === "h264" && message.data) {
        const data = new Uint8Array(message.data);
        if (decoder?.state === "configured") decode(data);
        else if (pendingH264.length < 32) pendingH264.push(data);
      }
    };
    try {
      const selected = await invoke<"h264" | "mjpeg">("bumi_box_camera", {
        enabled: true, frames, options: { preferH264: preferred === "h264", width: 640, streamId: owner },
      });
      if (generation !== cameraGeneration || !connected || destroyed) {
        await invoke("bumi_box_camera", {
          enabled: false, frames, options: { streamId: owner },
        }).catch(() => {});
        return;
      }
      encoding = selected;
      if (selected === "h264") {
        if (typeof VideoDecoder === "undefined" || typeof VideoFrame === "undefined" || typeof EncodedVideoChunk === "undefined") {
          await fallbackToMjpeg(generation, "当前 WebView 不支持 WebCodecs。");
          return;
        }
        const config: VideoDecoderConfig = {
          codec: "avc1.42001f", codedWidth: device.width || 640, codedHeight: device.height || 480,
          optimizeForLatency: true,
        };
        const support = await VideoDecoder.isConfigSupported(config);
        if (generation !== cameraGeneration || !connected || destroyed) return;
        if (!support.supported) {
          await fallbackToMjpeg(generation, "当前 WebView 无法解码此视频格式。");
          return;
        }
        const currentDecoder = new VideoDecoder({
          output(frame) {
            if (generation !== cameraGeneration || !connected) { frame.close(); return; }
            try {
              canvas.width = frame.displayWidth;
              canvas.height = frame.displayHeight;
              canvas.getContext("2d")!.drawImage(frame, 0, 0);
              stage.hidden = false;
              canvas.hidden = false;
              mjpeg.hidden = true;
              cameraStatus.textContent = "正在显示盒子画面。";
            } finally { frame.close(); }
          },
          error(cause) { void fallbackToMjpeg(generation, String(cause)); },
        });
        decoder = currentDecoder;
        try { currentDecoder.configure(config); }
        catch (cause) { await fallbackToMjpeg(generation, String(cause)); return; }
        for (const data of pendingH264.splice(0)) decode(data);
      }
      cameraOpening = false;
      cameraActive = true;
      codecLabel.textContent = selected === "h264" ? "H.264 · WebCodecs" : "MJPEG";
      updateControls();
    } catch (cause) {
      if (generation !== cameraGeneration || !connected || destroyed) return;
      if (preferred === "h264") await fallbackToMjpeg(generation, String(cause));
      else showCameraError(generation, cause);
    }
  }

  liveInput = createBumiVoiceInput({
    start: async (_id, _events: Channel<VoiceEvent>) => {
      await audio({ operation: "play", live: true, samples: [] });
      // Cancellation can happen while native playback is starting.
      if (!connected || destroyed || !liveInput.active()) await audio({ operation: "stop" });
    },
    send: (_id, samples) => audio({ operation: "send", samples }),
    finish: _id => audio({ operation: "stop" }),
    cancel: _id => nativeDrivenCancel || endingLink ? Promise.resolve() : audio({ operation: "stop" }),
    getUserMedia: constraints => {
      if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) throw new Error("当前窗口无法使用电脑麦克风。");
      return navigator.mediaDevices.getUserMedia(constraints);
    },
    createAudioContext: () => new AudioContext({ latencyHint: "interactive" }),
    createId: () => crypto.randomUUID(),
    canCapture: () => connected && !destroyed && document.hasFocus() && !document.hidden,
    captureMessage: "盒子正在播放电脑麦克风音频，点击“停止实时麦克风”结束。",
    onPhase(next: VoicePhase, message: string) {
      if (destroyed) return;
      if (next === "idle") phase = "idle";
      else if (liveInput.active()) phase = "live";
      if (message) status.textContent = message;
      updateControls();
    },
    onPreview() {},
    onResult() {},
  });

  camera.addEventListener("click", () => {
    if (cameraActive || cameraOpening) stopPreview("预览已关闭。");
    else void openPreview(device.h264 ? "h264" : "mjpeg");
  });
  record.addEventListener("click", () => {
    if (!preview.paused) preview.pause();
    if (phase === "idle") void action({ operation: "record", enabled: true });
    else void action({ operation: "record", enabled: false });
  });
  listen.addEventListener("click", () => {
    if (preview.paused) void preview.play().catch(cause => { status.textContent = `电脑试听失败：${String(cause)}`; });
    else preview.pause();
  });
  preview.addEventListener("play", updateControls);
  preview.addEventListener("pause", updateControls);
  preview.addEventListener("ended", updateControls);
  save.addEventListener("click", async () => {
    if (!recordingBase64 || saving || destroyed) return;
    saving = true;
    updateControls();
    try {
      const saved = await invoke<boolean>("bumi_box_save_recording", { data: recordingBase64 });
      if (!destroyed) status.textContent = saved ? "WAV 录音已保存。" : "已取消保存。";
    } catch (cause) { if (!destroyed) status.textContent = String(cause); }
    finally { saving = false; if (!destroyed) updateControls(); }
  });
  test.addEventListener("click", () => {
    void action({ operation: "play", live: false, samples: testTone() });
  });
  play.addEventListener("click", () => {
    if (!recording) return;
    try { void action({ operation: "play", live: false, samples: pcmFromWav(recording) }); }
    catch (cause) { status.textContent = String(cause); }
  });
  playFile.addEventListener("click", () => {
    filePickerSession = audioSession;
    fileInput.click();
  });
  fileInput.addEventListener("change", () => {
    const file = fileInput.files?.[0];
    fileInput.value = "";
    if (!file) return;
    if (filePickerSession !== audioSession) {
      fileStatus.textContent = "盒子连接已变化，请重新选择音频文件。";
      return;
    }
    if (playFile.disabled) {
      fileStatus.textContent = "请先结束当前盒子音频操作。";
      return;
    }
    void playAudioFile(file);
  });
  danceSelect.addEventListener("click", () => {
    dancePickerSession = audioSession;
    danceFile.click();
  });
  danceFile.addEventListener("change", () => {
    const file = danceFile.files?.[0];
    danceFile.value = "";
    if (file && dancePickerSession === audioSession) void configureDanceMusic(file);
  });
  danceClear.addEventListener("click", () => { void configureDanceMusic(); });
  fileToggle.addEventListener("click", () => {
    if (fileToggle.disabled) return;
    if (filePlayback) void changeFilePlayback(filePlayback, "pause");
    else void playAudioFile();
  });
  fileRange.addEventListener("input", () => {
    if (fileRange.disabled) return;
    fileScrubbing = true;
    updateFilePosition();
  });
  fileRange.addEventListener("change", () => {
    fileScrubbing = false;
    if (fileRange.disabled || !filePcm) return;
    const offset = Math.min(filePcm.length, Math.max(0, Math.round(Number(fileRange.value) * PCM_SAMPLE_RATE)));
    if (filePlayback) void changeFilePlayback(filePlayback, { offset });
    else {
      filePosition = offset;
      fileStatus.textContent = "";
      updateControls();
    }
  });
  fileRange.addEventListener("blur", () => {
    if (!fileScrubbing) return;
    fileScrubbing = false;
    updateFilePosition();
  });
  liveButton.addEventListener("click", () => {
    if (liveInput.active()) liveInput.cancel("实时麦克风已停止。");
    else { if (!preview.paused) preview.pause(); void liveInput.start(); }
  });
  stop.addEventListener("click", () => {
    if (filePlayback) void changeFilePlayback(filePlayback, "stop");
    else if (liveInput.active()) liveInput.cancel("实时麦克风已停止。");
    else if (phase === "capturing" || phase === "starting") void action({ operation: "record", enabled: false });
    else if (phase === "idle" && filePcm) {
      fileScrubbing = false;
      filePosition = 0;
      fileStatus.textContent = "音频文件播放已停止。";
      updateControls();
    } else void action({ operation: "stop" });
  });
  volume.addEventListener("input", () => { volumeValue.textContent = `${volume.value}%`; });
  volume.addEventListener("change", async () => {
    if (volumeBusy || !connected || destroyed) return;
    const percent = Number(volume.value);
    const generation = ++volumeGeneration;
    volumeBusy = true;
    volumeTarget = percent;
    clearVolumeTimer();
    updateControls();
    volumeValue.textContent = `${percent}%`;
    volumeTimer = window.setTimeout(() => {
      restoreVolume(generation, "未收到盒子音量确认，请重试。");
    }, 4000);
    try { await audio({ operation: "volume", percent }); }
    catch (cause) { restoreVolume(generation, String(cause)); }
  });

  function disconnect(keepAudio = false) {
    if (destroyed || !connected) return;
    connected = false;
    endingLink = keepAudio;
    ++audioSession;
    ++actionGeneration;
    actionPending = false;
    ++volumeGeneration;
    volumeBusy = false;
    volumeTarget = null;
    clearVolumeTimer();
    const live = liveInput.active();
    liveInput.cancel();
    const playback = filePlayback;
    filePlayback = null;
    filePcm = null;
    filePosition = 0;
    fileScrubbing = false;
    if (playback) void cancelFilePlayback(playback).catch(() => {});
    else if (!live && phase !== "idle" && phase !== "remote") void audio({ operation: "stop" }).catch(() => {});
    phase = "idle";
    playbackStatus = status;
    status.textContent = "";
    fileStatus.textContent = "";
    cameraStatus.textContent = "";
    if (!preview.paused) preview.pause();
    stopPreview();
    updateControls();
  }

  events = audioChannel(audioSession);
  if (confirmedVolume !== null) volume.value = String(confirmedVolume);
  updateControls();
  const startingSession = audioSession;
  void audio({ operation: "start" }).catch(cause => {
    if (connected && startingSession === audioSession) status.textContent = String(cause);
  });

  return {
    update(next: BoxMediaDevice) {
      if (destroyed) return;
      device = next;
      if (!connected) {
        connected = true;
        endingLink = false;
        phase = "idle";
        const session = ++audioSession;
        events = audioChannel(session);
        void audio({ operation: "start" }).catch(cause => {
          if (connected && session === audioSession) status.textContent = String(cause);
        });
      }
      if (!volumeBusy && typeof next.volume === "number") {
        confirmedVolume = next.volume;
        volume.value = String(next.volume);
      }
      updateControls();
    },
    disconnect,
    destroy() {
      disconnect();
      destroyed = true;
      if (recordingUrl) URL.revokeObjectURL(recordingUrl);
      recordingUrl = "";
      preview.removeAttribute("src");
    },
  };
}
