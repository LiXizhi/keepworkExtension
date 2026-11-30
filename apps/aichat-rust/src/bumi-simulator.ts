import { Channel, invoke } from "@tauri-apps/api/core";
import { bleStatusLabels } from "./bumi-workspace";

const directionCodes = new Map([
  ["up", "ArrowUp"], ["down", "ArrowDown"], ["left", "ArrowLeft"], ["right", "ArrowRight"],
]);
const arrowCodes = new Set(directionCodes.values());
const sampleTimeout = 500;
const loadTimeout = 30_000;
const remoteRetry = 1_000;
const keyboardHelp = "可使用屏幕遥控器，或在教室内用方向键或 WASD。";
const layoutKey = "keepwork.bumi-classroom.layout.v1";
const maxLayoutLength = 8_192;

interface Sample {
  keys: string[];
  sampledAt: number;
  error?: string;
}

interface Capture {
  id: number;
  ready: boolean;
  held: Set<string>;
  latest: number;
  watchdog?: number;
}

const closeButton = document.getElementById("close-simulator") as HTMLButtonElement;
const stage = document.getElementById("simulator-stage")!;
const retry = document.getElementById("retry-simulator") as HTMLButtonElement;
const status = document.getElementById("simulator-status")!;
const tvStatus = document.getElementById("simulator-tv-status")!;
let frame: HTMLIFrameElement | undefined;
let loadTimer: number | undefined;
let remoteTimer: number | undefined;
let frameReady = false;
let capture: Capture | undefined;
let opening: Promise<void> | undefined;
let releasePending = Promise.resolve();
let nextId = Date.now() * 1000;
let leaving = false;
let closePending = false;
let menuUpdate = Promise.resolve();
let screenshotQueue = Promise.resolve();
let twinTimer: number | undefined;
let twinGeneration = 0;
let readingTwin = false;
let lastTwinMessage = "";

interface TwinSnapshot {
  connected: boolean;
  deviceName: string | null;
  battery: number | null;
  status: number | null;
}

function telemetryInteger(value: unknown, min: number, max: number) {
  return typeof value === "number" && Number.isInteger(value) && value >= min && value <= max ? value : null;
}

function pauseTwin() {
  window.clearTimeout(twinTimer);
  twinGeneration++;
  lastTwinMessage = "";
}

async function refreshTwin() {
  if (readingTwin || !frameReady || leaving || document.hidden) return;
  window.clearTimeout(twinTimer);
  readingTwin = true;
  const generation = twinGeneration;
  let snapshot: TwinSnapshot | undefined;
  let error: string | undefined;
  try {
    snapshot = await invoke<TwinSnapshot>("bumi_simulator_twin");
  } catch (cause) {
    const message = cause instanceof Error ? cause.message : String(cause);
    error = /command .*not found/i.test(message)
      ? "当前桌面版本未提供实体状态同步。" : message.slice(0, 160);
  } finally {
    readingTwin = false;
  }
  if (!frameReady || leaving || document.hidden) return;
  if (generation !== twinGeneration) {
    void refreshTwin();
    return;
  }
  const available = typeof snapshot?.connected === "boolean";
  const device = snapshot?.connected === true ? snapshot : null;
  const status = telemetryInteger(device?.status, -128, 127);
  const state = {
    available,
    ...(error && { error }),
    deviceName: device ? device.deviceName || "Bumi" : null,
    battery: telemetryInteger(device?.battery, 0, 100),
    status,
    statusLabel: status === null ? null : bleStatusLabels[status] ?? null,
  };
  const serialized = JSON.stringify(state);
  if (serialized !== lastTwinMessage) {
    send("twin-state", { state });
    lastTwinMessage = serialized;
  }
  twinTimer = window.setTimeout(refreshTwin, available ? 500 : 3000);
}

function presentPetMenu(selection: string | null, revision?: number) {
  const owner = frame;
  menuUpdate = menuUpdate.then(async () => {
    if (!owner || frame !== owner) return;
    const presented = await invoke<boolean>("bumi_simulator_menu", { selection }).catch(() => false);
    if (frame === owner && revision !== undefined) {
      send("pet-menu-result", { revision, presented });
    }
  });
}

function send(bumiSimulator: string, payload = {}) {
  // A scripts-only sandbox has an opaque origin. Incoming messages are checked
  // against the window of this frame.
  frame?.contentWindow?.postMessage({ bumiSimulator, ...payload }, "*");
}

function readLayout() {
  try {
    const layout = window.localStorage.getItem(layoutKey);
    return layout && layout.length <= maxLayoutLength ? layout : null;
  } catch {
    return null;
  }
}

function saveLayout(layout: unknown) {
  if (typeof layout !== "string" || !layout.length || layout.length > maxLayoutLength) return false;
  try {
    window.localStorage.setItem(layoutKey, layout);
    return true;
  } catch {
    return false;
  }
}

function screenshotError(message: string) {
  tvStatus.textContent = message;
  tvStatus.hidden = !message;
}

function refreshTelevision() {
  const owner = frame;
  if (!owner || !frameReady) return;
  screenshotQueue = screenshotQueue.then(async () => {
    if (frame !== owner || leaving || document.hidden || !document.hasFocus()) return;
    try {
      const result = await invoke<ArrayBuffer | number[]>("bumi_simulator_screenshot");
      if (frame !== owner || leaving) return;
      // Tauri's postMessage fallback can deliver raw IPC bytes as a JSON array.
      const jpeg = Array.isArray(result) ? Uint8Array.from(result).buffer : result;
      owner.contentWindow?.postMessage({ bumiSimulator: "screenshot", jpeg }, "*", [jpeg]);
      screenshotError("");
    } catch (cause) {
      if (frame === owner && !leaving) screenshotError(`电视截图失败。${String(cause)}`);
    }
  });
}

function release(id: number) {
  releasePending = invoke<void>("bumi_remote_input", { enabled: false, captureId: id }).catch(() => {});
  return releasePending;
}

function stopRemote(note: string) {
  window.clearTimeout(remoteTimer);
  if (!capture) return releasePending;
  const { id, watchdog } = capture;
  capture = undefined;
  window.clearInterval(watchdog);
  send("remote", { enabled: false });
  presentPetMenu(null);
  status.textContent = note;
  return release(id);
}

function removeFrame() {
  pauseTwin();
  window.clearTimeout(loadTimer);
  loadTimer = undefined;
  frame?.remove();
  frame = undefined;
  frameReady = false;
  screenshotError("");
}

async function close() {
  if (closePending || leaving) return;
  closePending = true;
  try {
    await invoke("bumi_simulator_close");
  } catch (cause) {
    status.textContent = `关闭教室失败。${String(cause)}`;
  } finally {
    closePending = false;
  }
}

function loadFailed(note: string) {
  removeFrame();
  status.textContent = note;
  retry.hidden = false;
  retry.focus();
}

function loadFrame() {
  retry.hidden = true;
  status.textContent = "正在加载课堂示例…";
  frame = document.createElement("iframe");
  frame.title = "小布米课堂仿真";
  frame.setAttribute("sandbox", "allow-scripts");
  frame.src = "./bumi-simulator.html";
  loadTimer = window.setTimeout(() => loadFailed("课堂加载超时，请检查网络后重试。"), loadTimeout);
  stage.append(frame);
}

async function startRemote() {
  const session: Capture = { id: ++nextId, held: new Set(), latest: Date.now(), ready: false };
  capture = session;
  status.textContent = "正在读取已配对的小米 RC003 遥控器…";
  const events = new Channel<Sample>();
  events.onmessage = sample => {
    if (capture !== session) return;
    if (sample.error || Date.now() - sample.sampledAt >= sampleTimeout || !document.hasFocus() || document.hidden) {
      void stopRemote(sample.error ?? "遥控已暂停。返回前台后会自动恢复。").then(scheduleRemote);
      return;
    }
    session.latest = sample.sampledAt;
    if (!session.ready) return;
    const keys = new Set(sample.keys);
    for (const key of keys) {
      if (!session.held.has(key)) refreshTelevision();
    }
    for (const [key, code] of directionCodes) {
      if (session.held.has(key) !== keys.has(key)) send("key", { code, pressed: keys.has(key) });
    }
    if (keys.size === 1 && keys.has("ok") && !session.held.has("ok")) send("ok");
    if (keys.size === 1 && keys.has("menu") && !session.held.has("menu")) send("menu");
    session.held = keys;
  };
  try {
    await releasePending;
    if (capture !== session) return;
    const device = await invoke<string>("bumi_remote_input", {
      enabled: true, captureId: session.id, events, simulation: true,
    });
    if (capture !== session) {
      await release(session.id);
      return;
    }
    session.ready = true;
    send("remote", { enabled: true });
    status.textContent = `${device} · 双击左、右键侧走，菜单键打开 Bumi 动作。`;
    session.watchdog = window.setInterval(() => {
      if (Date.now() - session.latest >= sampleTimeout) {
        void stopRemote("遥控输入已超时，正在等待重新连接。").then(scheduleRemote);
      }
    }, 100);
  } catch (cause) {
    if (capture === session) {
      capture = undefined;
      status.textContent = `等待小米遥控器。${String(cause)} ${keyboardHelp}`;
      scheduleRemote();
    }
  }
}

function canCaptureRemote() {
  return !leaving && frameReady && document.documentElement.dataset.remoteSupported === "true" &&
    !capture && !document.hidden && document.hasFocus();
}

function tryRemote() {
  window.clearTimeout(remoteTimer);
  if (!canCaptureRemote() || opening) return;
  const task = startRemote();
  opening = task;
  void task.finally(() => {
    if (opening === task) opening = undefined;
    scheduleRemote();
  });
}

function scheduleRemote() {
  window.clearTimeout(remoteTimer);
  if (canCaptureRemote()) remoteTimer = window.setTimeout(tryRemote, remoteRetry);
}

retry.addEventListener("click", () => {
  if (leaving || frame || retry.hidden) return;
  closeButton.focus();
  loadFrame();
});
closeButton.addEventListener("click", close);
document.addEventListener("contextmenu", event => event.preventDefault(), true);
window.addEventListener("message", event => {
  if (leaving || !frame || event.origin !== "null" || event.source !== frame.contentWindow) return;
  if (event.data?.bumiSimulator === "layout-save" && frameReady) {
    send("layout-save-result", { saved: saveLayout(event.data.layout) });
    return;
  }
  if (event.data?.bumiSimulator === "close") {
    void close();
    return;
  }
  if (event.data?.bumiSimulator === "screenshot-request") {
    refreshTelevision();
    return;
  }
  if (event.data?.bumiSimulator === "focus") {
    tryRemote();
    return;
  }
  if (event.data?.bumiSimulator === "pet-menu" && frameReady) {
    const { selection, revision } = event.data;
    if (Number.isSafeInteger(revision) &&
        (selection === null || (capture?.ready && ["dance", "wave", "handshake", "cheer"].includes(selection)))) {
      presentPetMenu(selection, revision);
    }
    return;
  }
  if (loadTimer === undefined) return;
  switch (event.data?.bumiSimulator) {
    case "layout-request":
      send("layout-load", { layout: readLayout() });
      break;
    case "ready":
      window.clearTimeout(loadTimer);
      loadTimer = undefined;
      frameReady = true;
      status.textContent = keyboardHelp;
      frame.focus({ preventScroll: true });
      void refreshTwin();
      tryRemote();
      break;
    case "no-webgl":
      loadFailed("当前窗口无法启用 WebGL，课堂动作不可用。");
      break;
    case "unavailable":
      loadFailed("课堂资源加载失败，请检查网络后重试。");
      break;
  }
});
window.addEventListener("keydown", event => {
  if (event.key === "Escape") {
    event.preventDefault();
    void close();
  }
  if (capture && (event.key === "Enter" || arrowCodes.has(event.code))) event.preventDefault();
});
window.addEventListener("blur", () => {
  // Moving focus into the embedded classroom can also blur the parent window.
  window.setTimeout(() => {
    if (!document.hasFocus()) stopRemote("窗口已失去焦点。返回后会自动恢复遥控。");
  }, 0);
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    pauseTwin();
    stopRemote("窗口已隐藏。返回后会自动恢复遥控。");
  } else {
    void refreshTwin();
    tryRemote();
  }
});
window.addEventListener("focus", tryRemote);
window.addEventListener("pagehide", () => {
  leaving = true;
  void stopRemote("");
  removeFrame();
});
loadFrame();
