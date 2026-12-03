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
type Phase = "idle" | "starting" | "capturing" | "stopping" | "playing" | "live";
type AudioEvent =
  | { type: "state"; phase: Phase; message?: string }
  | { type: "recording"; wav: string; seconds: number }
  | { type: "progress"; seconds: number }
  | { type: "volume"; percent: number };
type AudioRequest =
  | { operation: "start" | "stop" }
  | { operation: "record"; enabled: boolean }
  | { operation: "play"; live: boolean; samples: number[] }
  | { operation: "send"; samples: number[] }
  | { operation: "volume"; percent: number };

function pcmFromWav(wav: Uint8Array): number[] {
  const view = new DataView(wav.buffer, wav.byteOffset, wav.byteLength);
  const ascii = (start: number, end: number) => new TextDecoder().decode(wav.subarray(start, end));
  if (wav.length < 48 || wav.length % 2 || ascii(0, 4) !== "RIFF" || ascii(8, 12) !== "WAVE"
      || ascii(12, 16) !== "fmt " || ascii(36, 40) !== "data"
      || view.getUint32(4, true) !== wav.length - 8 || view.getUint32(16, true) !== 16
      || view.getUint16(20, true) !== 1 || view.getUint16(22, true) !== 1
      || view.getUint32(24, true) !== 16000 || view.getUint32(28, true) !== 32000
      || view.getUint16(32, true) !== 2 || view.getUint16(34, true) !== 16
      || view.getUint32(40, true) !== wav.length - 44) {
    throw new Error("当前录音不是可播放的 16 kHz 单声道 WAV。");
  }
  if (wav.length - 44 > 16000 * 2 * 120) throw new Error("盒子单次最多播放 2 分钟，请先保存这段录音。");
  const samples: number[] = [];
  for (let offset = 44; offset < wav.length; offset += 2) samples.push(view.getInt16(offset, true));
  return samples;
}

function base64Bytes(value: string) {
  const binary = atob(value);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);
  return bytes;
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
  const test = element<HTMLButtonElement>("test");
  const liveButton = element<HTMLButtonElement>("live");
  const stop = element<HTMLButtonElement>("stop");
  const volume = element<HTMLInputElement>("volume");
  const volumeValue = element<HTMLOutputElement>("volume-value");
  const status = element("status");
  let device = initial;
  let connected = true;
  let destroyed = false;
  let phase: Phase = "idle";
  let audioSession = 1;
  let events: Channel<AudioEvent>;
  let actionPending = false;
  let actionGeneration = 0;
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

  function updateControls() {
    camera.disabled = !connected || device.camera === false || cameraOpening;
    camera.textContent = cameraOpening ? "正在开启…" : cameraActive ? "关闭预览" : "开启预览";
    record.disabled = !connected || actionPending || !["idle", "starting", "capturing"].includes(phase) || liveInput.active();
    record.textContent = phase === "capturing" ? "结束收音" : phase === "starting" && !liveInput.active() ? "取消收音" : "开始收音";
    record.setAttribute("aria-pressed", String(phase === "starting" || phase === "capturing"));
    recordTime.textContent = phase === "stopping" ? "正在生成 WAV…" : recordTime.textContent;
    listen.disabled = !recording;
    listen.textContent = preview.paused ? "电脑试听" : "暂停试听";
    save.disabled = !recording || saving;
    play.disabled = !connected || !recording || phase !== "idle" || actionPending || liveInput.active();
    test.disabled = !connected || phase !== "idle" || actionPending || liveInput.active();
    liveButton.disabled = !connected || phase !== "idle" && !liveInput.active() || actionPending;
    liveButton.textContent = liveInput.active() ? "停止实时麦克风" : "开始实时麦克风";
    liveButton.setAttribute("aria-pressed", String(liveInput.active()));
    stop.disabled = !connected || phase === "idle" && !liveInput.active() || phase === "stopping";
    volume.disabled = !connected || volumeBusy;
    volumeValue.textContent = confirmedVolume === null ? "—" : `${confirmedVolume}%`;
  }

  function setPhase(next: Phase, message?: string) {
    phase = next;
    if (message) status.textContent = message;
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

  function audio(request: AudioRequest) {
    return invoke<void>("bumi_box_audio", { request, events });
  }

  function audioChannel(session: number) {
    const channel = new Channel<AudioEvent>();
    channel.onmessage = event => {
      if (!connected || destroyed || session !== audioSession) return;
      if (event.type === "state") {
        if (event.phase !== "live" && liveInput.active()) {
          nativeDrivenCancel = true;
          liveInput.cancel();
          nativeDrivenCancel = false;
        }
        setPhase(event.phase, event.message);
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
    if (actionPending || !connected || destroyed) return;
    const generation = ++actionGeneration;
    actionPending = true;
    updateControls();
    try { await audio(request); }
    catch (cause) { if (generation === actionGeneration && connected) status.textContent = String(cause); }
    finally {
      if (generation === actionGeneration) {
        actionPending = false;
        updateControls();
      }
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
    if (!preview.paused) preview.pause();
    void action({ operation: "play", live: false, samples: testTone() });
  });
  play.addEventListener("click", () => {
    if (!recording) return;
    if (!preview.paused) preview.pause();
    try { void action({ operation: "play", live: false, samples: pcmFromWav(recording) }); }
    catch (cause) { status.textContent = String(cause); }
  });
  liveButton.addEventListener("click", () => {
    if (liveInput.active()) liveInput.cancel("实时麦克风已停止。");
    else { if (!preview.paused) preview.pause(); void liveInput.start(); }
  });
  stop.addEventListener("click", () => {
    if (liveInput.active()) liveInput.cancel("实时麦克风已停止。");
    else if (phase === "capturing" || phase === "starting") void action({ operation: "record", enabled: false });
    else void action({ operation: "stop" });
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
    if (!live && phase !== "idle") void audio({ operation: "stop" }).catch(() => {});
    phase = "idle";
    status.textContent = "";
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
