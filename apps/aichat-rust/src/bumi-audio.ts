import { listen } from "@tauri-apps/api/event";
import type { BumiAudioEvent, Request, Snapshot } from "./bumi-control-types";
import { bindSpeech, bindVolume, button, commandLabels, text } from "./bumi-workspace";

const BLE_TTS_MAX_BYTES = 120;
const WIFI_TTS_MAX_BYTES = 500;
const encoder = new TextEncoder();

interface AudioControllerOptions {
  volume: HTMLInputElement;
  speech: HTMLInputElement;
  render(): void;
  request(request: Request, success?: string, activity?: string): Promise<void>;
  state: {
    readonly snapshot: Snapshot;
    readonly pending: boolean;
    readonly disconnecting: boolean;
    readonly error: string;
  };
}

function utf8Bytes(value: string): number {
  return encoder.encode(value).byteLength;
}

function formatXmlyReturn(payload: unknown): string {
  if (typeof payload === "string") return payload;
  if (payload && typeof payload === "object") {
    try {
      const compact = JSON.stringify(payload);
      return compact.length > 240 ? `${compact.slice(0, 240)}…` : compact;
    } catch {
      return String(payload);
    }
  }
  return "";
}

export function createBumiAudio(options: AudioControllerOptions) {
  const { volume, speech, render, request, state } = options;

  const panel = document.getElementById("audio-panel");
  const ttsEnable = document.getElementById("audio-tts-enable") as HTMLInputElement | null;
  const ttsInput = document.getElementById("audio-tts-text") as HTMLInputElement | null;
  const ttsSend = document.getElementById("audio-tts-send") as HTMLButtonElement | null;
  const ttsStop = document.getElementById("audio-tts-stop") as HTMLButtonElement | null;
  const listRefresh = document.getElementById("audio-list-refresh") as HTMLButtonElement | null;
  const stopPlay = document.getElementById("audio-stop-play") as HTMLButtonElement | null;
  const fileList = document.getElementById("audio-file-list");
  const xmlyPrev = document.getElementById("audio-xmly-prev") as HTMLButtonElement | null;
  const xmlyPause = document.getElementById("audio-xmly-pause") as HTMLButtonElement | null;
  const xmlyStop = document.getElementById("audio-xmly-stop") as HTMLButtonElement | null;
  const xmlyNext = document.getElementById("audio-xmly-next") as HTMLButtonElement | null;
  const xmlyPlay = document.getElementById("audio-xmly-play") as HTMLButtonElement | null;
  const xmlyTrackId = document.getElementById("audio-xmly-track-id") as HTMLInputElement | null;
  const xmlyAlbumId = document.getElementById("audio-xmly-album-id") as HTMLInputElement | null;
  const xmlyTrackTitle = document.getElementById("audio-xmly-track-title") as HTMLInputElement | null;
  const xmlySort = document.getElementById("audio-xmly-sort") as HTMLSelectElement | null;
  const xmlyReturn = document.getElementById("audio-xmly-return");

  let statusNote = "";
  let xmlyReturnNote = "";
  let liveFiles: string[] | null = null;
  let renderedListKey = "";
  let listeningAudio = false;
  let ttsConnection = "";

  function setStatus(message: string) {
    statusNote = message;
    if (document.getElementById("audio-status")) text("audio-status", message);
  }

  function currentFiles(): string[] {
    if (liveFiles !== null) return liveFiles;
    return state.snapshot.audioFiles ?? [];
  }

  function renderFileList(files: string[], wifiConnected: boolean, disabled: boolean) {
    if (!fileList) return;
    const key = JSON.stringify({ wifiConnected, disabled, files });
    if (key === renderedListKey) return;
    renderedListKey = key;
    if (!files.length) {
      const empty = document.createElement("p");
      empty.className = "teach-empty";
      empty.textContent = wifiConnected
        ? "暂无已加载的机器人音频文件。点击“刷新音频列表”读取机器人上的音频文件。"
        : "通过 Wi-Fi 连接机器人后，点击“刷新音频列表”可读取并播放机器人端音频文件。";
      fileList.replaceChildren(empty);
      return;
    }
    const items: HTMLElement[] = [];
    for (const filename of files) {
      const item = document.createElement("div");
      item.className = "teach-item";
      item.setAttribute("role", "listitem");

      const info = document.createElement("div");
      info.className = "teach-item-info";
      const label = document.createElement("strong");
      label.className = "teach-item-name";
      label.textContent = filename;
      info.append(label);

      const actions = document.createElement("div");
      actions.className = "teach-item-actions";

      const play = document.createElement("button");
      play.type = "button";
      play.className = "secondary";
      play.textContent = "播放";
      play.disabled = disabled;
      play.dataset.audioPlay = filename;
      play.addEventListener("click", () => {
        void playFile(filename);
      });

      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "teach-delete";
      remove.textContent = "删除";
      remove.disabled = disabled;
      remove.dataset.audioDelete = filename;
      remove.addEventListener("click", () => {
        void deleteFile(filename);
      });

      actions.append(play, remove);
      item.append(info, actions);
      items.push(item);
    }
    fileList.replaceChildren(...items);
  }

  async function sendTts() {
    if (!ttsInput || !ttsEnable?.checked || state.pending || state.disconnecting || !state.snapshot.connected) return;
    const { connectionId, connected } = state.snapshot;
    const content = ttsInput.value.trim();
    const isWifi = state.snapshot.transport === "wifi";
    const maxBytes = isWifi ? WIFI_TTS_MAX_BYTES : BLE_TTS_MAX_BYTES;
    if (!content) {
      setStatus("请输入要让机器人说的内容。");
      return;
    }
    const bytes = utf8Bytes(content);
    if (bytes > maxBytes) {
      setStatus(`说话内容超出上限（当前 ${bytes} 字节，${isWifi ? "Wi-Fi" : "BLE"} 上限 ${maxBytes} UTF-8 字节）。`);
      return;
    }
    const submitted = "已发送试用指令，机器人是否播放未知。";
    await request(
      { operation: "send", command: { action: "speak", text: content }, ...(connectionId && { connectionId }) },
      submitted,
      "正在发送文字说话试用指令…",
    );
    if (state.snapshot.connectionId !== connectionId || state.snapshot.connected?.id !== connected.id) return;
    setStatus(state.error || submitted);
  }

  async function stopTts() {
    const { connectionId, connected, transport } = state.snapshot;
    if (!ttsEnable?.checked || !connected || state.pending || state.disconnecting || transport !== "wifi") return;
    const submitted = "已发送停止指令，机器人是否停止播放未知。";
    await request(
      { operation: "send", command: { action: "stopSpeak" }, ...(connectionId && { connectionId }) },
      submitted,
      "正在发送停止说话指令…",
    );
    if (state.snapshot.connectionId !== connectionId || state.snapshot.connected?.id !== connected.id) return;
    setStatus(state.error || submitted);
  }

  async function refreshAudioList() {
    if (state.pending || state.disconnecting || state.snapshot.transport !== "wifi") return;
    await request(
      { operation: "send", command: { action: "audioList" } },
      commandLabels.audioList,
      "正在读取机器人上的音频列表（show_audio_list）…",
    );
    if (!state.error) {
      liveFiles = null;
      const count = (state.snapshot.audioFiles ?? []).length;
      setStatus(count ? `已读取机器人音频列表，共 ${count} 个文件。` : "机器人音频列表为空。");
    } else {
      setStatus(state.error);
    }
    render();
  }

  async function playFile(filename: string) {
    if (state.pending || state.disconnecting || state.snapshot.transport !== "wifi") return;
    await request(
      { operation: "send", command: { action: "playAudio", filename } },
      `已请求机器人播放音频：${filename}`,
      `正在发送 play_audio：${filename}…`,
    );
    setStatus(state.error || `已请求机器人喇叭播放：${filename}。`);
  }

  async function stopLocalAudio() {
    if (state.pending || state.disconnecting || state.snapshot.transport !== "wifi") return;
    await request(
      { operation: "send", command: { action: "stopAudio" } },
      commandLabels.stopAudio,
      "正在停止机器人音频播放…",
    );
    setStatus(state.error || commandLabels.stopAudio);
  }

  async function deleteFile(filename: string) {
    if (state.pending || state.disconnecting || state.snapshot.transport !== "wifi") return;
    if (!window.confirm(`确定删除机器人上的音频文件“${filename}”吗？此操作无法撤销。`)) return;
    await request(
      { operation: "send", command: { action: "deleteAudio", filename } },
      `已发送删除音频指令：${filename}`,
      `正在删除机器人音频：${filename}…`,
    );
    if (!state.error) {
      if (liveFiles !== null) liveFiles = liveFiles.filter(item => item !== filename);
      setStatus(`已删除机器人音频：${filename}。`);
    } else {
      setStatus(state.error);
    }
    render();
  }

  async function playXmly() {
    if (!xmlyTrackId || state.pending || state.disconnecting || state.snapshot.transport !== "wifi") return;
    const trackId = xmlyTrackId.value.trim();
    if (!trackId) {
      setStatus("请输入喜马拉雅曲目 ID（trackId）。");
      return;
    }
    const albumId = xmlyAlbumId?.value.trim() ?? "";
    const trackTitle = xmlyTrackTitle?.value.trim() ?? "";
    const sort = xmlySort?.value === "desc" ? "desc" : "asc";
    await request(
      {
        operation: "send",
        command: {
          action: "xmlyPlay",
          trackId,
          albumId,
          sort,
          currentTime: 0,
          trackTitle,
          duration: 0,
        },
      },
      commandLabels.xmlyPlay,
      `正在请求机器人播放喜马拉雅曲目 #${trackId}…`,
    );
    setStatus(state.error || `已向机器人下发喜马拉雅播放指令（trackId=${trackId}）。`);
  }

  async function sendXmlyControl(action: "xmlyPause" | "xmlyStop" | "xmlyNext" | "xmlyPrev") {
    if (state.pending || state.disconnecting || state.snapshot.transport !== "wifi") return;
    await request({ operation: "send", command: { action } }, commandLabels[action]);
    setStatus(state.error || commandLabels[action]);
  }

  function ensureAudioListener() {
    if (listeningAudio) return;
    listeningAudio = true;
    void listen<BumiAudioEvent>(
      "bumi:audio",
      event => {
        const msg = event.payload;
        if (!msg || !state.snapshot.connected) return;
        if (msg.kind === "audio_list" && Array.isArray(msg.files)) {
          liveFiles = msg.files;
          render();
        } else if (msg.kind === "xmly_return") {
          xmlyReturnNote = formatXmlyReturn(msg.payload);
          render();
        } else if (msg.kind === "audio_upload_result") {
          setStatus(`收到机器人音频上传回执：${formatXmlyReturn(msg.payload)}`);
          render();
        }
      },
      { target: "bumi-control" },
    ).catch(() => {
      listeningAudio = false;
    });
  }

  function renderPanel(locked: boolean) {
    volume.disabled = locked;
    button("set-volume").disabled = locked;
    speech.disabled = locked;
    button("speak").disabled = locked || !speech.value.trim();

    const supported = state.snapshot.robotAudioVersion === 1;
    const { connected: device, connectionId, transport } = state.snapshot;
    const connection = supported && device ? JSON.stringify([device.id, connectionId, transport]) : "";
    if (connection !== ttsConnection) {
      if (ttsEnable) ttsEnable.checked = false;
      ttsConnection = connection;
    }
    if (!panel) return;
    panel.hidden = !supported;
    if (!supported) return;

    const connected = state.snapshot.connected !== null;
    const isWifi = connected && state.snapshot.transport === "wifi";
    if (isWifi) ensureAudioListener();
    const wifiLocked = locked || !isWifi;
    const stopLocked = !isWifi || state.pending || state.disconnecting;

    if (document.getElementById("audio-transport-badge")) {
      text(
        "audio-transport-badge",
        !connected
          ? "未连接 · 连接后通过机器人自带喇叭播放"
          : isWifi
            ? "Wi-Fi 链路 · 本地音频与喜马拉雅控制"
            : "BLE 链路 · 音量控制",
      );
    }

    const maxBytes = isWifi ? WIFI_TTS_MAX_BYTES : BLE_TTS_MAX_BYTES;
    const bytes = ttsInput ? utf8Bytes(ttsInput.value.trim()) : 0;
    if (document.getElementById("audio-tts-bytes")) {
      text("audio-tts-bytes", `${bytes} / ${maxBytes} 字节`);
    }
    const ttsLocked = locked || !connected || !ttsEnable?.checked;
    if (ttsEnable) ttsEnable.disabled = locked || !connected;
    if (ttsInput) ttsInput.disabled = ttsLocked;
    if (ttsSend) ttsSend.disabled = ttsLocked || bytes === 0 || bytes > maxBytes;
    if (ttsStop) ttsStop.disabled = stopLocked || !ttsEnable?.checked;

    if (listRefresh) listRefresh.disabled = wifiLocked;
    if (stopPlay) stopPlay.disabled = stopLocked;
    if (document.getElementById("audio-local-note")) {
      text(
        "audio-local-note",
        !connected
          ? "通过 Wi-Fi 连接机器人后，可查看、播放或删除机器人本地音频文件。"
          : isWifi
            ? "点击“刷新音频列表”读取机器人上的文件，按文件名由机器人喇叭播放（play_audio）。"
            : "机器人本地音频管理与播放仅支持 Wi-Fi（TCP 8888），请先在上方通过 Wi-Fi 连接机器人。",
      );
    }
    renderFileList(connected ? currentFiles() : [], isWifi, wifiLocked);

    if (xmlyPrev) xmlyPrev.disabled = wifiLocked;
    if (xmlyNext) xmlyNext.disabled = wifiLocked;
    if (xmlyPause) xmlyPause.disabled = stopLocked;
    if (xmlyStop) xmlyStop.disabled = stopLocked;
    if (xmlyTrackId) xmlyTrackId.disabled = wifiLocked;
    if (xmlyAlbumId) xmlyAlbumId.disabled = wifiLocked;
    if (xmlyTrackTitle) xmlyTrackTitle.disabled = wifiLocked;
    if (xmlySort) xmlySort.disabled = wifiLocked;
    if (xmlyPlay) xmlyPlay.disabled = wifiLocked || !(xmlyTrackId?.value.trim());
    if (xmlyReturn) {
      xmlyReturn.hidden = !xmlyReturnNote;
      xmlyReturn.textContent = xmlyReturnNote ? `机器人回包（xmly_return）：${xmlyReturnNote}` : "";
    }
    if (document.getElementById("audio-status")) text("audio-status", statusNote);
  }

  function reset() {
    if (ttsEnable) ttsEnable.checked = false;
    statusNote = "";
    xmlyReturnNote = "";
    liveFiles = null;
    renderedListKey = "";
  }

  function initialize() {
    bindVolume(volume, percent => void request({ operation: "send", command: { action: "volume", percent } }, commandLabels.volume));
    bindSpeech(speech, render, utterance => {
      void request({ operation: "send", command: { action: "speak", text: utterance } }, commandLabels.speak);
    });

    ttsEnable?.addEventListener("change", render);
    ttsInput?.addEventListener("input", render);
    ttsInput?.addEventListener("keydown", event => {
      if (event.key === "Enter" && !event.isComposing && event.keyCode !== 229 && ttsSend && !ttsSend.disabled) {
        event.preventDefault();
        ttsSend.click();
      }
    });
    ttsSend?.addEventListener("click", () => { void sendTts(); });
    ttsStop?.addEventListener("click", () => { void stopTts(); });
    listRefresh?.addEventListener("click", () => { void refreshAudioList(); });
    stopPlay?.addEventListener("click", () => { void stopLocalAudio(); });

    xmlyTrackId?.addEventListener("input", render);
    xmlyPrev?.addEventListener("click", () => { void sendXmlyControl("xmlyPrev"); });
    xmlyPause?.addEventListener("click", () => { void sendXmlyControl("xmlyPause"); });
    xmlyStop?.addEventListener("click", () => { void sendXmlyControl("xmlyStop"); });
    xmlyNext?.addEventListener("click", () => { void sendXmlyControl("xmlyNext"); });
    xmlyPlay?.addEventListener("click", () => { void playXmly(); });
  }

  return { initialize, render: renderPanel, reset };
}
