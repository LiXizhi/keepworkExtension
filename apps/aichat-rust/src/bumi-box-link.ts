import { Channel, invoke } from "@tauri-apps/api/core";
import { setupBumiBoxMedia } from "./bumi-box-media";

interface Device {
  ip: string;
  port: number;
  id?: string | null;
  name?: string | null;
  firmware?: string | null;
  camera?: boolean;
  h264?: boolean;
  width?: number | null;
  height?: number | null;
  cameraStreaming?: boolean | null;
  volume?: number | null;
}

interface BoxCameraChoice {
  label: string;
}

interface BoxCameraMessage {
  jpeg?: string;
  ended?: string;
}

export async function openBoxCamera(
  onFrame: (jpegBase64: string) => void,
  onEnded: (reason: string) => void,
): Promise<() => void> {
  let stopped = false;
  const frames = new Channel<BoxCameraMessage>();
  frames.onmessage = message => {
    if (stopped) return;
    if (message.ended) onEnded(message.ended);
    else if (message.jpeg) onFrame(message.jpeg);
  };
  await invoke("bumi_box_camera", { enabled: true, frames });
  return () => {
    if (stopped) return;
    stopped = true;
    void invoke("bumi_box_camera", { enabled: false, frames: new Channel() }).catch(() => {});
  };
}

interface Network {
  ssid: string;
  rssi: number;
  channel: number;
  band: "unknown" | "ghz2" | "ghz5" | "ghz6";
  security: "open" | "wep" | "wpa" | "wpa2" | "wpa3" | "wpa3Transition" | "owe" | "enterprise" | "unknown";
  isBox: boolean;
}

interface Status {
  last?: { ip: string; id?: string | null; requiresKey?: boolean; autoConnectDisabled?: boolean } | null;
  connected?: Device | null;
  disconnectReason?: string | null;
  bleProvisionVersion?: number;
  bleProvisionProgress?: boolean;
  bleProvisionSendOnly?: boolean;
}

interface BleDevice {
  id: string;
  name: string;
}

type Request =
  // `lan` lets the desktop look for the box on this computer's networks when no
  // address is given or no box answers at the one given.
  | { operation: "status" | "scan" | "scanWifi" | "disconnect" | "bleScan" | "bleCancel" }
  | { operation: "connect"; ip?: string; key: string; expectedId?: string; lan: boolean; provisionedName?: string }
  | { operation: "bleProvision"; deviceId: string; ssid: string; password: string; sendOnly?: boolean };

const SECURITY: Record<Network["security"], string> = {
  open: "开放", wep: "WEP", wpa: "WPA", wpa2: "WPA2", wpa3: "WPA3", wpa3Transition: "WPA2/WPA3",
  owe: "增强开放", enterprise: "企业级", unknown: "未知",
};
const BAND: Record<Network["band"], string> = { unknown: "", ghz2: "2.4G", ghz5: "5G", ghz6: "6G" };

function signal(rssi: number) {
  return rssi >= -55 ? "强" : rssi >= -70 ? "中" : "弱";
}

function validIPv4(address: string) {
  return /^(?:(?:0|[1-9]\d{0,2})\.){3}(?:0|[1-9]\d{0,2})$/.test(address)
    && !address.split(".").some(octet => Number(octet) > 255);
}

function boxLink<T>(request: Request, progress?: Channel<string>): Promise<T> {
  return invoke<T>("bumi_box_link", progress ? { request, progress } : { request });
}

export function setupBumiBoxLink(defaultCredentials: () => { ssid: string; password: string }, refreshWifiInfo: () => void) {
  const field = <T extends HTMLElement>(name: string) => document.getElementById(`box-link-${name}`) as T;
  const form = field<HTMLFormElement>("form");
  const ip = field<HTMLInputElement>("ip");
  const key = field<HTMLInputElement>("key");
  const picker = field<HTMLSelectElement>("picker");
  const choices = field("devices");
  const scanButton = field<HTMLButtonElement>("scan");
  const wifiScan = field<HTMLButtonElement>("wifi-scan");
  const wifi = field("wifi");
  const wifiTitle = field("wifi-title");
  const wifiList = field("wifi-list");
  const connectButton = field<HTMLButtonElement>("connect");
  const cancelButton = field<HTMLButtonElement>("cancel");
  const disconnectButton = field<HTMLButtonElement>("disconnect");
  const state = field("state");
  const status = field("status");
  const logPanel = field<HTMLDetailsElement>("log-panel");
  const logOutput = field("log");
  const details = field("details");
  const ble = field<HTMLDetailsElement>("ble");
  const bleForm = field<HTMLFormElement>("ble-form");
  const bleScan = field<HTMLButtonElement>("ble-scan");
  const blePicker = field<HTMLSelectElement>("ble-picker");
  const bleChoices = field("ble-devices");
  const bleSsid = field<HTMLInputElement>("ble-ssid");
  const blePassword = field<HTMLInputElement>("ble-password");
  const bleProvision = field<HTMLButtonElement>("ble-provision");
  const bleUseBumiWifi = field<HTMLButtonElement>("ble-use-bumi-wifi");
  let busy: "loading" | "scan" | "wifi" | "connect" | "disconnect" | "bleScan" | "bleProvision" | "bleCancel" | null = "loading";
  let device: Device | null = null;
  let last: Status["last"];
  // Boxes listed by the last search, and the one picked from that list.
  let scanned: Device[] = [];
  let chosen: Device | null = null;
  let bleSupported = false;
  let bleProgressSupported = false;
  let bleSendOnlySupported = false;
  let bleDevices: BleDevice[] = [];
  let bleWifiEdited = false;
  let reusedWifiSsid = "";
  let requireLanSelection = false;
  let generation = 0;
  let interval: number | undefined;
  let polling = false;
  let boxCamera: BoxCameraChoice | null = null;
  let media: ReturnType<typeof setupBumiBoxMedia> | null = null;
  let destroyed = false;
  const logEntries: string[] = [];
  let lastLogMessage = "";
  const host = window as Window & {
    __keepworkBoxCamera?: { current: () => BoxCameraChoice | null; open: typeof openBoxCamera };
    __keepworkBoxCameraNotify?: (camera: BoxCameraChoice | null) => void;
  };
  host.__keepworkBoxCamera = { current: () => boxCamera, open: openBoxCamera };

  function publishCamera() {
    const label = device && device.camera !== false ? device.name?.trim() || "xiaozhi-box" : "";
    const next = label ? { label } : null;
    if ((boxCamera?.label ?? "") === (next?.label ?? "")) return;
    boxCamera = next;
    host.__keepworkBoxCameraNotify?.(next);
  }

  function syncWifiCredentials() {
    if (destroyed || !bleSupported || device || bleWifiEdited) return;
    const { ssid, password } = defaultCredentials();
    if (bleSsid.value !== ssid) bleSsid.value = ssid;
    if (blePassword.value !== password) blePassword.value = password;
    reusedWifiSsid = password ? ssid : "";
  }

  function appendLog(message: string) {
    if (destroyed || !message || message === lastLogMessage) return;
    lastLogMessage = message;
    logEntries.push(`[${new Date().toLocaleTimeString()}] ${message}`);
    if (logEntries.length > 80) logEntries.shift();
    logOutput.textContent = logEntries.join("\n");
    logOutput.scrollTop = logOutput.scrollHeight;
  }

  function update(message = "") {
    state.dataset.state = busy ? "working" : device ? "connected" : "offline";
    state.textContent = busy ? "处理中" : device ? "已连接" : "未连接";
    status.textContent = message;
    appendLog(message);
    const locked = Boolean(busy || device);
    ip.disabled = key.disabled = picker.disabled = scanButton.disabled = wifiScan.disabled = connectButton.disabled = locked;
    disconnectButton.hidden = !device;
    disconnectButton.disabled = Boolean(busy);
    cancelButton.hidden = busy !== "scan" && busy !== "wifi" && busy !== "connect" && busy !== "bleScan" && busy !== "bleProvision";
    ble.hidden = !bleSupported || Boolean(device);
    bleScan.disabled = locked;
    const bleFieldsLocked = locked || bleDevices.length === 0;
    blePicker.disabled = bleSsid.disabled = blePassword.disabled = bleUseBumiWifi.disabled = bleFieldsLocked;
    syncWifiCredentials();
    updateBleProvisionButton();
    details.hidden = !device;
    details.textContent = device
      ? [device.name, `${device.ip}:${device.port}`, device.firmware && `固件 ${device.firmware}`].filter(Boolean).join(" · ")
      : "";
    publishCamera();
    if (!device) {
      media?.disconnect();
    } else if (media) {
      media.update(device);
    } else {
      media = setupBumiBoxMedia(device);
    }
  }

  function updateBleProvisionButton() {
    bleProvision.disabled = !bleSupported || Boolean(busy || device) || !blePicker.value;
  }

  function clearAudio() {
    // The native monitor owns the firmware stop command during link shutdown.
    media?.disconnect(true);
  }

  function stopPolling() {
    if (interval !== undefined) window.clearInterval(interval);
    interval = undefined;
  }

  function startPolling() {
    stopPolling();
    interval = window.setInterval(async () => {
      if (busy || !device || polling) return;
      const current = generation;
      polling = true;
      try {
        const snapshot = await boxLink<Status>({ operation: "status" });
        if (destroyed) return;
        if (current === generation && !snapshot.connected) {
          stopPolling();
          device = null;
          clearAudio();
          update(snapshot.disconnectReason || "盒子连接已断开。");
        } else if (current === generation) {
          device = snapshot.connected ?? null;
          update();
        }
      } catch {
        if (current === generation) update("暂时无法确认盒子的连接状态。");
      } finally {
        polling = false;
      }
    }, 3000);
  }

  function acceptConnection(found: Device, pairingKey: string) {
    device = found;
    last = { ip: found.ip, id: found.id, requiresKey: Boolean(pairingKey) };
    ip.value = found.ip;
    requireLanSelection = false;
    key.value = "";
    startPolling();
    return `已连接盒子 ${found.ip}:${found.port}。`;
  }

  async function connect(expectedId?: string, lan = !requireLanSelection) {
    if (busy || device) return;
    const address = ip.value.trim();
    if (requireLanSelection && !address) {
      update("请选择刚配网的盒子，或手动输入盒子的 IPv4 地址。");
      return;
    }
    if (address && !validIPv4(address)) {
      update("请输入盒子的 IPv4 地址，或点击“扫描设备”。");
      ip.focus();
      return;
    }
    const current = ++generation;
    busy = "connect";
    blePassword.value = "";
    const pairingKey = key.value;
    update(address ? `正在连接盒子 ${address}${lan ? "，连不上时会自动在局域网中查找" : ""}…` : "正在扫描局域网中的盒子…");
    let message = "";
    try {
      const found = await boxLink<Device | Device[]>({ operation: "connect", ip: address || undefined, key: pairingKey, expectedId, lan });
      if (destroyed) { void boxLink({ operation: "disconnect" }).catch(() => {}); return; }
      if (current !== generation) return;
      if (Array.isArray(found)) {
        // Several boxes are on the network; the user has to say which one.
        showDevices(found);
        ip.value = "";
        message = `${address ? `无法访问盒子 ${address}。` : ""}局域网中有 ${found.length} 个盒子，请选择后连接。`;
      } else {
        message = acceptConnection(found, pairingKey);
      }
    } catch (cause) {
      message = String(cause);
    } finally {
      if (current === generation) {
        busy = null;
        update(message);
      }
    }
  }

  async function run<T>(
    kind: "scan" | "wifi" | "bleScan",
    pending: string,
    request: Request,
    accept: (reply: T) => string,
  ) {
    const current = ++generation;
    busy = kind;
    update(pending);
    let message = "";
    try {
      const reply = await boxLink<T>(request);
      if (current !== generation) return;
      message = accept(reply);
    } catch (cause) {
      message = String(cause);
    } finally {
      if (current === generation) {
        busy = null;
        update(message);
      }
    }
    return current;
  }

  function showDevices(devices: Device[]) {
    scanned = devices;
    chosen = null;
    const placeholder = document.createElement("option");
    placeholder.value = "";
    placeholder.textContent = "请选择盒子…";
    picker.replaceChildren(placeholder);
    for (const item of devices) {
      const option = document.createElement("option");
      option.value = item.ip;
      option.textContent = [item.name || item.id || "视频语音盒子", `${item.ip}:${item.port}`].join(" · ");
      picker.append(option);
    }
    picker.value = "";
    choices.hidden = devices.length === 0;
  }

  function showBleDevices(devices: BleDevice[]) {
    bleDevices = devices;
    const placeholder = document.createElement("option");
    placeholder.value = "";
    placeholder.textContent = "请选择 BUMI_ 盒子…";
    const options = devices.map(item => {
      const option = document.createElement("option");
      option.value = item.id;
      option.textContent = item.name;
      return option;
    });
    blePicker.replaceChildren(placeholder, ...options);
    blePicker.value = "";
    bleChoices.hidden = devices.length === 0;
  }

  function showNetworks(networks: Network[]) {
    wifiTitle.textContent = `附近 Wi-Fi 热点（${networks.length}）`;
    wifiList.replaceChildren(...networks.map(network => {
      const row = document.createElement("li");
      const name = document.createElement("span");
      const meta = document.createElement("span");
      row.className = network.isBox ? "box" : "";
      name.className = "wifi-name";
      name.textContent = network.ssid;
      meta.className = "wifi-meta";
      meta.textContent = [
        network.isBox && "盒子热点",
        `${signal(network.rssi)} ${network.rssi} dBm`,
        SECURITY[network.security],
        [BAND[network.band], network.channel && `通道 ${network.channel}`].filter(Boolean).join(" "),
      ].filter(Boolean).join(" · ");
      row.replaceChildren(name, meta);
      return row;
    }));
    wifi.hidden = networks.length === 0;
  }

  function hotspotSummary(networks: Network[]) {
    const boxes = networks.filter(network => network.isBox);
    if (!networks.length) return "未发现 Wi-Fi 热点。请确认 Wi-Fi 已开启，并靠近盒子后重试。";
    if (boxes.length === 1) {
      return `发现盒子热点 ${boxes[0].ssid}（信号${signal(boxes[0].rssi)}）。请在系统 Wi-Fi 列表中加入该热点，再点击“扫描设备”。`;
    }
    if (boxes.length > 1) {
      return `发现 ${boxes.length} 个盒子热点。请在系统 Wi-Fi 列表中加入其中一个，再点击“扫描设备”。`;
    }
    return `发现 ${networks.length} 个 Wi-Fi 热点，未发现 xiaozhi-box 热点。请确认盒子已开机并靠近电脑后重试。`;
  }

  async function scanLan() {
    if (busy || device) return;
    if (requireLanSelection && chosen?.ip === ip.value) ip.value = "";
    choices.hidden = true;
    let reconnect: Device | undefined;
    const completed = await run<Device[]>("scan", "正在扫描局域网中的盒子，约需 3 秒…", { operation: "scan" }, devices => {
      showDevices(devices);
      if (!requireLanSelection && last?.id && !last.requiresKey && !last.autoConnectDisabled && !key.value) {
        const id = last.id;
        reconnect = devices.find(item => item.id === id);
        if (reconnect) {
          chosen = reconnect;
          ip.value = picker.value = reconnect.ip;
          return "已找到上次连接的盒子。";
        }
      }
      if (devices.length === 1 && !requireLanSelection) {
        ip.value = picker.value = devices[0].ip;
        return "已找到盒子，点击“连接盒子”。";
      }
      return devices.length ? "请选择盒子并连接。" : "未发现盒子。请确认电脑与盒子在同一网络，再扫描设备或手动输入盒子 IP。";
    });
    if (completed === generation && reconnect) await connect(reconnect.id ?? undefined, false);
  }

  scanButton.addEventListener("click", () => { void scanLan(); });

  async function findProvisionedBox(name: string, deadline: number) {
    const rounds = 3;
    const found = new Map<string, Device>();
    for (let round = 1; round <= rounds; round++) {
      let foundTarget = false;
      const completed = await run<Device[]>(
        "scan",
        `正在扫描局域网中的盒子（第 ${round}/${rounds} 轮）…`,
        { operation: "scan" },
        devices => {
          for (const item of devices) {
            found.set(item.id || item.ip, item);
            foundTarget ||= item.name === name || item.id === name;
          }
          showDevices([...found.values()]);
          const addresses = devices.map(item => `${item.ip}:${item.port}`).join("、");
          return addresses
            ? `第 ${round} 轮发现盒子 ${addresses}。请选择要连接的盒子。`
            : `第 ${round} 轮未发现盒子。`;
        },
      );
      if (completed !== generation || destroyed || busy || device) return;
      if (foundTarget || Date.now() >= deadline) break;
    }
    if (!found.size) update("盒子已确认连接 Wi-Fi，但局域网暂未发现盒子。请确认电脑与盒子在同一网络，或手动输入盒子 IP。");
  }

  async function provisionAndConnect(
    request: Extract<Request, { operation: "bleProvision" }>,
    name: string,
    current: number,
  ) {
    const address = ip.value.trim();
    const pairingKey = key.value;
    const connection: Request = {
      operation: "connect",
      ip: validIPv4(address) ? address : undefined,
      key: pairingKey,
      lan: true,
      provisionedName: name,
    };
    const attempts = 10;
    let failure = "";
    for (let round = 1; round <= 2; round++) {
      busy = "bleProvision";
      update(round === 1 ? `正在向 ${name} 发送 Wi-Fi 设置…` : "10 次局域网连接未成功，正在重新发送 Wi-Fi 设置…");
      await boxLink<null>({ ...request, sendOnly: true }, provisionProgress(current));
      if (current !== generation) return;
      busy = "connect";
      for (let attempt = 1; attempt <= attempts; attempt++) {
        update(`正在检测盒子局域网连接（第 ${round} 轮，第 ${attempt}/${attempts} 次）…`);
        try {
          const found = await boxLink<Device | Device[]>(connection);
          if (current !== generation) return;
          if (!Array.isArray(found)) {
            clearProvisionForm();
            busy = null;
            update(acceptConnection(found, pairingKey));
            return;
          }
          showDevices(found);
          failure = `发现 ${found.map(item => `${item.ip}:${item.port}`).join("、")}，无法确认哪个是刚配网的盒子。`;
        } catch (cause) {
          if (current !== generation) return;
          failure = String(cause);
        }
        appendLog(failure);
        if (attempt < attempts) {
          await new Promise<void>(resolve => { window.setTimeout(resolve, 1000); });
          if (current !== generation) return;
        }
      }
    }
    throw new Error(`两轮配网后仍未能确认盒子联网。${failure}`);
  }

  function clearProvisionForm() {
    ble.open = false;
    bleSsid.value = "";
    blePassword.value = "";
    reusedWifiSsid = "";
    bleWifiEdited = false;
    showBleDevices([]);
    showDevices([]);
  }

  function provisionProgress(current: number) {
    if (!bleProgressSupported) return undefined;
    const progress = new Channel<string>();
    progress.onmessage = message => {
      if (current === generation && busy === "bleProvision") appendLog(message);
    };
    return progress;
  }

  bleScan.addEventListener("click", () => {
    if (!bleSupported || busy || device) return;
    showBleDevices([]);
    void run<BleDevice[]>("bleScan", "正在扫描可配网的蓝牙盒子…", { operation: "bleScan" }, devices => {
      showBleDevices(devices);
      return devices.length ? "请选择要配网的盒子，再填写 Wi-Fi 名称和密码。" : "未找到可配网的 BUMI_ 盒子。请确认盒子已进入配网模式，并靠近电脑后重试。";
    });
  });

  blePicker.addEventListener("change", updateBleProvisionButton);

  function refreshOpenBle() {
    if (!destroyed && ble.open && !ble.hidden && !busy && !bleWifiEdited) refreshWifiInfo();
  }

  ble.addEventListener("toggle", refreshOpenBle);
  window.addEventListener("focus", refreshOpenBle);

  bleUseBumiWifi.addEventListener("click", () => {
    if (bleUseBumiWifi.disabled) return;
    const ssid = (document.getElementById("wifi-ssid") as HTMLInputElement | null)?.value.trim();
    const password = document.getElementById("wifi-password") as HTMLInputElement | null;
    if (!ssid || !password) {
      update("请先在 Bumi 的 Wi-Fi 配网区填写凭据或选择历史 Wi-Fi。");
      return;
    }
    bleWifiEdited = true;
    bleSsid.value = reusedWifiSsid = ssid;
    blePassword.value = password.value;
    update("已填入 Bumi 的 Wi-Fi 凭据。确认后点击“发送并连接 Wi-Fi”。");
  });
  bleSsid.addEventListener("input", () => {
    bleWifiEdited = true;
    if (reusedWifiSsid && bleSsid.value !== reusedWifiSsid) {
      blePassword.value = "";
      reusedWifiSsid = "";
    }
  });
  blePassword.addEventListener("input", () => {
    bleWifiEdited = true;
    reusedWifiSsid = "";
  });

  bleForm.addEventListener("submit", async event => {
    event.preventDefault();
    if (!bleSupported || busy || device || !bleSsid.value) return;
    const target = bleDevices.find(item => item.id === blePicker.value);
    if (!target) return;
    const deadline = Date.now() + 60_000;
    const current = ++generation;
    bleWifiEdited = true;
    busy = "bleProvision";
    logPanel.open = true;
    update(`正在为 ${target.name} 配置 Wi-Fi，等待盒子确认联网…`);
    const request = { operation: "bleProvision", deviceId: target.id, ssid: bleSsid.value, password: blePassword.value } as const;
    try {
      if (bleSendOnlySupported) {
        await provisionAndConnect(request, target.name, current);
        return;
      }
      await boxLink<null>(request, provisionProgress(current));
      if (current !== generation) return;
      clearProvisionForm();
      ip.value = key.value = "";
      requireLanSelection = true;
      busy = null;
      appendLog("盒子已连接 Wi-Fi。");
      void findProvisionedBox(target.name, deadline);
    } catch (cause) {
      if (current !== generation) return;
      busy = null;
      update(String(cause));
    }
  });

  wifiScan.addEventListener("click", () => {
    if (busy || device) return;
    wifi.hidden = true;
    void run<Network[]>("wifi", "正在扫描附近的 Wi-Fi 热点…如弹出定位授权，请选择「允许」以读取热点名称。", { operation: "scanWifi" }, networks => {
      showNetworks(networks);
      return hotspotSummary(networks);
    });
  });

  picker.addEventListener("change", () => {
    if (!picker.value) {
      if (requireLanSelection && chosen?.ip === ip.value) ip.value = "";
      chosen = null;
      return;
    }
    ip.value = picker.value;
    chosen = scanned.find(item => item.ip === picker.value) ?? null;
  });
  ip.addEventListener("input", () => {
    if (picker.value !== ip.value) picker.value = "";
    chosen = null;
  });
  form.addEventListener("submit", event => {
    event.preventDefault();
    void connect(chosen?.id ?? undefined);
  });

  async function disconnect() {
    if (busy === "disconnect") return;
    const cancelling = busy === "connect" || busy === "scan" || busy === "wifi";
    ++generation;
    busy = "disconnect";
    update(cancelling ? "正在取消…" : "正在断开盒子…");
    let message = "";
    try {
      await boxLink<null>({ operation: "disconnect" });
      if (last) last.autoConnectDisabled = true;
      stopPolling();
      device = null;
      clearAudio();
      key.value = "";
      message = cancelling ? "已取消。" : "已断开盒子。";
    } catch (cause) {
      message = String(cause);
    } finally {
      busy = null;
      update(message);
    }
  }

  async function cancelBle() {
    const provisioning = busy === "bleProvision";
    const current = ++generation;
    busy = "bleCancel";
    blePassword.value = "";
    update("正在取消蓝牙操作…");
    let message = provisioning ? "配网等待已取消。如果盒子已收到设置，可扫描局域网确认。" : "已取消蓝牙扫描。";
    try {
      await boxLink<null>({ operation: "bleCancel" });
    } catch (cause) {
      message = String(cause);
    } finally {
      if (current === generation) {
        busy = null;
        update(message);
      }
    }
  }

  cancelButton.addEventListener("click", () => {
    if (busy === "bleScan" || busy === "bleProvision") void cancelBle();
    else if (busy === "scan" || busy === "wifi" || busy === "connect") void disconnect();
  });
  disconnectButton.addEventListener("click", () => { void disconnect(); });

  update();
  void boxLink<Status>({ operation: "status" }).then(snapshot => {
    if (destroyed) return;
    bleSupported = snapshot.bleProvisionVersion === 1;
    bleProgressSupported = bleSupported && snapshot.bleProvisionProgress === true;
    bleSendOnlySupported = bleSupported && snapshot.bleProvisionSendOnly === true;
    last = snapshot.last;
    busy = null;
    device = snapshot.connected ?? null;
    if (device) {
      ip.value = device.ip;
      startPolling();
      update();
    } else if (snapshot.last) {
      ip.value = snapshot.last.ip;
      if (snapshot.last.autoConnectDisabled) {
        update();
      } else if (snapshot.last.requiresKey) {
        update("请输入上次连接的盒子配对码。");
      } else {
        void connect(snapshot.last.id ?? undefined);
      }
    } else {
      update(snapshot.disconnectReason ?? "");
    }
  }).catch(cause => {
    if (destroyed) return;
    busy = null;
    update(String(cause));
  });

  window.addEventListener("pagehide", () => {
    destroyed = true;
    ++generation;
    blePassword.value = "";
    stopPolling();
    media?.destroy();
    device = null;
    boxCamera = null;
    host.__keepworkBoxCameraNotify?.(null);
  }, { once: true });

  return { syncWifiCredentials };
}
