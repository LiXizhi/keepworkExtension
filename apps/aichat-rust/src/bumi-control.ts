import type { Gesture, LocomotionMode, Motion, PostureAction, RemoteSample, RemoteSession, Request, Snapshot, TeachAction } from "./bumi-control-types";
import { arrowDirections, bindManualSpeed, bindManualStick, bindSectionShortcuts, bindStickHorizontal, button, commandLabels, createRemoteShield, createTeachPanel, playRemoteGreeting, remoteActions, remoteClassroomHelp, renderConnectionPanel, stopRemoteGreeting, syncRemoteMenu, text } from "./bumi-workspace";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createBumiVision, ROBOT_CAMERA_ID } from "./bumi-vision";
import { bindPetBumiRoute } from "./bumi-pet-route";
import { createEmbodiedController, defaultSceneConfidence, parseEmbodiedTask, usableMotionFrame, type CountedWalk, type EmbodiedTask, type EmbodiedDirection } from "./bumi-embodied";
import { createChatHandoff, reportChat, isLiveChat, type ChatTask } from "./bumi-chat";
import { confirmedGait, executeCountedWalk, executeForwardContinueWalk, requestedMode, verifyWalkIntent } from "./bumi-walk";
import { bindRouteControls, classroomSettleMs, createRoutePreviewCache, executeSingleFrameRoute, planDirections, supportsRouteWalk } from "./bumi-route";
import { createPulseSettings, inspectClassroom, observeClassroom, readCalibration } from "./bumi-classroom-vision";
import { createBumiVoiceControl, syncRemoteVoiceStep } from "./bumi-voice-control";
import { bindBluetoothLog } from "./bumi-bluetooth-log";
import { connectionHint, createBumiConnection } from "./bumi-connection";
import { createBumiWifi } from "./bumi-wifi";
import { setupBumiBoxLink } from "./bumi-box-link";
import { createBumiAudio } from "./bumi-audio";
import { currentVoiceSample, spokenGestures, commandSentence, inspectionTarget, isForwardStepPrompt, isStopCommand, normalizeVoice, observationRequest, parseSpokenSteps, remoteVoiceExamples, withoutAddress, type SpokenWalkIntent, type StepDirection } from "./bumi-voice-commands";
import { DIGITAL_AXIS, MOTION_REFRESH_MS, moveVectors, remoteKeys, remoteMotions, REMOTE_RETRY_MS, REMOTE_TIMEOUT_MS, remoteGaitHint, supportsAutomaticRemote, zeroMotion, isZero, sameMotion, type ClassroomRun, type HeldLeg, type SinglePulse } from "./bumi-control-model";
import { createBumiTeach } from "./bumi-control-teach";

const picker = document.getElementById("device-picker") as HTMLSelectElement;
const preferWifi = /^Win/i.test(globalThis.navigator?.platform ?? "");
const disconnectedHint = preferWifi ? "可通过蓝牙配网后使用 Wi-Fi，或选择蓝牙直连。" : connectionHint;
const volume = document.getElementById("volume") as HTMLInputElement;
const speech = document.getElementById("speech-text") as HTMLInputElement;
const teachName = document.getElementById("teach-name") as HTMLInputElement;
const actionButtons = Array.from(document.querySelectorAll<HTMLButtonElement>("[data-command]"));
const queryButtons = Array.from(document.querySelectorAll<HTMLButtonElement>("[data-query]"));
const moveButtons = Array.from(document.querySelectorAll<HTMLButtonElement>("[data-move]"));

bindSectionShortcuts();
const stickHorizontal = bindStickHorizontal(updateRemoteLateralMode);
let remoteLateralPending = false;
const manualSpeed = bindManualSpeed(DIGITAL_AXIS, axis => remote && remoteSupportsManualSpeed(remote)
  ? invoke("bumi_remote_input", { enabled: true, captureId: remote.id, manualAxis: supportedRemoteAxis(axis) }) : undefined, render);
const stick = bindManualStick({ axis: () => manualSpeed.axis, defaultAxis: DIGITAL_AXIS, directions: moveVectors,
  lateral: () => stickHorizontal.lateral, moving, move: setMotion, stop: stopInput, render });
let snapshot: Snapshot = { available: true, devices: [], connected: null, battery: null, status: null, moving: false, walkMode: false, listening: false };
let pending = false;
let motionBusy = false;
let motionFailed = false;
let gaitError = "";
let disconnecting = false;
const connectionPageId = Math.random().toString(36).slice(2);
let stopQueued = false;
let refreshTimer: number | undefined;
let desiredMotion = zeroMotion();
let sentMotion = zeroMotion();
let motionRemote: RemoteSession | undefined;
let operation = disconnectedHint;
let error = "";
let teachTimer: number | undefined;
let teachRemaining = 0;
let namingTeach = false;
let awaitingTeach: { name: string; previousIds: Set<number> } | null = null;
let teachNote = "";
const teach = createBumiTeach({
  teachName, render, request, moving, endRemote, watchRobotDisconnect, teaching, clearTeachTimer,
  resetTracking: () => vision.resetTracking(),
  state: {
    get snapshot() { return snapshot; },
    get pending() { return pending; },
    get disconnecting() { return disconnecting; },
    get motionFailed() { return motionFailed; },
    get error() { return error; },
    get remote() { return remote; },
    get namingTeach() { return namingTeach; },
    set namingTeach(value: boolean) { namingTeach = value; },
    get teachNote() { return teachNote; },
    set teachNote(value: string) { teachNote = value; },
    get teachRemaining() { return teachRemaining; },
    set teachRemaining(value: number) { teachRemaining = value; },
    get awaitingTeach() { return awaitingTeach; },
    set awaitingTeach(value: { name: string; previousIds: Set<number> } | null) { awaitingTeach = value; },
    set teachTimer(value: number | undefined) { teachTimer = value; },
    set remoteNote(value: string) { remoteNote = value; },
  },
});
const teachPanel = createTeachPanel(teachName, teach.playTeachAction, teach.deleteTeachAction);

let remote: RemoteSession | null = null;
let remotePaused = false;
let automaticRemoteTimer: number | undefined;
let remoteRelease = Promise.resolve(true);
let leaving = false;
let nextCapture = Date.now();
let remoteNote = "可先检查按键，诊断期间不会发送运动指令。";
let lostConnectionId: string | null = null;
let disconnectMonitor: Promise<void> | undefined;
let heldLeg: HeldLeg | null = null;
let stoppingLeg: HeldLeg | null = null;
let nextPress = 0;
let classroom: ClassroomRun | undefined;
let classroomClosing: Promise<void> | undefined;
let nextClassroomId = 0;
let petRoutes: ReturnType<typeof bindPetBumiRoute> | undefined;

const voiceCommand = document.getElementById("voice-command") as HTMLInputElement;
const routePreview = createRoutePreviewCache();
const vision = createBumiVision({
  petRouteActive: () => petRoutes?.background() === true,
  onTrackingReset: routePreview.clear,
  inspectClassroom,
  inspectionTarget: () => inspectionTarget(voiceCommand.value),
  canInspectClassroom() {
    if (snapshot.sceneInspectionVersion !== 1) return "当前桌面宿主不支持只识别。";
    if (classroom || classroomClosing) return "请先结束当前课堂任务。";
    if (moving() || motionBusy || stopQueued || disconnecting) return "请等机器人停稳后再识别。";
    return true;
  },
});

const voiceInput = createBumiVoiceControl({ note: voiceNote, refreshTarget: vision.refreshTarget });
const routeControls = bindRouteControls({
  command: voiceCommand, enabled: vision.routePlanEnabled, render, voiceActive: voiceInput.active, note: voiceNote,
  start: task => { void startClassroom({ singleFrameWalk: task }); },
});

const bluetoothLog = bindBluetoothLog(() => snapshot.listening, active => {
  snapshot = { ...snapshot, listening: active };
  render();
});
function onConnected() {
  const diagnosticStop = snapshot.remoteAutoRoute === true && remote && !remote.drive
    ? endRemote("机器人已连接，正在切换到遥控模式。", true) : undefined;
  resetConnectionMotion();
  audio.reset();
  bluetoothLog.clear();
  return diagnosticStop;
}
const connection = createBumiConnection({
  pageId: connectionPageId, picker, render, request, acceptSnapshot, watchRobotDisconnect, tryAutomaticRemote,
  confirmedWalk: () => confirmedGait(snapshot,  "walk"),
  remoteDriving: () => remote?.drive === true,
  isLost: id => id === lostConnectionId,
  onConnected,
  onStatus: () => wifi.syncConnection(),
  state: {
    get snapshot() { return snapshot; },
    get pending() { return pending; },
    set pending(value) { pending = value; },
    get error() { return error; },
    set error(value) { error = value; },
    set operation(value: string) { operation = value; },
    get disconnecting() { return disconnecting; },
    get leaving() { return leaving; },
  },
});
const wifi = createBumiWifi({
  pageId: connectionPageId, blePicker: picker, render, request, acceptSnapshot, watchRobotDisconnect, tryAutomaticRemote,
  confirmedWalk: () => confirmedGait(snapshot, "walk"),
  remoteDriving: () => remote?.drive === true,
  onConnected,
  async openRobotCameraView() {
    document.getElementById("vision-panel")?.scrollIntoView({ behavior: "smooth", block: "nearest" });
    await vision.openExternalCamera(ROBOT_CAMERA_ID);
  },
  state: {
    get snapshot() { return snapshot; },
    get pending() { return pending; },
    set pending(value) { pending = value; },
    get error() { return error; },
    set error(value) { error = value; },
    set operation(value: string) { operation = value; },
    get disconnecting() { return disconnecting; },
    get leaving() { return leaving; },
  },
});
const boxLink = setupBumiBoxLink(wifi.defaultCredentials, wifi.refreshInfo);
const audio = createBumiAudio({ volume, speech, render, request,
  state: { get snapshot() { return snapshot; }, get pending() { return pending; }, get disconnecting() { return disconnecting; }, get error() { return error; } } });
const chatHandoff = createChatHandoff({
  connection: () => snapshot.connected && !disconnecting ? snapshot.connectionId ?? undefined : undefined,
  run: () => classroom,
  busy: () => !!(classroom || classroomClosing || (remote && !remote.automatic)),
  moving: () => moving() || motionBusy || stopQueued,
  getCamera: () => vision.acquireClassroomCamera(() => {}),
  watch: watchRobotDisconnect, say: classroomNote, render,
  async stop(reason, link) {
    const run = classroom;
    stopAllInput(true, reason);
    await run?.halt?.catch(() => {});
    if (snapshot.connectionId !== link || disconnecting) throw new Error("原机器人连接已改变。");
    await invoke("bumi_chat_handoff", {request: {operation: "stopConnection", connectionId: link}});
  },
  handshake: () => settledHandshake(),
  clarify: answer => embodied.clarify(answer),
  start: (task, owner) => startClassroom(task, undefined, undefined, owner),
});

let singlePulse: SinglePulse | undefined;
let jogPulse: SinglePulse | undefined;
function beginSinglePulse(session?: RemoteSession) {
  let resolve!: (confirmed: boolean) => void;
  const stopped = new Promise<boolean>(done => { resolve = done; });
  const pulse: SinglePulse = { session, stopped, finish(confirmed) {
    if (singlePulse === pulse) singlePulse = undefined;
    if (jogPulse === pulse) jogPulse = undefined;
    resolve(confirmed);
  } };
  singlePulse?.finish(false);
  singlePulse = pulse;
  return pulse;
}

function classroomNote(message: string) {
  classroom?.pet?.report(message);
  voiceNote(message);
  const task = classroom?.chat;
  if (task?.result.status === "running") reportChat(task, "running", message);
}
function classroomRequest(request: Request) {
  return invoke<Snapshot>("bumi_control", { request });
}
function classroomStop() {
  const run = classroom;
  if (!run || run.directionsOnly || run.link !== snapshot.connectionId) return;
  if (run.halt) return run.halt;
  run.halt = classroomRequest({ operation: "classroomStop", taskId: run.id, sequence: run.sequence })
    .then(next => {
      if (next.connectionId !== run.link || next.moving) throw new Error("原机器人未确认零速。");
      if (classroom === run) acceptSnapshot(next);
    })
    .catch(cause => {
      if (snapshot.connectionId === run.link) {
        error = `停止指令未确认，请现场确认机器人已停稳。${String(cause)}`;
        motionFailed = true;
        render();
      }
      throw cause;
    });
  // A stop can be the final operation with no subsequent gesture to await it.
  void run.halt.catch(() => {});
  return run.halt;
}
function releaseClassroom() {
  const run = classroom;
  if (!run) return;
  classroom = undefined;
  run.camera?.release();
  if (run.directionsOnly) {
    render();
    return Promise.resolve(true);
  }
  const end = () => classroomRequest({ operation: "endClassroom", taskId: run.id });
  // classroomStop interrupts a pulse immediately. Keep ownership until its
  // zero-speed write finishes. End can also revoke a not-yet-delivered begin.
  const closing = run.begin ? end() : (run.halt ?? Promise.resolve()).then(end, end);
  let confirmed = true;
  classroomClosing = closing.then(() => {}, cause => {
    confirmed = false;
    if (snapshot.connectionId === run.link) error = `结束课堂控制会话未获确认。${String(cause)}`;
  }).finally(() => {
    classroomClosing = undefined;
    render();
  });
  render();
  return classroomClosing.then(() => confirmed);
}
function cancelClassroom(reason: string, preserveFailureFrame = false) {
  if (!classroom) return;
  if (!preserveFailureFrame) classroom.camera?.clearObservation(true);
  if (classroom.directionsOnly) {
    const task = classroom.chat;
    if (task && isLiveChat(task) && task.result.status !== "stopping") reportChat(task, "stopped", "规划已取消。");
    classroomNote("规划已取消。");
    void releaseClassroom();
    return;
  }
  singlePulse?.finish(false);
  if (embodied.isActive()) embodied.stop(reason);
  else {
    const task = classroom.chat;
    const pet = classroom.pet;
    const notify = task && isLiveChat(task) && task.result.status !== "stopping";
    if (notify) reportChat(task, "stopping", reason);
    const halt = classroomStop();
    classroomNote(reason);
    const closing = releaseClassroom();
    if (pet) void Promise.all([halt, closing]).then(([, closed]) => {
      pet.report(closed && halt ? reason : reason + " 停止写入未获确认。", true);
    }, cause => pet.report(reason + " 停止写入未获确认。" + String(cause), true));
    if (notify) void Promise.all([halt, closing]).then(([, closed]) => {
      const confirmed = !!halt && closed && snapshot.connectionId === task.link;
      reportChat(task, confirmed ? "stopped" : "failed", reason + (confirmed ? " 原连接已确认零速。" : " 停止写入未获确认。"));
    }, cause => reportChat(task, "failed", reason + " 停止写入未获确认。" + String(cause)));
  }
}
function currentClassroom(run?: ClassroomRun): ClassroomRun {
  if (!run || run !== classroom || run.link !== (snapshot.connectionId ?? "") || disconnecting ||
      motionFailed || (run.pet ? !run.pet.current() : !consoleFocused()) || (run.camera && !run.camera.isCurrent()) ||
      (run.session && !drivingHere(run.session))) throw new Error("课堂任务或摄像头已停止。");
  return run;
}
async function classroomAction(action: EmbodiedDirection | "handshake" | "wave" | "greet" | "askDoorOrLectern" | "askWhich", run = currentClassroom(classroom), requireFrame: boolean | (() => void) = true) {
  if (run.directionsOnly) throw new Error("单图指路只显示走法。");
  await run.halt;
  currentClassroom(run);
  const pulse = action === "forward" || action === "backward" || action === "left" || action === "right";
  if (requireFrame === true && run.camera && (pulse || action === "handshake" || action === "wave")) {
    const captured = run.motionFrameAt;
    if (captured === undefined || !usableMotionFrame(captured, Date.now())) throw new Error("动作前的画面已失效，请重新观察。");
    run.motionFrameAt = undefined;
  }
  if (pulse) run.camera?.clearObservation();
  run.halt = undefined;
  if (typeof requireFrame === "function") requireFrame();
  const next = await classroomRequest({ operation: "classroomStep", taskId: run.id, sequence: ++run.sequence, action,
    ...(run.pet && { petRouteId: run.pet.id }) });
  currentClassroom(run);
  if (next.connectionId !== run.link || next.moving) throw new Error("未能确认原机器人已停止移动。");
  acceptSnapshot(next);
  if (run.session && !requestedMode(snapshot)) run.session.gaitReady = false;
  render();
  if (pulse) {
    await new Promise<void>(resolve => window.setTimeout(resolve, classroomSettleMs));
    currentClassroom(run);
  }
}
const embodied = createEmbodiedController({
  calibration: () => currentClassroom(classroom).calibration,
  observe(target, estimates) {
    const run = currentClassroom(classroom);
    return observeClassroom(() => currentClassroom(run), target, estimates);
  },
  ask: async doorAndLectern => {
    if (snapshot.sceneSpokenChoice) await classroomAction(doorAndLectern ? "askDoorOrLectern" : "askWhich");
  },
  state(status, message) {
    const task = classroom?.chat;
    if (task && !task.paused && task.result.status !== "stopping") reportChat(task, status, message);
  },
  pulse: classroomAction, gesture: classroomAction, greet: () => classroomAction("greet"),
  say: classroomNote, stop: classroomStop, ended: releaseClassroom,
});
async function startClassroom(command: EmbodiedTask | { singleFrameWalk: EmbodiedTask; spokenInstruction?: string; petConnection?: string; pet?: ClassroomRun["pet"] } | { countedPetWalk: CountedWalk; petConnection: string; pet: ClassroomRun["pet"] } | CountedWalk | SpokenWalkIntent | EmbodiedDirection | "wave" | "greet" | "trialForward", session?: RemoteSession, voiceId?: number, chat?: ChatTask, preview = false) {
  const pet = typeof command === "object" && "pet" in command ? command.pet : undefined;
  function declined(message: string) {
    if (pet) { pet.report(message, true); return; }
    classroomNote(message);
    if (chat) reportChat(chat, "failed", message);
  }
  const intent = typeof command === "object" && "walkText" in command ? command : undefined;
  const explicitRoute = typeof command === "object" && "singleFrameWalk" in command;
  const countedPetWalk = typeof command === "object" && "countedPetWalk" in command;
  const normalized = explicitRoute ? command.singleFrameWalk : countedPetWalk ? command.countedPetWalk : command === "trialForward" ? "forward" : command;
  const distanceTask = typeof normalized === "object" && "target" in normalized ? normalized : undefined;
  const forwardDistanceM = distanceTask?.forwardDistanceM;
  if (forwardDistanceM === null) { declined("请输入有效的前进距离，例如「走到 2 米处」。"); return; }
  const singleFrame = vision.routePlanEnabled();
  let distanceWalk: CountedWalk | undefined;
  if (forwardDistanceM !== undefined && !singleFrame) {
    const stepM = readCalibration().stepM;
    if (!stepM || !Number.isFinite(stepM) || stepM < 0.001 || stepM > 100) {
      declined("请在行走设置填写当前档位的实测前进一步距离。"); return;
    }
    const count = Math.floor(forwardDistanceM / stepM + 1e-9);
    if (count < 1 || count > 10) { declined("这个距离需要 1 到 10 个完整步进。请调整距离后重试。"); return; }
    distanceWalk = { direction: "forward", count };
  }
  const task = distanceWalk ?? (typeof normalized === "object" && "walkText" in normalized
    ? (normalized.expected.count === 1 ? normalized.expected.direction : normalized.expected) : normalized);
  if (intent && snapshot.walkIntentVersion !== 1) { declined("当前桌面不支持 AI 理解步数，请直接说“向前走三步”或“向后走两步”。"); return; }
  if (countedPetWalk && snapshot.singleFrameForwardCountVersion !== 1) { declined("当前桌面宿主不支持单图定步数行走。"); return; }
  if (!countedPetWalk && typeof task === "object" && "count" in task && snapshot.sceneWalkPathVersion !== 1) { declined("当前桌面宿主不支持逐步观察通路，请分次发出单步指令。"); return; }
  const singleFrameTarget = typeof task === "object" && "target" in task && task.mode === "approach" && !task.gesture
    && singleFrame;
  const routeWalk = explicitRoute || (singleFrameTarget && !preview && supportsRouteWalk(snapshot));
  const directionsOnly = singleFrameTarget && !routeWalk;
  const standOffM = typeof task === "object" && "target" in task ? task.standOffM : undefined;
  const approxDistance = standOffM ?? forwardDistanceM;
  // Match the nominal forward step in the host's single-photo route prompt.
  const nominalStepM = 0.4;
  const maxForwardSteps = forwardDistanceM === undefined ? undefined : Math.floor(forwardDistanceM / nominalStepM + 1e-9);
  const distanceInstruction = distanceTask && typeof approxDistance === "number"
    && approxDistance >= nominalStepM && supportsRouteWalk(snapshot) && snapshot.remoteClassroomVoiceRouteVersion === 2
    ? forwardDistanceM !== undefined ? `沿当前朝向直行约 ${forwardDistanceM} 米并停下`
      : `走到距离${distanceTask.target}约 ${approxDistance} 米的位置`
    : undefined;
  if (forwardDistanceM !== undefined && singleFrame && !distanceInstruction) {
    declined("单图无法可靠规划这段前进距离。请关闭「单图规划」，填写实测步幅后执行。"); return;
  }
  if (standOffM !== undefined) {
    if (standOffM === null) {
      declined("请输入有效的停靠距离，例如「走到距离灭火器 0.8 米处」。"); return;
    }
    if ((directionsOnly || routeWalk) && !distanceInstruction) {
      declined(`单图无法可靠核对 ${standOffM} 米的停靠距离。请标定固定摄像头、实测步幅，再关闭「单图规划」逐步观察。`); return;
    }
  }
  const petConnection = explicitRoute || countedPetWalk ? command.petConnection : undefined;
  if (routeWalk && (!supportsRouteWalk(snapshot) || (!petConnection && !vision.routePlanEnabled()))) { declined("当前未启用单图行走。"); return; }
  if (petConnection && (snapshot.connectionId !== petConnection || !vision.externalCameraReady(ROBOT_CAMERA_ID))) { declined("Bumi 连接或内置摄像头已改变。"); return; }
  const pulseDirections = countedPetWalk || ((routeWalk || directionsOnly) && supportsRouteWalk(snapshot));
  if (directionsOnly && !pulseDirections && snapshot.singleFrameDirectionsVersion !== 1) { declined("当前桌面不支持单图指路。"); return; }
  if (!directionsOnly && !routeWalk && snapshot.sceneVisionVersion !== 1) { declined("当前桌面宿主没有课堂目标跟随能力。"); return; }
  if (!directionsOnly && (!snapshot.connectionId || !snapshot.connected || !confirmedGait(snapshot, "walk"))) {
    const linkLabel = snapshot.transport === "wifi" ? "Wi-Fi" : "BLE";
    declined(`${linkLabel} 连接后，还需机器人确认行走步态。请让它在平坦地面站稳，再重试。`); return;
  }
  if (classroom || classroomClosing || (session ? remote !== session : remote && !remote.automatic) ||
      pending || moving() || motionBusy || stopQueued || motionFailed || teaching() || disconnecting ||
      (pet ? !pet.current() : !consoleFocused()) || (!directionsOnly && session && !session.gaitReady)) {
    declined("请先结束当前控制，等机器人停稳后再执行。"); return;
  }
  let minConfidence: number | undefined;
  if (!directionsOnly && !routeWalk && typeof task === "object" && "target" in task) {
    try { minConfidence = vision.readConfidenceThreshold(); }
    catch (cause) { declined(cause instanceof Error ? cause.message : String(cause)); return; }
    if (minConfidence !== defaultSceneConfidence && snapshot.sceneConfidenceVersion !== 1) {
      declined("当前桌面宿主仅支持 0.75 的行走置信度阈值，请在行走设置中恢复 0.75 后重试。"); return;
    }
  }
  const profile = pulseSettings.request(snapshot.classroomPulseVersion);
  const run: ClassroomRun = { id: connectionPageId + "-" + ++nextClassroomId, link: snapshot.connectionId ?? "", directionsOnly,
    session, chat, pet, interpreting: !!intent, calibration: readCalibration(false),
    automaticWalkClearance: snapshot.automaticWalkClearanceVersion === 1,
    walkPathReference: snapshot.walkPathReferenceVersion === 1,
    walkFloorScale: snapshot.walkFloorScaleVersion === 1, supportsSearchView: snapshot.searchViewVersion === 1,
    frames: 0, sequence: 0 };
  const released = !pet && !session && remote?.automatic ? endRemote("课堂任务进行中。", true) : undefined;
  classroom = run;
  if (!routeWalk || petConnection) routePreview.clear();
  const autoContinueForward = command !== "trialForward" && task === "forward" && snapshot.walkContinueVersion === 1
    && vision.walkContinueEnabled() && vision.isReady();
  const pulse = typeof task === "string" && !autoContinueForward && ["forward", "backward", "left", "right"].includes(task) ? beginSinglePulse(session) : undefined;
  async function complete(note: string) {
    currentClassroom(run);
    classroomNote(note);
    const closed = await releaseClassroom();
    pet?.report(closed ? note : "结束导航未获确认，请检查机器人是否已停稳。", true);
    pulse?.finish(closed === true);
    if (chat && isLiveChat(chat) && chat.result.status !== "stopping") reportChat(chat, closed ? "completed" : "failed", closed ? note : "结束课堂会话未获确认。");
  }
  function fail(cause: unknown) {
    pulse?.finish(false);
    if (classroom !== run) return;
    const problem = cause instanceof Error ? cause.message : String(cause);
    const message = typeof task === "object" && "count" in task ? `${task.direction === "forward" ? "前进" : "后退"}${task.count}步。${problem}` : problem;
    if (chat && isLiveChat(chat) && !chat.paused && chat.result.status !== "stopping") reportChat(chat, "failed", message);
    if (directionsOnly) {
      classroomNote(message);
      void releaseClassroom();
      return;
    }
    cancelClassroom(message, true);
  }
  try {
    if (released) { await released; currentClassroom(run); }
    if (typeof task !== "string" || autoContinueForward) {
      run.camera = vision.acquireClassroomCamera(cancelClassroom, pulseDirections, pet?.current);
      if (!pulseDirections) run.calibration = readCalibration(run.camera.calibrated);
      run.calibration.minConfidence = minConfidence;
      if (typeof standOffM === "number" && !routeWalk && !directionsOnly) {
        const { auto, widthM, heightM, stepM } = run.calibration;
        let problem: string | undefined;
        if (run.camera.source !== "classroom" || auto || widthM === undefined || heightM === undefined ||
            stepM === undefined || ![widthM, heightM, stepM].every(m => Number.isFinite(m) && m > 0) ||
            widthM > 1000 || heightM > 1000 || stepM > 100) {
          problem = "指定停靠距离需要标定固定摄像头的地面、填写场地尺寸和当前档位的实测前进步幅。";
        } else if (standOffM < stepM) {
          problem = "指定停靠距离小于当前档位的一步距离，无法可靠停靠。";
        }
        if (problem) {
          run.camera.release();
          classroom = undefined;
          declined(problem);
          render();
          return;
        }
        run.calibration.greetingM = standOffM;
      }
      if (chat) {
        if (typeof task === "object" && "target" in task) chat.description = { ...task };
        chat.sameCamera = run.camera.matchesSource;
      }
    }
    render();
    if (directionsOnly) {
      if (!run.camera) throw new Error("请先开启摄像头。");
      if (chat) reportChat(chat, "running", "正在规划…");
      classroomNote("正在规划…");
      void planDirections(run.camera, task.target, pulseDirections ? { cache: routePreview, link: run.link,
        profile: profile.pulseProfile, local: !chat && !session, spokenInstruction: distanceInstruction, maxForwardSteps } : undefined).then(complete).catch(fail);
      return;
    }
    await watchRobotDisconnect();
    currentClassroom(run);
    if (intent) {
      if (chat) reportChat(chat, "running", "AI 正在核对方向和步数。");
      classroomNote("AI 正在核对方向和步数。");
      await verifyWalkIntent(intent);
      currentClassroom(run);
      if (session && session.lastVoiceId !== voiceId) throw new Error("已有新的遥控口令，请重新说出步数。");
      run.interpreting = false;
      classroomNote(`AI 已核对口令：${intent.expected.direction === "forward" ? "前进" : "后退"}${intent.expected.count}步。`);
    }
    run.begin = classroomRequest({ operation: "beginClassroom", taskId: run.id, connectionId: run.link, ...profile,
      ...(pet && { petRouteId: pet.id }),
      ...(session ? { captureId: session.id, voiceId } : {}) });
    await run.begin;
    run.begin = undefined;
    currentClassroom(run);
    if (countedPetWalk) {
      const note = await executeSingleFrameRoute(() => currentClassroom(run), "",
        (direction, checkRoute) => classroomAction(direction, run, checkRoute), classroomNote, profile.pulseProfile,
        { cache: routePreview, link: run.link, forwardSteps: command.countedPetWalk.count, petRoute: true });
      await complete(note);
      return;
    }
    if (typeof task === "object" && "target" in task) {
      if (routeWalk) {
        const currentRouteRun = () => {
          if (!supportsRouteWalk(snapshot) || !confirmedGait(snapshot, "walk")) throw new Error("当前连接的单图行走已中断。");
          return currentClassroom(run);
        };
        if (chat) reportChat(chat, "running", "正在规划…");
        const execution = executeSingleFrameRoute(currentRouteRun, task.target,
          (direction, checkRoute) => classroomAction(direction, run, checkRoute), classroomNote, profile.pulseProfile,
          { cache: routePreview, link: run.link, spokenInstruction: distanceInstruction ?? (explicitRoute ? command.spokenInstruction : undefined),
            maxForwardSteps, petRoute: !!pet });
        if (chat) void execution.then(complete).catch(fail);
        else await complete(await execution);
        return;
      }
      embodied.start(task);
      return;
    }
    let note: string;
    if (typeof task !== "string") {
      if (chat) reportChat(chat, "running", "正在观察通路。");
      note = await executeCountedWalk(task, () => currentClassroom(run), direction => classroomAction(direction, run), classroomNote);
      if (distanceWalk) note = `按实测步幅估算前进 ${forwardDistanceM} 米以内。 ${note}`;
    } else if (autoContinueForward) {
      if (chat) reportChat(chat, "running", "正在向前移动，完成后将由 AI 判断是否继续行走。");
      note = await executeForwardContinueWalk(() => currentClassroom(run), requireFrame => classroomAction("forward", run, requireFrame), classroomNote);
    } else {
      vision.resetTracking();
      if (task === "greet") await classroomAction("wave", run);
      await classroomAction(task, run);
      note = task === "wave" ? "挥手动作指令已写入。" : task === "greet" ? "挥手和问候语指令已写入。" : "本次点动和停止指令已写入，请核对实际位移或转角。";
    }
    await complete(note);
  } catch (cause) {
    fail(cause);
  }
}
function handleSceneTask(phrase: string, session?: RemoteSession, voiceId?: number, preview = false) {
  const task = parseEmbodiedTask(phrase);
  if (!task) {
    if (phrase.length > 64 && /^(?:走到|走去|前往|去|跟着|跟随|跟上)/u.test(phrase)) {
      classroomNote("请输入一个简短的目标描述（最多 64 个字符）。");
      return true;
    }
    return false;
  }
  void startClassroom(task, session, voiceId, undefined, preview);
  return true;
}

const pulseSettings = createPulseSettings();
function acceptSnapshot(next: Snapshot) {
  // A completed GATT request can arrive after its disconnect notification.
  if (next.connectionId && next.connectionId === lostConnectionId) return;
  if (next.connectionId !== snapshot.connectionId || next.connected?.id !== snapshot.connected?.id ||
      confirmedGait(next, requestedMode(next))) gaitError = "";
  if (next.connectionId !== snapshot.connectionId || next.moving || !supportsRouteWalk(next)) routePreview.clear();
  snapshot = next;
  // An explicit false revokes confirmation immediately. Older hosts omit the field
  // and retain their legacy walk-mode fallback until a status query proves otherwise.
  if (next.gaitConfirmed === false) snapshot.gaitConfirmed = false;
  if (remote?.drive && remote.ready && remote.connectionId === next.connectionId &&
      !remote.gaitReady && confirmedGait(snapshot, requestedMode(snapshot))) {
    remote.gaitReady = true;
    if (remote.held !== "") remote.blocked = true;
  }
}

function moving() { return snapshot.moving || !!remote?.nativeMoving || !isZero(desiredMotion) || stick.active || !!heldLeg || !!stoppingLeg; }
function teaching() { return snapshot.teachRecording === true; }
function clearTeachTimer() {
  window.clearInterval(teachTimer);
  teachTimer = undefined;
}
function resetTeachState() {
  clearTeachTimer();
  teachRemaining = 0;
  namingTeach = false;
  awaitingTeach = null;
  teachName.value = "";
  teachNote = "";
  teachPanel.reset();
}

function render() {
  const connected = snapshot.connected !== null;
  const unavailable = !snapshot.available;
  const isMoving = moving();
  const isTeaching = teaching();
  const teachBusy = isTeaching || namingTeach;
  renderConnectionPanel(picker, snapshot, {
    preferWifi, pending, connecting: connection.connecting(), disconnecting, moving: isMoving, teaching: isTeaching,
  });
  wifi.render();
  boxLink.syncWifiCredentials();
  chatHandoff.refresh(connected && !disconnecting && snapshot.sceneVisionVersion === 1);
  const classroomBusy = !!classroom || !!classroomClosing;
  pulseSettings.sync(snapshot.connected?.id, snapshot.classroomPulseVersion, classroomBusy || isMoving);
  for (const field of document.querySelectorAll<HTMLInputElement>("#classroom-settings input")) field.disabled = classroomBusy;
  vision.syncConfidenceField(snapshot.sceneConfidenceVersion === 1, classroomBusy);
  vision.syncSearchView(snapshot.searchViewVersion === 1, classroomBusy);
  vision.syncWalkContinue(snapshot.walkContinueVersion === 1, classroomBusy);
  const routeWalkSupported = supportsRouteWalk(snapshot);
  vision.syncRoutePlan(routeWalkSupported ? "walk" : snapshot.singleFrameDirectionsVersion === 1 ? "preview" : "unavailable", classroomBusy);
  const controlsBusy = classroomBusy || pending || !connected || disconnecting || isMoving || teachBusy;
  for (const control of queryButtons) control.disabled = controlsBusy;
  for (const control of actionButtons) control.disabled = controlsBusy || motionFailed;
  teachPanel.render(snapshot, { pending, disconnecting, controlsBusy, motionFailed, namingTeach, teachRemaining, teachNote });
  const mode = requestedMode(snapshot);
  const gaitReady = confirmedGait(snapshot, mode);
  const lastStatus = snapshot.status == null ? "尚未收到状态码。" : `最近收到的状态码为 ${snapshot.status}。`;
  const linkLabel = snapshot.transport === "wifi" ? "Wi-Fi" : "BLE";
  text("gait-help", !connected ? "按随机说明书或厂商说明开机，放在平坦地面并退出手机 App，再连接机器人。"
    : gaitError ? `${gaitError} ${lastStatus}${gaitReady ? "" : "移动控制保持锁定。"}`
    : !mode ? `${linkLabel} 已连接，当前没有已确认的步态。${lastStatus} 确认机器人站稳后，可手动选择步态。`
      : !gaitReady ? `已发送${mode === "walk" ? "行走" : "全身行走"}模式指令，正在等待机器人确认。${lastStatus}移动控制保持锁定。`
        : `③ 已确认${mode === "walk" ? "行走" : "全身行走"}步态，可以移动。点动前请确认机器人在平坦地面站稳。`);
  const trialStep = button("class-trial-step");
  const exclusiveRemote = !!remote && !remote.automatic;
  trialStep.hidden = snapshot.sceneVisionVersion !== 1 || exclusiveRemote;
  trialStep.disabled = trialStep.hidden || !gaitReady || mode !== "walk" || !snapshot.connectionId || unavailable ||
    controlsBusy || motionFailed || motionBusy || stopQueued;
  routeControls.sync(routeWalkSupported, !exclusiveRemote, controlsBusy || !gaitReady || mode !== "walk" || !snapshot.connectionId ||
    unavailable || motionFailed || motionBusy || stopQueued);
  const legacyHost = snapshot.locomotionMode === undefined;
  button("run-mode").hidden = legacyHost;
  const modeDisabled = controlsBusy || motionFailed || !!(remote?.automatic && remote.ready && remote.held);
  button("walk-mode").disabled = modeDisabled;
  button("run-mode").disabled = legacyHost || modeDisabled;
  text("walk-mode", mode === "walk" ? "重发行走模式指令" : "进入行走模式");
  text("run-mode", mode === "run" ? "重发全身行走模式指令" : "进入全身行走模式");
  const motionDisabled = classroomBusy || exclusiveRemote || !!motionRemote || !connected || unavailable || !gaitReady || manualSpeed.pending ||
    disconnecting || motionFailed || teachBusy || (pending && !motionBusy);
  manualSpeed.sync(isMoving || motionBusy || stopQueued || remoteLateralPending ||
    !!(remote && remoteSupportsManualSpeed(remote) && (!remote.ready || remote.held !== "" || remote.stopping)),
    !connected ? "" : snapshot.remoteManualSpeedVersion !== 1 || snapshot.remoteNativeMotionVersion !== 1 || !supportsBackgroundRemote()
      ? "当前桌面版本仅支持调整屏幕摇杆和方向按钮的速度。"
      : supportedRemoteAxis(manualSpeed.axis) !== manualSpeed.axis ? "当前桌面版本的小米方向键在中速档使用低速。" : "");
  stick.disabled = motionDisabled || (isMoving && !stick.active);
  const supportsLateral = snapshot.remoteMotionVersion === 1 || snapshot.remoteMotionVersion === 2;
  stickHorizontal.sync({ connected, supportsLateral, gaitSelected: gaitReady,
    locked: motionDisabled || isMoving || motionBusy || stopQueued || remoteLateralPending ||
      !!(remote && remoteSupportsLateralMode(remote) && (!remote.ready || remote.held !== "")) });
  for (const control of moveButtons) {
    control.disabled = motionDisabled || stick.active;
    const direction = control.dataset.move!;
    if (direction === "left" || direction === "right") {
      const label = (direction === "left" ? "左" : "右") + (stickHorizontal.lateral ? "移" : "转");
      if (control.textContent !== label) {
        control.textContent = label;
        control.setAttribute("aria-label", `按住${label}`);
      }
    }
    const active = !isZero(desiredMotion) && sameMotion(desiredMotion, stick.step(direction));
    control.setAttribute("aria-pressed", String(active));
  }
  button("stop-move").disabled = !connected || unavailable;
  audio.render(classroomBusy || pending || !connected || isMoving || teachBusy);
  button("remote-toggle").hidden = !snapshot.available || snapshot.remoteMotionVersion !== 2 || supportsAutomaticRemote(snapshot);
  button("remote-toggle").disabled = remote ? !remote.drive :
    snapshot.remoteMotionVersion !== 2 || (!mode && snapshot.remoteAutoRoute !== true) || controlsBusy || motionFailed;
  button("remote-diagnose").disabled = (remote?.drive === true && !remote.automatic) ||
    classroomBusy || unavailable || pending || disconnecting || isMoving;
  text("remote-toggle", remote?.drive ? "关闭方向键遥控" : "开启方向键遥控");
  text("remote-diagnose", remote && !remote.drive ? "结束检查" : "检查按键");
  const keyStatus = remote?.menuSwitch && remote.ready
    ? `左右键：${remote.strafe ? "平移" : "转向"}（菜单键切换） · ${remoteNote}` : remoteNote;
  const remoteStatus = remote?.drive && remote.ready && !remote.gaitReady && remote.menuIndex === null
    ? (remote.classroomKeys ? `${error || keyStatus} ${remoteGaitHint(snapshot, remote?.automatic)}` :
      remote.automatic && error ? `${error} ${remoteGaitHint(snapshot, remote?.automatic)}` : remoteGaitHint(snapshot, remote?.automatic)) : keyStatus;
  let panelRemoteStatus = remoteStatus;
  if (!remote && connected && snapshot.remoteMotionVersion !== 2) {
    panelRemoteStatus = "当前桌面接口不支持遥控器左右转向。可继续使用屏幕摇杆。";
  } else if (!remote && !connected && supportsAutomaticRemote(snapshot)) {
    panelRemoteStatus = "连接 Bumi 后自动启用已配对的小米遥控器。";
  }
  text("remote-status", panelRemoteStatus);
  const report = document.getElementById("remote-strafe-report")!;
  report.hidden = !remote?.strafeReport;
  text("remote-strafe-report", remote?.strafeReport ?? "");
  const lateralRemote = !!remote && remoteSupportsLateralMode(remote) && stickHorizontal.lateral;
  text("remote-help", remote?.classroomKeys ? remoteClassroomHelp(lateralRemote, remoteSupportsLateralMode(remote)) : "RC003 可用方向键移动，按住语音键说话，松开执行。");
  syncRemoteMenu("remote-action-menu", remote?.automatic ? remote.menuIndex : null,
    remote?.automatic ? remote.menuTeachActions : undefined);
  button("listen-toggle").disabled = classroomBusy || pending || !connected || isMoving || disconnecting;
  text("listen-toggle", bluetoothLog.active ? "停止监听" : "开始监听");
  bluetoothLog.render();
  text("operation", operation);
  text("error", error || (unavailable ? "Bumi 蓝牙控制目前支持 macOS 和 Windows 桌面版。" : ""));
  vision.refreshTarget();
  voiceInput.render();
  renderRemoteVoiceStep();
  renderRemoteShield(remoteStatus, remote, remotePaused, Boolean(classroom), lateralRemote);
}

async function pumpMotion(refresh = false) {
  if (pending || motionFailed || !snapshot.connected) return;
  if (motionRemote && Date.now() - motionRemote.lastSample > REMOTE_TIMEOUT_MS) {
    endRemote("遥控器输入超时，已请求停止。");
    return;
  }
  // A lost gait acknowledgement revokes motion; still serialize a zero write.
  if (!stopQueued && !isZero(desiredMotion) && !confirmedGait(snapshot, requestedMode(snapshot))) {
    stopQueued = true;
    desiredMotion = zeroMotion();
  }
  const next = stopQueued ? zeroMotion() : { ...desiredMotion };
  const source = isZero(next) ? undefined : motionRemote;
  if (!stopQueued && sameMotion(next, sentMotion) && !(refresh && !isZero(next))) return;
  stopQueued = false;
  motionBusy = true;
  pending = true;
  error = "";
  if (!refresh) operation = isZero(next) ? "正在停止移动…" : "正在发送移动指令…";
  render();
  let directionExpired = false;
  try {
    const result = await invoke<Snapshot>("bumi_control", {
      request: { operation: "send", command: { action: "move", ...next },
        remoteCaptureId: source?.id } satisfies Request,
    });
    if (source?.nativeStrafe && (motionRemote !== source || !sameMotion(next, desiredMotion))) return;
    acceptSnapshot(result);
    if (!snapshot.connected) return;
    sentMotion = next;
    if (isZero(next)) jogPulse?.finish(true);
    if (remote && isZero(next) && !stopQueued) remote.stopping = false;
    operation = isZero(next) ? "停止指令已发送。" : "正在发送移动指令，松开即发送停止指令。";
  } catch (cause) {
    jogPulse?.finish(false);
    // The key or its capture can be released while the write waits for the
    // native check.
    if (source && String(cause) === "遥控方向键已释放或遥控会话已结束。") {
      if (remote !== source || source.classroomKeys) directionExpired = true;
      else if (!stopQueued) setMotion(zeroMotion(), true);
      return;
    }
    if (remote?.drive) endRemote("机器人通信异常，遥控已关闭。请确认机器人已停稳。");
    error = String(cause);
    stick.reset();
    window.clearInterval(refreshTimer);
    desiredMotion = zeroMotion();
    motionRemote = undefined;
    motionFailed = true;
    stopQueued = false;
    operation = isZero(next) ? "停止指令未确认，请立即断开连接。" : "移动指令异常，请检查连接。";
    if (!isZero(next)) {
      try {
        acceptSnapshot(await invoke<Snapshot>("bumi_control", {
          request: { operation: "send", command: { action: "move", vx: 0, vyaw: 0 } } satisfies Request,
        }));
        sentMotion = zeroMotion();
        motionFailed = false;
        operation = "移动指令异常，已尝试停止。";
      } catch {
        operation = "移动状态未确认，请立即断开连接。";
      }
    }
  } finally {
    motionBusy = false;
    pending = false;
    render();
    if (!motionFailed && snapshot.connected && (stopQueued ||
        (!directionExpired && isZero(sentMotion) && !isZero(desiredMotion)))) void pumpMotion();
  }
}

function setMotion(next: Motion, force = false, source?: RemoteSession) {
  if (!snapshot.connected || (!force && sameMotion(next, desiredMotion))) return;
  if (!isZero(next) && !confirmedGait(snapshot, requestedMode(snapshot))) {
    voiceNote("步态尚未确认，移动控制保持锁定。请等窗口确认后再试。");
    return;
  }
  if (!isZero(next) && (disconnecting || motionFailed || (pending && !motionBusy))) return;
  const starting = isZero(desiredMotion);
  if (isZero(next)) {
    window.clearInterval(refreshTimer);
    stopQueued = true;
  } else if (starting) {
    vision.resetTracking();
    if (!source?.background) {
      refreshTimer = window.setInterval(() => void pumpMotion(true), MOTION_REFRESH_MS);
    }
  }
  desiredMotion = { ...next };
  motionRemote = isZero(next) ? undefined : source;
  motionFailed = false;
  render();
  if (starting || stopQueued) void pumpMotion();
}

function stopInput(force = false) {
  stick.reset();
  setMotion(zeroMotion(), force);
  render();
}

function endRemote(note: string, dismiss = false) {
  const session = remote;
  if (!session) return;
  voiceInput.clearRemoteResult();
  if (singlePulse?.session === session) singlePulse.finish(false);
  cancelHandshake?.();
  cancelClassroom(note);
  remote = null;
  remotePaused = session.drive && !session.automatic && session.ready && !dismiss;
  remoteNote = note;
  if (remotePaused) text("voice-status", note);
  stopLeg();
  window.clearInterval(session.watchdog);
  session.releaseWakeLock?.();
  if (motionRemote === session) stopInput();
  remoteRelease = invoke("bumi_remote_input", { enabled: false, captureId: session.id }).then(() => true, () => false);
  render();
  if (session.automatic || !session.drive) void remoteRelease.then(tryAutomaticRemote);
  return remoteRelease;
}

function consoleFocused() { return document.hasFocus() && !document.hidden; }
function supportsBackgroundRemote() {
  return snapshot.remoteBackgroundVersion === 1 && snapshot.remoteClassroomKeysVersion === 1;
}

function drivingHere(session: RemoteSession) {
  return remote === session && session.drive && session.ready && (session.background || consoleFocused()) &&
    !disconnecting && !!snapshot.connected && !!session.connectionId && session.connectionId === snapshot.connectionId &&
    Date.now() - session.lastSample <= REMOTE_TIMEOUT_MS;
}

function startLeg(direction: StepDirection, voiceId: number, foregroundVoiceStep = false) {
  const session = remote;
  if (!session || !drivingHere(session) || !session.gaitReady || session.stopping || snapshot.guidedMotionVersion !== 1 || pending || moving() ||
      motionBusy || stopQueued || motionFailed || session.held !== "" || session.blocked) return false;
  const leg: HeldLeg = { session, pressId: ++nextPress, writing: false, pulse: beginSinglePulse(session), foregroundVoiceStep };
  vision.resetTracking();
  heldLeg = leg;
  async function refresh() {
    if (heldLeg !== leg || leg.writing) return;
    if (!drivingHere(leg.session)) { endRemote("遥控连接已改变，点动已结束。"); return; }
    leg.writing = true;
    try {
      const next = await invoke<Snapshot>("bumi_control", {
        request: { operation: "guide", captureId: leg.session.id, pressId: leg.pressId, direction, voiceId },
      });
      if (heldLeg === leg && remote === leg.session) acceptSnapshot(next);
    } catch (cause) {
      leg.pulse.finish(false);
      if (heldLeg === leg && remote === leg.session) {
        error = String(cause);
        endRemote(`点动未确认。${error} 请现场检查机器人是否停稳。`);
      }
    } finally { leg.writing = false; }
  }
  leg.timer = window.setInterval(() => void refresh(), MOTION_REFRESH_MS);
  leg.deadline = window.setTimeout(() => { if (heldLeg === leg) stopLeg(); }, 400);
  void refresh();
  render();
  return true;
}

function stopLeg() {
  const leg = heldLeg;
  if (!leg) return;
  heldLeg = null;
  window.clearInterval(leg.timer);
  window.clearTimeout(leg.deadline);
  stoppingLeg = leg;
  let confirmed = false;
  void invoke<Snapshot>("bumi_control", {
    request: { operation: "guide", captureId: leg.session.id, pressId: leg.pressId },
  }).then(next => {
    if (stoppingLeg === leg && snapshot.connectionId === leg.session.connectionId) acceptSnapshot(next);
    confirmed = stoppingLeg === leg && !next.moving && next.connectionId === leg.session.connectionId;
  }).catch(cause => {
    leg.pulse.finish(false);
    motionFailed = true;
    error = String(cause);
    vision.resetTracking();
    const note = `停止未确认。请返回控制面板断开连接并现场核对。${error}`;
    if (remote === leg.session) endRemote(note);
    else if (remotePaused && nextCapture === leg.session.id) remoteNote = note;
  }).finally(() => {
    if (stoppingLeg === leg) stoppingLeg = null;
    leg.pulse.finish(confirmed);
    render();
  });
  render();
}

function inspectFromCommand(sentence: string): boolean {
  const target = observationRequest(sentence);
  if (target === undefined) return false;
  if (target) void vision.inspectTarget(target);
  else voiceNote("请说要识别的人或物，例如“看看讲台”。");
  return true;
}

function remoteVoiceCommand(session: RemoteSession, sample: RemoteSample) {
  const { voiceId, voiceCommand: raw } = sample;
  if (!drivingHere(session) || snapshot.remoteVoiceCommandVersion !== 1 || !voiceId ||
      !Number.isSafeInteger(voiceId) || voiceId <= session.lastVoiceId) return;
  session.lastVoiceId = voiceId;
  const feedback = voiceNote;
  if (session.voiceStepPending && sample.voiceStop !== true) return;
  const foreground = consoleFocused();
  const scoped = (session.voiceStep && foreground) || sample.voiceStep === true;
  if (scoped && (!session.voiceStep || sample.voiceStep !== true || !foreground)) return;
  if (typeof sample.voiceError === "string") { feedback(sample.voiceError.slice(0, 180)); return; }
  if (typeof raw !== "string" || !raw.trim() || raw.length > 120) return;
  if (foreground) voiceInput.showRemoteResult(raw, scoped && sample.voiceDictation === true);
  if (sample.voiceDictation === true) return;
  const phrase = commandSentence(raw);
  if (sample.voiceStop === true || isStopCommand(phrase)) {
    singlePulse?.finish(false);
    cancelHandshake?.();
    const note = "已收到停止口令，已请求停止移动。";
    if (snapshot.remoteVoiceContinue === true) {
      if (classroom) {
        cancelClassroom(note);
        feedback(note);
        return;
      }
      session.stopping = true;
      stopLeg();
      session.blocked = session.held !== "";
      vision.resetTracking();
      stopInput(true);
    } else {
      stopAllInput(true, note);
    }
    feedback(note);
    return;
  }
  if (scoped && voiceInput.active()) { feedback("请先结束电脑麦克风录音，再使用遥控器行走口令。"); return; }
  if (scoped && sample.voicePosture !== true) {
    const routeVersion = snapshot.remoteClassroomVoiceRouteVersion;
    if (sample.voiceForwardStep !== true && (sample.voiceRoute === true || routeVersion === 2)) {
      if (sample.voiceRoute !== true) return;
      if ((routeVersion !== 1 && routeVersion !== 2) || !supportsRouteWalk(snapshot) || !vision.routePlanEnabled()) {
        feedback("遥控器目的地口令需要开启「单图规划」。逐步观察请在控制台输入指令并执行。");
        return;
      }
      const parsed = routeVersion === 2 ? parseEmbodiedTask(phrase) : undefined;
      const task: EmbodiedTask | undefined = routeVersion === 2
        ? parsed?.forwardDistanceM !== undefined ? parsed : { mode: "approach", target: raw } :
        /^(?:请)?走到.+旁边[。！!.]*$/u.test(raw.trim()) ? routeControls.approach(commandSentence(raw)) : undefined;
      if (!task || task.standOffM !== undefined) { feedback("请说出一个静物目标，例如“走到灭火器旁边”。"); return; }
      if (session.held !== "" || session.blocked || session.stopping) {
        feedback("请松开方向键，等机器人停稳后再说目的地口令。");
        return;
      }
      void startClassroom({ singleFrameWalk: task, spokenInstruction: routeVersion === 2 ? raw : undefined }, session, voiceId);
      return;
    }
    if (sample.voiceForwardStep !== true && !isForwardStepPrompt(raw)) {
      feedback("未匹配行走口令。请只说“向前走一步”。");
      return;
    }
    if (classroom || !startLeg("forward", voiceId, true)) {
      feedback("请松开方向键，确认步态就绪并等机器人停稳后，再说“向前走一步”。");
      return;
    }
    feedback("已请求向前点动一次，约 0.4 秒后发送停止指令。");
    return;
  }
  const background = session.background && !foreground;
  if (background && (observationRequest(phrase) !== undefined || parseEmbodiedTask(phrase))) {
    feedback("请打开控制台并开启摄像头后，再说这条指令。");
    return;
  }
  if (classroom?.interpreting) { cancelClassroom("已收到新的语音输入，先前的步数分析已取消。请重新发出指令。"); return; }
  if (inspectFromCommand(phrase)) return;
  if (singlePulse?.session === session && /^(?:握手|握个手)(?:吧)?$/u.test(phrase)
      && snapshot.remoteVoiceGestures === true && session.held === "" && !session.blocked && !session.stopping) {
    // The new voice turn supersedes renewals of an older guided voice pulse.
    // Release its lease and await the native zero before handling the new turn.
    if (heldLeg?.pulse === singlePulse) stopLeg();
    void settledHandshake(session, voiceId).then(() => feedback(commandLabels.handshake), cause => {
      if (session === remote && voiceId === session.lastVoiceId) feedback(String(cause));
    });
    return;
  }
  if (classroom) {
    if (!embodied.clarify(phrase)) feedback("课堂任务进行中，可以说“停下来”。");
    return;
  }
  if (session.held !== "" || session.blocked || session.stopping || pending || moving() || motionBusy || stopQueued || motionFailed) {
    feedback("请松开方向键，等机器人停稳后重新说指令。");
    return;
  }
  const { step, walk, intent, hint } = parseSpokenSteps(phrase);
  if (hint) { feedback(hint); return; }
  if ((step || walk || intent) && !session.gaitReady) {
    feedback(remoteGaitHint(snapshot, remote?.automatic));
    return;
  }
  const walkCommand = walk ?? intent;
  if (background && walkCommand) {
    feedback("多步行走需要摄像头。请打开控制台后再试。");
    return;
  }
  if (walkCommand) { void startClassroom(walkCommand, session, voiceId); return; }
  if (step) {
    if (!background && snapshot.classroomPulseVersion === 1 && requestedMode(snapshot) === "walk" && step !== "strafeLeft" && step !== "strafeRight") {
      void startClassroom(step, session, voiceId);
      return;
    }
    const extended = step === "backward" || step === "strafeLeft" || step === "strafeRight";
    if (snapshot.guidedMotionVersion !== 1 || (extended && snapshot.remoteVoiceStepDirections !== true)) {
      feedback("当前桌面版本不支持这个语音点动方向。可使用遥控器方向键。");
      return;
    }
    feedback(startLeg(step, voiceId) ? `已请求“${phrase}”，约 0.4 秒后发送停止指令。` : "请松开方向键并确认步态已就绪。");
    return;
  }
  const gestureName = phrase.replace(/吧$/u, "").replace(/^跳(?:个|支|一支)舞$/u, "跳舞");
  const gesture = spokenGestures.get(gestureName);
  const gait = gestureName === "进入行走模式" ? "walk" : gestureName === "进入全身行走模式" ? "run" : null;
  const posture = gait ?? gesture;
  if (posture) {
    if (gesture && gesture !== "dance" && snapshot.remoteVoiceGestures !== true) {
      feedback(`当前桌面版本暂不支持用遥控器语音执行“${gestureName}”。可关闭遥控后点击动作按钮。`);
      return;
    }
    if (snapshot.remoteVoiceContinue !== true && (gait || !session.gaitReady)) {
      feedback(remoteGaitHint(snapshot, remote?.automatic));
      return;
    }
    if (gesture === "handshake") {
      void settledHandshake(session, voiceId).then(() => feedback(commandLabels.handshake), cause => {
        if (session === remote && voiceId === session.lastVoiceId) feedback(String(cause));
      });
      return;
    }
    session.gaitReady = false;
    vision.resetTracking();
    feedback(`正在向 Bumi 发送${phrase}指令…`);
    void request({ operation: "send", command: { action: posture }, remoteCaptureId: session.id, voiceId },
      commandLabels[posture]).then(() => {
      if (remote !== session) return;
      if (session.lastVoiceId === voiceId) {
        if (gait && !error) session.gaitReady = confirmedGait(snapshot, gait);
        if (error) feedback(error);
        else if (!gait) feedback(`${operation} 可继续按住语音键说下一句。`);
        else if (session.gaitReady) feedback(`已确认${gait === "walk" ? "行走" : "全身行走"}模式，可以说“向前走一步”。`);
        else feedback("所选步态尚未确认，请等机器人站稳后再说一次。");
      }
      render();
    });
    return;
  }
  if (handleSceneTask(phrase, session, voiceId)) return;
  feedback(`未识别这个指令。可以说${remoteVoiceExamples(snapshot, spokenGestures.keys())}。`);
}

function remoteSample(session: RemoteSession, sample: RemoteSample) {
  if (session !== remote) return;
  if (sample.error) {
    endRemote(sample.error);
    return;
  }
  const age = Date.now() - sample.sampledAt;
  if (sample.voiceCommand !== undefined || sample.voiceError !== undefined) {
    const voiceId = sample.voiceId ?? 0;
    if (!currentVoiceSample(sample, REMOTE_TIMEOUT_MS) || !Number.isSafeInteger(voiceId) ||
        voiceId <= Math.max(session.lastVoiceId, session.pendingVoice?.voiceId ?? 0)) return;
    if (session.nativeMotion && Date.now() - session.lastSample > REMOTE_TIMEOUT_MS) {
      // A hidden webview can receive the fresh voice result before its next
      // current direction sample. Apply the normal interlocks once both arrive.
      session.pendingVoice = sample;
    } else {
      session.pendingVoice = undefined;
      remoteVoiceCommand(session, sample);
    }
    return;
  }
  if (session.nativeMotion && Number.isFinite(age) && age > REMOTE_TIMEOUT_MS) return;
  const menuSize = remoteActions.length + ((sample.menuTeachActions ?? session.menuTeachActions)?.length ?? 0);
  if (!Number.isFinite(age) || age < -REMOTE_TIMEOUT_MS || age > REMOTE_TIMEOUT_MS ||
      (session.menuSwitch && typeof sample.strafe !== "boolean") ||
      (session.classroomKeys && sample.motion !== null &&
        (typeof sample.motion !== "string" || !Object.prototype.hasOwnProperty.call(remoteMotions, sample.motion))) ||
      (session.classroomKeys && sample.menuIndex !== null &&
        (typeof sample.menuIndex !== "number" || !Number.isInteger(sample.menuIndex) ||
          sample.menuIndex < 0 || sample.menuIndex >= menuSize)) ||
      !Array.isArray(sample.keys) || sample.keys.some(key => !Object.prototype.hasOwnProperty.call(remoteKeys, key) ||
        (key === "menu" && !session.menuSwitch && !session.classroomKeys) ||
        (key === "ok" && !session.classroomKeys) ||
        (key === "back" && !session.background && !session.classroomKeys))) {
    endRemote("遥控器按键状态已失效，请重新开启。");
    return;
  }
  session.lastSample = sample.sampledAt;
  if (typeof sample.strafeReport === "string") session.strafeReport = sample.strafeReport;
  if (remoteSupportsLateralMode(session) && typeof sample.strafe === "boolean" && !remoteLateralPending) {
    stickHorizontal.restore(sample.strafe);
  }
  session.strafe = (session.menuSwitch || remoteSupportsLateralMode(session)) && sample.strafe === true;
  const held = sample.keys.join("+");
  if (held === session.held && !(session.classroomKeys && session.drive)) return;
  const previous = session.held;
  session.held = held;
  if (session.classroomKeys && session.drive) {
    classroomRemoteSample(session, sample, previous);
    const voice = session.pendingVoice;
    session.pendingVoice = undefined;
    if (voice && currentVoiceSample(voice, REMOTE_TIMEOUT_MS)) remoteVoiceCommand(session, voice);
    return;
  }
  if (held && cancelHandshake) {
    cancelHandshake();
    session.blocked = true;
    if (heldLeg || stoppingLeg) stopLeg();
    return;
  }
  if (held && classroom) {
    cancelClassroom("已按下方向键，课堂任务已停止。请松开按键。");
    session.blocked = true;
    return;
  }
  if (held && (heldLeg || stoppingLeg)) {
    stopLeg();
    session.blocked = true;
    remoteNote = "点动已中断，请松开方向键。";
    render();
    return;
  }
  if (!session.drive) {
    const names = sample.keys.map(key => remoteKeys[key]).join(" + ");
    remoteNote = names ? `检测到按键：${names}` : "按键均已释放。";
  } else if (!held) {
    session.blocked = false;
    if (motionRemote === session) stopInput();
    if (session.ready) remoteNote = "按键均已释放。";
  } else if (!session.ready || !document.hasFocus() || document.hidden || !snapshot.connected ||
      session.connectionId !== snapshot.connectionId || session.stopping || previous !== "" ||
      sample.keys.length !== 1 || (pending && !motionBusy) ||
      (session.automatic && motionRemote !== session && (moving() || motionBusy || stopQueued))) {
    session.blocked = true;
    if (motionRemote === session) stopInput();
    remoteNote = "请松开全部按键，再单独按一个键。";
  } else if (!session.blocked) {
    const key = sample.keys[0];
    if (key === "menu") {
      remoteNote = "松开菜单键后，按方向键移动。";
    } else if (session.gaitReady) {
      const direction = key === "up" ? "forward" : key === "down" ? "backward" : key;
      const vector = moveVectors[direction];
      remoteNote = `方向键：${remoteKeys[key]} · 松开即停`;
      setMotion(session.strafe && vector.vyaw ? { vx: 0, vyaw: 0, vy: vector.vyaw } : vector, false, session);
    }
  }
  render();
}

function classroomRemoteSample(session: RemoteSession, sample: RemoteSample, previous: string | null) {
  const held = session.held;
  const priorSelection = session.menuIndex;
  const priorTeachActions = session.menuTeachActions;
  session.menuIndex = sample.menuIndex ?? null;
  session.menuTeachActions = session.menuIndex === null ? undefined : sample.menuTeachActions ?? priorTeachActions;
  const nativeMoving = session.nativeMotion ? sample.motion != null :
    session.nativeStrafe && (sample.motion === "strafeLeft" || sample.motion === "strafeRight");
  const nativeStopped = sample.nativeStopped || (session.nativeMotion && !nativeMoving);
  if (sample.menuStopped || ((session.nativeStrafe || session.nativeMotion) && nativeStopped &&
      (motionRemote === session || session.nativeMoving))) {
    // Native serialized zero against the earlier writes. Do not enqueue a
    // second zero that could stop a new gesture after that acknowledgement.
    window.clearInterval(refreshTimer);
    motionRemote = undefined;
    desiredMotion = sentMotion = zeroMotion();
    snapshot = { ...snapshot, moving: false };
    operation = "停止指令已发送。";
    if (sample.menuStopped) {
      stick.reset();
      stopQueued = false;
      motionFailed = false;
      session.stopping = false;
    }
  }
  session.nativeMoving = nativeMoving;
  if (held !== previous) {
    if (!held) {
      session.blocked = false;
    } else {
      session.allowMotion = false;
      const key = sample.keys[0];
      const action = key === "ok" ? (priorSelection === null ? "wave" :
        remoteActions[priorSelection] ?? priorTeachActions?.[priorSelection - remoteActions.length]) : undefined;
      const singlePress = drivingHere(session) && previous === "" && sample.keys.length === 1;
      if (sample.keys.includes("menu") && !previous?.split("+").includes("menu") && drivingHere(session)) {
        session.blocked ||= !singlePress;
        remoteNote = !singlePress ? "已请求停止移动。请松开全部按键。" :
          session.menuIndex === null ? (remoteSupportsLateralMode(session) && priorSelection === null
            ? "短按菜单键切换转向或侧移，长按后松开打开动作菜单。" : "动作菜单已关闭。")
          : "上下选择，按确认执行，再按菜单关闭。";
        stopRemoteGreeting();
        stopAllInput(true, "已按下菜单键，停止当前动作。", session, sample.menuStopped === true);
        render();
        return;
      }
      if (singlePress && !session.blocked) {
        if (session.background && priorSelection === null && (key === "back" || (key === "ok" && !consoleFocused()))) {
          stopAllInput(true, "已请求停止移动。");
          return;
        }
      }
      if (cancelHandshake || classroom || heldLeg || stoppingLeg) {
        cancelHandshake?.();
        cancelClassroom("已按下遥控器按键，课堂任务已停止。请松开按键。");
        stopLeg();
        session.blocked = true;
      } else if (!singlePress || session.stopping) {
        session.blocked = true;
        remoteNote = "请松开全部按键，再单独按一个键。";
      } else if (!session.blocked) {
        if (action) {
          void runRemoteAction(session, action);
        } else if (key === "back") {
          remoteNote = "动作菜单已关闭。";
        } else if (key !== "menu" && session.menuIndex === null) {
          session.allowMotion = session.gaitReady && !motionFailed && !teaching() && !namingTeach && !classroomClosing &&
            (motionRemote === session || (!moving() && !pending && !stopQueued));
          remoteNote = `方向键：${remoteKeys[key]}`;
        }
      }
    }
  }
  if (session.nativeMoving) {
    remoteNote = sample.motion === "strafeLeft" ? "已发送向左侧移指令。" :
      sample.motion === "strafeRight" ? "已发送向右侧移指令。" : "正在发送移动指令，松开即停。";
  } else if (!session.nativeMotion && sample.motion && session.allowMotion && session.gaitReady && !session.blocked &&
      !classroom && !classroomClosing && !cancelHandshake && drivingHere(session)) {
    setMotion(remoteMotions[sample.motion], false, session);
    if (session.background && motionRemote === session) void pumpMotion(true);
  } else if (motionRemote === session) {
    stopInput();
  }
  render();
}

async function runRemoteAction(session: RemoteSession, action: Gesture | TeachAction) {
  if (!drivingHere(session) || pending || disconnecting || moving() || motionBusy || stopQueued ||
      motionFailed || teaching() || namingTeach || classroom || classroomClosing) {
    remoteNote = "请等机器人停稳后再按确认键。";
    return;
  }
  try {
    if (typeof action !== "string") {
      await teach.playTeachAction(action, session);
      return;
    }
    if (action === "handshake") await settledHandshake(session);
    else if (!await sendPostureCommand(action, session)) return;
    if (!drivingHere(session)) return;
    remoteNote = commandLabels[action];
    if (action === "wave") playRemoteGreeting();
  } catch (cause) {
    if (remote === session) remoteNote = String(cause);
  } finally {
    if (remote === session) render();
  }
}

function watchRobotDisconnect() {
  // Keep watching the BLE connection even if a failed write closes remote
  // input before the corresponding native disconnect event reaches the page.
  disconnectMonitor ??= listen<{ id: string; connectionId: string }>("bumi:disconnected", ({ payload }) => {
    if (!payload.connectionId) return;
    if (!snapshot.connected && connection.connecting()) lostConnectionId = payload.connectionId;
    if (snapshot.connectionId !== payload.connectionId || snapshot.connected?.id !== payload.id) return;
    lostConnectionId = payload.connectionId;
    singlePulse?.finish(false);
    cancelHandshake?.();
    const wasWifi = snapshot.transport === "wifi";
    cancelClassroom(wasWifi ? "Wi-Fi 连接已断开，请现场确认机器人已停稳。" : "蓝牙连接已断开，请现场确认机器人已停稳。");
    vision.resetTracking();
    resetTeachState();
    snapshot = { ...snapshot, connected: null, connectionId: null, transport: null, wifiIp: null, moving: false, walkMode: false,
      locomotionMode: null, teachRecording: false, teachActions: [], status: null, battery: null, listening: false };
    window.clearInterval(refreshTimer);
    desiredMotion = sentMotion = zeroMotion();
    motionRemote = undefined;
    stopQueued = false;
    stick.reset();
    operation = wasWifi
      ? `机器人 Wi-Fi 连接已断开，停止状态未知。请现场确认机器人已停稳。${wifi.autoReconnectEnabled() ? "收到上线广播后将自动重连。" : ""}`
      : "机器人蓝牙连接已断开，停止状态未知。请现场确认机器人已停稳。";
    if (remote?.drive) endRemote(operation, snapshot.remoteAutoRoute === true);
    else if (remotePaused) {
      remoteNote = operation;
      if (snapshot.remoteAutoRoute === true) remotePaused = false;
    }
    render();
  }, { target: "bumi-control" }).then(() => {}).catch(cause => {
    disconnectMonitor = undefined;
    throw cause;
  });
  return disconnectMonitor;
}

function tryAutomaticRemote() {
  window.clearTimeout(automaticRemoteTimer);
  const link = snapshot.connectionId;
  if (!supportsAutomaticRemote(snapshot) || !snapshot.connected || !link || leaving || remote || remotePaused ||
      disconnecting || (!supportsBackgroundRemote() && !consoleFocused()) || motionFailed) return;
  if (pending || moving() || motionBusy || stopQueued || manualSpeed.pending || teaching() || classroom || classroomClosing) {
    automaticRemoteTimer = window.setTimeout(tryAutomaticRemote, REMOTE_RETRY_MS);
    return;
  }
  return startRemote(true, true).then(() => {
    if (!remote && snapshot.connectionId === link && !leaving) {
      automaticRemoteTimer = window.setTimeout(tryAutomaticRemote, REMOTE_RETRY_MS);
    }
  });
}

function remoteSupportsLateralMode(session: RemoteSession) {
  return session.nativeMotion && snapshot.remoteLateralModeVersion === 1;
}

function remoteSupportsManualSpeed(session: RemoteSession) {
  return session.nativeMotion && snapshot.remoteManualSpeedVersion === 1;
}

function supportedRemoteAxis(axis: number) {
  const axes = snapshot.remoteManualSpeedAxes;
  return axis === 72 && !(Array.isArray(axes) && axes.includes(72)) ? 64 : axis;
}

function updateRemoteLateralMode(previous: boolean) {
  const session = remote;
  const lateral = stickHorizontal.lateral;
  if (session?.ready && remoteSupportsLateralMode(session) && lateral !== previous) {
    remoteLateralPending = true;
    void invoke("bumi_remote_input", { enabled: true, captureId: session.id, lateral }).catch(cause => {
      if (remote !== session) return;
      stickHorizontal.restore(previous);
      remoteNote = `无法切换遥控方向键模式：${String(cause)}`;
    }).finally(() => {
      remoteLateralPending = false;
      render();
    });
  }
  render();
}

async function startRemote(drive: boolean, automatic = false) {
  if (remotePaused) return;
  if (remote) { closeRemote(); return; }
  if (pending || disconnecting || moving() || manualSpeed.pending) return;
  if (drive && (!snapshot.connected || snapshot.remoteMotionVersion !== 2 ||
      (!requestedMode(snapshot) && snapshot.remoteAutoRoute !== true))) return;
  const classroomKeys = snapshot.remoteClassroomKeysVersion === 1;
  const background = drive && supportsBackgroundRemote();
  const session: RemoteSession = {
    id: ++nextCapture, drive, automatic, ready: false, gaitReady: false, stopping: false, lastSample: Date.now(), held: null,
    classroomKeys, nativeStrafe: drive && classroomKeys && snapshot.remoteNativeStrafe === true,
    nativeMotion: background && snapshot.remoteNativeMotionVersion === 1,
    nativeMoving: false, background, menuSwitch: !classroomKeys && snapshot.remoteMenuSwitch === true,
    menuIndex: null, allowMotion: false, strafe: false,
    blocked: true, connectionId: snapshot.connectionId, lastVoiceId: 0,
  };
  remote = session;
  remoteNote = drive && requestedMode(snapshot) && !automatic
    ? "正在确认机器人当前步态…" : "正在识别已配对的小米遥控器…";
  render();
  try {
    await remoteRelease;
    if (remote !== session) return;
    if (drive) {
      await watchRobotDisconnect();
      if (remote !== session) return;
      if (!automatic && requestedMode(snapshot)) {
        await request({ operation: "send", command: { action: "status" } });
        if (remote !== session) return;
      }
      session.gaitReady = confirmedGait(snapshot, requestedMode(snapshot)) && (automatic || !error);
      if (!snapshot.connected || snapshot.connectionId !== session.connectionId ||
          (!session.gaitReady && snapshot.remoteAutoRoute !== true)) {
        endRemote("机器人尚未确认所选步态。请让它站稳并进入行走模式后重试。");
        return;
      }
    }
    const events = new Channel<RemoteSample>();
    events.onmessage = sample => remoteSample(session, sample);
    const voiceCommands = drive && snapshot.remoteVoiceCommandVersion === 1;
    const device = await invoke<string>("bumi_remote_input", {
      enabled: true, captureId: session.id, events, drive, voiceCommands, menuSwitch: session.menuSwitch,
      classroomKeys: classroomKeys || undefined,
      nativeStrafe: session.nativeStrafe || undefined,
      nativeMotion: session.nativeMotion || undefined,
      lateral: remoteSupportsLateralMode(session) ? stickHorizontal.lateral : undefined,
      manualAxis: remoteSupportsManualSpeed(session) ? supportedRemoteAxis(manualSpeed.axis) : undefined,
      background: session.background || undefined,
      connectionId: drive ? session.connectionId ?? undefined : undefined,
    });
    if (remote !== session) {
      await invoke("bumi_remote_input", { enabled: false, captureId: session.id });
      return;
    }
    session.ready = true;
    // WebView2 may throttle hidden documents. A held Web Lock keeps its
    // timers active where the webview supports that scheduling exception.
    const locks = globalThis.navigator?.locks;
    if (session.background && locks) {
      const released = new Promise<void>(resolve => { session.releaseWakeLock = resolve; });
      void locks.request("keepwork-bumi-remote", () => released).catch(() => {});
    }
    if (drive) text("remote-shield-voice", voiceCommands
      ? `启用遥控器语音设置中的机器人口令后，按住语音键说话，松开执行。可说${remoteVoiceExamples(snapshot, spokenGestures.keys())}。`
      : "此版本支持方向键。可以输入目标，只识别当前位置。");
    if (session.held === null) session.lastSample = Date.now();
    remoteNote = drive ? `${device} · 上、下键控制前后。` :
      `${device} · 请依次按下并松开方向键${classroomKeys ? "、菜单键和确认键" : session.menuSwitch ? "和菜单键" : ""}。`;
    if (!session.nativeMotion) {
      session.watchdog = window.setInterval(() => {
        if (remote === session && Date.now() - session.lastSample > REMOTE_TIMEOUT_MS) {
          endRemote("遥控器输入超时，请重新开启。");
        }
      }, MOTION_REFRESH_MS);
    }
    render();
  } catch (cause) {
    if (remote === session) {
      // A failed open never acquired the native slot.
      remote = null;
      remoteNote = automatic ? `等待遥控器就绪。${String(cause)}` : `无法读取遥控器。${String(cause)}`;
      render();
      if (!drive) void tryAutomaticRemote();
    }
  }
}

const { dialog: remoteShield, render: renderRemoteShield } = createRemoteShield();
function swallowRemoteKeys(event: KeyboardEvent) {
  // Native RC003 OK also arrives as Enter in the webview. Use the
  // source-checked channel for robot actions, so Enter cannot activate a focused control.
  if (remote?.drive && remote.ready && remote.classroomKeys && !event.isComposing &&
      (event.key === "Enter" || event.key === "ContextMenu")) {
    event.preventDefault();
    event.stopImmediatePropagation();
    return;
  }
  if (remote?.automatic && remote.ready && arrowDirections[event.key] &&
      !(event.target as Element | null)?.closest?.("input, textarea, select, [contenteditable]")) {
    event.preventDefault();
    event.stopImmediatePropagation();
    return;
  }
  if (!remoteShield.open || remotePaused || event.key === "Tab" || event.target === voiceCommand) return;
  if ((event.target as Element | null)?.closest?.("#classroom-panel")) return;
  if (event.target === button("classroom-stop") || event.target === button("remote-shield-close") ||
      ((event.key === "Enter" || event.key === " ") &&
        (event.target === button("walk-mode") || event.target === button("run-mode")))) return;
  event.preventDefault();
  event.stopImmediatePropagation();
}
for (const type of ["keydown", "keyup", "keypress"] as const) {
  window.addEventListener(type, swallowRemoteKeys, true);
}
remoteShield.addEventListener("cancel", event => {
  event.preventDefault();
  if (remotePaused) button("remote-shield-close").click();
});
remoteShield.addEventListener("contextmenu", event => {
  if (remote?.menuSwitch || remote?.classroomKeys) event.preventDefault();
});
remoteShield.addEventListener("close", () => {
  // A close event may arrive after a new session has reopened the dialog.
  if (remoteShield.open) return;
  remotePaused = false;
  if (remote?.drive) closeRemote();
});
function closeRemote() {
  endRemote("遥控器方向键已关闭。", true);
}
button("remote-shield-close").addEventListener("click", () => {
  if (remote?.drive) closeRemote();
  else { remotePaused = false; render(); }
});
button("remote-diagnose").addEventListener("click", () => {
  if (remote?.automatic) endRemote("正在切换到按键检查。", true);
  void startRemote(false);
});
button("remote-toggle").addEventListener("click", () => void startRemote(true));

async function request(request: Request, success = "", activity = "", confirmingGait?: LocomotionMode) {
  if (pending || (disconnecting && request.operation !== "disconnect")) return;
  const link = snapshot.connectionId;
  pending = true;
  error = "";
  operation = activity || (request.operation === "disconnect" ? "正在断开连接…" : "正在与 Bumi 通信…");
  render();
  try {
    if (request.operation === "listen" && request.enabled) await bluetoothLog.register();
    acceptSnapshot(await invoke<Snapshot>("bumi_control", { request }));
    if (confirmingGait && link && snapshot.connectionId === link && requestedMode(snapshot) === confirmingGait &&
        snapshot.gaitConfirmed === false && snapshot.status === 1) {
      // Some firmware reports Ready while the requested gait is taking effect.
      await new Promise<void>(resolve => window.setTimeout(resolve, 200));
      if (leaving || disconnecting || snapshot.connectionId !== link || requestedMode(snapshot) !== confirmingGait) return;
      acceptSnapshot(await invoke<Snapshot>("bumi_control", { request }));
    }
    if (remote?.drive && remote.ready && (!snapshot.connected || remote.connectionId !== snapshot.connectionId ||
        (remote.gaitReady && !confirmedGait(snapshot, requestedMode(snapshot))))) {
      endRemote("连接或步态已改变。请确认机器人状态后重新开启遥控。");
    }
    if (request.operation === "status") {
      if (snapshot.listening) await bluetoothLog.register();
      operation = snapshot.connected ? "已读取机器人连接状态。" : disconnectedHint;
    } else {
      operation = success || (request.operation === "disconnect" ? "已断开连接。" : "状态已更新。");
    }
    if (request.operation === "disconnect") { resetConnectionMotion(); vision.resetTracking(); }
  } catch (cause) {
    error = String(cause);
    if (request.operation === "send" && request.command.action === "battery") {
      operation = "本次电量查询未完成。";
    } else {
      operation = snapshot.transport === "wifi"
        ? "操作未完成，请检查机器人与 Wi-Fi 状态后重试。"
        : "操作未完成，请检查机器人与蓝牙状态后重试。";
    }
  } finally {
    pending = false;
    render();
    if (stopQueued || !sameMotion(desiredMotion, sentMotion)) void pumpMotion();
  }
}

let cancelHandshake: (() => void) | undefined;
async function settledHandshake(session?: RemoteSession, voiceId?: number) {
  const pulse = singlePulse;
  if (pulse && pulse.session === session) {
    if (cancelHandshake) throw new Error("已收到握手指令，正在等本次点动结束。");
    const link = snapshot.connectionId;
    const cancel = () => { if (cancelHandshake === cancel) cancelHandshake = undefined; };
    cancelHandshake = cancel;
    classroomNote("已收到握手指令，等本次点动结束并站稳后执行。");
    const stopped = await pulse.stopped;
    const valid = stopped && cancelHandshake === cancel && link === snapshot.connectionId &&
      (!session || (drivingHere(session) && session.lastVoiceId === voiceId));
    cancel();
    if (!valid) throw new Error("点动结束未获确认或握手已取消。");
  }
  if (!snapshot.connected || (session ? remote !== session : remote && !remote.automatic) || classroom || classroomClosing || pending ||
      disconnecting || moving() || motionBusy || stopQueued || motionFailed || teaching() || namingTeach ||
      (!session?.background && !consoleFocused())) {
    throw new Error("请先结束当前控制，等机器人静止后再握手。");
  }
  const device = snapshot.connected.id;
  const link = snapshot.connectionId;
  const released = !session && remote?.automatic ? endRemote("正在确认机器人停稳。", true) : undefined;
  const assertCurrent = (state: Snapshot) => {
    if (cancelHandshake !== release || state.connected?.id !== device || state.connectionId !== link ||
        state.moving || disconnecting || (!session?.background && !consoleFocused()) ||
        (session && (!drivingHere(session) || (voiceId !== undefined && session.lastVoiceId !== voiceId) ||
          (session.held !== "" && (voiceId !== undefined || session.held !== "ok"))))) {
      throw new Error("握手已取消或无法确认机器人静止。");
    }
  };
  function release() {
    if (cancelHandshake !== release) return;
    cancelHandshake = undefined;
    pending = false;
    render();
  }
  cancelHandshake = release;
  pending = true;
  if (session) session.gaitReady = false;
  classroomNote("正在确认机器人停稳，再执行握手。");
  vision.resetTracking();
  render();
  try {
    if (released) { await released; assertCurrent(snapshot); }
    const stopped = await classroomRequest({ operation: "send", command: { action: "move", vx: 0, vyaw: 0 } });
    assertCurrent(stopped);
    await new Promise<void>(resolve => window.setTimeout(resolve, 700));
    assertCurrent(snapshot);
    const ready = await classroomRequest({ operation: "send", command: { action: "status" } });
    assertCurrent(ready);
    if (ready.status === null || ![1, 2, 3].includes(ready.status)) {
      throw new Error("机器人尚未确认准备或行走姿态，已取消握手。");
    }
    // A lost handshake reply can still leave the robot in the gesture posture.
    snapshot.walkMode = false;
    if (snapshot.locomotionMode !== undefined) snapshot.locomotionMode = null;
    const result = await classroomRequest({ operation: "send", command: { action: "handshake" },
      ...(session && voiceId !== undefined ? { remoteCaptureId: session.id, voiceId } : {}) });
    assertCurrent(result);
    acceptSnapshot(result);
    operation = commandLabels.handshake;
  } finally {
    release();
  }
}

async function sendPostureCommand(action: PostureAction, fromRemote?: RemoteSession) {
  if (pending || disconnecting || moving() || motionFailed || teaching() || namingTeach || !snapshot.connected) return;
  if (action === "run" && snapshot.locomotionMode === undefined) return;
  const gait = action === "walk" || action === "run" ? action : null;
  const session = fromRemote ?? (gait && remote?.automatic && remote.held === "" && !remote.blocked && drivingHere(remote) ? remote : null);
  const link = snapshot.connectionId;
  if (gait) gaitError = "";
  if (session) {
    if (!drivingHere(session) || (session.held !== "" && !(fromRemote && session.held === "ok")) || session.blocked) return;
    session.gaitReady = false;
  } else if (remote?.automatic && gait) {
    if (remote.held) return;
    // A delayed WebView sample cannot authorize a remote command. Release its
    // native owner before handling the operator's independent screen action.
    pending = true;
    const released = await endRemote("正在切换步态，等待遥控会话释放。", true);
    pending = false;
    if (!released || leaving || disconnecting || !snapshot.connected || snapshot.connectionId !== link) {
      if (!released) gaitError = "未能确认原遥控会话已释放，本次未发送步态指令。";
      render();
      return;
    }
  } else if (remote) endRemote("步态或姿态已切换，请重新开启遥控。");
  vision.resetTracking();
  // A failed write can leave the robot's gait unknown. Require a fresh selection.
  snapshot.walkMode = false;
  if (snapshot.locomotionMode !== undefined) snapshot.locomotionMode = null;
  await request({ operation: "send", command: { action }, ...(gait && link ? { connectionId: link } : {}) }, commandLabels[action]);
  if (!gait) return !error;
  if (error && snapshot.connectionId === link) { gaitError = `步态指令失败。${error}`; render(); }
  if (snapshot.remoteAutoRoute !== true || error || !snapshot.connected || snapshot.connectionId !== link ||
      (session && remote !== session)) return;
  await request({ operation: "send", command: { action: "status" }, ...(link ? { connectionId: link } : {}) }, "", "正在确认所选步态…", gait);
  if (snapshot.connectionId === link && !confirmedGait(snapshot, gait)) {
    gaitError = error ? `未能读取步态确认。${error}` : "已发送步态指令，机器人尚未回报所选步态。";
    render();
  }
  if (!session || remote !== session) return;
  session.gaitReady = !error && confirmedGait(snapshot, gait);
  if (session.gaitReady) remoteNote = "步态已确认。按住方向键移动，松开即停。";
  render();
}

function voiceNote(message: string) { text("voice-status", message); }

const remoteVoiceStepControl = document.getElementById("class-remote-voice-step") as HTMLInputElement;
function canSetRemoteVoiceStep(session: RemoteSession | null): session is RemoteSession {
  return snapshot.remoteClassroomVoiceStepVersion === 1 && snapshot.remoteVoiceCommandVersion === 1 &&
    snapshot.guidedMotionVersion === 1 && !!session?.ready && session.drive &&
    !!session.connectionId && session.connectionId === snapshot.connectionId && !!snapshot.connected &&
    !session.voiceStepPending && !disconnecting && !pending && !classroom && !moving() && !motionBusy && !stopQueued;
}

function renderRemoteVoiceStep() {
  syncRemoteVoiceStep(snapshot, remote, remoteVoiceStepControl, canSetRemoteVoiceStep(remote), supportsRouteWalk(snapshot));
}

remoteVoiceStepControl.addEventListener("change", async () => {
  const session = remote;
  if (!canSetRemoteVoiceStep(session) || !consoleFocused()) { renderRemoteVoiceStep(); return; }
  const voiceStep = remoteVoiceStepControl.checked;
  session.voiceStepPending = true;
  session.pendingVoice = undefined;
  renderRemoteVoiceStep();
  try {
    await invoke("bumi_remote_input", { enabled: true, captureId: session.id, voiceStep });
    if (remote === session) session.voiceStep = voiceStep;
  } catch (cause) {
    if (remote === session) voiceNote(String(cause));
  } finally {
    session.voiceStepPending = false;
    renderRemoteVoiceStep();
  }
});
function pressControl(control: HTMLButtonElement | undefined, unavailable: string) {
  if (!control || control.disabled || control.hidden) {
    voiceNote(unavailable);
    return false;
  }
  control.click();
  return true;
}
function resetConnectionMotion() {
  stick.reset();
  resetTeachState();
  gaitError = "";
  desiredMotion = zeroMotion();
  sentMotion = zeroMotion();
  motionRemote = undefined;
  motionFailed = false;
  stopQueued = false;
}

function jog(direction: string) {
  if (remote && !remote.automatic) { voiceNote("请先关闭小米遥控器方向键。"); return; }
  if (!snapshot.connected || disconnecting) {
    voiceNote("请先连接机器人。");
    return;
  }
  if (!confirmedGait(snapshot, requestedMode(snapshot))) {
    const linkLabel = snapshot.transport === "wifi" ? "Wi-Fi" : "BLE";
    voiceNote(`${linkLabel} 已连接后，还需选择步态并等窗口确认。请确认机器人在平坦地面站稳。`);
    return;
  }
  if (classroom || classroomClosing || pending || motionBusy || motionFailed || teaching() || moving()) {
    voiceNote("机器人正在移动。先说“停止”。");
    return;
  }
  const motion = moveVectors[direction];
  setMotion(motion);
  jogPulse = beginSinglePulse();
  voiceNote("正在短距离点动，松手一样会停止。");
  window.setTimeout(() => {
    if (!motionRemote && !stick.active && sameMotion(desiredMotion, motion)) stopInput();
  }, 800);
}
function runVoiceCommand(raw: string, preview = false) {
  if (voiceInput.active()) { voiceNote("请先结束或取消本次语音输入。"); return; }
  const sentence = commandSentence(raw);
  const phrase = normalizeVoice(sentence);
  if (!phrase) {
    voiceNote("请说一个指令，例如：连接、行走、前进、停止、跳舞。");
    return;
  }
  if (isStopCommand(sentence)) {
    stopAllInput(true); voiceNote("已请求停止。"); return;
  }
  if (inspectFromCommand(sentence)) return;
  if (remote?.drive && !remote.automatic) {
    voiceNote("遥控期间可输入目标进行识别，动作指令请按住遥控器语音键说出。");
    return;
  }
  if (!routeControls.approach(sentence)) voiceCommand.value = "";
  vision.refreshTarget();
  if (classroom?.interpreting) { cancelClassroom("先前的步数分析已取消，请重新发出指令。"); return; }
  if (classroom && singlePulse && /^(?:握手|握个手)$/u.test(sentence)) {
    void settledHandshake().then(() => voiceNote(commandLabels.handshake), cause => voiceNote(String(cause)));
    return;
  }
  if (classroom) {
    if (!embodied.clarify(sentence)) voiceNote("课堂任务进行中，可以说“停下来”。");
    return;
  }
  const spoken = withoutAddress(raw).match(/^(?:说话|说)[：:，,\s]*(.*)$/su);
  if (spoken) {
    if (!spoken[1]) { voiceNote("请在“说”后输入要播报的内容。"); return; }
    if (new TextEncoder().encode(spoken[1]).byteLength > 120) {
      voiceNote("说话内容最多 120 个 UTF-8 字节，请缩短后重试。");
      return;
    }
    speech.value = spoken[1];
    render();
    if (pressControl(button("speak"), "现在不能让机器人说话。请先连接，并等它停稳。")) voiceNote("已提交说话指令。");
    return;
  }
  const { step, walk, intent, hint } = parseSpokenSteps(sentence);
  if (hint) { voiceNote(hint); return; }
  const walkCommand = walk ?? intent;
  if (walkCommand) { void startClassroom(walkCommand); return; }
  if (handleSceneTask(sentence, undefined, undefined, preview)) return;
  if (/[？?]/u.test(sentence)) { voiceNote("请输入要执行的指令。"); return; }
  if (connection.handleVoiceCommand(phrase, voiceNote)) return;
  const volumeRequest = phrase.match(/^音量(\d{1,3})$/);
  if (volumeRequest) {
    const percent = Math.min(100, Number(volumeRequest[1]));
    volume.value = String(percent);
    text("volume-value", `${percent}%`);
    if (pressControl(button("set-volume"), "现在不能设置音量。")) voiceNote(`已提交音量 ${percent}%。`);
    return;
  }
  if (!snapshot.connected) {
    voiceNote("请先说“连接”，或点“连接机器人”。");
    return;
  }
  if (step && step !== "strafeLeft" && step !== "strafeRight") {
    if (snapshot.sceneVisionVersion === 1) void startClassroom(step);
    else jog(step);
    return;
  }
  const posture = spokenGestures.get(phrase) ??
    ({ 起身: "standUp", 一键起身: "standUp", 收纳: "standToFall", 一键收纳: "standToFall" } as Record<string, string>)[phrase];
  if (posture) {
    if (posture === "handshake") {
      void settledHandshake().then(() => voiceNote(commandLabels.handshake), cause => voiceNote(String(cause)));
      return;
    }
    const control = actionButtons.find(item => item.dataset.command === posture);
    if (pressControl(control, "现在不能执行这个动作。请先连接，并等机器人停稳。")) voiceNote("已提交动作。起身和收纳仍会要求确认。");
    return;
  }
  const query = ({ 电量: "battery", 查询电量: "battery", 状态: "status", 查询状态: "status" } as Record<string, string>)[phrase];
  if (query) {
    const control = queryButtons.find(item => item.dataset.query === query);
    if (pressControl(control, "现在不能查询。")) voiceNote("已提交查询。");
    return;
  }
  if (phrase === "行走" || phrase === "行走模式" || phrase === "进入行走模式") {
    if (pressControl(button("walk-mode"), "现在不能切换步态。")) voiceNote("已提交行走模式。");
    return;
  }
  if (phrase === "全身行走" || phrase === "全身行走模式" || phrase === "进入全身行走模式") {
    if (pressControl(button("run-mode"), "当前不能切换全身行走。")) voiceNote("已提交全身行走模式。");
    return;
  }
  if (phrase === "开始示教" || phrase === "开始录制" || phrase === "示教录制") {
    if (pressControl(button("teach-start"), "当前不能开始示教录制。")) voiceNote("已提交示教录制。");
    return;
  }
  if (phrase === "停止示教" || phrase === "停止录制" || phrase === "结束示教") {
    if (teaching() && !pending && !disconnecting) {
      voiceNote("正在停止录制。");
      void teach.stopTeachRecording(false);
    } else {
      voiceNote("当前不能停止示教录制。");
    }
    return;
  }
  if (phrase === "刷新动作库" || phrase === "动作库" || phrase === "查看动作库") {
    if (pressControl(button("teach-refresh"), "当前不能刷新动作库。")) voiceNote("正在刷新动作库…");
    return;
  }
  const replay = phrase.match(/^(?:回放|播放)(.+)$/);
  if (replay && snapshot.teachVersion === 1) {
    const matched = (snapshot.teachActions ?? []).find(item => normalizeVoice(item.name) === replay[1]);
    if (matched) {
      if (pending || disconnecting || moving() || motionFailed || teaching() || namingTeach) {
        voiceNote("现在不能回放自定义动作。请等机器人停稳。");
      } else {
        voiceNote(`正在回放自定义动作“${matched.name}”…`);
        void teach.playTeachAction(matched);
      }
      return;
    }
  }
  if (phrase === "断开" || phrase === "断开连接") {
    if (pressControl(button("disconnect"), "现在不能断开。")) voiceNote("正在断开连接…");
    return;
  }
  if (phrase === "开始监听" || phrase === "停止监听") {
    const active = bluetoothLog.active;
    const enable = phrase === "开始监听";
    if (active === enable) {
      voiceNote(enable ? "已经在监听。" : "监听未开启。");
      return;
    }
    if (pressControl(button("listen-toggle"), "现在不能切换监听。")) voiceNote(enable ? "已开启监听。" : "已停止监听。");
    return;
  }
  if (phrase === "清空" || phrase === "清空记录") {
    if (pressControl(button("clear-messages"), "没有可清空的记录。")) voiceNote("已清空监听记录。");
    return;
  }
  const direction = ({ 前进: "forward", 后退: "backward", 左转: "left", 右转: "right" } as Record<string, EmbodiedDirection>)[phrase];
  if (direction) {
    if (snapshot.classroomPulseVersion === 1 && confirmedGait(snapshot, "walk")) void startClassroom(direction);
    else jog(direction);
    return;
  }
  voiceNote("不认识这个指令。可以说：连接、行走、前进、停止、跳舞、音量50、说你好。");
}
voiceCommand.addEventListener("keydown", event => {
  if (event.key === "Enter" && !event.repeat && !event.isComposing && event.keyCode !== 229) {
    event.preventDefault();
    runVoiceCommand(voiceCommand.value);
  }
});
button("voice-run").addEventListener("click", () => runVoiceCommand(voiceCommand.value, true));
button("class-trial-step").addEventListener("click", () => {
  if (voiceInput.active()) { voiceNote("请先结束或取消本次语音输入。"); return; }
  void startClassroom("trialForward");
});
button("vision-inspect-classroom").addEventListener("click", () => {
  if (voiceInput.active()) { voiceNote("请先结束或取消本次语音输入。"); return; }
  void vision.inspectTarget(inspectionTarget(voiceCommand.value));
});
button("listen-toggle").addEventListener("click", () => {
  const enabled = !bluetoothLog.active;
  void request({ operation: "listen", enabled }, enabled ? "蓝牙消息监听已开启。" : "蓝牙消息监听已停止。");
});
button("walk-mode").addEventListener("click", () => sendPostureCommand("walk"));
button("run-mode").addEventListener("click", () => sendPostureCommand("run"));
button("disconnect").addEventListener("click", () => {
  if (disconnecting) return;
  disconnecting = true;
  stopAllInput();
  operation = "正在停止移动并断开连接…";
  render();
  const disconnect = async () => {
    while (pending) await new Promise(resolve => setTimeout(resolve, 25));
    await request({ operation: "disconnect" });
    disconnecting = false;
    render();
  };
  void disconnect();
});
for (const control of actionButtons) {
  control.addEventListener("click", () => {
    const action = control.dataset.command!;
    if (action === "standUp" && !window.confirm("请确认 Bumi 已开机并正面朝上平躺，四肢自然放在腰部两侧、双腿伸直；地面平坦不打滑，脚底无异物，周围 3m × 3m 内没有杂物或行人。\n\n确定执行一键起身吗？")) return;
    if (action === "standToFall" && !window.confirm("请确认 Bumi 当前处于站立姿态，地面平坦不打滑，周围没有杂物或行人。收纳完成后需要立即将机器人扶稳并坐于地面。\n\n确定执行一键收纳吗？")) return;
    sendPostureCommand(action as PostureAction);
  });
}
for (const control of queryButtons) {
  control.addEventListener("click", () => {
    const action = control.dataset.query as "battery" | "status";
    void request({ operation: "send", command: { action } }, commandLabels[action]);
  });
}
for (const control of moveButtons) {
  const start = () => {
    if (!control.disabled) setMotion(stick.step(control.dataset.move!));
  };
  const stop = () => { if (!motionRemote && (!remote || remote.automatic)) setMotion(zeroMotion()); };
  control.addEventListener("pointerdown", event => {
    if (event.button !== 0) return;
    event.preventDefault();
    control.setPointerCapture(event.pointerId);
    start();
  });
  for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) control.addEventListener(event, stop);
  control.addEventListener("keydown", event => {
    if ((event.key === " " || event.key === "Enter") && !event.repeat) {
      event.preventDefault();
      start();
    }
  });
  control.addEventListener("keyup", event => {
    if (event.key === " " || event.key === "Enter") stop();
  });
  control.addEventListener("blur", stop);
  control.addEventListener("contextmenu", event => event.preventDefault());
}
function stopAllInput(force = false, note = "已请求停止移动。", keepRemote?: RemoteSession, nativeStopped = false) {
  petRoutes?.cancel(note);
  routePreview.clear();
  singlePulse?.finish(false);
  cancelHandshake?.();
  if (force) {
    chatHandoff.clearPaused(note);
  }
  const stoppingClassroom = !!classroom && !classroom.directionsOnly;
  cancelClassroom(note);
  if (!stoppingClassroom && vision.classroomActive()) vision.resetTracking();
  else if (!stoppingClassroom && force) vision.clearSnapshot();
  if (remote && remote === keepRemote) {
    if (!stoppingClassroom && !nativeStopped) remote.stopping = true;
    stopLeg();
  } else if (remote) {
    const wasRemoteMoving = motionRemote === remote;
    endRemote(note);
    if (wasRemoteMoving) return;
  }
  if (!stoppingClassroom && !nativeStopped) stopInput(force);
}
button("stop-move").addEventListener("click", () => stopAllInput(true));
window.addEventListener("bumi:console-hidden", () => {
  voiceInput.cancel("控制台已关闭。");
  if (heldLeg?.foregroundVoiceStep) stopLeg();
  if (!petRoutes?.background()) vision.stop();
});
button("classroom-stop").addEventListener("click", () => {
  stopAllInput(true);
  voiceNote(snapshot.connected ? "已请求停止。" : "已停止当前课堂操作。");
});
function suspendClassroomForFocusLoss(note: string) {
  if (remote?.pendingVoice?.voiceStep) remote.pendingVoice = undefined;
  if (heldLeg?.foregroundVoiceStep) stopLeg();
  if (petRoutes?.background() && (classroom?.pet || (!classroom && !moving() && !motionBusy && !stopQueued))) return;
  const task = classroom?.chat;
  // Ambiguity was reported only after a confirmed stop. Keep the question
  // without keeping a motion lease while the operator answers in main chat.
  if (task?.result.status === "awaitingChoice") task.paused = true;
  if (!remote?.background) {
    stopAllInput(false, note);
  } else {
    cancelClassroom(note);
    if (!motionRemote && !isZero(desiredMotion)) stopInput();
  }
}
window.addEventListener("blur", () => {
  suspendClassroomForFocusLoss("Bumi 窗口已失去焦点。请确认机器人站稳后重新开启遥控。");
});
window.addEventListener("focus", tryAutomaticRemote);
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    suspendClassroomForFocusLoss("Bumi 窗口已隐藏。请确认机器人站稳后重新开启遥控。");
  } else tryAutomaticRemote();
});
window.addEventListener("pagehide", () => {
  leaving = true;
  window.clearTimeout(automaticRemoteTimer);
  void connection.cancel();
  void wifi.cancel();
  stopAllInput();
});
teach.initialize();
audio.initialize();
wifi.initialize();
button("connect").addEventListener("click", preferWifi ? wifi.openSetup : connection.connectRobot);
button("connect-ble").addEventListener("click", connection.connectRobot);
petRoutes = bindPetBumiRoute({
  connection: () => snapshot.connected && !disconnecting ? snapshot.connectionId ?? undefined : undefined,
  refresh: () => request({ operation: "status" }),
  ready: () => confirmedGait(snapshot, "walk"),
  singleFrameEnabled: vision.prefersSingleFrameRoute,
  canStart: () => !classroom && !classroomClosing && !(remote && !remote.automatic) && !pending && !moving() && !motionBusy && !stopQueued && !motionFailed && !teaching() && !voiceInput.active(),
  openCamera: owner => vision.openExternalCamera(ROBOT_CAMERA_ID, owner),
  releaseCamera: vision.releaseRobotCamera,
  cameraReady: () => vision.externalCameraReady(ROBOT_CAMERA_ID),
  start: (task, petConnection, pet) => startClassroom("count" in task
    ? { countedPetWalk: task, petConnection, pet }
    : { singleFrameWalk: task, petConnection, pet }),
  stop: id => {
    if (!id) { stopAllInput(true); return; }
    petRoutes?.cancel();
    if (classroom?.pet?.id === id) cancelClassroom("已请求停止导航。");
  },
  note: voiceNote,
  acknowledge: petRouteId => classroomRequest({ operation: "ackPetRoute", petRouteId }),
  status: (petRouteId, message, done) => classroomRequest({ operation: "petRouteStatus", petRouteId, message, done }),
});
connection.initialize();
