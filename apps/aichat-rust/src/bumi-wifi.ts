import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Request, SavedWifiCredential, Snapshot, WifiRobotDevice } from "./bumi-control-types";
import { button, text } from "./bumi-workspace";

interface RobotCameraChoice {
  label: string;
}

interface RobotCameraMessage {
  image?: string;
  mime?: string;
  status?: string;
  ended?: string;
}

interface WifiDiscoveryEvent {
  listening: boolean;
  devices: WifiRobotDevice[];
  error?: string;
}

interface WifiAutoConnectEvent {
  active: boolean;
  name?: string;
  armed?: boolean;
  disabled?: boolean;
  connected?: boolean;
  error?: string;
  snapshot?: Snapshot;
}

export async function subscribeRobotCamera(
  onFrame: (imageBase64: string, mime?: string) => void,
  onEnded: (reason: string) => void,
  onStatus?: (message: string) => void,
): Promise<{ transport: string; close: () => void }> {
  let stopped = false;
  const options = { streamId: crypto.randomUUID() };
  const frames = new Channel<RobotCameraMessage>();
  frames.onmessage = message => {
    if (stopped) return;
    if (message.ended) onEnded(message.ended);
    else if (message.image) onFrame(message.image, message.mime);
    else if (message.status) onStatus?.(message.status);
  };
  const transport: string = await invoke("bumi_robot_camera", { enabled: true, frames, options });
  function close() {
    if (stopped) return;
    stopped = true;
    frames.onmessage = () => {};
    if (transport === "udp-image") {
      void invoke("bumi_robot_camera", { enabled: false, frames: new Channel(), options }).catch(() => {});
    }
  }
  return { transport, close };
}

export async function openRobotCamera(
  onFrame: (imageBase64: string, mime?: string) => void,
  onEnded: (reason: string) => void,
  onStatus?: (message: string) => void,
): Promise<() => void> {
  return (await subscribeRobotCamera(onFrame, onEnded, onStatus)).close;
}

interface WifiControllerOptions {
  pageId: string;
  blePicker: HTMLSelectElement;
  render(): void;
  request(request: Request, success?: string, activity?: string): Promise<void>;
  acceptSnapshot(snapshot: Snapshot): void;
  watchRobotDisconnect(): Promise<void>;
  tryAutomaticRemote(): Promise<void> | undefined;
  confirmedWalk(): boolean;
  remoteDriving(): boolean;
  onConnected(): Promise<unknown> | undefined;
  openRobotCameraView?(): Promise<void>;
  state: {
    readonly snapshot: Snapshot;
    readonly disconnecting: boolean;
    readonly leaving: boolean;
    pending: boolean;
    error: string;
    operation: string;
  };
}

export function createBumiWifi(options: WifiControllerOptions) {
  const {
    pageId, blePicker, render, request, acceptSnapshot, watchRobotDisconnect,
    tryAutomaticRemote, confirmedWalk, remoteDriving, onConnected, openRobotCameraView, state,
  } = options;

  const panel = document.getElementById("wifi-panel") as HTMLDetailsElement;
  const ssidInput = document.getElementById("wifi-ssid") as HTMLInputElement;
  const networkPicker = document.getElementById("wifi-network-picker") as HTMLUListElement;
  const networkChoice = document.getElementById("wifi-network-choice") as HTMLDetailsElement;
  const networkStatus = document.getElementById("wifi-network-status")!;
  const passwordInput = document.getElementById("wifi-password") as HTMLInputElement;
  const togglePassword = button("wifi-toggle-password");
  const editHotspotPassword = document.getElementById("wifi-edit-hotspot-password") as HTMLButtonElement;
  const encryptInput = document.getElementById("wifi-use-encryption") as HTMLInputElement;
  const ipInput = document.getElementById("wifi-ip") as HTMLInputElement;
  const wifiPicker = document.getElementById("wifi-device-picker") as HTMLSelectElement;
  const wifiChoice = document.getElementById("wifi-device-choice")!;
  const historyRow = document.getElementById("wifi-history-row");
  const historyPicker = document.getElementById("wifi-history-picker") as HTMLSelectElement | null;
  const historyDeleteBtn = document.getElementById("wifi-history-delete") as HTMLButtonElement | null;
  const bandHint = document.getElementById("wifi-band-hint");
  const openCameraBtn = document.getElementById("wifi-open-camera") as HTMLButtonElement | null;

  function setPasswordRevealed(revealed: boolean): void {
    passwordInput.type = revealed ? "text" : "password";
    togglePassword.setAttribute("aria-pressed", String(revealed));
  }

  function setPassword(value: string): void {
    if (passwordInput.value !== value) setPasswordRevealed(false);
    passwordInput.value = value;
  }

  let nextAttempt = 0;
  let activeAttemptId: string | null = null;
  let ssidTouched = false;
  let passwordTouched = false;
  let scanningNetworks = false;
  let renderedDevicesKey = "";
  let renderedHistoryKey = "";
  let statusNote = "";
  let discovery: WifiDiscoveryEvent | null = null;
  let autoTargetName: string | null = null;
  let autoActive = false;
  let autoError = "";
  let preparedConnectionId: string | null = null;
  let setupRequested = false;
  let robotCamera: RobotCameraChoice | null = null;
  const host = window as Window & {
    __keepworkRobotCamera?: { current: () => RobotCameraChoice | null; open: typeof openRobotCamera };
    __keepworkRobotCameraNotify?: (camera: RobotCameraChoice | null) => void;
  };
  host.__keepworkRobotCamera = { current: () => robotCamera, open: openRobotCamera };

  function publishRobotCamera() {
    const canStream = state.snapshot.robotCameraVersion === 1
      && state.snapshot.connected !== null
      && state.snapshot.transport === "wifi"
      && Boolean(state.snapshot.wifiIp)
      && !state.disconnecting;
    const label = canStream
      ? `Bumi 内置摄像头（${state.snapshot.connected?.name?.trim() || state.snapshot.wifiIp}）`
      : "";
    const next = label ? { label } : null;
    if ((robotCamera?.label ?? "") === (next?.label ?? "")) return;
    robotCamera = next;
    host.__keepworkRobotCameraNotify?.(next);
  }

  function setStatus(message: string) {
    statusNote = message;
    text("wifi-status", message);
  }

  function reconnectTarget() {
    return autoTargetName ?? state.snapshot.wifiAutoReconnectName ?? null;
  }

  function renderDiscoveryStatus() {
    const element = document.getElementById("wifi-discovery-status")!;
    if (state.snapshot.wifiAutoDiscoveryVersion !== 1) {
      element.hidden = true;
      return;
    }
    element.hidden = false;
    const devices = state.snapshot.wifiDevices ?? [];
    const first = devices[0];
    const target = reconnectTarget();
    let message: string;
    if (autoActive) {
      message = `正在自动重连 ${target ?? first?.name ?? "Bumi"}…`;
    } else if (state.snapshot.connected && state.snapshot.transport === "wifi") {
      message = `Wi-Fi 已连接；UDP 9090 自动发现和断线重连保持开启。`;
    } else if (first) {
      message = `在线：${first.name}（${first.perceptionIp}）${devices.length > 1 ? `，另有 ${devices.length - 1} 台` : ""}。${target ? `等待自动重连 ${target}。` : "可选择后手动连接。"}`;
    } else if (target) {
      message = autoError
        ? `${target} 暂未自动重连：${autoError} 将继续等待上线广播。`
        : `正在等待 ${target} 的 UDP 9090 上线广播，收到后自动重连。`;
    } else if (discovery?.error) {
      message = `自动发现暂不可用：${discovery.error} 仍可手动扫描或输入 IP 连接。`;
    } else if (discovery?.listening) {
      message = "正在自动监听 UDP 9090；暂未发现在线机器人。";
    } else {
      message = "正在启动 UDP 9090 自动发现…";
    }
    text("wifi-discovery-status", message);
  }

  async function readConnectedTelemetry(automatic = false) {
    if (!state.snapshot.connected || state.disconnecting) return;
    const name = state.snapshot.connected.name || "Bumi";
    const message = automatic ? `已自动重连 ${name}` : `已通过 Wi-Fi 连接 ${name}`;
    await request(
      { operation: "send", command: { action: "battery" } },
      `${message}。电量已更新。`,
      `${message}。正在查询电量和状态…`,
    );
    if (!state.snapshot.connected || state.disconnecting || confirmedWalk()) return;
    await request(
      { operation: "send", command: { action: "status" } },
      `${message}。电量和状态已更新。`,
      `${message}。正在查询状态…`,
    );
  }

  function renderDevices(devices: WifiRobotDevice[]) {
    const key = JSON.stringify(devices);
    if (key !== renderedDevicesKey) {
      renderedDevicesKey = key;
      const previous = wifiPicker.value;
      const placeholder = document.createElement("option");
      placeholder.value = "";
      placeholder.textContent = devices.length ? "请选择局域网机器人…" : "暂未发现局域网机器人";
      wifiPicker.replaceChildren(placeholder);
      for (const device of devices) {
        const option = document.createElement("option");
        option.value = device.perceptionIp;
        option.textContent = `${device.name} · ${device.perceptionIp}`;
        wifiPicker.appendChild(option);
      }
      if (devices.some(item => item.perceptionIp === previous)) {
        wifiPicker.value = previous;
      } else if (devices.length === 1) {
        wifiPicker.value = devices[0].perceptionIp;
        if (!ipInput.value.trim()) ipInput.value = devices[0].perceptionIp;
      }
    }
    wifiChoice.hidden = devices.length === 0;
  }

  function savedCredentials(): SavedWifiCredential[] {
    return state.snapshot.wifiCredentials ?? [];
  }

  function defaultSsid(): string {
    return state.snapshot.wifiInfo?.ssid ?? savedCredentials()[0]?.ssid ?? "";
  }

  function defaultCredentials() {
    const ssid = defaultSsid();
    const password = savedCredentials().find(item => item.ssid === ssid)?.password ?? "";
    return { ssid, password };
  }

  function refreshInfo() {
    if (!state.leaving && !state.pending && !state.disconnecting) {
      void request({ operation: "wifiInfo" }, "", "正在读取本机 Wi-Fi…");
    }
  }

  function findSavedCredential(ssid: string): SavedWifiCredential | undefined {
    const trimmed = ssid.trim();
    if (!trimmed) return undefined;
    return savedCredentials().find(item => item.ssid === trimmed);
  }

  function setSsid(ssid: string, touched: boolean) {
    const changedNetwork = ssidInput.value.trim() !== ssid;
    ssidInput.value = ssid;
    ssidTouched = touched;
    const matched = findSavedCredential(ssid);
    if (matched) {
      setPassword(matched.password);
      encryptInput.checked = matched.useEncryption;
      passwordTouched = false;
    } else if (changedNetwork) {
      setPassword("");
      encryptInput.checked = encryptInput.defaultChecked;
      passwordTouched = false;
    }
  }

  async function scanNetworks() {
    if (scanningNetworks || ssidInput.disabled) return;
    scanningNetworks = true;
    networkPicker.replaceChildren();
    networkStatus.hidden = false;
    networkStatus.textContent = "正在扫描附近 Wi-Fi…";
    render();
    let networks: { ssid: string }[] = [];
    try {
      networks = await invoke<{ ssid: string }[]>("bumi_box_link", { request: { operation: "scanWifi" } });
      networkStatus.textContent = networks.length ? "" : "未发现附近 Wi-Fi，可手动输入名称。";
    } catch (cause) {
      networkStatus.textContent = String(cause);
    }
    const current = state.snapshot.wifiInfo;
    const options = new Map<string, string>();
    if (current?.ssid) {
      options.set(current.ssid, `${current.ssid}（${current.isHotspot ? "本机热点" : "本机已连接"}）`);
    }
    for (const { ssid } of networks) {
      if (!options.has(ssid)) options.set(ssid, ssid);
    }
    for (const [ssid, label] of options) {
      const row = document.createElement("li");
      const selectNetwork = document.createElement("button");
      selectNetwork.type = "button";
      selectNetwork.className = "secondary";
      selectNetwork.textContent = label;
      selectNetwork.addEventListener("click", () => {
        if (ssidInput.disabled) return;
        setSsid(ssid, true);
        networkChoice.open = false;
        ssidInput.focus();
        render();
      });
      row.append(selectNetwork);
      networkPicker.append(row);
    }
    networkStatus.hidden = !networkStatus.textContent;
    scanningNetworks = false;
    render();
  }

  function applySavedCredential(entry: SavedWifiCredential, announce = false) {
    ssidInput.value = entry.ssid;
    setPassword(entry.password);
    encryptInput.checked = entry.useEncryption;
    ssidTouched = true;
    passwordTouched = true;
    if (announce) {
      setStatus(`已填入历史 Wi-Fi「${entry.ssid}」的凭据。`);
    }
  }

  function renderHistory(credentials: SavedWifiCredential[], locked: boolean) {
    const supported = state.snapshot.wifiHistoryVersion === 1;
    if (!historyRow || !historyPicker) return;
    if (!supported || credentials.length === 0) {
      historyRow.hidden = true;
      if (historyDeleteBtn) historyDeleteBtn.hidden = true;
      renderedHistoryKey = "";
      return;
    }
    const key = JSON.stringify(credentials.map(item => [item.ssid, item.password.length > 0, item.useEncryption]));
    if (key !== renderedHistoryKey) {
      renderedHistoryKey = key;
      const placeholder = document.createElement("option");
      placeholder.value = "";
      placeholder.textContent = `选择已保存的 Wi-Fi（共 ${credentials.length} 条）…`;
      historyPicker.replaceChildren(placeholder);
      for (const item of credentials) {
        const option = document.createElement("option");
        option.value = item.ssid;
        option.textContent = item.password
          ? `${item.ssid}（已保存密码）`
          : `${item.ssid}（无密码）`;
        historyPicker.appendChild(option);
      }
    }
    const currentSsid = ssidInput.value.trim();
    const matched = credentials.some(item => item.ssid === currentSsid);
    historyPicker.value = matched ? currentSsid : "";
    historyRow.hidden = false;
    historyPicker.disabled = locked;
    if (historyDeleteBtn) {
      historyDeleteBtn.hidden = !matched;
      historyDeleteBtn.disabled = locked || !matched;
    }
  }

  function renderBandHint() {
    if (!bandHint) return;
    const ssid = ssidInput.value.trim();
    const info = state.snapshot.wifiInfo;
    const matchesCurrent5g = Boolean(ssid && info?.ssid === ssid && info.band === "5GHz");
    const looks5gName = /(?:^|[\s_-])5g(?:hz)?$/i.test(ssid);
    if (matchesCurrent5g || looks5gName) {
      bandHint.textContent = "提示：当前 Wi-Fi 疑似 5GHz 频段；若 Bumi 仅支持 2.4GHz 导致配网超时，请改填同路由器的 2.4GHz Wi-Fi 名称。";
      bandHint.hidden = false;
    } else {
      bandHint.textContent = "";
      bandHint.hidden = true;
    }
  }

  function renderPanel() {
    publishRobotCamera();
    const supported = state.snapshot.wifiControlVersion === 1;
    panel.hidden = !supported;
    if (!supported) return;
    if (setupRequested) {
      setupRequested = false;
      panel.open = true;
      panel.scrollIntoView({ block: "nearest" });
    }
    renderDiscoveryStatus();
    const credentials = savedCredentials();
    if (!ssidTouched && !passwordTouched) {
      const ssid = defaultSsid();
      if (ssidInput.value !== ssid) setSsid(ssid, false);
    }
    if (!passwordTouched && !passwordInput.value && ssidInput.value.trim()) {
      const matched = findSavedCredential(ssidInput.value);
      if (matched) {
        setPassword(matched.password);
        encryptInput.checked = matched.useEncryption;
      }
    }
    const info = state.snapshot.wifiInfo;
    if (info?.connected && info.ssid) {
      const meta = [info.bssid, info.band].filter(Boolean).join(" · ");
      const source = info.isHotspot ? "本机热点 Wi-Fi" : "当前电脑 Wi-Fi";
      text("wifi-current-info", `${source}：${info.ssid}${meta ? `（${meta}）` : ""}`);
    } else if (info?.note) {
      text("wifi-current-info", info.note);
    } else {
      text("wifi-current-info", "可扫描附近 Wi-Fi 或手动输入名称。");
    }
    editHotspotPassword.hidden = !(info?.isHotspot && info.ssid === ssidInput.value.trim());

    const connected = state.snapshot.connected !== null;
    const wifiConnected = connected && state.snapshot.transport === "wifi";
    if (!wifiConnected) preparedConnectionId = null;
    if (!wifiConnected && activeAttemptId === null
      && (statusNote.startsWith("已通过 Wi-Fi 连接") || statusNote.startsWith("已自动重连"))) {
      statusNote = "";
    }
    const busy = state.pending || state.disconnecting || !state.snapshot.available;
    const locked = busy || wifiConnected || autoActive;
    renderDevices(state.snapshot.wifiDevices ?? []);
    renderHistory(credentials, locked);
    renderBandHint();

    ssidInput.disabled = locked;
    passwordInput.disabled = locked;
    togglePassword.disabled = locked;
    encryptInput.disabled = locked;
    ipInput.disabled = locked;
    wifiPicker.disabled = locked;
    networkChoice.inert = locked;
    if (locked) networkChoice.open = false;
    button("wifi-scan-networks").disabled = locked || scanningNetworks;
    button("wifi-refresh-info").disabled = locked;
    button("wifi-provision").disabled = locked || !ssidInput.value.trim();
    button("wifi-scan").disabled = locked;
    button("wifi-connect").disabled = locked || !ipInput.value.trim();
    if (openCameraBtn) {
      const showCamera = wifiConnected && state.snapshot.robotCameraVersion === 1;
      openCameraBtn.hidden = !showCamera;
      openCameraBtn.disabled = !showCamera || busy;
    }
    const showCancel = activeAttemptId !== null || (!wifiConnected && (autoActive || reconnectTarget() !== null));
    button("wifi-cancel").hidden = !showCancel;
    button("wifi-cancel").disabled = !showCancel || busy;
    text("wifi-cancel", activeAttemptId !== null ? "取消" : autoActive ? "取消自动重连" : "禁用自动重连");
    text("wifi-status", statusNote);
  }

  async function runWifiAction(
    activity: string,
    work: (attemptId: string) => Promise<Snapshot>,
    onSuccess: (result: Snapshot) => Promise<void> | void,
    onError?: () => Promise<void> | void,
  ) {
    const wifiConnected = state.snapshot.connected !== null && state.snapshot.transport === "wifi";
    if (state.pending || state.disconnecting || wifiConnected) return;
    const attemptId = `${pageId}-wifi-${++nextAttempt}`;
    activeAttemptId = attemptId;
    state.pending = true;
    state.error = "";
    state.operation = activity;
    setStatus(activity);
    render();
    let result: Snapshot | undefined;
    try {
      result = await work(attemptId);
      if (activeAttemptId !== attemptId) return;
      acceptSnapshot(result);
    } catch (cause) {
      if (activeAttemptId !== attemptId) return;
      state.error = String(cause);
      setStatus(String(cause));
      await onError?.();
      return;
    } finally {
      if (activeAttemptId === attemptId) {
        activeAttemptId = null;
        state.pending = false;
        render();
      }
    }
    if (result) await onSuccess(result);
  }

  async function finishWifiConnect(automatic = false) {
    if (!state.snapshot.connected || state.snapshot.transport !== "wifi") return;
    const link = state.snapshot.connectionId;
    if (!link || preparedConnectionId === link) return;
    preparedConnectionId = link;
    autoActive = false;
    autoError = "";
    if (state.snapshot.remoteAutoRoute === true) await watchRobotDisconnect().catch(() => {});
    const diagnosticStop = onConnected();
    const name = state.snapshot.connected.name || "Bumi";
    const ip = state.snapshot.wifiIp ? `（${state.snapshot.wifiIp}:8888）` : "";
    const message = automatic
      ? `已自动重连 ${name}${ip}。${confirmedWalk() ? "已进入行走模式。" : ""}`
      : `已通过 Wi-Fi 连接 ${name}${ip}，并已自动断开蓝牙连接。${confirmedWalk() ? "已进入行走模式。" : ""}`;
    state.operation = message;
    setStatus(message);
    render();
    await diagnosticStop;
    if (state.snapshot.connectionId !== link || state.disconnecting) return;
    await tryAutomaticRemote();
    if (!remoteDriving() && state.snapshot.connectionId === link) await readConnectedTelemetry(automatic);
  }

  async function syncConnection() {
    if (state.snapshot.connected && state.snapshot.transport === "wifi") {
      await finishWifiConnect(true);
    }
  }

  async function disableAutoReconnect() {
    if (!autoActive && !reconnectTarget()) return;
    state.pending = true;
    state.error = "";
    state.operation = "正在停止自动重连…";
    render();
    try {
      acceptSnapshot(await invoke<Snapshot>("bumi_control", { request: { operation: "disconnect" } }));
      autoTargetName = null;
      autoActive = false;
      autoError = "";
      setStatus("已禁用 Wi-Fi 自动重连。机器人重新上线后仍可手动连接。");
      state.operation = "已禁用 Wi-Fi 自动重连。";
    } catch (cause) {
      state.error = String(cause);
      setStatus(String(cause));
    } finally {
      state.pending = false;
      render();
    }
  }

  async function cancel(disableIdleAutoReconnect = false) {
    const attemptId = activeAttemptId;
    if (!attemptId) {
      if (disableIdleAutoReconnect) await disableAutoReconnect();
      return;
    }
    activeAttemptId = null;
    setStatus("正在取消 Wi-Fi 操作…");
    state.operation = "正在取消 Wi-Fi 操作…";
    render();
    try {
      const result = await invoke<Snapshot>("bumi_control", {
        request: { operation: "cancelConnection", attemptId },
      });
      acceptSnapshot(result);
      setStatus("已取消 Wi-Fi 操作。");
      state.operation = "已取消 Wi-Fi 操作。";
    } catch (cause) {
      state.error = String(cause);
      setStatus(String(cause));
    } finally {
      state.pending = false;
      render();
    }
  }

  function openSetup() {
    setupRequested = true;
    renderPanel();
  }

  function initialize() {
    window.addEventListener("aichat:bumi-wifi-connect", openSetup);
    void listen<WifiDiscoveryEvent>("bumi:wifi-discovery", event => {
      discovery = event.payload;
      acceptSnapshot({ ...state.snapshot, wifiDevices: event.payload.devices });
      render();
    }, { target: "bumi-control" }).catch(() => {});
    void listen<WifiAutoConnectEvent>("bumi:wifi-auto-connect", event => {
      const payload = event.payload;
      if (payload.disabled) {
        autoTargetName = null;
        autoError = "";
      } else if (payload.name) {
        autoTargetName = payload.name;
      }
      autoActive = payload.active;
      if (payload.error) autoError = payload.error;
      else if (payload.armed || payload.connected || payload.disabled) autoError = "";
      if (payload.snapshot) {
        acceptSnapshot(payload.snapshot);
        void finishWifiConnect(true).catch(cause => {
          state.error = String(cause);
          render();
        });
      }
      render();
    }, { target: "bumi-control" }).catch(() => {});
    ssidInput.addEventListener("input", () => {
      ssidTouched = true;
      const matched = findSavedCredential(ssidInput.value);
      if (matched && !passwordTouched) {
        setPassword(matched.password);
        encryptInput.checked = matched.useEncryption;
      }
      render();
    });
    passwordInput.addEventListener("input", () => {
      passwordTouched = true;
    });
    togglePassword.addEventListener("click", () => {
      setPasswordRevealed(passwordInput.type === "password");
    });
    editHotspotPassword.addEventListener("click", () => {
      void invoke("bumi_control", { request: { operation: "openHotspotSettings" } }).catch(cause => {
        state.error = String(cause);
        render();
      });
    });
    historyPicker?.addEventListener("change", () => {
      const selected = findSavedCredential(historyPicker.value);
      if (selected) {
        applySavedCredential(selected, true);
      }
      render();
    });
    historyDeleteBtn?.addEventListener("click", () => {
      const ssid = historyPicker?.value.trim();
      if (!ssid) return;
      void request(
        { operation: "deleteWifiCredential", ssid },
        `已删除历史 Wi-Fi「${ssid}」的凭据。`,
        "正在删除历史 Wi-Fi 凭据…",
      ).then(() => {
        if (state.error) return;
        if (ssidInput.value.trim() === ssid) {
          setPassword("");
          passwordTouched = false;
        }
        setStatus(`已删除历史 Wi-Fi「${ssid}」的凭据。`);
        render();
      });
    });
    ipInput.addEventListener("input", render);
    wifiPicker.addEventListener("change", () => {
      if (wifiPicker.value) ipInput.value = wifiPicker.value;
      render();
    });
    const refreshOpenPanel = () => {
      if (panel.open && !panel.hidden && !networkChoice.open) refreshInfo();
    };
    panel.addEventListener("toggle", () => {
      if (!panel.open) setPasswordRevealed(false);
      refreshOpenPanel();
    });
    window.addEventListener("focus", refreshOpenPanel);
    button("wifi-scan-networks").addEventListener("click", () => void scanNetworks());
    networkChoice.addEventListener("toggle", () => {
      if (networkChoice.open) void scanNetworks();
    });
    networkChoice.addEventListener("keydown", event => {
      if (event.key !== "Escape" || !networkChoice.open) return;
      event.stopPropagation();
      networkChoice.open = false;
      networkChoice.querySelector("summary")?.focus();
    });
    button("wifi-refresh-info").addEventListener("click", () => {
      void request({ operation: "wifiInfo" }, "已读取本机 Wi-Fi 信息。", "正在读取本机 Wi-Fi 信息…")
        .then(() => {
          if (state.error) return;
          const ssid = state.snapshot.wifiInfo?.ssid;
          if (ssid) setSsid(ssid, false);
          render();
        });
    });
    button("wifi-provision").addEventListener("click", () => {
      const ssid = ssidInput.value.trim();
      if (!ssid) return;
      const password = passwordInput.value;
      const useEncryption = encryptInput.checked;
      const deviceId = blePicker.value || undefined;
      void runWifiAction(
        "正在通过 BLE 下发 Wi-Fi 凭据并等待机器人上线（UDP 9090 → TCP 8888）…",
        attemptId => invoke<Snapshot>("bumi_control", {
          request: { operation: "wifiProvision", deviceId, ssid, password, useEncryption, attemptId },
        }),
        async () => { await finishWifiConnect(); },
        async () => {
          try {
            acceptSnapshot(await invoke<Snapshot>("bumi_control", { request: { operation: "status" } }));
          } catch {
            // Keep the provisioning error if status cannot be refreshed.
          }
        },
      );
    });
    button("wifi-scan").addEventListener("click", () => {
      void runWifiAction(
        "正在被动监听局域网 UDP 9090 机器人广播（约 6 秒）…",
        attemptId => invoke<Snapshot>("bumi_control", {
          request: { operation: "wifiScan", timeoutSecs: 6, attemptId },
        }),
        result => {
          const count = result.wifiDevices?.length ?? 0;
          if (count === 0) {
            setStatus("6 秒内未收到局域网机器人 UDP 9090 广播。请先执行“蓝牙配网并连接”，或确认机器人与电脑在同一局域网。");
          } else {
            const first = result.wifiDevices![0];
            ipInput.value = first.perceptionIp;
            setStatus(`发现 ${count} 台局域网机器人：${first.name}（${first.perceptionIp}）。点击“连接 Wi-Fi”即可控制。`);
          }
          render();
        },
      );
    });
    button("wifi-connect").addEventListener("click", () => {
      const ip = ipInput.value.trim();
      if (!ip) return;
      const device = (state.snapshot.wifiDevices ?? []).find(item => item.perceptionIp === ip);
      void runWifiAction(
        `正在连接机器人 Wi-Fi TCP ${ip}:8888…`,
        attemptId => invoke<Snapshot>("bumi_control", {
          request: { operation: "wifiConnect", ip, name: device?.name, attemptId },
        }),
        async () => { await finishWifiConnect(); },
      );
    });
    button("wifi-cancel").addEventListener("click", () => { void cancel(true); });
    openCameraBtn?.addEventListener("click", () => {
      void openRobotCameraView?.();
    });
  }

  return {
    initialize,
    openSetup,
    render: renderPanel,
    defaultCredentials,
    refreshInfo,
    cancel,
    syncConnection,
    autoReconnectEnabled: () => reconnectTarget() !== null,
    working: () => activeAttemptId !== null,
  };
}
