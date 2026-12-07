import { invoke } from "@tauri-apps/api/core";
import type { Request, Snapshot, WifiRobotDevice } from "./bumi-control-types";
import { button, text } from "./bumi-workspace";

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
    tryAutomaticRemote, confirmedWalk, remoteDriving, onConnected, state,
  } = options;

  const panel = document.getElementById("wifi-panel") as HTMLDetailsElement;
  const ssidInput = document.getElementById("wifi-ssid") as HTMLInputElement;
  const passwordInput = document.getElementById("wifi-password") as HTMLInputElement;
  const encryptInput = document.getElementById("wifi-use-encryption") as HTMLInputElement;
  const ipInput = document.getElementById("wifi-ip") as HTMLInputElement;
  const wifiPicker = document.getElementById("wifi-device-picker") as HTMLSelectElement;
  const wifiChoice = document.getElementById("wifi-device-choice")!;

  let nextAttempt = 0;
  let activeAttemptId: string | null = null;
  let ssidTouched = false;
  let renderedDevicesKey = "";
  let statusNote = "";

  function setStatus(message: string) {
    statusNote = message;
    text("wifi-status", message);
  }

  async function readConnectedTelemetry() {
    if (!state.snapshot.connected || state.disconnecting) return;
    const name = state.snapshot.connected.name || "Bumi";
    await request(
      { operation: "send", command: { action: "battery" } },
      `已通过 Wi-Fi 连接 ${name}。电量已更新。`,
      `已通过 Wi-Fi 连接 ${name}。正在查询电量和状态…`,
    );
    if (!state.snapshot.connected || state.disconnecting || confirmedWalk()) return;
    await request(
      { operation: "send", command: { action: "status" } },
      `已通过 Wi-Fi 连接 ${name}。电量和状态已更新。`,
      `已通过 Wi-Fi 连接 ${name}。正在查询状态…`,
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

  function renderPanel() {
    const supported = state.snapshot.wifiControlVersion === 1;
    panel.hidden = !supported;
    if (!supported) return;
    // Open by default on Windows/hosts that report Wi-Fi info before a connection exists.
    if (!ssidTouched && !ssidInput.value.trim() && state.snapshot.wifiInfo?.ssid) {
      ssidInput.value = state.snapshot.wifiInfo.ssid;
    }
    const info = state.snapshot.wifiInfo;
    if (info?.connected && info.ssid) {
      text("wifi-current-info", `当前电脑 Wi-Fi：${info.ssid}${info.bssid ? `（${info.bssid}）` : ""}`);
    } else if (info?.note) {
      text("wifi-current-info", info.note);
    } else {
      text("wifi-current-info", "点击“读取当前 Wi-Fi”可自动填入路由器名称。");
    }

    const connected = state.snapshot.connected !== null;
    const wifiConnected = connected && state.snapshot.transport === "wifi";
    if (!wifiConnected && activeAttemptId === null && statusNote.startsWith("已通过 Wi-Fi 连接")) {
      statusNote = "";
    }
    const busy = state.pending || state.disconnecting || !state.snapshot.available;
    const locked = busy || wifiConnected;
    renderDevices(state.snapshot.wifiDevices ?? []);

    ssidInput.disabled = locked;
    passwordInput.disabled = locked;
    encryptInput.disabled = locked;
    ipInput.disabled = locked;
    wifiPicker.disabled = locked;
    button("wifi-refresh-info").disabled = busy;
    button("wifi-provision").disabled = locked || !ssidInput.value.trim();
    button("wifi-scan").disabled = locked;
    button("wifi-connect").disabled = locked || !ipInput.value.trim();
    button("wifi-cancel").hidden = activeAttemptId === null;
    button("wifi-cancel").disabled = activeAttemptId === null;
    text("wifi-status", statusNote);
  }

  async function runWifiAction(
    activity: string,
    work: (attemptId: string) => Promise<Snapshot>,
    onSuccess: (result: Snapshot) => Promise<void> | void,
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

  async function finishWifiConnect() {
    if (!state.snapshot.connected) return;
    const link = state.snapshot.connectionId;
    if (state.snapshot.remoteAutoRoute === true) await watchRobotDisconnect().catch(() => {});
    const diagnosticStop = onConnected();
    const name = state.snapshot.connected.name || "Bumi";
    const ip = state.snapshot.wifiIp ? `（${state.snapshot.wifiIp}:8888）` : "";
    const message = `已通过 Wi-Fi 连接 ${name}${ip}，并已自动断开蓝牙连接。${confirmedWalk() ? "已进入行走模式。" : ""}`;
    state.operation = message;
    setStatus(message);
    render();
    await diagnosticStop;
    if (state.snapshot.connectionId !== link || state.disconnecting) return;
    await tryAutomaticRemote();
    if (!remoteDriving() && state.snapshot.connectionId === link) await readConnectedTelemetry();
  }

  async function cancel() {
    const attemptId = activeAttemptId;
    if (!attemptId) return;
    activeAttemptId = null;
    setStatus("正在取消 Wi-Fi 操作…");
    state.operation = "正在取消 Wi-Fi 操作…";
    render();
    try {
      const next = await invoke<Snapshot>("bumi_control", {
        request: { operation: "cancelConnection", attemptId },
      });
      acceptSnapshot(next);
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

  function initialize() {
    ssidInput.addEventListener("input", () => {
      ssidTouched = true;
      render();
    });
    ipInput.addEventListener("input", render);
    wifiPicker.addEventListener("change", () => {
      if (wifiPicker.value) ipInput.value = wifiPicker.value;
      render();
    });
    button("wifi-refresh-info").addEventListener("click", () => {
      void request({ operation: "wifiInfo" }, "已读取当前电脑 Wi-Fi 信息。", "正在读取当前电脑 Wi-Fi 信息…")
        .then(() => {
          if (state.snapshot.wifiInfo?.ssid) {
            ssidInput.value = state.snapshot.wifiInfo.ssid;
            ssidTouched = false;
          }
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
          request: {
            operation: "wifiProvision",
            deviceId,
            ssid,
            password,
            useEncryption,
            attemptId,
          },
        }),
        async () => { await finishWifiConnect(); },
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
      const matched = (state.snapshot.wifiDevices ?? []).find(d => d.perceptionIp === ip);
      void runWifiAction(
        `正在连接机器人 Wi-Fi TCP ${ip}:8888…`,
        attemptId => invoke<Snapshot>("bumi_control", {
          request: { operation: "wifiConnect", ip, name: matched?.name, attemptId },
        }),
        async () => { await finishWifiConnect(); },
      );
    });
    button("wifi-cancel").addEventListener("click", () => { void cancel(); });
  }

  return {
    initialize,
    render: renderPanel,
    cancel,
    working: () => activeAttemptId !== null,
  };
}
