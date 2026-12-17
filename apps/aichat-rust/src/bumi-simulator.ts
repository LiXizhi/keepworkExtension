import { Channel, invoke } from "@tauri-apps/api/core";
import { bindClassroomBlocks } from "./bumi-classroom-blocks";
import type { RemoteMotion } from "./bumi-control-types";
import { bindParacraftWorld, bleStatusLabels, remoteActions } from "./bumi-workspace";
import { cameraReferenceFingerprint, captureStartPose, syncStartPose } from "./bumi-start-camera";

const directionCodes = new Map([
  ["up", "ArrowUp"], ["down", "ArrowDown"], ["left", "ArrowLeft"], ["right", "ArrowRight"],
]);
const arrowCodes = new Set(directionCodes.values());
const sampleTimeout = 500;
const loadTimeout = 30_000;
const remoteRetry = 1_000;
const keyboardHelp = "可使用屏幕遥控器或 WASD";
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
const baselineButton = document.getElementById("sync-baseline") as HTMLButtonElement;
const setupButton = document.getElementById("sync-setup") as HTMLButtonElement;
const syncStatus = document.getElementById("sync-status")!;
const stage = document.getElementById("simulator-stage")!;
const sceneSelect = document.getElementById("scene-select") as HTMLSelectElement;
const sceneReset = document.getElementById("scene-reset") as HTMLButtonElement;
type Scene = "classroom" | "sandbox";
let scene: Scene = "classroom";
let transition: { requestId: number; scene: Scene; reset: boolean; timer?: number } | undefined;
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
let editingLayout = false;
let cameraCapture: { requestId: number; controller: AbortController } | undefined;

interface Pose { x: number; z: number; yaw: number }
interface TwinBaseline {
  physical: Pose;
  virtual: Pose;
  reference: string;
  roomWidth: number;
  roomDepth: number;
}
interface SyncOperation {
  id: number;
  controller: AbortController;
  setup: boolean;
  baseline: boolean;
  waiting: boolean;
  timer?: number;
  before?: Pose;
  observed?: Pose;
  submitted?: Pose;
  reference?: string;
  nextBaseline?: TwinBaseline;
  error?: string;
}
let syncOperation: SyncOperation | undefined;
let twinBaseline: TwinBaseline | undefined;
let lastCommandPose: TwinSnapshot["commandPose"];

interface TwinSnapshot {
  connected: boolean;
  remotePhase?: string;
  deviceName: string | null;
  battery: number | null;
  status: number | null;
  commandPose?: { epoch: number; x: number; z: number; yaw: number; moving: boolean };
  telemetryError?: string;
}

const blocks = bindClassroomBlocks({
  ready: () => frameReady && !transition && !leaving && !closePending && !calibrating && !editingLayout &&
    !syncOperation && !cloudBusy && !document.hidden && document.hasFocus(),
  prepare: async () => {
    await stopRemote("");
    await opening;
    send("program-motion", { motion: null });
  },
  changed: () => {
    stage.inert = blocks.running || Boolean(transition);
    updateSyncButtons();
    updateCloudControls();
    renderDevices();
    if (!blocks.running) {
      if (transition) sendSceneChange();
      else scheduleRemote();
    }
  },
  virtual: motion => send("program-motion", { motion }),
  physical: (step, motion, epoch) => invoke<void>("bumi_simulator_program", { step, motion, epoch }),
  nextStep: () => ++nextId,
});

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
  if (!frameReady || leaving || document.hidden || transition) return;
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
  if (syncOperation && !syncOperation.observed && (commandPose?.moving || (lastCommandPose &&
      (lastCommandPose.epoch !== commandPose?.epoch || lastCommandPose.x !== commandPose.x ||
       lastCommandPose.z !== commandPose.z || lastCommandPose.yaw !== commandPose.yaw)))) {
    syncOperation.error = "同步期间检测到运动指令或连接变化，请等真机站稳后再同步。";
    syncOperation.controller.abort();
  }
  lastCommandPose = commandPose;
  const programSupported = document.documentElement.dataset.programSupported === "true";
  robotConnected = available ? Boolean(device) : null;
  remotePhase = snapshot?.remotePhase;
  renderDevices();
  blocks.connection(programSupported ? commandPose?.epoch : undefined, device?.deviceName, robotConnected);
  const state = {
    available,
    ...(error && { error }),
    deviceName: device ? device.deviceName || "Bumi" : null,
    battery: telemetryInteger(device?.battery, 0, 100),
    status,
    statusLabel: status === null ? null : bleStatusLabels[status] ?? null,
    ...(commandPose && !blocks.virtualRun && { commandPose }),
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

interface CloudLayoutEntry {
  id: string;
  name: string;
  updatedAt: number;
  file: string;
}
interface CloudLayoutIndex {
  schemaVersion: 1;
  revision: number;
  layouts: CloudLayoutEntry[];
}
interface CloudLoadReply {
  generation: number;
  resolve: (result: { ok: boolean; localSaved?: boolean; error?: string }) => void;
  timer: number;
}

const cloudPanel = document.getElementById("cloud-layouts") as HTMLDetailsElement;
const cloudSelect = document.getElementById("cloud-layout-select") as HTMLSelectElement;
const cloudName = document.getElementById("cloud-layout-name") as HTMLInputElement;
const cloudSave = document.getElementById("cloud-layout-save") as HTMLButtonElement;
const cloudRefresh = document.getElementById("cloud-layout-refresh") as HTMLButtonElement;
const cloudStatus = document.getElementById("cloud-layout-status")!;
const cloudLoadReplies = new Map<number, CloudLoadReply>();
const cloudId = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
let cloudReady = false;
let cloudBusy = false;
let cloudGeneration = 0;
let nextCloudRequestId = 0;
let currentCloudId = "";

function cloudMessage(cause: unknown) {
  const message = cause instanceof Error ? cause.message : String(cause);
  return /command .*not found/i.test(message)
    ? "当前桌面版本未提供云布局，本机布局仍可正常使用。"
    : message.slice(0, 1000);
}

function validCloudIndex(value: unknown): CloudLayoutIndex {
  const index = value as CloudLayoutIndex;
  if (!index || index.schemaVersion !== 1 || !Number.isSafeInteger(index.revision) ||
      !Array.isArray(index.layouts) || index.layouts.length > 200) throw new Error("云端布局列表格式无效。");
  const ids = new Set<string>();
  for (const entry of index.layouts) {
    if (!entry || !cloudId.test(entry.id) || ids.has(entry.id) || typeof entry.name !== "string" ||
        !entry.name.trim() || entry.name.length > 48 || !Number.isSafeInteger(entry.updatedAt) ||
        entry.file !== `bumi/classroom-layouts/layouts/${entry.id}.json`) {
      throw new Error("云端布局列表包含无效条目。");
    }
    ids.add(entry.id);
  }
  return index;
}

function presentCloudIndex(index: CloudLayoutIndex) {
  const selected = index.layouts.some(entry => entry.id === currentCloudId) ? currentCloudId : "";
  cloudSelect.replaceChildren(new Option("选择要切换的布局…", ""));
  for (const entry of index.layouts) cloudSelect.add(new Option(entry.name, entry.id));
  cloudSelect.value = selected;
  currentCloudId = selected;
  updateCloudControls();
}

function updateCloudControls() {
  const available = scene === "classroom" && !transition && cloudReady && frameReady && !leaving && !calibrating && !editingLayout && !blocks.running;
  cloudSelect.disabled = !available || cloudBusy || cloudSelect.options.length < 2;
  cloudName.disabled = !available || cloudBusy;
  cloudSave.disabled = !available || cloudBusy;
  cloudRefresh.disabled = !available || cloudBusy;
  cloudPanel.dataset.busy = String(cloudBusy);
  blocks.render();
}

function resetCloudLayouts() {
  cloudGeneration++;
  cloudReady = false;
  cloudBusy = false;
  currentCloudId = "";
  for (const { resolve, timer } of cloudLoadReplies.values()) {
    window.clearTimeout(timer);
    resolve({ ok: false, error: "教室已重新加载，云布局切换已取消。" });
  }
  cloudLoadReplies.clear();
  presentCloudIndex({ schemaVersion: 1, revision: 0, layouts: [] });
  cloudName.value = "";
  updateCloudControls();
}

async function applyCloudLayout(layout: unknown, generation: number) {
  if (typeof layout !== "string" || !layout.length || layout.length > maxLayoutLength ||
      cloudLoadReplies.size || generation !== cloudGeneration || !frameReady || transition || scene !== "classroom") {
    return { ok: false, error: "云端布局内容无效或教室已变化。" };
  }
  const requestId = ++nextCloudRequestId;
  const applied = new Promise<{ ok: boolean; localSaved?: boolean; error?: string }>(resolve => {
    const timer = window.setTimeout(() => {
      cloudLoadReplies.delete(requestId);
      updateSceneControls();
      resolve({ ok: false, error: "教室加载云布局超时，请重试。" });
    }, 5000);
    cloudLoadReplies.set(requestId, { generation, resolve, timer });
    updateSceneControls();
    send("cloud-layout-load", { requestId, layout });
  });
  return applied;
}

async function cloudOperation(work: () => Promise<void>) {
  if (scene !== "classroom" || transition || cloudBusy || !frameReady || !cloudReady || calibrating || editingLayout) return;
  cloudBusy = true;
  updateCloudControls();
  const generation = cloudGeneration;
  try {
    await work();
  } catch (cause) {
    if (generation === cloudGeneration) {
      cloudStatus.textContent = cloudMessage(cause);
      if (/command .*not found/i.test(String(cause))) {
        cloudReady = false;
        updateCloudControls();
      }
    }
    throw cause;
  } finally {
    if (generation === cloudGeneration) {
      cloudBusy = false;
      updateCloudControls();
    }
  }
}

function refreshCloudLayouts() {
  return cloudOperation(async () => {
    cloudStatus.textContent = "正在读取云布局列表…";
    const generation = cloudGeneration;
    const index = validCloudIndex(await invoke("bumi_simulator_layout", { request: { operation: "list" } }));
    if (generation !== cloudGeneration) return;
    presentCloudIndex(index);
    cloudStatus.textContent = index.layouts.length
      ? `已读取 ${index.layouts.length} 套布局，可通过下拉框切换。`
      : "还没有云布局。输入名称并保存当前布局。";
  });
}

cloudRefresh.addEventListener("click", () => { void refreshCloudLayouts().catch(() => {}); });
cloudSave.addEventListener("click", () => { void cloudOperation(async () => {
  const name = cloudName.value.trim().normalize("NFC");
  if (!name || Array.from(name).length > 48 || /[\u0000-\u001f\u007f]/.test(name)) {
    cloudStatus.textContent = "请输入 1–48 个字符的布局名称。";
    cloudName.focus();
    return;
  }
  const layout = readLayout();
  if (!layout) {
    cloudStatus.textContent = "本机布局尚未保存，请检查浏览器存储后重试。";
    return;
  }
  const key = name.toLocaleLowerCase("zh-CN");
  const overwritten = Array.from(cloudSelect.options).some(option =>
    option.value && option.textContent?.trim().normalize("NFC").toLocaleLowerCase("zh-CN") === key);
  cloudStatus.textContent = `正在保存“${name}”，等待云端确认…`;
  const generation = cloudGeneration;
  const result = await invoke<{ index: unknown; entry: CloudLayoutEntry }>("bumi_simulator_layout", {
    request: { operation: "save", name, layout },
  });
  if (generation !== cloudGeneration) return;
  const index = validCloudIndex(result.index);
  const entry = index.layouts.find(item => item.id === result.entry?.id && item.name === result.entry.name);
  if (!entry) throw new Error("云端保存确认与布局列表不一致。");
  presentCloudIndex(index);
  currentCloudId = entry.id;
  cloudSelect.value = currentCloudId;
  cloudName.value = entry.name;
  cloudStatus.textContent = `已保存“${entry.name}”，云端布局内容和索引均已确认。${overwritten ? "同名布局已覆盖。" : ""}`;
}).catch(() => {}); });
cloudSelect.addEventListener("change", () => {
  const id = cloudSelect.value;
  const name = cloudSelect.selectedOptions[0]?.textContent || "云布局";
  const previousId = currentCloudId;
  if (!cloudId.test(id)) {
    cloudSelect.value = currentCloudId;
    return;
  }
  void cloudOperation(async () => {
    cloudStatus.textContent = `正在加载“${name}”…`;
    const generation = cloudGeneration;
    const result = await invoke<{ entry: CloudLayoutEntry; layout: string }>("bumi_simulator_layout", {
      request: { operation: "load", id },
    });
    if (generation !== cloudGeneration) return;
    cloudSelect.value = previousId;
    let parsed: unknown;
    try { parsed = JSON.parse(result.layout); }
    catch { throw new Error("云端布局 JSON 无效，当前教室保持不变。"); }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error("云端布局必须是 JSON 对象，当前教室保持不变。");
    }
    const entry = parsed as { roomWidth?: unknown; roomDepth?: unknown };
    if (typeof entry.roomWidth !== "number" || typeof entry.roomDepth !== "number" ||
        result.entry?.id !== id || result.entry.name !== name || !cloudId.test(result.entry.id)) {
      throw new Error("云端布局确认与所选布局不一致。");
    }
    const applied = await applyCloudLayout(result.layout, generation);
    if (generation !== cloudGeneration) return;
    if (!applied.ok) {
      cloudSelect.value = previousId;
      cloudStatus.textContent = applied.error || "加载失败，当前教室保持不变。";
      return;
    }
    currentCloudId = id;
    cloudSelect.value = id;
    cloudName.value = result.entry.name;
    restoreBaseline(parsed, { roomWidth: entry.roomWidth, roomDepth: entry.roomDepth });
    updateSyncButtons();
    cloudStatus.textContent = applied.localSaved === true
      ? `已切换到“${result.entry.name}”，本机也已自动保存。`
      : `已切换到“${result.entry.name}”，但本机自动保存未确认；重载后可能恢复之前的布局。`;
  }).catch(cause => {
    cloudSelect.value = previousId;
    cloudStatus.textContent = cloudMessage(cause);
  });
});

function screenshotError(message: string) {
  tvStatus.textContent = message;
  tvStatus.hidden = !message;
}

function refreshTelevision() {
  const owner = frame;
  if (!owner || !frameReady || calibrating || scene !== "classroom" || transition) return;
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

let robotConnected: boolean | null = null;
let remotePhase: string | undefined;
let remoteDetail = "";

function renderDevices() {
  if (!frameReady || leaving || calibrating || closePending) return;
  const ready = capture?.ready;
  const remoteConnected = ready || remotePhase === "connected";
  const parts = [];
  if (robotConnected) parts.push("● Bumi 已连接");
  if (ready) parts.push("● 遥控器已就绪");
  else if (remoteConnected) parts.push("● 遥控器已连接");
  else if (remotePhase === "select") parts.push("请在标题栏选择遥控器");
  else if (remotePhase === "reconnecting") parts.push("遥控器重连中");
  else if (remotePhase === "connecting" || remotePhase === "searching") parts.push("正在连接遥控器");
  if (!parts.length) parts.push(robotConnected === null ? "真机状态待确认" : "虚拟模式");
  if (blocks.running) parts.push("积木运行中");
  else if (document.hidden || !document.hasFocus()) parts.push("按键已暂停，返回后恢复");
  else if (!ready) parts.push(remoteConnected ? "正在恢复按键控制" : keyboardHelp);
  const label = parts.join(" · ");
  if (status.textContent !== label) status.textContent = label;
  const detail = ready ? remoteDetail : [remoteDetail, "方向键未接管时也可用键盘方向键。"].filter(Boolean).join(" ");
  if (status.title !== detail) status.title = detail;
  if (status.dataset.normal !== "true") status.dataset.normal = "true";
  const live = String(Boolean(robotConnected || remoteConnected));
  if (status.dataset.live !== live) status.dataset.live = live;
}

function stopRemote(note: string) {
  window.clearTimeout(remoteTimer);
  remoteDetail = note;
  if (!capture) {
    renderDevices();
    return releasePending;
  }
  const { id, watchdog } = capture;
  capture = undefined;
  window.clearInterval(watchdog);
  send("remote", { enabled: false });
  presentPetMenu(null);
  renderDevices();
  return release(id);
}

function removeFrame() {
  window.clearTimeout(transition?.timer);
  transition = undefined;
  scene = "classroom";
  stage.inert = false;
  remotePhase = undefined;
  remoteDetail = "";
  robotConnected = null;
  status.title = "";
  status.dataset.normal = status.dataset.live = "false";
  blocks.cancel();
  blocks.connection();
  calibrating = false;
  editingLayout = false;
  resetCloudLayouts();
  cameraCapture?.controller.abort();
  releaseSync();
  twinBaseline = undefined;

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
  blocks.cancel();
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
  cloudStatus.textContent = "教室未加载，暂时无法使用云布局。";
  retry.hidden = false;
  if (!blocks.isOpen) retry.focus();
}

function loadFrame() {
  retry.hidden = true;
  status.textContent = "正在加载课堂示例…";
  cloudStatus.textContent = "教室正在加载，完成后会读取云布局。";
  frame = document.createElement("iframe");
  frame.title = "小布米课堂仿真";
  frame.setAttribute("sandbox", "allow-scripts");
  frame.src = "./bumi-simulator.html";
  loadTimer = window.setTimeout(() => loadFailed("课堂加载超时，请重试加载。"), loadTimeout);
  stage.append(frame);
}

async function startRemote() {
  const session: Capture = { id: ++nextId, held: new Set(), latest: Date.now(), ready: false };
  capture = session;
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
    remoteDetail = `${device} · 双击左、右键侧走，菜单键打开 Bumi 动作。`;
    renderDevices();
    session.watchdog = window.setInterval(() => {
      if (Date.now() - session.latest >= sampleTimeout) {
        void stopRemote("遥控输入已超时，正在等待重新连接。").then(scheduleRemote);
      }
    }, 100);
  } catch (cause) {
    if (capture === session) {
      capture = undefined;
      remoteDetail = String(cause).slice(0, 200);
      renderDevices();
      scheduleRemote();
    }
  }
}

function canCaptureRemote() {
  return !leaving && !transition && !calibrating && !blocks.running && frameReady && document.documentElement.dataset.remoteSupported === "true" &&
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

function updateSceneControls() {
  sceneSelect.value = transition?.scene ?? scene;
  sceneSelect.disabled = sceneReset.disabled = !frameReady || !!transition || calibrating || editingLayout || !!syncOperation || cloudLoadReplies.size > 0;
  const sandbox = scene === "sandbox";
  const options = document.getElementById("sync-options") as HTMLDetailsElement;
  if (sandbox) options.open = cloudPanel.open = false;
  syncButton.hidden = baselineButton.hidden = options.hidden = cloudPanel.hidden = sandbox;
  if (sandbox) syncStatus.hidden = true;
}

function finishSceneChange(next: Scene) {
  window.clearTimeout(transition?.timer);
  transition = undefined;
  scene = next;
  stage.inert = false;
  updateSyncButtons();
  updateCloudControls();
  pauseTwin();
  void refreshTwin();
  scheduleRemote();
  frame?.focus({ preventScroll: true });
}

function sendSceneChange() {
  if (!transition || transition.timer !== undefined || leaving) return;
  const { requestId, scene: next, reset } = transition;
  screenshotGeneration++;
  pauseTwin();
  screenshotError("");
  send("scene-change", { requestId, scene: next, reset });
  transition.timer = window.setTimeout(() => {
    if (transition?.requestId !== requestId) return;
    finishSceneChange(scene);
    screenshotError("场景未响应，请重试。");
  }, 4000);
}

function changeScene(next: string, reset: boolean) {
  if (sceneSelect.disabled || (next !== "classroom" && next !== "sandbox") || (!reset && next === scene)) return;
  transition = { requestId: ++nextId, scene: next, reset };
  stage.inert = true;
  updateSyncButtons();
  updateCloudControls();
  if (blocks.running) blocks.cancel(reset ? "已停止积木并复位虚拟机器人。" : "切换场景，积木已停止。");
  else sendSceneChange();
}
sceneSelect.addEventListener("change", () => changeScene(sceneSelect.value, false));
sceneReset.addEventListener("click", () => changeScene(scene, true));
bindParacraftWorld(() => invoke("bumi_open_paracraft"));

function updateSyncButtons() {
  updateSceneControls();
  syncButton.disabled = baselineButton.disabled = setupButton.disabled = scene !== "classroom" || !!transition || !frameReady || calibrating || blocks.running || Boolean(syncOperation);
  blocks.render();
  baselineButton.setAttribute("aria-pressed", String(Boolean(twinBaseline)));
  syncButton.textContent = twinBaseline ? "同步增量" : "同步并建基准";
  syncButton.title = twinBaseline
    ? "以物理世界为准，将相对基准的位移和转角应用到虚拟 Bumi"
    : "拍摄物理位姿，与当前虚拟位姿一起保存为数字孪生基准";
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

function yawDelta(to: number, from: number) {
  return Math.atan2(Math.sin(to - from), Math.cos(to - from));
}

function validPose(pose: unknown): pose is Pose {
  if (!pose || typeof pose !== "object") return false;
  const { x, z, yaw } = pose as Pose;
  return [x, z, yaw].every(Number.isFinite) && Math.abs(yaw) <= Math.PI + 1e-8;
}

function restoreBaseline(layout: unknown, room: { roomWidth: number; roomDepth: number }) {
  twinBaseline = undefined;
  if (!layout || typeof layout !== "object") return;
  const candidate = (layout as { twinBaseline?: unknown }).twinBaseline;
  if (!candidate || typeof candidate !== "object") return;
  const value = candidate as TwinBaseline;
  if (validPose(value.physical) && validPose(value.virtual) && typeof value.reference === "string" &&
      value.roomWidth === room.roomWidth && value.roomDepth === room.roomDepth &&
      value.reference === cameraReferenceFingerprint(room)) {
    twinBaseline = { physical: { ...value.physical }, virtual: { ...value.virtual },
      reference: value.reference, roomWidth: value.roomWidth, roomDepth: value.roomDepth };
  }
}

function startSync(event: Event, setup: boolean, baseline = false) {
  if (scene !== "classroom" || transition) return;
  if (!event.isTrusted || !frameReady || blocks.running || calibrating || syncOperation || leaving || document.hidden) return;
  if (lastCommandPose?.moving) {
    showSyncStatus("真机仍在接收运动指令，请松手并等它站稳后再同步。");
    return;
  }
  const op: SyncOperation = { id: ++nextId, controller: new AbortController(), setup, baseline, waiting: true };
  syncOperation = op;
  (document.getElementById("sync-options") as HTMLDetailsElement).open = false;
  updateSyncButtons();
  showSyncStatus(baseline ? "请保持真机静止，正在固化物理和虚拟位姿基准…" : "请保持真机静止，正在同步位置和朝向…");
  op.timer = window.setTimeout(() => {
    if (syncOperation !== op || !op.waiting) return;
    send("calibration-cancel", { syncId: op.id });
    releaseSync();
    showSyncStatus("教室未响应，请重新点按同步。");
  }, 3000);
  send("sync-start", { syncId: op.id });
}
syncButton.addEventListener("click", event => startSync(event, false));
baselineButton.addEventListener("click", event => startSync(event, false, true));
setupButton.addEventListener("click", event => startSync(event, true, true));

function yawDegrees(to: number, from: number) {
  return yawDelta(to, from) * 180 / Math.PI;
}

function turnLabel(angle: number) {
  const degrees = Math.round(Math.abs(angle));
  return degrees ? `${angle > 0 ? "左转" : "右转"} ${degrees}°` : "0°";
}

function describeSync(op: SyncOperation) {
  const before = op.before!, observed = op.observed!, pose = op.submitted!;
  if (op.baseline) {
    return `已固化数字孪生基准。物理 X ${observed.x.toFixed(2)}，Z ${observed.z.toFixed(2)}；虚拟 X ${pose.x.toFixed(2)}，Z ${pose.z.toFixed(2)}。后续同步将应用物理位移和转角。`;
  }
  const dx = observed.x - twinBaseline!.physical.x;
  const dz = observed.z - twinBaseline!.physical.z;
  const angle = yawDegrees(observed.yaw, twinBaseline!.physical.yaw);
  const distance = Math.hypot(pose.x - before.x, pose.z - before.z);
  const correction = yawDegrees(pose.yaw, before.yaw);
  return `已同步物理增量：ΔX ${dx.toFixed(2)}，ΔZ ${dz.toFixed(2)}，${turnLabel(angle)}。虚拟位置 X ${pose.x.toFixed(2)}，Z ${pose.z.toFixed(2)}；本次校正 ${distance.toFixed(2)} 个场景单位、${Math.abs(correction).toFixed(1)}°。`;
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
    const reference = cameraReferenceFingerprint({ roomWidth, roomDepth });
    if (!op.baseline && (!twinBaseline || twinBaseline.roomWidth !== roomWidth ||
        twinBaseline.roomDepth !== roomDepth || twinBaseline.reference !== reference)) {
      op.baseline = true;
      showSyncStatus("摄像头或教室参照已变化，本次将重新固化物理和虚拟位姿基准。");
    }
    op.reference = reference;
    const pose = await syncStartPose({ roomWidth, roomDepth }, signal, imageDataUrl => {
      if (signal.aborted || document.hidden || !document.hasFocus()) throw new Error("本次同步已取消。");
      return invoke("bumi_simulator_locate", { imageDataUrl });
    }, op.setup);
    if (syncOperation !== op) return;
    if (!pose || signal.aborted || document.hidden || !document.hasFocus()) throw new Error("本次同步已取消。");
    const observed = { x: pose.x, z: pose.z, yaw: pose.yaw };
    op.observed = observed;
    const currentReference = cameraReferenceFingerprint({ roomWidth, roomDepth });
    if (currentReference !== op.reference) {
      op.reference = currentReference;
      op.baseline = true;
    }
    if (op.baseline) {
      op.submitted = { ...room.before };
      op.nextBaseline = { physical: { ...observed }, virtual: { ...room.before },
        reference: op.reference, roomWidth, roomDepth };
    } else {
      if (!twinBaseline || twinBaseline.reference !== op.reference) throw new Error("物理基准已失效，请按 B 重新固化基准。");
      const { physical, virtual } = twinBaseline;
      op.submitted = {
        x: virtual.x + observed.x - physical.x,
        z: virtual.z + observed.z - physical.z,
        yaw: yawDelta(virtual.yaw + yawDelta(observed.yaw, physical.yaw), 0),
      };
    }
    send("sync-apply", { syncId: op.id, pose: op.submitted, twinBaseline: op.nextBaseline ?? twinBaseline });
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
  if (event.data?.bumiSimulator === "scene-state") {
    const { requestId, scene: active, ok } = event.data;
    if (!transition || transition.requestId !== requestId || (active !== "sandbox" && active !== "classroom")) return;
    finishSceneChange(active);
    if (!ok) screenshotError("请先完成布置或校准，再切换场景。");
    return;
  }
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
    restoreBaseline(event.data.layout, event.data.room);
    updateSyncButtons();
    void locateForSync(op, event.data.room);
    return;
  }
  if (event.data?.bumiSimulator === "layout-state" && frameReady && event.data.room) {
    restoreBaseline(event.data.layout, event.data.room);
    updateSyncButtons();
    return;
  }
  if (event.data?.bumiSimulator === "cloud-layout-result" && frameReady) {
    const { requestId, ...result } = event.data;
    const pending = cloudLoadReplies.get(requestId);
    if (!pending || pending.generation !== cloudGeneration || typeof result.ok !== "boolean") return;
    cloudLoadReplies.delete(requestId);
    updateSceneControls();
    window.clearTimeout(pending.timer);
    pending.resolve({ ok: result.ok, localSaved: result.localSaved === true,
      ...(typeof result.error === "string" && { error: result.error.slice(0, 1000) }) });
    return;
  }
  if (event.data?.bumiSimulator === "layout-editing" && frameReady) {
    editingLayout = event.data.active === true;
    updateSceneControls();
    if (editingLayout) blocks.cancel();
    blocks.render();
    updateCloudControls();
    return;
  }
  if (event.data?.bumiSimulator === "calibration-active" && frameReady) {
    calibrating = event.data.active === true;
    if (calibrating) {
      blocks.cancel();
      screenshotGeneration++;
      updateCloudControls();
      void stopRemote("");
      status.textContent = "正在校准虚拟 Bumi 的初始位置。";
    } else {
      cameraCapture?.controller.abort();
      const op = syncOperation;
      if (op && event.data.syncId === op.id) {
        if (event.data.saved === true && op.before && op.observed && op.submitted &&
            (!op.nextBaseline || event.data.baselineSaved === true)) {
          if (op.nextBaseline) twinBaseline = op.nextBaseline;
          showSyncStatus(describeSync(op));
        } else {
          showSyncStatus(event.data.error || op.error || "已取消同步。原有数字孪生基准保持不变。");
        }
        releaseSync();
      } else if (event.data.saved === true) {
        twinBaseline = undefined;
        syncStatus.hidden = true;
      }
      renderDevices();
      // Establish a new command baseline at the confirmed camera/manual pose.
      // A twin read started before confirmation cannot replay the old movement.
      pauseTwin();
      void refreshTwin();
      scheduleRemote();
    }
    updateSyncButtons();
    return;
  }
  if (event.data?.bumiSimulator === "baseline-request") {
    if (frameReady && !calibrating) startSync(event, false, true);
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
  if (event.data?.bumiSimulator === "layout-save" && frameReady && scene === "classroom") {
    const { calibrationId, cloudRequestId } = event.data;
    send("layout-save-result", {
      saved: saveLayout(event.data.layout),
      ...(Number.isSafeInteger(calibrationId) && { calibrationId }),
      ...(Number.isSafeInteger(cloudRequestId) && { cloudRequestId }),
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
      cloudReady = true;
      updateCloudControls();
      updateSyncButtons();
      void refreshCloudLayouts().catch(() => {});
      renderDevices();
      if (!blocks.isOpen) frame.focus({ preventScroll: true });
      void refreshTwin();
      tryRemote();
      break;
    case "no-webgl":
      loadFailed("当前窗口无法启用 WebGL，课堂动作不可用。");
      break;
    case "missing-assets":
      loadFailed("无法加载本地课堂资源，请重试加载。");
      break;
    case "unavailable":
      loadFailed("课堂场景初始化失败，请重试加载。");
      break;
  }
});
window.addEventListener("keydown", event => {
  if (calibrating) {
    if (event.code === "Escape" && !event.repeat && !cameraCapture) {
      event.preventDefault();
      send("calibration-cancel", { syncId: syncOperation?.id });
    }
    return;
  }
  if (event.code === "KeyB" && !event.repeat && !event.altKey && !event.ctrlKey && !event.metaKey &&
      !(event.target instanceof Element && event.target.closest("input,textarea,select,[contenteditable]")) &&
      !document.querySelector("dialog[open]")) {
    event.preventDefault();
    startSync(event, false, true);
    return;
  }
  if (event.key === "Escape") {
    event.preventDefault();
    if (blocks.running) blocks.cancel();
    else void close();
  }
  if (capture?.ready && !(event.target instanceof Element && event.target.closest("select,input,textarea,button")) &&
      (event.key === "Enter" || arrowCodes.has(event.code))) event.preventDefault();
});
window.addEventListener("blur", () => {
  // Moving focus into the embedded classroom can also blur the parent window.
  window.setTimeout(() => {
    if (!document.hasFocus()) {
      blocks.cancel("教室失去焦点，积木已停止。");
      stopRemote("窗口已失去焦点。返回后会自动恢复遥控。");
    }
    blocks.render();
  }, 0);
});
document.addEventListener("visibilitychange", () => {
  blocks.render();
  if (document.hidden) {
    blocks.cancel("教室已隐藏，积木已停止。");
    cameraCapture?.controller.abort();
    syncOperation?.controller.abort();
    pauseTwin();
    stopRemote("窗口已隐藏。返回后会自动恢复遥控。");
  } else {
    void refreshTwin();
    tryRemote();
  }
});
window.addEventListener("focus", () => { blocks.render(); renderDevices(); tryRemote(); });
window.addEventListener("pagehide", () => {
  leaving = true;
  void stopRemote("");
  removeFrame();
});
loadFrame();
