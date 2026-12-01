import { Channel, invoke } from "@tauri-apps/api/core";
import type { RemoteMotion } from "./bumi-control-types";
import { bleStatusLabels, remoteActions } from "./bumi-workspace";
import { captureStartPose, syncStartPose } from "./bumi-start-camera";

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
  motion?: RemoteMotion | null;
  menuIndex?: number | null;
  parallelRobot?: boolean;
  followsCommandPose?: boolean;
}

interface Capture {
  id: number;
  ready: boolean;
  held: Set<string>;
  latest: number;
  motion?: RemoteMotion | null;
  menuIndex?: number | null;
  watchdog?: number;
}

const closeButton = document.getElementById("close-simulator") as HTMLButtonElement;
const syncButton = document.getElementById("sync-simulator") as HTMLButtonElement;
const setupButton = document.getElementById("sync-setup") as HTMLButtonElement;
const syncStatus = document.getElementById("sync-status")!;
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
let screenshotGeneration = 0;
let twinTimer: number | undefined;
let twinGeneration = 0;
let readingTwin = false;
let lastTwinMessage = "";
let calibrating = false;
let cameraCapture: { requestId: number; controller: AbortController } | undefined;

interface Pose { x: number; z: number; yaw: number }
interface SyncOperation {
  id: number;
  controller: AbortController;
  setup: boolean;
  waiting: boolean;
  timer?: number;
  before?: Pose;
  observed?: Pose;
  error?: string;
}
let syncOperation: SyncOperation | undefined;
let previousObservation: Pose | undefined;
let lastCommandPose: TwinSnapshot["commandPose"];

interface TwinSnapshot {
  connected: boolean;
  deviceName: string | null;
  battery: number | null;
  status: number | null;
  commandPose?: { epoch: number; x: number; z: number; yaw: number; moving: boolean };
  telemetryError?: string;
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
  const pose = device?.commandPose;
  const commandPose = pose && Number.isSafeInteger(pose.epoch) && pose.epoch > 0 &&
    [pose.x, pose.z, pose.yaw].every(Number.isFinite) && typeof pose.moving === "boolean" ? pose : undefined;
  if (lastCommandPose && lastCommandPose.epoch !== commandPose?.epoch) previousObservation = undefined;
  if (syncOperation && !syncOperation.observed && (commandPose?.moving || (lastCommandPose &&
      (lastCommandPose.epoch !== commandPose?.epoch || lastCommandPose.x !== commandPose.x ||
       lastCommandPose.z !== commandPose.z || lastCommandPose.yaw !== commandPose.yaw)))) {
    syncOperation.error = "同步期间检测到运动指令或连接变化，请等真机站稳后再同步。";
    syncOperation.controller.abort();
  }
  lastCommandPose = commandPose;
  const state = {
    available,
    ...(error && { error }),
    deviceName: device ? device.deviceName || "Bumi" : null,
    battery: telemetryInteger(device?.battery, 0, 100),
    status,
    statusLabel: status === null ? null : bleStatusLabels[status] ?? null,
    ...(commandPose && { commandPose }),
    ...(device?.telemetryError && { telemetryError: device.telemetryError }),
  };
  const serialized = JSON.stringify(state);
  if (serialized !== lastTwinMessage) {
    send("twin-state", { state });
    lastTwinMessage = serialized;
  }
  twinTimer = window.setTimeout(refreshTwin, commandPose ? 100 : available ? 500 : 3000);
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
  if (!owner || !frameReady || calibrating) return;
  const generation = screenshotGeneration;
  const current = () => frame === owner && !leaving && generation === screenshotGeneration;
  screenshotQueue = screenshotQueue.then(async () => {
    if (!current() || document.hidden || !document.hasFocus()) return;
    try {
      const result = await invoke<ArrayBuffer | number[]>("bumi_simulator_screenshot");
      if (!current()) return;
      // Tauri's postMessage fallback can deliver raw IPC bytes as a JSON array.
      const jpeg = Array.isArray(result) ? Uint8Array.from(result).buffer : result;
      owner.contentWindow?.postMessage({ bumiSimulator: "screenshot", jpeg }, "*", [jpeg]);
      screenshotError("");
    } catch (cause) {
      if (current()) screenshotError(`电视截图失败。${String(cause)}`);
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
  calibrating = false;
  cameraCapture?.controller.abort();
  releaseSync();
  previousObservation = undefined;
  lastCommandPose = undefined;
  pauseTwin();
  window.clearTimeout(loadTimer);
  loadTimer = undefined;
  frame?.remove();
  frame = undefined;
  frameReady = false;
  updateSyncButtons();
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
    if (sample.motion !== undefined && sample.menuIndex !== undefined) {
      const selection = session.menuIndex;
      const newKey = session.held.size === 0 && keys.size === 1;
      const menuPressed = keys.has("menu") && !session.held.has("menu");
      const action = menuPressed ? "stop" : newKey && keys.has("ok")
        ? (selection == null ? sample.parallelRobot ? "stop" : "wave" : remoteActions[selection])
        : newKey && keys.has("back") && selection == null && sample.parallelRobot ? "stop" : undefined;
      // A paired native host mirrors its actual GATT writes independently of
      // RC003 sampling. Keep key/menu actions but avoid a second gait command.
      const motion = sample.followsCommandPose ? null : sample.motion;
      if (session.motion !== motion || session.menuIndex !== sample.menuIndex || action) {
        send("remote-state", { motion, menuIndex: sample.menuIndex, action });
      }
      session.motion = motion;
      session.menuIndex = sample.menuIndex;
      session.held = keys;
      return;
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
  return !leaving && !calibrating && frameReady && document.documentElement.dataset.remoteSupported === "true" &&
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

function updateSyncButtons() {
  syncButton.disabled = setupButton.disabled = !frameReady || calibrating || Boolean(syncOperation);
}

function releaseSync() {
  if (!syncOperation) return;
  window.clearTimeout(syncOperation.timer);
  syncOperation.controller.abort();
  syncOperation = undefined;
  updateSyncButtons();
}

function showSyncStatus(message: string) {
  syncStatus.hidden = false;
  syncStatus.textContent = message;
}

function startSync(event: MouseEvent, setup: boolean) {
  if (!event.isTrusted || !frameReady || calibrating || syncOperation || leaving || document.hidden) return;
  if (lastCommandPose?.moving) {
    showSyncStatus("真机仍在接收运动指令，请松手并等它站稳后再同步。");
    return;
  }
  const op: SyncOperation = { id: ++nextId, controller: new AbortController(), setup, waiting: true };
  syncOperation = op;
  (document.getElementById("sync-options") as HTMLDetailsElement).open = false;
  updateSyncButtons();
  showSyncStatus("请保持真机静止，正在同步位置和朝向…");
  op.timer = window.setTimeout(() => {
    if (syncOperation !== op || !op.waiting) return;
    send("calibration-cancel", { syncId: op.id });
    releaseSync();
    showSyncStatus("教室未响应，请重新点按同步。");
  }, 3000);
  send("sync-start", { syncId: op.id });
}
syncButton.addEventListener("click", event => startSync(event, false));
setupButton.addEventListener("click", event => startSync(event, true));

function yawDegrees(to: number, from: number) {
  return Math.atan2(Math.sin(to - from), Math.cos(to - from)) * 180 / Math.PI;
}

function turnLabel(angle: number) {
  const degrees = Math.round(Math.abs(angle));
  return degrees ? `${angle > 0 ? "左转" : "右转"} ${degrees}°` : "0°";
}

function describeSync(before: Pose, observed: Pose, previous?: Pose) {
  const distance = Math.hypot(observed.x - before.x, observed.z - before.z);
  const angle = Math.abs(yawDegrees(observed.yaw, before.yaw));
  const turn = previous ? ` 距上次同步的净转角：相机估计${turnLabel(yawDegrees(observed.yaw, previous.yaw))}，虚拟${turnLabel(yawDegrees(before.yaw, previous.yaw))}。` : "";
  const heading = yawDegrees(Math.PI, observed.yaw);
  return `已同步位置和朝向。X ${observed.x.toFixed(2)}，Z ${observed.z.toFixed(2)}，朝向 ${heading.toFixed(1)}°（黑板为 0°，向右为正）。同步前相差 ${distance.toFixed(2)} 个场景单位、${angle.toFixed(1)}°。${turn}`;
}

async function locateForSync(op: SyncOperation, room: { roomWidth: number; roomDepth: number; before: Pose }) {
  const { signal } = op.controller;
  try {
    if (!room || !Number.isFinite(room.roomWidth) || room.roomWidth < 8 || room.roomWidth > 16 ||
        !Number.isFinite(room.roomDepth) || room.roomDepth < 7 || room.roomDepth > 14 ||
        !room.before || ![room.before.x, room.before.z, room.before.yaw].every(Number.isFinite)) {
      throw new Error("请先完成当前教室布置或校准，再点按同步。");
    }
    if (document.hidden || !document.hasFocus()) throw new Error("请将教室切回前台。");
    op.before = room.before;
    const { roomWidth, roomDepth } = room;
    const pose = await syncStartPose({ roomWidth, roomDepth }, signal, imageDataUrl => {
      if (signal.aborted || document.hidden || !document.hasFocus()) throw new Error("本次同步已取消。");
      return invoke("bumi_simulator_locate", { imageDataUrl });
    }, op.setup);
    if (syncOperation !== op) return;
    if (!pose || signal.aborted || document.hidden || !document.hasFocus()) throw new Error("本次同步已取消。");
    if (pose.reconfigured) previousObservation = undefined;
    op.observed = { x: pose.x, z: pose.z, yaw: pose.yaw };
    send("sync-apply", { syncId: op.id, pose: op.observed });
  } catch (cause) {
    if (syncOperation !== op) return;
    op.error ??= cause instanceof Error ? cause.message : String(cause);
    if (calibrating) send("calibration-cancel", { syncId: op.id });
    else {
      showSyncStatus(op.error);
      releaseSync();
    }
  }
}

async function requestCamera(owner: HTMLIFrameElement, requestId: number, roomWidth: number, roomDepth: number) {
  if (cameraCapture || !Number.isSafeInteger(requestId) || requestId < 1) return;
  const controller = new AbortController();
  cameraCapture = { requestId, controller };
  let pose = null;
  let error: string | undefined;
  try {
    if (document.hidden || !document.hasFocus()) throw new Error("请将教室切回前台，再打开摄像头。");
    if (!Number.isFinite(roomWidth) || roomWidth < 8 || roomWidth > 16 ||
        !Number.isFinite(roomDepth) || roomDepth < 7 || roomDepth > 14) throw new Error("无法读取当前教室尺寸。");
    pose = await captureStartPose({ roomWidth, roomDepth }, controller.signal);
  } catch (cause) {
    error = cause instanceof Error ? cause.message : "无法完成拍摄，请重试或使用手动校准。";
  } finally {
    cameraCapture = undefined;
  }
  if (frame === owner && calibrating && !leaving) {
    send("camera-result", { requestId, pose, error });
    owner.focus({ preventScroll: true });
  }
}

window.addEventListener("message", event => {
  if (leaving || !frame || event.origin !== "null" || event.source !== frame.contentWindow) return;
  if (event.data?.bumiSimulator === "sync-ready") {
    const op = syncOperation;
    if (!op || !op.waiting || op.id !== event.data.syncId) return;
    op.waiting = false;
    window.clearTimeout(op.timer);
    if (!event.data.room) {
      releaseSync();
      showSyncStatus("请先完成当前教室布置或校准，再点按同步。");
      return;
    }
    void locateForSync(op, event.data.room);
    return;
  }
  if (event.data?.bumiSimulator === "calibration-active" && frameReady) {
    calibrating = event.data.active === true;
    if (calibrating) {
      screenshotGeneration++;
      void stopRemote("");
      status.textContent = "正在校准虚拟 Bumi 的初始位置。";
    } else {
      cameraCapture?.controller.abort();
      const op = syncOperation;
      if (op && event.data.syncId === op.id) {
        if (event.data.saved === true && op.before && op.observed) {
          showSyncStatus(describeSync(op.before, op.observed, op.setup ? undefined : previousObservation));
          previousObservation = op.observed;
        } else {
          showSyncStatus(event.data.error || op.error || "已取消同步。");
        }
        releaseSync();
      } else if (event.data.saved === true) {
        previousObservation = undefined;
        syncStatus.hidden = true;
      }
      status.textContent = event.data.saved === true && !op ? "已保存初始位置和朝向。" : keyboardHelp;
      // Establish a new command baseline at the confirmed camera/manual pose.
      // A twin read started before confirmation cannot replay the old movement.
      pauseTwin();
      void refreshTwin();
      scheduleRemote();
    }
    updateSyncButtons();
    return;
  }
  if (event.data?.bumiSimulator === "camera-request" && calibrating && frameReady && !syncOperation) {
    const { requestId, roomWidth, roomDepth } = event.data;
    void requestCamera(frame, requestId, roomWidth, roomDepth);
    return;
  }
  if (event.data?.bumiSimulator === "camera-cancel") {
    if (cameraCapture && event.data.requestId === cameraCapture.requestId) cameraCapture.controller.abort();
    return;
  }
  if (event.data?.bumiSimulator === "layout-save" && frameReady) {
    const { calibrationId } = event.data;
    send("layout-save-result", {
      saved: saveLayout(event.data.layout),
      ...(Number.isSafeInteger(calibrationId) && { calibrationId }),
    });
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
        (selection === null || (capture?.ready && remoteActions.some(action => action === selection)))) {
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
      updateSyncButtons();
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
  if (calibrating) {
    if (!cameraCapture && !syncOperation && event.key === "Escape") {
      event.preventDefault();
      send("calibration-cancel");
    }
    return;
  }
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
    cameraCapture?.controller.abort();
    syncOperation?.controller.abort();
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
