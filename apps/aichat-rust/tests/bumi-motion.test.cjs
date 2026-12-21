const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");

const read = name => fs.readFileSync(path.join(__dirname, "..", name), "utf8");
const html = read("bumi-control.html");
const compileRenderer = name => ts.transpileModule(read("src/" + name + ".ts"), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
const script = compileRenderer("bumi-control");
const classroomModules = Object.fromEntries([
  "bumi-firmware",
  "bumi-unbind",
  "bumi-device-settings",
  "bumi-workspace", "bumi-chat", "bumi-classroom-vision", "bumi-route", "bumi-walk",
  "bumi-voice-commands", "bumi-voice-input", "bumi-voice-control", "bumi-bluetooth-log", "bumi-connection", "bumi-wifi", "bumi-robot-camera", "bumi-audio", "bumi-control-model",
  "bumi-box-link", "bumi-box-media", "bumi-control-teach", "bumi-control-presentation", "bumi-pet-route", "bumi-conversation-motion",
].map(name =>
  ["./" + name, new vm.Script("(function(exports){" + compileRenderer(name) + "\n})")]));
const embodiedScript = new vm.Script("(function(exports){" + compileRenderer("bumi-embodied") + "\n})");
const visionScript = new vm.Script("(function(exports){" + compileRenderer("bumi-vision") + "\n})");
const settle = () => new Promise(resolve => setImmediate(resolve));

class Control extends EventTarget {
  dataset = {};
  value = "";
  children = [];
  open = false;
  style = { setProperty(name, value) { this[name] = value; } };
  showModal() { this.open = true; }
  close() {
    if (!this.open) return;
    this.open = false;
    setTimeout(() => this.fire("close"), 0);
  }
  focus() {}
  scrollIntoView() {}
  setAttribute(name, value) { this[name] = value; }
  removeAttribute(name) { delete this[name]; }
  setPointerCapture(id) { this.captured = id; }
  hasPointerCapture(id) { return this.captured === id; }
  releasePointerCapture(id) { if (this.captured === id) this.captured = undefined; }
  append(...children) { for (const child of children) this.appendChild(child); }
  appendChild(child) {
    if (child.parentElement) child.parentElement.children = child.parentElement.children.filter(c => c !== child);
    child.parentElement = this;
    this.children.push(child);
    return child;
  }
  contains(node) { for (; node; node = node.parentElement) if (node === this) return true; return false; }
  insertBefore(child) { return this.appendChild(child); }
  remove() { if (this.parentElement) this.parentElement.children = this.parentElement.children.filter(c => c !== this); }
  replaceChildren(...children) { this.children = []; this.append(...children); }
  get options() { return this.children; }
  get selectedOptions() { return this.children.filter(child => child.value === this.value); }
  add(option) { this.appendChild(option); }
  fire(type, properties = {}) {
    this.dispatchEvent(Object.assign(new Event(type, { cancelable: true }), properties));
  }
  click() { if (!this.disabled) this.fire("click"); }
}

async function renderer(t, {
  beforeMove = () => {}, beforeGuide = () => {}, beforeMode = () => {}, beforeListen = () => {}, legacy = false, initial = {},
  scanDevices = null, beforeStatus = () => {}, beforeScan = () => {}, beforeConnect = () => {}, robotVoice, firmwareAction,
  remote = false, robotStatus = null, connectSnapshot, beforeCapture = () => {}, beforeCaptureStop = () => {}, readBattery = () => 83,
  readVoiceModeStatus = mode => mode === "walk" ? 2 : 3,
  readTeachList = actions => actions, classroom, platform, setManualAxis = () => {}, manualSpeedStorage, microphone = false,
  readRemoteVoiceStatus = () => { throw new Error("Unexpected classroom remote voice status read"); }, beforeVoiceStep = () => {},
  hiddenAtStart = false, openParacraft, unbindAction,
} = {}) {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: Date.now() });
  const ids = new Map();
  const groups = new Map();
  const ancestors = [];
  for (const [, tag, closing, name, content] of html.matchAll(/(<(\/?)([a-z][\w-]*)\b[^>]*>)([^<]*)/g)) {
    if (closing) { if (ancestors.at(-1)?.tagName === name.toUpperCase()) ancestors.pop(); continue; }
    const control = new Control();
    control.tagName = name.toUpperCase();
    ancestors.at(-1)?.appendChild(control);
    if (!["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"].includes(name)) ancestors.push(control);
    const id = tag.match(/\bid="([^"]+)"/)?.[1];
    if (id) { assert.ok(!ids.has(id), id); ids.set(id, control); control.id = id; }
    if (id === "direction-pad" || id === "motion-stick") {
      const size = id === "direction-pad" ? 252 : 52;
      control.getBoundingClientRect = () => ({
        left: 146 - size / 2, top: 186 - size / 2, width: size, height: size,
      });
    }
    control.disabled = /\sdisabled\b/.test(tag);
    control.hidden = /\shidden\b/.test(tag);
    const data = tag.match(/\bdata-(command|query|move)="([^"]+)"/);
    if (data) {
      control.dataset[data[1]] = data[2];
      if (data[1] === "move") {
        control.textContent = content;
        control.setAttribute("aria-label", tag.match(/\baria-label="([^"]+)"/)?.[1]);
      }
      const selector = `[data-${data[1]}]`;
      if (!groups.has(selector)) groups.set(selector, []);
      groups.get(selector).push(control);
    }
  }
  const document = Object.assign(new Control(), {
    hidden: hiddenAtStart,
    hasFocus: () => !hiddenAtStart,
    getElementById: id => ids.get(id),
    createElement: () => new Control(),
    querySelectorAll: selector => groups.get(selector) || [],
  });
  const window = Object.assign(new Control(), { setTimeout, clearTimeout, setInterval, clearInterval, confirm: () => true });
  if (manualSpeedStorage) window.localStorage = {
    getItem: key => manualSpeedStorage.get(key),
    setItem: (key, value) => manualSpeedStorage.set(key, value),
  };
  const classroomRequests = [];
  const previewLabels = [];
  const previewLabelHistory = [];
  const capturedLabels = [];
  const snapshotPaint = { images: [], labels: [] };
  const encodedFrameSizes = [];
  let videoFramesRequested = 0;
  let media;
  if (classroom) {
    const storage = classroom.storage ?? new Map();
    if (!classroom.uncalibrated) storage.set("keepwork.bumi.vision-calibration.v1", JSON.stringify({
      quad: [{ x: 0, y: 0 }, { x: 1, y: 0 }, { x: 1, y: 1 }, { x: 0, y: 1 }],
      calibratedCamera: { deviceId: "classroom-camera", width: 640, height: 480 },
    }));
    window.localStorage = { getItem: key => storage.get(key), setItem: (key, value) => storage.set(key, value) };
    const track = Object.assign(new EventTarget(), { stop() {}, getSettings: () => ({ deviceId: "classroom-camera" }) });
    media = { mediaDevices: classroom.mediaDevices ?? { getUserMedia: async () => ({ getVideoTracks: () => [track], getTracks: () => [track] }) } };
    const pixels = (width, height) => ({ width, height, data: new Uint8ClampedArray(width * height * 4) });
    const context2d = {
      beginPath() {}, moveTo() {}, lineTo() {}, stroke() {}, arc() {}, fill() {}, clearRect() {}, drawImage() {},
      save() {}, restore() {}, translate() {}, scale() {},
      fillRect() {}, fillText(text) { capturedLabels.push(text); }, getImageData: (_x, _y, w, h) => pixels(w, h), createImageData: pixels, putImageData() {},
    };
    window.Image = class {
      naturalWidth = classroom.uncalibrated ? 640 : 1024;
      naturalHeight = classroom.uncalibrated ? 480 : 512;
      set src(value) { this.url = value; queueMicrotask(() => this.onload()); }
      get src() { return this.url; }
    };
    ids.get("vision-snapshot-canvas").getContext = () => ({ ...context2d,
      drawImage(source) { snapshotPaint.images.push(source.src); snapshotPaint.labels.length = 0; },
      fillText(label) { snapshotPaint.labels.push(label); },
    });
    Object.assign(ids.get("vision-overlay"), { width: 320, height: 240,
      getContext: () => ({ ...context2d,
        clearRect() { previewLabels.length = 0; },
        fillText(text) { previewLabels.push(text); previewLabelHistory.push(text); },
      }),
    });
    Object.assign(ids.get("vision-video"), {
      videoWidth: 640, videoHeight: 480, readyState: 4, play: async () => {},
      requestVideoFrameCallback(cb) { queueMicrotask(cb); return ++videoFramesRequested; }, cancelVideoFrameCallback() {},
    });
    document.createElement = tag => {
      if (tag !== "canvas") return new Control();
      return Object.assign(new Control(), { width: 300, height: 150, getContext: () => context2d,
        toDataURL() {
          encodedFrameSizes.push([this.width, this.height]);
          return "data:image/jpeg;base64," + Buffer.from("jpeg" + videoFramesRequested).toString("base64");
        } });
    };
  }
  const robot = { id: "test-bumi", name: "Bumi", rssi: -50 };
  const snapshot = {
    ...(remote ? { remoteMotionVersion: 2, remoteVoiceCommandVersion: 1, remoteVoiceGestures: true,
      remoteVoiceContinue: true, guidedMotionVersion: 1, connectionId: "test-link" } : {}),
    connected: robot, devices: [robot], available: true, walkMode: false, locomotionMode: null,
    moving: false, status: null, battery: null, listening: false, ...initial,
  };
  const actions = [];
  let storedTeachActions = [...(snapshot.teachActions ?? [])];
  const commandRequests = [];
  const menuTickets = [];
  const moves = [];
  const movementRequests = [];
  const conversationMotionRequests = [];
  const guidanceRequests = [];
  const calls = [];
  const connectionRequests = [];
  const listeners = new Set();
  const monitorRequests = [];
  const captures = [];
  const lateralUpdates = [];
  const voiceStepUpdates = [];
  const remoteVoiceStatusRequests = [];
  const microphoneRequests = [];
  let microphoneEvents;
  const captureStops = [];
  async function listen(event, handle, options) {
    await beforeListen(event);
    const listener = { event, handle, target: options?.target };
    listeners.add(listener);
    return async () => { listeners.delete(listener); };
  }
  function emit(event, payload) {
    for (const listener of listeners) {
      if (listener.event === event) listener.handle({ event, payload });
    }
  }
  async function invoke(name, args) {
    if (name === "bumi_unbind") return unbindAction(args.request);
    if (name === "bumi_open_paracraft") return openParacraft(args);
    if (name === "bumi_box_link") {
      assert.equal(args.request.operation, "status");
      return { bleProvisionVersion: 1 };
    }
    if (name === "bumi_chat_handoff" && classroom?.handoff) return classroom.handoff(args.request);
    if (name === "bumi_voice_input" && microphone) {
      microphoneRequests.push(args.request);
      if (args.request.operation === "start") microphoneEvents = args.events;
      return;
    }
    if (name === "bumi_remote_voice_status") {
      assert.equal(snapshot.remoteClassroomVoiceStatusVersion, 1);
      remoteVoiceStatusRequests.push(args);
      return readRemoteVoiceStatus(args);
    }
    if (name === "bumi_remote_input") {
      assert.ok(remote, "native remote capture requires support from the host");
      if (args.enabled) {
        if (!args.events && typeof args.lateral === "boolean") {
          assert.equal(args.captureId, captures.at(-1)?.captureId);
          lateralUpdates.push(args.lateral);
          return;
        }
        if (!args.events && typeof args.manualAxis === "number") {
          assert.equal(args.captureId, captures.at(-1)?.captureId);
          return setManualAxis(args.manualAxis);
        }
        if (!args.events && typeof args.voiceStep === "boolean") {
          assert.equal(snapshot.remoteClassroomVoiceStepVersion, 1);
          assert.equal(args.captureId, captures.at(-1)?.captureId);
          voiceStepUpdates.push(args.voiceStep);
          return beforeVoiceStep(args.voiceStep);
        }
        assert.ok(args.events);
        captures.push(args);
        await beforeCapture(args);
        return "Xiaomi RC003";
      }
      captureStops.push(args.captureId);
      await beforeCaptureStop(args.captureId);
      return;
    }
    assert.equal(name, "bumi_control");
    const { request } = args;
    calls.push(request.operation === "connect" ? `connect:${request.id}` : request.operation);
    if (request.operation === "status") await beforeStatus();
    if (request.operation === "firmwareCheck" || request.operation === "firmwareUpdate") {
      assert.equal(request.connectionId, snapshot.connectionId);
      snapshot.firmware = await firmwareAction(request);
      return { ...snapshot };
    }
    if (request.operation === "robotVoice") {
      assert.equal(request.connectionId, snapshot.connectionId);
      snapshot.robotVoiceEnabled = await robotVoice(request.enabled);
      return { ...snapshot, robotVoiceSent: request.enabled };
    }
    if (request.operation === "conversationMotion") {
      conversationMotionRequests.push(JSON.parse(JSON.stringify(request)));
      assert.ok(Number.isInteger(snapshot.conversationMotion), "older hosts do not support conversation motion");
      assert.ok(Number.isInteger(request.level) && request.level >= 0 && request.level <= 100);
      snapshot.conversationMotion = request.level;
      return { conversationMotion: request.level };
    }
    if (classroom) {
      if (["ackPetRoute", "petRouteStatus"].includes(request.operation)) {
        classroomRequests.push(JSON.parse(JSON.stringify(request)));
        if (request.operation === "ackPetRoute" && classroom.ackPetRoute) await classroom.ackPetRoute(request);
        return { ...snapshot };
      }
      if (request.operation === "interpretWalk") return { ...snapshot, walkIntent: await classroom.interpret(request.text) };
      if (request.operation === "locateVision") {
        if (request.inspection?.pulseDirections) {
          classroomRequests.push(JSON.parse(JSON.stringify(request)));
          return { ...snapshot, visionPose: await classroom.pulseDirections(request) };
        }
        if (request.inspection?.directionsOnly) {
          classroomRequests.push(JSON.parse(JSON.stringify(request)));
          const visionPose = { directions: await classroom.directions(request), timingMs: classroom.timingMs };
          if (classroom.directionSteps !== undefined) visionPose.directionSteps = classroom.directionSteps;
          return { ...snapshot, visionPose };
        }
        if (request.walkContinue) {
          classroomRequests.push(JSON.parse(JSON.stringify(request)));
          return { ...snapshot, visionPose: { walkContinue: await classroom.walkContinue(request), timingMs: classroom.timingMs } };
        }
        if (request.walkPath) {
          classroomRequests.push(JSON.parse(JSON.stringify(request)));
          return { ...snapshot, visionPose: { walkPath: await classroom.walkPath(request) } };
        }
        if (request.inspection) {
          classroomRequests.push(JSON.parse(JSON.stringify(request)));
          return { ...snapshot, visionPose: { inspection: await classroom.inspect(request), timingMs: classroom.timingMs } };
        }
        if (!request.sceneTarget) return { ...snapshot, visionPose: { detected: false, confidence: 0 } };
        classroomRequests.push(JSON.parse(JSON.stringify(request)));
        return { ...snapshot, visionPose: { scene: await classroom.observe(request), timingMs: classroom.timingMs } };
      }
      if (["beginClassroom", "classroomStep", "classroomStop", "endClassroom"].includes(request.operation)) {
        classroomRequests.push(JSON.parse(JSON.stringify(request)));
        if (request.operation === "classroomStep") {
          await classroom.step?.(request);
          if (["wave", "handshake"].includes(request.action)) {
            snapshot.walkMode = false;
            snapshot.locomotionMode = null;
          }
        }
        return { ...snapshot, moving: false };
      }
    }
    if (["scan", "connect", "cancelConnection"].includes(request.operation)) connectionRequests.push(request);
    if (request.operation === "scan" && scanDevices) {
      await beforeScan();
      snapshot.devices = scanDevices.map(device => ({ ...device }));
    } else if (request.operation === "connect" && scanDevices) {
      await beforeConnect(request.id);
      const found = snapshot.devices.find(device => device.id === request.id);
      if (!found) throw new Error(`unknown device ${request.id}`);
      snapshot.connected = { ...found };
      if (snapshot.remoteAutoRoute) Object.assign(snapshot, {
        connectionId: request.attemptId, moving: false, walkMode: false, locomotionMode: null,
        gaitConfirmed: false, status: null,
      });
      Object.assign(snapshot, connectSnapshot);
    } else if (request.operation === "disconnect") {
      Object.assign(snapshot, { connected: null, walkMode: false, locomotionMode: null, teachRecording: false, teachActions: [], moving: false, status: null, wifiAutoReconnectName: null });
    } else if (request.operation === "listen") {
      monitorRequests.push(request.enabled);
      snapshot.listening = request.enabled;
    } else if (request.operation === "guide") {
      assert.equal(snapshot.guidedMotionVersion, 1, "older hosts reject the optional operation");
      guidanceRequests.push(JSON.parse(JSON.stringify(request)));
      await beforeGuide(request);
      snapshot.moving = !!request.direction;
    } else if (request.operation === "send") {
      const cmd = request.command;
      actions.push(cmd.action);
      commandRequests.push(JSON.parse(JSON.stringify(request)));
      if (Object.hasOwn(args, "menuTicket")) menuTickets.push(args.menuTicket);
      if (cmd.action === "walk" || cmd.action === "run") {
        await beforeMode(cmd.action);
        snapshot.walkMode = cmd.action === "walk";
        snapshot.locomotionMode = cmd.action;
        if (snapshot.gaitConfirmed !== undefined) snapshot.gaitConfirmed = false;
        if (request.voiceId !== undefined) {
          assert.equal(snapshot.remoteVoiceContinue, true, "spoken gait selection requires host support");
          snapshot.status = await readVoiceModeStatus(cmd.action);
          if (snapshot.status !== (cmd.action === "walk" ? 2 : 3)) {
            snapshot.walkMode = false;
            snapshot.locomotionMode = null;
            throw new Error("机器人未确认所选步态。");
          }
          if (snapshot.gaitConfirmed !== undefined) snapshot.gaitConfirmed = true;
        }
      }
      if (["dance", "wave", "handshake", "cheer", "standUp", "standToFall", "startTeach", "stopTeach", "saveTeach", "playTeach"].includes(cmd.action)) {
        snapshot.walkMode = false;
        snapshot.locomotionMode = null;
      }
      if (cmd.action === "startTeach") snapshot.teachRecording = true;
      if (cmd.action === "stopTeach") snapshot.teachRecording = false;
      if (cmd.action === "saveTeach") {
        snapshot.teachRecording = false;
        const nextId = storedTeachActions.reduce((max, item) => Math.max(max, item.id), 0) + 1;
        storedTeachActions.push({ id: nextId, name: cmd.name, duration: null, time: "2026-11-25 14:30" });
      }
      if (cmd.action === "teachList") {
        snapshot.teachActions = readTeachList([...storedTeachActions]);
      }
      if (cmd.action === "deleteTeach") {
        storedTeachActions = storedTeachActions.filter(item => item.id !== cmd.id);
        snapshot.teachActions = (snapshot.teachActions || []).filter(item => item.id !== cmd.id);
      }
      if (cmd.action === "battery") snapshot.battery = await readBattery();
      if (cmd.action === "status") {
        // The simulated robot acknowledges the selected gait unless a test pins a reply.
        const reply = typeof robotStatus === "function" ? robotStatus() : robotStatus;
        snapshot.status = reply ?? (legacy ? 1 : snapshot.locomotionMode === "run" ? 3 : 2);
        if (snapshot.gaitConfirmed !== undefined) snapshot.gaitConfirmed =
          (snapshot.locomotionMode === "walk" && reply === 2) ||
          (snapshot.locomotionMode === "run" && reply === 3);
      }
      if (cmd.action === "move") {
        if (!remote) assert.equal(Object.hasOwn(cmd, "vy"), false);
        movementRequests.push(JSON.parse(JSON.stringify(request)));
        assert.ok(Number.isInteger(cmd.vx) && Number.isInteger(cmd.vyaw));
        // Tauri's serialized IPC sends JavaScript -0 as an ordinary zero.
        const axes = [cmd.vx, cmd.vyaw];
        if (remote) axes.push(cmd.vy ?? 0);
        moves.push(JSON.parse(JSON.stringify(axes)));
        await beforeMove(moves.length);
        snapshot.moving = !!(cmd.vx || cmd.vyaw || cmd.vy);
      }
    }
    const result = { ...snapshot };
    if (request.operation !== "status") delete result.conversationMotion;
    // Older hosts could acknowledge the known walk transition with Ready(1).
    // An explicit failure marker always revokes that legacy fallback.
    if (snapshot.gaitConfirmed === undefined) result.gaitConfirmed =
        (snapshot.locomotionMode === "walk" && [1, 2].includes(snapshot.status)) ||
        (snapshot.locomotionMode === "run" && snapshot.status === 3);
    else result.gaitConfirmed = snapshot.gaitConfirmed &&
        ((snapshot.locomotionMode === "walk" && [1, 2].includes(snapshot.status)) ||
        (snapshot.locomotionMode === "run" && snapshot.status === 3));
    if (legacy) {
      delete result.locomotionMode;
    }
    return result;
  }
  if (microphone) {
    window.isSecureContext = true;
    const track = Object.assign(new EventTarget(), { stop() {} });
    media = { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [track] }) } };
  }
  const audioNode = () => ({ connect() {}, disconnect() {} });
  const context = vm.createContext({ exports: {}, document, window, navigator: { ...media, platform }, Date, Event, crypto, TextEncoder, Image: window.Image, setTimeout, clearTimeout,
    Option: class extends Control {
      constructor(label, value) { super(); this.textContent = label; this.value = value; }
    },
    AudioContext: class {
      state = "running";
      createMediaStreamSource = audioNode;
      createScriptProcessor = audioNode;
      createGain = () => ({ ...audioNode(), gain: { value: 1 } });
      async close() {}
    },
    require(name) {
      if (name === "@tauri-apps/api/event") return { listen };
      if (classroomModules[name]) { const m = {}; classroomModules[name].runInContext(context)(m); return m; }
      if (name === "./bumi-embodied") { const m = {}; embodiedScript.runInContext(context)(m); return m; }
      if (name === "./bumi-vision") {
        const module = {};
        visionScript.runInContext(context)(module);
        return module;
      }
      assert.equal(name, "@tauri-apps/api/core");
      return { invoke, Channel: class {} };
    },
  });
  vm.runInContext(script, context);
  await settle();
  const forward = document.querySelectorAll("[data-move]").find(control => control.dataset.move === "forward");
  if (!snapshot.walkMode && !snapshot.locomotionMode) assert.equal(forward.disabled, true);
  async function chooseMode(mode, expectReady = true) {
    const control = document.getElementById(mode + "-mode");
    assert.ok(control, mode + " mode button is present");
    assert.equal(control.hidden, false);
    assert.equal(control.disabled, false);
    control.click();
    await settle();
    // A gait command and the robot's telemetry acknowledgement are separate steps.
    document.querySelectorAll("[data-query]").find(control => control.dataset.query === "status").click();
    await settle();
    assert.equal(forward.disabled, !expectReady);
  }
  return {
    document, window, actions, moves, calls, forward, chooseMode, monitorRequests, listeners, emit,
    captures, captureStops, lateralUpdates, voiceStepUpdates, remoteVoiceStatusRequests,
    commandRequests, menuTickets, guidanceRequests, movementRequests, conversationMotionRequests, connectionRequests, classroomRequests, robotSnapshot: snapshot,
    microphoneRequests,
    finishTranscription(text) { microphoneEvents.onmessage({ type: "done", text }); },
    previewLabels, previewLabelHistory, capturedLabels, snapshotPaint, encodedFrameSizes, videoFramesRequested: () => videoFramesRequested,
    stick(type, dx = 0, dy = 0, pointerId = 2) {
      // The user grabs the thumb off-center. Available drag radius is 100 px.
      document.getElementById("motion-stick").fire(type, {
        clientX: 152 + dx, clientY: 180 + dy, pointerId, button: 0, isPrimary: true,
      });
    },
    press() { forward.fire("pointerdown", { button: 0, pointerId: 1 }); },
    release() { forward.fire("pointerup", { pointerId: 1 }); },
    async tick(ms) { t.mock.timers.tick(ms); await settle(); },
  };
}

test("a confirmed rise prepares ordinary walking once, without moving", async t => {
  let reads = 0;
  const ui = await renderer(t, {
    initial: { status: 0, connectionId: "live", remoteAutoRoute: true, gaitConfirmed: false },
    robotStatus: () => ++reads === 1 ? 1 : 2,
  });
  ui.window.confirm = () => true;
  ui.document.getElementById("stand-up").click();
  await settle();
  await ui.tick(1200);
  assert.deepEqual(ui.actions.slice(-4), ["standUp", "status", "walk", "status"]);
  assert.equal(ui.forward.disabled, false);
  assert.deepEqual(ui.moves, []);
  await ui.tick(1200);
  assert.equal(ui.actions.filter(x => x === "walk").length, 1);
});

test("stop cancels automatic mode selection during a rise", async t => {
  const ui = await renderer(t, {
    initial: { status: 0, connectionId: "live", remoteAutoRoute: true, gaitConfirmed: false },
    robotStatus: 1,
  });
  ui.window.confirm = () => true;
  ui.document.getElementById("stand-up").click();
  await settle();
  ui.document.getElementById("stop-move").click();
  await ui.tick(1200);
  assert.ok(ui.actions.includes("standUp"));
  assert.ok(!ui.actions.includes("walk"));
});

test("posture is always above the tabs, with one explicit stand-up action and read-only confirmation", async t => {
  let reply = 0;
  const ui = await renderer(t, { initial: { status: 0, connectionId: "live" }, robotStatus: () => reply });
  const get = id => ui.document.getElementById(id);
  const panel = get("posture-controls");
  assert.equal(panel.hidden, false);
  assert.equal(panel.dataset.phase, "down");
  assert.equal(get("posture-check").hidden, false);
  assert.equal(get("walk-mode").disabled, true);
  assert.equal(get("stow").disabled, true);
  for (const action of ["standUp", "standToFall"]) {
    const buttons = ui.document.querySelectorAll("[data-command]").filter(b => b.dataset.command === action);
    assert.equal(buttons.length, 1);
    assert.ok(panel.contains(buttons[0]));
    assert.ok(!get("manual-controls").contains(buttons[0]));
  }
  ui.window.confirm = () => false;
  get("stand-up").click();
  assert.ok(!ui.actions.includes("standUp"));
  ui.window.confirm = () => true;
  get("stand-up").click();
  await settle();
  assert.equal(get("stand-up").disabled, true);
  get("stand-up").click();
  await ui.tick(1200);
  assert.equal(panel.dataset.phase, "rising");
  reply = 1;
  await ui.tick(1200);
  assert.equal(panel.dataset.phase, "standing");
  assert.equal(get("walk-mode").disabled, false);
  assert.equal(get("stow").disabled, false);
  assert.deepEqual(ui.actions.slice(-3), ["standUp", "status", "status"]);
  ui.window.confirm = () => false;
  get("stow").click();
  assert.ok(!ui.actions.includes("standToFall"));
  ui.window.confirm = () => true;
  get("stow").click();
  await settle();
  reply = 0;
  await ui.tick(1200);
  assert.equal(panel.dataset.phase, "down");
  assert.deepEqual(ui.actions.slice(-2), ["standToFall", "status"]);
});

test("battery is refreshed for a restored link, console hide/show and every ten minutes without taking control", async t => {
  let level = 91;
  const ui = await renderer(t, { initial: { connectionId: "restored", transport: "ble", status: 1 },
    readBattery: () => level-- });
  const battery = ui.document.getElementById("battery");
  await ui.tick(250);
  assert.equal(battery.textContent, "91%");
  ui.window.fire("bumi:console-hidden");
  await ui.tick(250);
  assert.equal(battery.textContent, "90%");
  ui.window.fire("bumi:console-shown");
  ui.window.fire("bumi:console-shown");
  await ui.tick(250);
  assert.equal(battery.textContent, "89%");
  await ui.tick(600000);
  assert.equal(battery.textContent, "88%");
  assert.deepEqual(ui.actions, Array(4).fill("battery"));
  assert.equal(ui.commandRequests[0].connectionId, "restored");
  ui.window.fire("pagehide");
  await ui.tick(600000);
  assert.equal(level, 87);
});

test("opening a connected robot shows its name and replaces the discovery instructions", async t => {
  const connected = { id: "classroom", name: "NTXB-01", rssi: -50 };
  const ui = await renderer(t, { initial: { connected } });
  assert.match(ui.document.getElementById("device-help").textContent, /BLE 已连接：NTXB-01/);
  assert.equal(ui.document.getElementById("operation").textContent, "已读取机器人连接状态。");
});

test("the box prefills the same detected or saved Wi-Fi credentials as the robot", async t => {
  const ui = await renderer(t, { initial: {
    connected: null, wifiControlVersion: 1, wifiInfo: null,
    wifiCredentials: [
      { ssid: "Saved network", password: "saved-password", useEncryption: true },
      { ssid: "Current network", password: " current-password ", useEncryption: true },
    ],
  } });
  const box = ui.document.getElementById("box-link-ble");
  const boxSsid = ui.document.getElementById("box-link-ble-ssid");
  const robotSsid = ui.document.getElementById("wifi-ssid");
  assert.equal(boxSsid.value, "Saved network");
  assert.equal(robotSsid.value, boxSsid.value);
  const boxPassword = ui.document.getElementById("box-link-ble-password");
  assert.equal(boxPassword.value, "saved-password");

  ui.robotSnapshot.wifiInfo = { available: true, connected: true, ssid: "Current network" };
  box.open = true;
  box.fire("toggle");
  await settle();
  assert.ok(ui.calls.includes("wifiInfo"));
  assert.equal(boxSsid.value, "Current network");
  assert.equal(robotSsid.value, boxSsid.value);
  assert.equal(boxPassword.value, " current-password ");

  ui.robotSnapshot.wifiInfo = { available: true, connected: true, ssid: "New network" };
  ui.window.fire("focus");
  await settle();
  assert.equal(boxSsid.value, "New network");
  assert.equal(boxPassword.value, "");
});

test("Wi-Fi discovery and auto-connect events update presence and initialize each link once", async t => {
  const ui = await renderer(t, { initial: {
    connected: null, devices: [], wifiControlVersion: 1, wifiAutoDiscoveryVersion: 1,
    wifiDevices: [], remoteAutoRoute: false,
  } });
  const device = { name: "NTX-Auto", host: "192.168.1.50", perceptionIp: "192.168.1.50" };
  ui.emit("bumi:wifi-discovery", { listening: true, devices: [device] });
  await settle();
  assert.equal(ui.document.getElementById("connection-state").textContent, "Wi-Fi 在线（1）· 未连接");
  assert.match(ui.document.getElementById("wifi-discovery-status").textContent, /在线：NTX-Auto/);

  const connected = {
    ...ui.robotSnapshot,
    connected: { id: "wifi:192.168.1.50", name: device.name, rssi: null },
    connectionId: "wifi-auto-link", transport: "wifi", wifiIp: device.perceptionIp,
    wifiAutoReconnectName: device.name, wifiAutoDiscoveryVersion: 1,
  };
  Object.assign(ui.robotSnapshot, connected);
  const event = { active: false, connected: true, name: device.name, snapshot: connected };
  ui.emit("bumi:wifi-auto-connect", event);
  await settle();
  await settle();
  assert.equal(ui.document.getElementById("connection-state").textContent, "Wi-Fi（192.168.1.50） 已连接");
  assert.match(ui.document.getElementById("operation").textContent, /已自动重连 NTX-Auto/);
  const initializedCalls = ui.calls.length;
  ui.emit("bumi:wifi-auto-connect", event);
  await settle();
  assert.equal(ui.calls.length, initializedCalls);

  ui.emit("bumi:wifi-discovery", { listening: true, devices: [] });
  await settle();
  assert.equal(ui.document.getElementById("connection-state").textContent, "Wi-Fi（192.168.1.50） 已连接");
});

test("pagehide preserves the saved Wi-Fi target while explicit disable sends disconnect", async t => {
  const ui = await renderer(t, { initial: {
    connected: null, devices: [], wifiControlVersion: 1, wifiAutoDiscoveryVersion: 1,
    wifiAutoReconnectName: "NTX-Auto", remoteAutoRoute: false,
  } });
  ui.window.fire("pagehide");
  await settle();
  assert.equal(ui.calls.filter(call => call === "disconnect").length, 0);

  ui.document.getElementById("wifi-cancel").click();
  await settle();
  assert.equal(ui.calls.filter(call => call === "disconnect").length, 1);
  assert.match(ui.document.getElementById("wifi-status").textContent, /已禁用 Wi-Fi 自动重连/);
});

test("the native monitor starts after all window event subscriptions are ready", async t => {
  let finishRegistration;
  const registering = new Promise(resolve => { finishRegistration = resolve; });
  const ui = await renderer(t, {
    beforeListen: event => event === "bumi:listener" ? registering : undefined,
  });
  ui.document.getElementById("listen-toggle").click();
  await settle();
  assert.deepEqual(ui.monitorRequests, []);
  finishRegistration();
  await settle();
  assert.deepEqual(ui.monitorRequests, [true]);
  assert.deepEqual([...ui.listeners].map(({ event }) => event).sort(), [
    "bumi:listener", "bumi:message", "bumi:teacher-control", "bumi:wifi-auto-connect", "bumi:wifi-discovery",
  ]);
  for (const { target } of ui.listeners) assert.equal(target, "bumi-control");
});

for (const [status, label] of [[0, "未启动（0）"], [2, "行走（2）"], [87, "状态码（87）"]]) {
  test(`the last queried BLE status preserves code ${status} when a gait is requested`, async t => {
    const ui = await renderer(t, { initial: { status }, robotStatus: status });
    // A walk write alone keeps the previous telemetry; no automatic status query.
    ui.document.getElementById("walk-mode").click();
    await settle();
    assert.equal(ui.document.getElementById("robot-status").textContent, label);
    assert.equal(ui.forward.disabled, status !== 2);
  });
}

test("an event registration failure is visible and a retry registers each listener once", async t => {
  let rejectRegistration = true;
  const ui = await renderer(t, { beforeListen(event) {
    if (rejectRegistration && event === "bumi:listener") throw new Error("event permission denied");
  } });
  const toggle = ui.document.getElementById("listen-toggle");
  toggle.click();
  await settle();
  assert.deepEqual(ui.monitorRequests, []);
  assert.match(ui.document.getElementById("error").textContent, /event permission denied/);
  assert.equal(toggle.disabled, false);

  rejectRegistration = false;
  toggle.click();
  await settle();
  assert.deepEqual(ui.monitorRequests, [true]);
  assert.equal(ui.listeners.size, 5);
  assert.equal(ui.document.getElementById("error").textContent, "");
});

function simulatorRenderer(t, {
  openParacraft,
  remote = true, beforeCapture = () => {}, useExistingTimers = false,
  screenshot = () => { throw new Error("Screen recording is unavailable in this fixture"); },
  readTwin = () => ({ connected: false, deviceName: null, battery: null, status: null }),
  localStorage,
} = {}) {
  if (!useExistingTimers) t.mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: Date.now() });
  const ids = new Map();
  for (const [tag, id] of read("bumi-classroom.html").matchAll(/<[a-z][\w-]*\b[^>]*\bid="([^"]+)"[^>]*>/g)) {
    const control = new Control();
    control.hidden = /\shidden\b/.test(tag);
    ids.set(id, control);
  }
  const document = Object.assign(new Control(), {
    documentElement: { dataset: { remoteSupported: String(remote) } },
    hasFocus: () => true,
    getElementById: id => ids.get(id),
    createElement: () => new Control(),
  });
  const window = Object.assign(new Control(), { setTimeout, clearTimeout, setInterval, clearInterval, localStorage });
  const captures = [];
  const captureStops = [];
  const simulatorMenus = [];
  let closeRequests = 0;
  async function invoke(name, args) {
    if (name === "bumi_open_paracraft") return openParacraft(args);
    if (name === "bumi_simulator_twin") {
      assert.equal(args, undefined);
      return readTwin();
    }
    if (name === "bumi_simulator_screenshot") return screenshot();
    if (name === "bumi_simulator_close") {
      closeRequests++;
      window.fire("pagehide");
      return;
    }
    if (name === "bumi_simulator_menu") {
      simulatorMenus.push(args.selection);
      return args.selection === "dance";
    }
    assert.equal(name, "bumi_remote_input", "the simulator cannot send robot commands");
    assert.equal(remote, true, "native remote capture requires platform support");
    if (args.enabled) {
      assert.equal(args.simulation, true);
      captures.push(args);
      await beforeCapture(args);
      return "Xiaomi RC003";
    }
    captureStops.push(args.captureId);
  }
  const context = vm.createContext({ exports: {}, document, window, Date, setTimeout, clearTimeout,
    Option: class {
      constructor(text, value) { this.textContent = text; this.value = value; }
    },
    require(name) {
      if (name === "./bumi-classroom-blocks") {
        return { bindClassroomBlocks: () => ({ render() {}, cancel() {}, connection() {} }) };
      }
      if (name === "./bumi-start-camera") {
        return { captureStartPose() { throw new Error("No camera in the native input fixture"); } };
      }
      if (name === "./bumi-workspace") {
        const exports = {};
        classroomModules[name].runInContext(context)(exports);
        return exports;
      }
      assert.equal(name, "@tauri-apps/api/core");
      return { invoke, Channel: class {} };
    },
  });
  vm.runInContext(compileRenderer("bumi-simulator"), context);
  return {
    document, window, captures, captureStops, simulatorMenus,
    get closeRequests() { return closeRequests; },
    async tick(ms) { t.mock.timers.tick(ms); await settle(); },
  };
}

for (const [surface, render] of [["settings", renderer], ["classroom", simulatorRenderer]]) {
  test("Bumi " + surface + " opens the fixed Paracraft tool once per click and supports retry", async t => {
    const calls = [];
    const ui = await render(t, { remote: false, initial: { connected: null }, openParacraft(args) {
      calls.push(args);
      if (calls.length === 1) return Promise.reject("AIChat 工具尚未就绪");
    } });
    const entry = ui.document.getElementById("open-paracraft");
    const error = ui.document.getElementById("paracraft-error");
    entry.click();
    entry.click();
    await settle();
    assert.deepEqual(calls, [undefined]);
    assert.equal(error.hidden, false);
    assert.match(error.textContent, /AIChat/);
    entry.click();
    await settle();
    assert.deepEqual(calls, [undefined, undefined]);
    assert.equal(error.hidden, true);
    assert.equal(entry.disabled, false);
    if (surface === "classroom") assert.equal(ui.closeRequests, 0);
  });
}

test("classroom layout storage is limited to the active sandbox with bounded messages", t => {
  const key = "keepwork.bumi-classroom.layout.v1";
  let saved = '{"studentCount":6}';
  let available = true;
  const ui = simulatorRenderer(t, { remote: false, localStorage: {
    getItem(name) {
      assert.equal(name, key);
      return saved;
    },
    setItem(name, layout) {
      assert.equal(name, key);
      if (!available) throw new Error("storage unavailable");
      saved = layout;
    },
  } });
  const posted = [];
  const frame = ui.document.getElementById("simulator-stage").children[0];
  frame.contentWindow = { postMessage: message => posted.push({ ...message }) };
  const message = (bumiSimulator, layout, source = frame.contentWindow, origin = "null") => {
    ui.window.fire("message", { source, origin, data: { bumiSimulator, layout } });
  };
  const next = '{"studentCount":3}';
  message("layout-request", null, {});
  message("layout-request", null, frame.contentWindow, "https://keepwork.com");
  message("layout-save", next);
  assert.deepEqual(posted, []);
  assert.equal(saved, '{"studentCount":6}');
  message("layout-request");
  assert.deepEqual(posted.splice(0), [{ bumiSimulator: "layout-load", layout: saved }]);

  message("ready");
  message("layout-request");
  message("layout-save", next, {});
  assert.deepEqual(posted, []);
  message("layout-save", "x".repeat(8_193));
  assert.deepEqual(posted.pop(), { bumiSimulator: "layout-save-result", saved: false });
  assert.equal(saved, '{"studentCount":6}');
  message("layout-save", next);
  assert.deepEqual(posted.pop(), { bumiSimulator: "layout-save-result", saved: true });
  assert.equal(saved, next);
  available = false;
  message("layout-save", '{"studentCount":0}');
  assert.deepEqual(posted.pop(), { bumiSimulator: "layout-save-result", saved: false });
  assert.equal(saved, next);
});

test("scene changes keep the RC003 listener, reject stale frames and stop TV captures in the sandbox", async t => {
  let shots = 0;
  const ui = simulatorRenderer(t, { screenshot: () => { shots++; return new ArrayBuffer(1); } });
  const get = id => ui.document.getElementById(id);
  const [frame] = get("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(message) };
  const reply = (data, source = frame.contentWindow) => ui.window.fire("message", { origin: "null", source, data });
  reply({ bumiSimulator: "ready" });
  await settle();
  const select = get("scene-select");
  const switchScene = scene => {
    select.value = scene;
    select.fire("change");
    const change = posted.at(-1);
    assert.equal(change.bumiSimulator, "scene-change");
    assert.equal(change.scene, scene);
    const ack = { bumiSimulator: "scene-state", requestId: change.requestId, scene, ok: true };
    reply(ack, {});
    reply({ ...ack, requestId: change.requestId - 1 });
    assert.equal(select.disabled, true);
    reply(ack);
    assert.equal(select.disabled, false);
  };
  switchScene("sandbox");
  const active = ui.captures[0];
  pushKeys(active, "up");
  pushKeys(active);
  reply({ bumiSimulator: "screenshot-request" });
  await settle();
  assert.equal(shots, 0);
  assert.ok(posted.some(message => message.bumiSimulator === "key" && message.pressed));
  get("scene-reset").click();
  const reset = posted.at(-1);
  assert.equal(reset.reset, true);
  reply({ ...reset, bumiSimulator: "scene-state", ok: true });
  switchScene("classroom");
  pushKeys(active, "up");
  pushKeys(active);
  await settle();
  assert.equal(shots, 1);
  assert.equal(ui.captures.length, 1);
  assert.deepEqual(ui.captureStops, []);
});

test("classroom twin reads are single-flight, pause while hidden and ignore replies after closing", async t => {
  const pending = [];
  const ui = simulatorRenderer(t, {
    remote: false,
    readTwin: () => new Promise(resolve => pending.push(resolve)),
  });
  const [frame] = ui.document.getElementById("simulator-stage").children;
  const states = [];
  frame.contentWindow = { postMessage(message) {
    if (message.bumiSimulator === "twin-state") states.push(message.state);
  } };
  const ready = { origin: "null", data: { bumiSimulator: "ready" } };
  ui.window.fire("message", { ...ready, source: {} });
  await settle();
  assert.equal(pending.length, 0);
  ui.window.fire("message", { ...ready, source: frame.contentWindow });
  await ui.tick(2_000);
  assert.equal(pending.length, 1);
  pending[0]({ connected: true, deviceName: "NTXB-A", battery: 80, status: 1 });
  await settle();
  assert.equal(states.at(-1).statusLabel, "准备");
  await ui.tick(1_000);
  assert.equal(pending.length, 2);
  ui.document.hidden = true;
  ui.document.fire("visibilitychange");
  await ui.tick(3_000);
  assert.equal(pending.length, 2);
  ui.document.hidden = false;
  ui.document.fire("visibilitychange");
  await ui.tick(1_000);
  assert.equal(pending.length, 2);
  // The pending read belongs to the previous visible generation. Even if
  // it resolves after the window returns, request a fresh snapshot.
  const countAtResume = states.length;
  pending[1]({ connected: true, deviceName: "NTXB-A", battery: 79, status: 26 });
  await settle();
  assert.equal(states.length, countAtResume);
  assert.equal(pending.length, 3);
  ui.window.fire("pagehide");
  const countAtClose = states.length;
  pending[2]({ connected: false });
  await ui.tick(3_000);
  assert.equal(states.length, countAtClose);
  assert.equal(pending.length, 3);
});

test("the classroom distinguishes a missing native twin command from a telemetry failure", async t => {
  let fail = "Command bumi_simulator_twin not found";
  const ui = simulatorRenderer(t, {
    remote: false,
    readTwin() { throw fail; },
  });
  const [frame] = ui.document.getElementById("simulator-stage").children;
  const states = [];
  frame.contentWindow = { postMessage(message) {
    if (message.bumiSimulator === "twin-state") states.push(message.state);
  } };
  ui.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();
  assert.equal(states.at(-1).available, false);
  assert.match(states.at(-1).error, /当前桌面版本未提供/);
  fail = "机器人状态通知暂不可用。";
  await ui.tick(3_000);
  assert.equal(states.at(-1).available, false);
  assert.equal(states.at(-1).error, fail);
});

test("paired RC003 turn keys cannot rotate the classroom separately from delivered BLE frames", async t => {
  const ui = simulatorRenderer(t);
  const [frame] = ui.document.getElementById("simulator-stage").children;
  const states = [];
  frame.contentWindow = { postMessage(message) {
    if (message.bumiSimulator === "remote-state") states.push(message.motion);
  } };
  ui.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();
  const remote = ui.captures[0].events;
  for (const [key, motion] of [["left", "turnLeft"], ["right", "turnRight"]]) {
    remote.onmessage({ keys: [key], motion, menuIndex: null, parallelRobot: true,
      followsCommandPose: true, sampledAt: Date.now() });
    remote.onmessage({ keys: [], motion: null, menuIndex: null, followsCommandPose: true, sampledAt: Date.now() });
  }
  assert.deepEqual(states, [null], "only the twin command pose can apply a physical turn");
  remote.onmessage({ keys: ["left"], motion: "turnLeft", menuIndex: null, sampledAt: Date.now() });
  assert.equal(states.at(-1), "turnLeft", "the standalone classroom can still turn left");
});

test("the virtual classroom routes RC003 edges to its own sandbox and releases on close", async t => {
  const ui = simulatorRenderer(t);
  const get = id => ui.document.getElementById(id);
  const contextMenu = new Event("contextmenu", { cancelable: true });
  ui.document.dispatchEvent(contextMenu);
  assert.equal(contextMenu.defaultPrevented, true, "the classroom suppresses the browser menu");
  await settle();
  assert.equal(ui.captures.length, 0);
  const stage = get("simulator-stage");
  const frame = stage.children[0];
  assert.equal(frame.sandbox, "allow-scripts");
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(JSON.parse(JSON.stringify(message))) };
  let focusCount = 0;
  frame.focus = () => focusCount++;
  const ready = { origin: "null", data: { bumiSimulator: "ready" } };
  ui.window.fire("message", { ...ready, source: {} });
  await settle();
  assert.equal(ui.captures.length, 0);
  assert.equal(focusCount, 0);
  ui.window.fire("message", { ...ready, source: frame.contentWindow });
  await settle();
  assert.equal(focusCount, 1, "the classroom takes keyboard focus as soon as it is ready");
  const [capture] = ui.captures;
  assert.equal(capture.simulation, true);
  assert.equal(capture.drive, undefined);
  const sample = keys => capture.events.onmessage({ keys, sampledAt: Date.now() });
  const directions = [
    ["up", "ArrowUp"], ["down", "ArrowDown"], ["left", "ArrowLeft"], ["right", "ArrowRight"],
  ];
  for (const [key] of directions) {
    sample([key]);
    sample([key]);
    sample([]);
  }
  sample(["ok"]);
  sample(["ok"]);
  sample([]);
  sample(["menu"]);
  sample(["menu"]);
  assert.deepEqual(posted.filter(message => message.bumiSimulator !== "twin-state"), [
    { bumiSimulator: "remote", enabled: true },
    ...directions.flatMap(([, code]) => [
      { bumiSimulator: "key", code, pressed: true },
      { bumiSimulator: "key", code, pressed: false },
    ]),
    { bumiSimulator: "ok" },
    { bumiSimulator: "menu" },
  ]);
  const menu = (selection, revision, source = frame.contentWindow) => ui.window.fire("message", {
    origin: "null", source, data: { bumiSimulator: "pet-menu", selection, revision },
  });
  menu("dance", 1, {});
  menu("unexpected", 1);
  menu("dance", 1);
  menu("wave", 2);
  menu(null, 3);
  await settle();
  assert.deepEqual(ui.simulatorMenus, ["dance", "wave", null]);
  assert.deepEqual(posted.slice(-3), [
    { bumiSimulator: "pet-menu-result", revision: 1, presented: true },
    { bumiSimulator: "pet-menu-result", revision: 2, presented: false },
    { bumiSimulator: "pet-menu-result", revision: 3, presented: false },
  ]);
  await click(ui, "close-simulator");
  sample(["left"]);
  assert.deepEqual(posted.at(-1), { bumiSimulator: "remote", enabled: false });
  assert.deepEqual(ui.captureStops, [capture.captureId]);
  assert.equal(ui.closeRequests, 1);
});

test("start calibration suspends classroom RC003 input until the active sandbox exits calibration", async t => {
  const screenshots = [];
  const ui = simulatorRenderer(t, { screenshot: () => new Promise(resolve => screenshots.push(resolve)) });
  const [frame] = ui.document.getElementById("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push({ ...message }) };
  const message = (data, source = frame.contentWindow, origin = "null") =>
    ui.window.fire("message", { origin, source, data });
  const mode = active => ({ bumiSimulator: "calibration-active", active });
  message({ bumiSimulator: "ready" });
  await settle();
  const [capture] = ui.captures;
  assert.equal(capture.simulation, true);
  message(mode(true), {});
  message(mode(true), frame.contentWindow, "https://keepwork.com");
  assert.deepEqual(ui.captureStops, []);
  message({ bumiSimulator: "screenshot-request" });
  await settle();
  assert.equal(screenshots.length, 1);
  message(mode(true));
  await settle();
  assert.deepEqual(ui.captureStops, [capture.captureId]);
  posted.length = 0;
  message({ bumiSimulator: "screenshot-request" });
  pushKeys(capture, "up");
  message({ bumiSimulator: "focus" });
  ui.window.fire("focus");
  await ui.tick(2_000);
  assert.equal(ui.captures.length, 1);
  assert.ok(posted.every(msg => !["key", "remote-state"].includes(msg.bumiSimulator)));
  message(mode(false), {});
  await ui.tick(2_000);
  assert.equal(ui.captures.length, 1);
  message(mode(false));
  await ui.tick(1_000);
  assert.equal(ui.captures.length, 2);
  assert.notEqual(ui.captures[1].captureId, capture.captureId);
  screenshots[0](Uint8Array.of(1).buffer);
  await settle();
  assert.equal(screenshots.length, 1, "calibration must not queue a screenshot of a camera preview");
  assert.ok(!posted.some(msg => msg.bumiSimulator === "screenshot"), "discard pre-calibration requests even after calibration has closed");
});

test("classroom screenshots follow distinct remote presses and stay with the active sandbox", async t => {
  const pending = [];
  const ui = simulatorRenderer(t, {
    screenshot: () => new Promise((resolve, reject) => pending.push({ resolve, reject })),
  });
  const get = id => ui.document.getElementById(id);
  const frame = get("simulator-stage").children[0];
  const photos = [];
  frame.contentWindow = { postMessage(message, origin, transfer) {
    if (message.bumiSimulator !== "screenshot") return;
    assert.equal(origin, "*");
    assert.deepEqual(Array.from(transfer), [message.jpeg]);
    photos.push([...new Uint8Array(message.jpeg)]);
  } };
  const message = (bumiSimulator, source = frame.contentWindow, origin = "null") => {
    ui.window.fire("message", { origin, source, data: { bumiSimulator } });
  };
  message("screenshot-request");
  message("ready");
  message("screenshot-request", {});
  message("screenshot-request", frame.contentWindow, "https://keepwork.com");
  await settle();
  assert.equal(pending.length, 0);

  const [capture] = ui.captures;
  const sample = (...keys) => capture.events.onmessage({ keys, sampledAt: Date.now() });
  for (const key of ["up", "down", "left", "right", "ok", "menu"]) {
    sample(key);
    sample(key);
    sample();
  }
  message("screenshot-request");
  await settle();
  assert.equal(pending.length, 1);
  pending[0].resolve([1]); // Tauri postMessage fallback returns a byte array.
  await settle();
  assert.deepEqual(photos, [[1]]);
  pending[1].reject("屏幕录制权限未开启");
  await settle();
  assert.equal(get("simulator-tv-status").hidden, false);
  assert.match(get("simulator-tv-status").textContent, /屏幕录制权限未开启/);
  assert.deepEqual(photos, [[1]]);
  for (let i = 2; i < 6; i++) {
    assert.equal(pending.length, i + 1);
    pending[i].resolve(Uint8Array.of(i + 1).buffer);
    await settle();
  }
  assert.equal(get("simulator-tv-status").hidden, true);
  assert.equal(pending.length, 7);
  await click(ui, "close-simulator");
  pending[6].resolve(Uint8Array.of(7).buffer);
  await settle();
  assert.deepEqual(photos, [[1], [3], [4], [5], [6]]);
  assert.equal(pending.length, 7);
});

test("switching between Bumi and the independent classroom returns RC003 to the focused window", async t => {
  let finishRealRelease;
  let realFocused = true;
  const robot = await renderer(t, {
    remote: true, initial: { remoteAutoRoute: true, locomotionMode: "walk", gaitConfirmed: true, status: 2 },
    beforeCaptureStop() { return new Promise(resolve => { finishRealRelease = resolve; }); },
  });
  robot.document.hasFocus = () => realFocused;
  const [real] = robot.captures;
  realFocused = false;
  robot.window.fire("blur");
  await settle();
  assert.deepEqual(robot.captureStops, [real.captureId]);

  const classroom = simulatorRenderer(t, { useExistingTimers: true, beforeCapture() {
    if (finishRealRelease) throw new Error("方向键监听尚未结束，请稍后重试。");
  } });
  const [frame] = classroom.document.getElementById("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(JSON.parse(JSON.stringify(message))) };
  classroom.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  pushKeys(real, "up");
  await settle();
  assert.deepEqual(robot.moves, []);
  assert.deepEqual(posted.filter(message => message.bumiSimulator !== "twin-state"), []);
  finishRealRelease();
  finishRealRelease = undefined;
  await classroom.tick(1_000);
  const simulated = classroom.captures[1];
  assert.equal(simulated.simulation, true);
  pushKeys(simulated, "left");
  assert.deepEqual(posted.at(-1), { bumiSimulator: "key", code: "ArrowLeft", pressed: true });
  assert.equal(robot.document.getElementById("connection-state").textContent, "BLE 已连接");

  await click(classroom, "close-simulator");
  pushKeys(simulated, "right");
  assert.deepEqual(posted.at(-1), { bumiSimulator: "remote", enabled: false });
  realFocused = true;
  robot.window.fire("focus");
  await settle();
  const resumed = robot.captures[1];
  assert.equal(resumed.connectionId, real.connectionId);
  assert.equal(resumed.simulation, undefined);
  pushKeys(resumed);
  pushKeys(resumed, "up");
  await settle();
  pushKeys(resumed);
  await settle();
  assert.deepEqual(robot.moves, [[80, 0, 0], [0, 0, 0]]);
});

test("one RC003 controls the foreground classroom and the connected Bumi in the background", async t => {
  const robot = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: {
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
      locomotionMode: "walk", gaitConfirmed: true, status: 2,
    },
  });
  const [real] = robot.captures;
  assert.equal(real.background, true);
  assert.equal(real.nativeMotion, undefined, "an older host still gets renderer-driven movement");
  robot.document.hasFocus = () => false;
  robot.document.hidden = true;
  robot.window.fire("blur");
  robot.document.fire("visibilitychange");
  robot.window.fire("bumi:console-hidden");

  const classroom = simulatorRenderer(t, { useExistingTimers: true });
  const [frame] = classroom.document.getElementById("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(JSON.parse(JSON.stringify(message))) };
  classroom.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();

  function sampleRemote(key, motion = null, menuIndex = null) {
    const keys = key ? [key] : [];
    const sampledAt = Date.now();
    real.events.onmessage({ keys, sampledAt, motion, menuIndex });
    classroom.captures.at(-1).events.onmessage({ keys, sampledAt, motion, menuIndex, parallelRobot: true });
  }
  const states = () => posted.filter(message => message.bumiSimulator === "remote-state");
  const [simulated] = classroom.captures;
  assert.equal(simulated.simulation, true);
  sampleRemote();
  sampleRemote("up", "forward");
  await settle();
  assert.deepEqual(states().at(-1), { bumiSimulator: "remote-state", motion: "forward", menuIndex: null });
  assert.deepEqual(robot.moves, [[80, 0, 0]]);
  sampleRemote();
  await settle();
  assert.deepEqual(states().at(-1), { bumiSimulator: "remote-state", motion: null, menuIndex: null });
  assert.deepEqual(robot.moves.at(-1), [0, 0, 0]);

  classroom.document.hasFocus = () => false;
  classroom.document.hidden = true;
  classroom.document.fire("visibilitychange");
  await settle();
  assert.deepEqual(posted.at(-1), { bumiSimulator: "remote", enabled: false });
  assert.deepEqual(classroom.captureStops, [simulated.captureId]);
  sampleRemote("down", "backward");
  await settle();
  assert.deepEqual(robot.moves.at(-1), [-80, 0, 0]);
  assert.equal(states().length, 3);
  sampleRemote();
  await settle();

  classroom.document.hasFocus = () => true;
  classroom.document.hidden = false;
  classroom.window.fire("focus");
  await settle();
  assert.equal(classroom.captures.length, 2);
  sampleRemote("menu", null, 0);
  sampleRemote(undefined, null, 0);
  await settle();
  sampleRemote("down", null, 1);
  sampleRemote(undefined, null, 1);
  sampleRemote("menu");
  sampleRemote();
  await settle();
  assert.deepEqual(states().slice(-3).map(({ motion, menuIndex, action }) => [motion, menuIndex, action]),
    [[null, 0, "stop"], [null, 1, undefined], [null, null, "stop"]]);
  sampleRemote("up", "forward");
  await settle();
  assert.deepEqual(states().at(-1), { bumiSimulator: "remote-state", motion: "forward", menuIndex: null });
  assert.deepEqual(robot.moves.at(-1), [80, 0, 0]);
  await click(classroom, "close-simulator");
  assert.deepEqual(posted.at(-1), { bumiSimulator: "remote", enabled: false });
  assert.deepEqual(robot.moves.at(-1), [80, 0, 0], "closing the classroom does not stop the held physical direction");
  sampleRemote();
  await settle();
  assert.deepEqual(robot.moves, [
    [80, 0, 0], [0, 0, 0], [-80, 0, 0], [0, 0, 0],
    [0, 0, 0], [0, 0, 0], [80, 0, 0], [0, 0, 0],
  ]);
  assert.equal(states().length, 7);
  assert.deepEqual(robot.captureStops, []);
  assert.equal(robot.captures.length, 1);
  assert.equal(robot.document.getElementById("connection-state").textContent, "BLE 已连接");
  assert.ok(robot.movementRequests.filter(({ command }) => command.vx !== 0)
    .every(request => request.remoteCaptureId === real.captureId));
});

test("switching horizontal mode updates the same native RC003 capture", async t => {
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: {
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
      remoteNativeMotionVersion: 1, remoteLateralModeVersion: 1,
      locomotionMode: "walk", gaitConfirmed: true, status: 2,
    },
  });
  const [capture] = ui.captures;
  assert.equal(capture.lateral, false);
  pushClassroomKeys(capture);
  selectStickMode(ui, "lateral");
  await settle();
  assert.deepEqual(ui.lateralUpdates, [true]);
  assert.match(ui.document.getElementById("remote-help").textContent, /按住左、右键侧移/);
  for (const [key, motion] of [["left", "strafeLeft"], ["right", "strafeRight"]]) {
    pushClassroomKeys(capture, [key], motion);
    assert.equal(ui.document.getElementById("stick-horizontal").disabled, true);
    pushClassroomKeys(capture, [], null, null, true);
  }
  selectStickMode(ui, "yaw");
  await settle();
  assert.deepEqual(ui.lateralUpdates, [true, false]);
  capture.events.onmessage({ keys: ["menu"], motion: null, menuIndex: null, menuStopped: true, strafe: false, sampledAt: Date.now() });
  capture.events.onmessage({ keys: [], motion: null, menuIndex: null, strafe: true, sampledAt: Date.now() });
  assert.equal(ui.document.getElementById("stick-lateral").checked, true);
  assert.match(ui.document.getElementById("remote-help").textContent, /按住左、右键侧移/);
  assert.deepEqual(ui.lateralUpdates, [true, false], "native mode updates must not echo an IPC request");
  assert.deepEqual(ui.captures, [capture]);
  assert.deepEqual(ui.captureStops, []);
  assert.deepEqual(ui.moves, [], "the renderer does not duplicate native movement");
});

test("manual speed updates the owned RC003 capture only while stopped and keeps its last accepted setting", async t => {
  const updates = [];
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: {
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
      remoteNativeMotionVersion: 1, remoteManualSpeedVersion: 1,
      remoteManualSpeedAxes: [40, 64, 72, 80],
      locomotionMode: "walk", gaitConfirmed: true, status: 2,
    },
    setManualAxis(axis) {
      updates.push(axis);
      if (axis === 72) throw new Error("capture busy");
    },
  });
  const [capture] = ui.captures;
  const speed = ui.document.getElementById("manual-speed");
  assert.equal(capture.manualAxis, 80);
  pushClassroomKeys(capture);
  speed.value = "64";
  speed.fire("change");
  await settle();
  assert.equal(speed.value, "64");
  assert.deepEqual(updates, [64]);
  pushClassroomKeys(capture, ["up"], "forward");
  assert.equal(speed.disabled, true);
  speed.value = "72";
  speed.fire("change");
  assert.deepEqual(updates, [64]);
  pushClassroomKeys(capture, [], null, null, true);
  speed.value = "72";
  speed.fire("change");
  await settle();
  assert.deepEqual(updates, [64, 72]);
  assert.equal(speed.value, "64");
  assert.match(ui.document.getElementById("manual-speed-help").textContent, /capture busy/);
  assert.deepEqual(ui.captureStops, []);
  assert.deepEqual(ui.moves, []);
});

test("conversation motion reads the native level and applies each slider input without moving the robot", async t => {
  const ui = await renderer(t, { initial: {
    connectionId: "current", conversationMotion: 50, walkMode: true, locomotionMode: "walk", status: 2,
  } });
  const slider = ui.document.getElementById("conversation-motion");
  const label = ui.document.getElementById("conversation-motion-value");
  assert.equal(slider.disabled, false);
  assert.equal(slider.value, "50");
  assert.match(label.textContent, /50%.*轻转身/);
  assert.deepEqual(ui.conversationMotionRequests, []);
  for (const [level, expected] of [[70, /70%.*前后/], [100, /100%.*挥手/], [0, /关闭/], [50, /50%.*轻转身/]]) {
    slider.value = String(level);
    slider.fire("input");
    await settle();
    assert.match(label.textContent, expected);
    assert.equal(slider.value, String(level));
    assert.equal(ui.forward.disabled, false, "a settings receipt must preserve the confirmed gait");
  }
  assert.deepEqual(ui.conversationMotionRequests, [70, 100, 0, 50].map(level => ({ operation: "conversationMotion", level })));
  assert.deepEqual(ui.moves, []);
  assert.ok(!ui.actions.includes("wave"));
});

test("conversation motion is unavailable on older hosts without affecting manual control", async t => {
  const ui = await renderer(t, { legacy: true });
  const slider = ui.document.getElementById("conversation-motion");
  assert.ok(slider.disabled || slider.hidden || slider.parentElement.hidden);
  assert.ok(![...ui.listeners].some(({ event }) => event === "bumi:conversation-motion"));
  await ui.chooseMode("walk");
  ui.press();
  await settle();
  ui.release();
  await settle();
  assert.ok(ui.moves.some(([vx]) => vx > 0));
  assert.deepEqual(ui.conversationMotionRequests, []);
});

test("conversation motion restores a saved zero even before connecting a robot", async t => {
  const ui = await renderer(t, { initial: { connected: null, conversationMotion: 0 } });
  assert.equal(ui.document.getElementById("conversation-motion").value, "0");
  assert.match(ui.document.getElementById("conversation-motion-value").textContent, /关闭/);
  assert.deepEqual(ui.conversationMotionRequests, []);
});

test("conversation motion keeps zero after rapid slider changes and a later telemetry reply", async t => {
  const ui = await renderer(t, { initial: { connectionId: "current", conversationMotion: 50 } });
  const slider = ui.document.getElementById("conversation-motion");
  for (const level of [70, 100, 0]) {
    slider.value = String(level);
    slider.fire("input");
  }
  await settle();
  assert.equal(ui.conversationMotionRequests.at(-1).level, 0);
  await ui.chooseMode("walk");
  assert.equal(slider.value, "0");
  assert.match(ui.document.getElementById("conversation-motion-value").textContent, /关闭/);
  assert.equal(ui.forward.disabled, false);
});

test("conversation motion ignores stale links, shows manual takeover and clears the gait after a wave", async t => {
  const ui = await renderer(t, { hiddenAtStart: true, initial: {
    connectionId: "current", conversationMotion: 100, walkMode: true, locomotionMode: "walk", status: 2,
  } });
  const status = ui.document.getElementById("conversation-motion-status");
  const report = async (kind, connectionId = "current") => {
    ui.emit("bumi:conversation-motion", { connectionId, kind });
    await settle();
  };
  assert.deepEqual([...ui.listeners].filter(({ event }) => event === "bumi:conversation-motion")
    .map(({ target }) => target), ["bumi-control"]);
  assert.equal(ui.forward.disabled, false);
  await report("manual");
  assert.match(status.textContent, /手动/);
  await report("active", "previous");
  await report("wave", "previous");
  assert.match(status.textContent, /手动/);
  assert.equal(ui.forward.disabled, false);
  await report("active");
  assert.doesNotMatch(status.textContent, /手动/);
  await report("busy");
  assert.match(status.textContent, /蓝牙正忙/);
  await report("idle");
  assert.match(status.textContent, /上次对话.*蓝牙正忙/);
  await report("turn");
  assert.match(status.textContent, /已发送轻转身指令/);
  await report("step", "previous");
  await report("idle");
  assert.match(status.textContent, /上次对话.*轻转身/);
  await report("active");
  assert.doesNotMatch(status.textContent, /轻转身/);
  await report("step");
  assert.match(status.textContent, /小步指令/);
  await report("recovering");
  assert.match(status.textContent, /重新确认步态/);
  await report("no-gait");
  assert.match(status.textContent, /步态未确认/);
  await report("blocked");
  assert.match(status.textContent, /中止/);
  await report("write-failed");
  assert.match(status.textContent, /发送未确认/);
  assert.equal(ui.forward.disabled, false);
  await report("wave");
  assert.equal(ui.forward.disabled, true);
  assert.deepEqual(ui.moves, []);
  assert.ok(!ui.actions.includes("wave"), "a wave receipt must not trigger another wave");
});

for (const platform of ["Win32", "MacIntel"]) {
test(platform + " lesson wave and OK keep the same capture and unlock only on a fresh matching gait", async t => {
  const ui = await renderer(t, { platform, remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1, remoteNativeMotionVersion: 1,
    conversationMotion: 50, locomotionMode: "walk", gaitConfirmed: true, walkMode: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.ok(capture);
  pushClassroomKeys(capture);
  await settle();
  const event = async (kind, revision, connectionId = "test-link") => {
    ui.emit("bumi:teacher-control", { connectionId, revision, kind, note: "" });
    await settle();
  };
  assert.equal(ui.forward.disabled, false);
  Object.assign(ui.robotSnapshot, { gaitConfirmed: false, locomotionMode: null, walkMode: false });
  ui.emit("bumi:conversation-motion", { connectionId: "test-link", kind: "wave" });
  await event("stop", 9);
  await event("written", 9);
  assert.equal(ui.forward.disabled, true, "a zero write and cached status 2 cannot restore a gait");
  Object.assign(ui.robotSnapshot, { gaitConfirmed: true, locomotionMode: "walk", walkMode: true });
  await event("gait", 8);
  await event("gait", 9, "previous");
  assert.equal(ui.forward.disabled, true);
  await event("gait", 9);
  assert.equal(ui.forward.disabled, false);
  assert.equal(ui.document.getElementById("movement-title").textContent, "普通行走");
  await event("action", 10);
  assert.equal(ui.forward.disabled, true);
  Object.assign(ui.robotSnapshot, { status: 3, locomotionMode: "run", walkMode: false });
  await event("gait", 10);
  assert.equal(ui.forward.disabled, false);
  assert.equal(ui.document.getElementById("movement-title").textContent, "全身行走");
  assert.equal(ui.captures.length, 1);
  assert.deepEqual(ui.captureStops, []);
  assert.deepEqual(ui.moves, []);
  assert.ok(!ui.actions.some(action => ["wave", "walk", "run"].includes(action)));
});

async function waveConsole(t, hiddenAtStart) {
  const ui = await renderer(t, { platform, hiddenAtStart, remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1, remoteNativeMotionVersion: 1,
    conversationMotion: 0, walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  assert.equal(ui.captures.length, 1);
  const [capture] = ui.captures;
  assert.equal(capture.background, true);
  const sample = keys => capture.events.onmessage({
    keys, motion: null, menuIndex: null, nativeConfirm: true, sampledAt: Date.now(),
  });
  sample([]);
  const report = (kind, revision, ticket, connectionId = "test-link") =>
    ui.emit("bumi:teacher-control", { connectionId, revision, kind, ticket, note: "" });
  return { ui, report, sample };
}

for (const source of ["action library", "pet menu"]) {
  test(`${platform} wave from the ${source} sends exactly one gesture and restores automatic RC003 capture`, async t => {
    const menu = source === "pet menu";
    const { ui, report, sample } = await waveConsole(t, menu);
    const [original] = ui.captures;
    if (menu) {
      report("stop", 9);
      report("written", 9);
      sample(["ok"]);
      await settle();
      assert.deepEqual(ui.commandRequests, [], "the native confirmation must not also run the old OK action");
      report("menu-wave", 9, 21);
      report("menu-wave", 9, 21);
      sample([]);
    } else {
      const wave = ui.document.querySelectorAll("[data-command]").find(item => item.dataset.command === "wave");
      assert.equal(wave.disabled, false);
      wave.click();
    }
    await settle();
    assert.deepEqual(ui.actions, ["wave"], "the first confirmation must send without waiting for another press");
    await ui.tick(1_000);
    if (menu) {
      report("menu-wave", 9, 21);
      await settle();
      assert.equal(ui.document.hidden, true);
    }
    assert.deepEqual(ui.commandRequests, [{
      operation: "send", command: { action: "wave" },
      ...(menu ? { connectionId: "test-link" } : {}),
    }]);
    assert.deepEqual(ui.menuTickets, menu ? [21] : []);
    assert.deepEqual(ui.captureStops, [original.captureId]);
    assert.equal(ui.captures.length, 2);
    assert.notEqual(ui.captures[1].captureId, original.captureId);
    assert.equal(ui.captures[1].background, true);
    assert.equal(ui.forward.disabled, true, "a previous status 2 must not authorize movement after waving");
    report("stop", 10);
    report("written", 10);
    await settle();
    assert.equal(ui.forward.disabled, true, "a stop alone does not establish a gait");
    Object.assign(ui.robotSnapshot, { status: 2, locomotionMode: "walk", walkMode: true, gaitConfirmed: true });
    report("gait", 10);
    await settle();
    assert.equal(ui.forward.disabled, false, "a fresh gait after OK restores control without selecting a mode");
    assert.equal(ui.document.getElementById("movement-title").textContent, "普通行走");
    assert.deepEqual(ui.actions, ["wave"]);
    assert.deepEqual(ui.moves, []);
    assert.deepEqual(ui.guidanceRequests, []);
  });
}

for (const delayed of [false, true]) {
  test(platform + " first menu wave after walking ignores a stale native " + (delayed ? "motion sample" : "held key"), async t => {
    const { ui, report } = await waveConsole(t, true);
    const [old] = ui.captures;
    pushClassroomKeys(old, ["up"], "forward");
    report("stop", 10);
    report("written", 10);
    if (delayed) pushClassroomKeys(old, ["up"], "forward");
    report("menu-wave", 10, 31);
    await settle();
    assert.deepEqual(ui.actions, ["wave"], "a renderer cache cannot override the native stop and menu confirmation");
    assert.deepEqual(ui.captureStops, [old.captureId]);
    assert.equal(ui.captures.length, 2, "rearm immediately, without a one-second retry timer");
    pushClassroomKeys(old, [], null, null, true);
    Object.assign(ui.robotSnapshot, { status: 2, locomotionMode: "walk", walkMode: true, gaitConfirmed: true });
    report("gait", 10);
    await settle();
    assert.equal(ui.forward.disabled, false);
    const next = ui.captures[1];
    pushClassroomKeys(next);
    report("stop", 11);
    report("written", 11);
    report("menu-wave", 11, 32);
    await settle();
    assert.deepEqual(ui.actions, ["wave", "wave"]);
    assert.deepEqual(ui.menuTickets, [31, 32]);
    assert.deepEqual(ui.moves, []);
  });
}

test(platform + " menu wave ignores old stop revisions, previous connections and replayed tickets", async t => {
  const { ui, report } = await waveConsole(t, true);
  report("stop", 10);
  report("written", 10);
  report("menu-wave", 9, 22);
  report("menu-wave", 11, 23, "old-link");
  report("menu-wave", 10, undefined);
  report("menu-wave", 10, -1);
  await settle();
  assert.deepEqual(ui.commandRequests, []);
  assert.deepEqual(ui.captureStops, []);
  report("menu-wave", 10, 24);
  await settle();
  assert.deepEqual(ui.actions, ["wave"]);
  await ui.tick(1_000);
  report("menu-wave", 10, 24);
  report("menu-wave", 10, 22);
  await settle();
  assert.deepEqual(ui.commandRequests, [
    { operation: "send", command: { action: "wave" }, connectionId: "test-link" },
  ]);
  assert.deepEqual(ui.menuTickets, [24]);
  assert.equal(ui.captureStops.length, 1);
});
}

test("a v1 RC003 capture uses the supported low axis when the selected middle axis is unavailable", async t => {
  const updates = [];
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: {
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
      remoteNativeMotionVersion: 1, remoteManualSpeedVersion: 1,
      locomotionMode: "walk", gaitConfirmed: true, status: 2,
    },
    manualSpeedStorage: new Map([["keepwork.bumi.manual-speed.v1", "64"]]),
    setManualAxis: axis => updates.push(axis),
  });
  const [capture] = ui.captures;
  const speed = ui.document.getElementById("manual-speed");
  assert.equal(speed.value, "72");
  assert.equal(capture.manualAxis, 64);
  assert.match(ui.document.getElementById("manual-speed-help").textContent, /中速档使用低速/);
  pushClassroomKeys(capture);
  speed.value = "80";
  speed.fire("change");
  await settle();
  speed.value = "72";
  speed.fire("change");
  await settle();
  assert.deepEqual(updates, [80, 64]);
});

test("native movement survives a hidden Bumi console delaying its RC003 samples while the classroom responds", async t => {
  const robot = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: {
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1, remoteNativeMotionVersion: 1,
      locomotionMode: "walk", gaitConfirmed: true, status: 2,
    },
  });
  const [real] = robot.captures;
  robot.document.hasFocus = () => false;
  robot.document.hidden = true;
  robot.window.fire("blur");
  robot.document.fire("visibilitychange");
  robot.window.fire("bumi:console-hidden");

  const classroom = simulatorRenderer(t, { useExistingTimers: true });
  const [frame] = classroom.document.getElementById("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(JSON.parse(JSON.stringify(message))) };
  classroom.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();
  const [simulated] = classroom.captures;
  const states = () => posted.filter(message => message.bumiSimulator === "remote-state");
  const listenToggle = robot.document.getElementById("listen-toggle");
  const sampleClassroom = (keys, motion) =>
    simulated.events.onmessage({ keys, motion, menuIndex: null, sampledAt: Date.now(), parallelRobot: true });

  pushClassroomKeys(real);
  pushClassroomKeys(real, ["up"], "forward");
  sampleClassroom(["up"], "forward");
  await settle();
  assert.deepEqual(states().at(-1), { bumiSimulator: "remote-state", motion: "forward", menuIndex: null });
  assert.deepEqual(robot.moves, [], "a native move must never be sent again over renderer IPC");
  assert.equal(real.nativeMotion, true);
  assert.equal(listenToggle.disabled, true, "the control console displays native movement");
  real.events.onmessage({ keys: [], motion: null, menuIndex: null, nativeStopped: true, sampledAt: Date.now() - 750 });
  await settle();
  assert.deepEqual(robot.captureStops, []);
  assert.equal(listenToggle.disabled, true, "an old stop sample cannot clear the current movement");

  for (let i = 0; i < 6; i++) {
    await robot.tick(100);
    sampleClassroom(["up"], "forward");
  }
  assert.deepEqual(robot.captureStops, [], "the native session owns its watchdog while the console is delayed");
  assert.deepEqual(classroom.captureStops, []);
  sampleClassroom(["up", "menu"], null);
  real.events.onmessage({ keys: ["up", "menu"], motion: null, menuIndex: null,
    nativeStopped: true, menuStopped: true, sampledAt: Date.now() });
  await settle();
  assert.deepEqual(states().at(-1), { bumiSimulator: "remote-state", motion: null, menuIndex: null, action: "stop" });
  assert.equal(listenToggle.disabled, false, "a fresh native stop clears the console movement");
  assert.deepEqual(robot.moves, [], "a native stop acknowledgement must never enqueue a second zero");

  real.events.onmessage({ keys: [], sampledAt: Date.now(), error: "遥控器已断开或来源发生变化。" });
  await settle();
  assert.deepEqual(robot.captureStops, [real.captureId]);
  const restored = robot.captures.at(-1);
  assert.notEqual(restored.captureId, real.captureId);
  pushClassroomKeys(restored);
  pushClassroomKeys(restored, ["up"], "forward");
  await click(robot, "stop-move");
  assert.ok(robot.captureStops.includes(restored.captureId), "the explicit stop still revokes native movement");
  assert.ok(robot.moves.every(([vx, vyaw, vy]) => vx === 0 && vyaw === 0 && vy === 0));
});

test("a direction rejected after its own RC003 capture ends is handled as cancellation", async t => {
  let rejectDirection;
  const delayedDirection = new Promise((_, reject) => { rejectDirection = reject; });
  const robot = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: {
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
      locomotionMode: "walk", gaitConfirmed: true, status: 2,
    },
    beforeMove: count => count === 1 ? delayedDirection : undefined,
  });
  const [real] = robot.captures;
  pushClassroomKeys(real);
  pushClassroomKeys(real, ["up"], "forward");
  await settle();
  assert.deepEqual(robot.moves, [[80, 0, 0]]);
  real.events.onmessage({ keys: [], sampledAt: Date.now(), error: "方向键监听已停止。" });
  rejectDirection("遥控方向键已释放或遥控会话已结束。");
  await settle();
  assert.deepEqual(robot.captureStops, [real.captureId]);
  assert.deepEqual(robot.moves, [[80, 0, 0], [0, 0, 0]]);
  assert.equal(robot.document.getElementById("error").textContent, "");
  assert.match(robot.document.getElementById("operation").textContent, /停止指令已发送/);
});

test("closing the virtual classroom while RC003 is starting suppresses late input", async t => {
  let confirmCapture;
  const ui = simulatorRenderer(t, {
    beforeCapture() { return new Promise(resolve => { confirmCapture = resolve; }); },
  });
  const [frame] = ui.document.getElementById("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(JSON.parse(JSON.stringify(message))) };
  ui.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();
  const [capture] = ui.captures;

  ui.window.fire("pagehide");
  confirmCapture();
  await settle();
  pushKeys(capture, "right");
  await ui.tick(1_000);
  assert.equal(ui.captures.length, 1);
  assert.ok(ui.captureStops.length > 0 && ui.captureStops.every(id => id === capture.captureId));
  assert.ok(posted.filter(message => message.bumiSimulator !== "twin-state")
    .every(message => message.bumiSimulator === "remote" && message.enabled === false));
});

test("classroom keeps robot, toolbar connection and keyboard capture independent across retries", async t => {
  let snapshot = { connected: true, deviceName: "NTXB-A", battery: 77, status: 2, remotePhase: "connected" };
  let listening = false;
  const ui = simulatorRenderer(t, {
    readTwin: () => snapshot,
    beforeCapture() { if (!listening) throw new Error("未找到可用的唯一 RC003 蓝牙遥控器。"); },
  });
  const frame = ui.document.getElementById("simulator-stage").children[0];
  frame.contentWindow = { postMessage() {} };
  ui.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();
  const status = ui.document.getElementById("simulator-status");
  assert.match(status.textContent, /Bumi 已连接.*遥控器已连接.*恢复按键控制/);
  assert.doesNotMatch(status.textContent, /未找到|未连接|等待小米/);
  assert.match(status.title, /RC003/);
  snapshot = { ...snapshot, remotePhase: "reconnecting" };
  await ui.tick(500);
  assert.match(status.textContent, /Bumi 已连接.*重连中/);
  snapshot = { connected: true, deviceName: "NTXB-A" };
  await ui.tick(500);
  assert.match(status.textContent, /Bumi 已连接.*WASD/);
  snapshot = { connected: false, remotePhase: "future" };
  await ui.tick(500);
  assert.match(status.textContent, /虚拟模式.*WASD/);
  listening = true;
  await ui.tick(500);
  assert.match(status.textContent, /遥控器已就绪/);
  assert.doesNotMatch(status.title, /未找到/);
});

test("virtual classroom retries an unavailable RC003 and restores input after returning to the window", async t => {
  let deviceReady = false;
  let focused = true;
  const ui = simulatorRenderer(t, {
    beforeCapture() { if (!deviceReady) throw new Error("RC003 unavailable"); },
  });
  ui.document.hasFocus = () => focused;
  const [frame] = ui.document.getElementById("simulator-stage").children;
  const posted = [];
  frame.contentWindow = { postMessage: message => posted.push(JSON.parse(JSON.stringify(message))) };
  ui.window.fire("message", { origin: "null", source: frame.contentWindow, data: { bumiSimulator: "ready" } });
  await settle();
  assert.deepEqual(posted.filter(message => message.bumiSimulator !== "twin-state"), []);
  deviceReady = true;
  await ui.tick(1_000);
  const current = ui.captures[1];
  assert.equal(current.simulation, true);
  ui.window.dispatchEvent(new Event("blur"));
  await ui.tick(0);
  assert.deepEqual(ui.captureStops, [], "focusing the sandbox does not release the remote");
  focused = false;
  current.events.onmessage({ keys: [], sampledAt: Date.now(), error: "方向键监听已停止。" });
  await settle();
  assert.deepEqual(ui.captureStops, [current.captureId]);
  await ui.tick(1_000);
  assert.equal(ui.captures.length, 2, "the background classroom does not retry");
  focused = true;
  const focus = { origin: "null", data: { bumiSimulator: "focus" } };
  ui.window.fire("message", { ...focus, source: {} });
  await settle();
  assert.equal(ui.captures.length, 2, "a different frame cannot restart input");
  ui.window.fire("message", { ...focus, source: frame.contentWindow });
  await settle();
  pushKeys(ui.captures[2], "up");
  pushKeys(ui.captures[2]);
  assert.deepEqual(posted.filter(message => message.bumiSimulator !== "twin-state"), [
    { bumiSimulator: "remote", enabled: true }, { bumiSimulator: "remote", enabled: false },
    { bumiSimulator: "remote", enabled: true },
    { bumiSimulator: "key", code: "ArrowUp", pressed: true },
    { bumiSimulator: "key", code: "ArrowUp", pressed: false },
  ]);
  focused = false;
  ui.window.dispatchEvent(new Event("blur"));
  await ui.tick(0);
  assert.deepEqual(ui.captureStops, [current.captureId, ui.captures[2].captureId]);
});

test("a classroom load without a ready message times out and can retry", async t => {
  const ui = simulatorRenderer(t, { remote: false });
  const get = id => ui.document.getElementById(id);
  const stage = get("simulator-stage");
  const retry = get("retry-simulator");
  const status = get("simulator-status");
  const [first] = stage.children;
  first.contentWindow = {};
  await ui.tick(30_000);
  assert.equal(stage.children.length, 0);
  assert.match(status.textContent, /课堂加载超时/);
  assert.equal(retry.hidden, false);
  retry.click();
  const [second] = stage.children;
  second.contentWindow = { postMessage() {} };
  assert.notEqual(first, second);
  const data = { bumiSimulator: "ready" };
  ui.window.fire("message", { origin: "null", source: first.contentWindow, data });
  assert.match(status.textContent, /正在加载/);
  ui.window.fire("message", { origin: "null", source: second.contentWindow, data });
  assert.match(status.textContent, /可使用屏幕遥控器/);
  await ui.tick(30_000);
  assert.equal(stage.children[0], second);
  assert.equal(retry.hidden, true);
  ui.window.fire("message", { origin: "null", source: second.contentWindow, data: { bumiSimulator: "close" } });
  await settle();
  assert.equal(ui.closeRequests, 1);
  assert.deepEqual(ui.captures, []);
});

test("the monitor distinguishes a status query write from the robot's response", async t => {
  const ui = await renderer(t);
  ui.document.getElementById("listen-toggle").click();
  await settle();
  const status = ui.document.querySelectorAll("[data-query]").find(control => control.dataset.query === "status");
  status.click();
  await settle();
  assert.deepEqual(ui.actions, ["status"]);

  const log = ui.document.getElementById("message-log");
  const counts = ui.document.getElementById("listener-status");
  const textOf = element => [element.textContent || "", ...element.children.map(textOf)].join(" ");
  const timestamp = "2026-11-24T10:00:00.000Z";
  ui.emit("bumi:message", { direction: "tx", receivedAt: timestamp, hex: "55 AA 05 31 05",
    size: 5, opcode: 0x31, summary: "查询状态", text: null, truncated: false });
  assert.equal(log.children.length, 1);
  assert.match(textOf(log.children[0]), /发送/);
  assert.match(textOf(log.children[0]), /55 AA 05 31 05/);
  assert.match(counts.textContent, /发送 1 条.*接收 0 条/);
  ui.emit("bumi:message", { direction: "rx", receivedAt: timestamp, hex: "55 AA 06 51 02 06",
    size: 6, opcode: 0x51, summary: "运行状态码 2", text: null, truncated: false });
  assert.equal(log.children.length, 2);
  assert.match(textOf(log.children[1]), /接收/);
  assert.match(textOf(log.children[1]), /55 AA 06 51 02 06/);
  assert.match(counts.textContent, /发送 1 条.*接收 1 条/);
  ui.document.getElementById("clear-messages").click();
  assert.match(counts.textContent, /发送 0 条.*接收 0 条/);
});

test("BLE connection and a gait write cannot enable motion before the robot confirms its gait", async t => {
  const ui = await renderer(t, {
    initial: { sceneVisionVersion: 1, connectionId: "test-link", gaitConfirmed: false, status: 1 }, robotStatus: 1,
  });
  ui.document.getElementById("walk-mode").click();
  await settle();
  assert.equal(ui.forward.disabled, true);
  assert.equal(ui.document.getElementById("motion-stick").disabled, true);
  assert.equal(ui.document.getElementById("class-trial-step").disabled, true);
  assert.match(ui.document.getElementById("gait-help").textContent, /等待机器人确认/);
  ui.press();
  ui.stick("pointerdown");
  ui.stick("pointermove", 0, -80);
  ui.document.getElementById("class-trial-step").fire("click");
  ui.document.getElementById("voice-command").value = "向前走一步";
  ui.document.getElementById("voice-run").fire("click");
  await ui.tick(1000);
  assert.deepEqual(ui.moves, []);
  assert.equal(ui.actions.includes("move"), false);
  assert.match(ui.document.getElementById("voice-status").textContent, /确认行走步态/);
  assert.match(ui.document.getElementById("gait-help").textContent, /移动控制保持锁定/);
});

for (const [mode, nextStatus, ready] of [["walk", 2, true], ["run", 3, true], ["walk", 1, false]]) {
  test(`a ${mode} switch rechecks Ready once and gates movement after status ${nextStatus}`, async t => {
    const replies = [1, nextStatus];
    const ui = await renderer(t, {
      initial: { connectionId: "test-link", remoteAutoRoute: true, gaitConfirmed: false, status: 1 },
      robotStatus: () => replies.shift(),
    });
    ui.document.getElementById(mode + "-mode").click();
    await settle();
    assert.deepEqual(ui.actions, [mode, "status"]);
    assert.equal(ui.forward.disabled, true);
    await ui.tick(200);
    await ui.tick(1000);
    assert.deepEqual(ui.actions, [mode, "status", "status"]);
    assert.equal(ui.forward.disabled, !ready);
    assert.deepEqual(ui.moves, []);
  });
}

test("requesting or re-requesting walk mode never moves the robot on its own", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  await ui.tick(1000);
  await ui.chooseMode("walk");
  await ui.tick(1000);
  assert.equal(ui.actions.filter(action => action === "walk").length, 2);
  assert.deepEqual(ui.moves, []);
});

test("mode switches never initiate movement and other actions clear the selected gait", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  await ui.chooseMode("run");
  await ui.tick(1000);
  assert.deepEqual(ui.actions, ["walk", "status", "run", "status"]);
  const wave = ui.document.querySelectorAll("[data-command]").find(button => button.dataset.command === "wave");
  for (const mode of ["walk", "run"]) {
    await ui.chooseMode(mode);
    wave.click();
    await settle();
    assert.equal(ui.forward.disabled, true);
    ui.press();
    await ui.tick(1000);
    assert.equal(ui.moves.length, 0);
  }
  await ui.chooseMode("walk");
  assert.deepEqual(ui.actions, ["walk", "status", "run", "status", "walk", "status", "wave", "run", "status", "wave", "walk", "status"]);
});

test("a pending or failed switch to run blocks motion until a new mode is selected", async t => {
  let rejectWrite;
  const pendingRun = new Promise((resolve, reject) => { rejectWrite = reject; });
  const ui = await renderer(t, { beforeMode: mode => mode === "run" ? pendingRun : undefined });
  await ui.chooseMode("walk");
  ui.document.getElementById("run-mode").click();
  assert.equal(ui.forward.disabled, true);
  ui.press();
  ui.document.getElementById("walk-mode").click();
  await ui.tick(1000);
  assert.deepEqual(ui.actions, ["walk", "status", "run"]);
  rejectWrite(new Error("run mode write failed"));
  await settle();
  assert.match(ui.document.getElementById("error").textContent, /run mode write failed/);
  assert.equal(ui.forward.disabled, true);
  ui.press();
  await ui.tick(1000);
  assert.deepEqual(ui.actions, ["walk", "status", "run"]);
  await ui.chooseMode("walk");
  assert.deepEqual(ui.moves, []);
});

test("legacy snapshots keep walk controls available and hide run", async t => {
  const ui = await renderer(t, { legacy: true });
  assert.equal(ui.document.getElementById("run-mode").hidden, true);
  await ui.chooseMode("walk");
  ui.press();
  await settle();
  ui.release();
  await settle();
  assert.deepEqual(ui.moves, [[80, 0], [0, 0]]);
});

test("NTXB exposes full-body walking through the existing run IPC command", async t => {
  const ui = await renderer(t, { initial: { connected: { id: "bumi", name: "NTXB001", rssi: -42 } } });
  assert.match(ui.document.getElementById("run-mode").textContent, /全身行走/);
  await ui.chooseMode("run");
  assert.deepEqual(ui.actions, ["run", "status"]);
  assert.deepEqual(ui.moves, []);
});

for (const mode of [null, "future-mode"]) {
  test(`snapshot mode ${mode} keeps directions disabled despite a legacy walk flag`, async t => {
    const ui = await renderer(t, { initial: { walkMode: true, locomotionMode: mode } });
    ui.press();
    await ui.tick(1000);
    assert.deepEqual(ui.actions, []);
  });
}

for (const mode of ["walk", "run"]) {
  test(`holding a direction in ${mode} mode refreshes its low-speed vector until release`, async t => {
    const ui = await renderer(t);
    await ui.chooseMode(mode);
    ui.press();
    await settle();
    for (const id of ["walk-mode", "run-mode"]) {
      const control = ui.document.getElementById(id);
      assert.equal(control.disabled, true);
      control.click();
    }
    assert.deepEqual(ui.actions, [mode, "status", "move"]);
    await ui.tick(99);
    assert.deepEqual(ui.moves, [[80, 0]]);
    await ui.tick(1);
    await ui.tick(100);
    assert.deepEqual(ui.moves, [[80, 0], [80, 0], [80, 0]]);
    ui.release();
    await settle();
    await ui.tick(1000);
    assert.deepEqual(ui.moves, [[80, 0], [80, 0], [80, 0], [0, 0]]);
  });
}

test("four directions follow the official x/yaw axes: forward, backward, left turn, right turn", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  const expected = {
    forward: [80, 0], backward: [-80, 0],
    left: [0, 80], right: [0, -80],
  };
  for (const [direction, vector] of Object.entries(expected)) {
    const control = ui.document.querySelectorAll("[data-move]").find(button => button.dataset.move === direction);
    assert.equal(control.disabled, false, direction);
    control.fire("pointerdown", { button: 0, pointerId: 1 });
    await settle();
    control.fire("pointerup", { pointerId: 1 });
    await settle();
  }
  assert.deepEqual(ui.moves, [
    expected.forward, [0, 0], expected.backward, [0, 0],
    expected.left, [0, 0], expected.right, [0, 0],
  ]);
});

test("manual speed scales screen buttons and joystick even on an older host", async t => {
  const storage = new Map([["keepwork.bumi.manual-speed.v1", "40"]]);
  const ui = await renderer(t, { manualSpeedStorage: storage });
  await ui.chooseMode("walk");
  const speed = ui.document.getElementById("manual-speed");
  assert.match(ui.document.getElementById("manual-speed-help").textContent, /仅支持调整屏幕/);
  assert.equal(speed.value, "64");
  ui.press();
  await settle();
  assert.equal(speed.disabled, true);
  ui.release();
  await settle();
  speed.value = "72";
  speed.fire("change");
  ui.stick("pointerdown");
  ui.stick("pointermove", -100, 0);
  await settle();
  ui.stick("pointerup");
  await settle();
  assert.deepEqual(ui.moves, [[64, 0], [0, 0], [0, 114], [0, 0]]);
  assert.equal(storage.get("keepwork.bumi.manual-speed.v2"), "72");
});

test("portrait stick travel controls speed and maps the screen axes to forward and yaw", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  // Expected signed bytes follow the Bumi 3.2.2 portrait joystick path.
  for (const [dx, dy, vector] of [
    [-30, -40, [51, 38]], [0, 50, [-64, 0]], [0, -100, [127, 0]],
    [0, 100, [-127, 0]], [-100, 0, [0, 127]], [100, 0, [0, -127]],
    [120, -160, [102, -76]],
  ]) {
    const start = ui.moves.length;
    ui.stick("pointerdown");
    await ui.tick(200);
    assert.equal(ui.moves.length, start, "touching the thumb alone must not move the robot");
    ui.stick("pointermove", dx, dy);
    await settle();
    assert.deepEqual(ui.moves.slice(start), [vector]);
    ui.stick("pointerup", dx, dy);
    await settle();
    assert.deepEqual(ui.moves.slice(start), [vector, [0, 0]]);
  }
});

function selectStickMode(ui, mode) {
  const option = ui.document.getElementById(`stick-${mode}`);
  option.checked = true;
  option.fire("change");
}

test("lateral stick travel uses vy proportionally, preserves vx, and sends zero on release", async t => {
  const ui = await renderer(t, { remote: true });
  await ui.chooseMode("walk");
  const horizontal = ui.document.getElementById("stick-horizontal");
  assert.equal(horizontal.disabled, false);
  selectStickMode(ui, "lateral");
  assert.deepEqual(ui.moves, []);
  for (const [dx, dy, expected] of [
    [-30, -40, [51, 0, 38]], [30, 40, [-51, 0, -38]],
    [-100, 0, [0, 0, 127]], [120, -160, [102, 0, -76]],
  ]) {
    const start = ui.moves.length;
    ui.stick("pointerdown");
    assert.equal(horizontal.disabled, true);
    selectStickMode(ui, "yaw");
    assert.equal(ui.document.getElementById("stick-lateral").checked, true);
    assert.equal(ui.document.getElementById("stick-yaw").checked, false);
    ui.stick("pointermove", dx, dy);
    await settle();
    ui.stick("pointerup");
    await settle();
    assert.deepEqual(ui.moves.slice(start), [expected, stopped]);
    assert.equal(horizontal.disabled, false);
  }
  selectStickMode(ui, "yaw");
  ui.stick("pointerdown");
  ui.stick("pointermove", -30, -40);
  await settle();
  ui.stick("pointerup");
  await settle();
  assert.deepEqual(ui.moves.slice(-2), [[51, 38, 0], stopped]);
  assert.ok(ui.movementRequests.every(request => !Object.hasOwn(request, "remoteCaptureId")));
});

test("stick arrow keys follow the selected horizontal axis", async t => {
  const ui = await renderer(t, { remote: true });
  await ui.chooseMode("walk");
  const stick = ui.document.getElementById("motion-stick");
  selectStickMode(ui, "lateral");
  for (const [key, vector] of [["ArrowRight", [0, 0, -80]], ["ArrowUp", [80, 0, 0]]]) {
    stick.fire("keydown", { key });
    await settle();
    stick.fire("keyup", { key });
    await settle();
    assert.deepEqual(ui.moves.slice(-2), [vector, stopped]);
  }
});

function assertDirectionLabels(ui, expected) {
  for (const button of ui.document.querySelectorAll("[data-move]")) {
    const label = expected[button.dataset.move];
    assert.equal(button.textContent, label, button.dataset.move);
    assert.equal(button["aria-label"], "按住" + label);
  }
}

const yawLabels = { left: "左转", right: "右转", forward: "前进", backward: "后退" };
const lateralLabels = { ...yawLabels, left: "左移", right: "右移" };

test("screen direction labels and their low-speed actions follow lateral mode and switching back to yaw", async t => {
  const ui = await renderer(t, { remote: true });
  await ui.chooseMode("walk");
  assertDirectionLabels(ui, yawLabels);
  for (const [mode, labels, left, right] of [
    ["lateral", lateralLabels, [0, 0, 80], [0, 0, -80]],
    ["yaw", yawLabels, [0, 80, 0], [0, -80, 0]],
  ]) {
    const beforeChange = ui.moves.length;
    selectStickMode(ui, mode);
    assertDirectionLabels(ui, labels);
    assert.equal(ui.moves.length, beforeChange);
    for (const [side, vector] of [["left", left], ["right", right]]) {
      const control = ui.document.querySelectorAll("[data-move]").find(button => button.dataset.move === side);
      control.fire("pointerdown", { button: 0, pointerId: 1 });
      await settle();
      assert.equal(control["aria-pressed"], "true");
      control.fire("pointerup", { pointerId: 1 });
      await settle();
      assert.deepEqual(ui.moves.slice(-2), [vector, stopped]);
      assert.equal(control["aria-pressed"], "false");
    }
  }
});

test("fast drags sample the latest deflection, and returning to center stops immediately", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  ui.stick("pointerdown");
  ui.stick("pointermove", 0, -20);
  await settle();
  await ui.tick(20);
  ui.stick("pointermove", 0, -80);
  await ui.tick(20);
  ui.stick("pointermove", 0, 50);
  await ui.tick(59);
  assert.deepEqual(ui.moves, [[25, 0]]);
  await ui.tick(1);
  assert.deepEqual(ui.moves, [[25, 0], [-64, 0]]);
  ui.stick("pointermove", 0, 0);
  await settle();
  assert.deepEqual(ui.moves, [[25, 0], [-64, 0], [0, 0]]);
  await ui.tick(500);
  assert.equal(ui.moves.length, 3);
});

test("arrow keys on the stick keep the low-speed step and release only their own direction", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  const stick = ui.document.getElementById("motion-stick");
  stick.fire("keydown", { key: "ArrowDown" });
  await settle();
  stick.fire("keydown", { key: "ArrowDown", repeat: true });
  stick.fire("keyup", { key: "ArrowLeft" });
  await settle();
  assert.deepEqual(ui.moves, [[-80, 0]]);
  stick.fire("keyup", { key: "ArrowDown" });
  await settle();
  assert.deepEqual(ui.moves, [[-80, 0], [0, 0]]);
});

for (const end of ["pointercancel", "stop", "blur"]) {
  test(`a stick ${end} stops after an in-flight write and ignores subsequent stale pointer moves`, async t => {
    let finish;
    const first = new Promise(resolve => { finish = resolve; });
    const ui = await renderer(t, { beforeMove: count => count === 1 ? first : undefined });
    await ui.chooseMode("walk");
    ui.stick("pointerdown");
    ui.stick("pointermove", 0, -100);
    ui.stick("pointermove", 100, 0);
    await ui.tick(250);
    if (end === "pointercancel") ui.stick(end);
    if (end === "stop") ui.document.getElementById("stop-move").click();
    if (end === "blur") ui.window.fire(end);
    ui.stick("pointermove", -100, 0);
    assert.deepEqual(ui.moves, [[127, 0]]);
    finish();
    await settle();
    ui.stick("pointermove", 0, 100);
    await ui.tick(500);
    assert.deepEqual(ui.moves, [[127, 0], [0, 0]]);
  });
}

test("a new stick gesture waits for the previous release's queued zero", async t => {
  let finish;
  const first = new Promise(resolve => { finish = resolve; });
  const ui = await renderer(t, { beforeMove: count => count === 1 ? first : undefined });
  await ui.chooseMode("walk");
  ui.stick("pointerdown");
  ui.stick("pointermove", 0, -100);
  ui.stick("pointerup");
  ui.stick("pointerdown", 0, 0, 3);
  ui.stick("pointermove", 100, 0, 3);
  ui.stick("lostpointercapture", 0, 0, 2);
  finish();
  await settle();
  await ui.tick(100);
  assert.deepEqual(ui.moves.slice(0, 3), [[127, 0], [0, 0], [0, -127]]);
  ui.stick("pointerup", 100, 0, 3);
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 0]);
});

test("a 60 ms write keeps the second joystick frame at 100 ms from press", async t => {
  let finishFirst;
  const firstWrite = new Promise(resolve => { finishFirst = resolve; });
  const ui = await renderer(t, { beforeMove: count => count === 1 ? firstWrite : undefined });
  await ui.chooseMode("walk");
  ui.press();
  await ui.tick(60);
  finishFirst();
  await settle();
  await ui.tick(39);
  assert.deepEqual(ui.moves, [[80, 0]]);
  await ui.tick(1);
  assert.deepEqual(ui.moves, [[80, 0], [80, 0]]);
  ui.release();
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 0]);
});

test("ticks missed during a write are skipped and the next available tick resumes the hold", async t => {
  let finishFirst;
  const firstWrite = new Promise(resolve => { finishFirst = resolve; });
  const ui = await renderer(t, { beforeMove: count => count === 1 ? firstWrite : undefined });
  await ui.chooseMode("walk");
  ui.press();
  for (let i = 0; i < 3; i++) await ui.tick(100);
  await ui.tick(20);
  assert.deepEqual(ui.moves, [[80, 0]]);
  finishFirst();
  await settle();
  await ui.tick(79);
  assert.deepEqual(ui.moves, [[80, 0]]);
  await ui.tick(1);
  assert.deepEqual(ui.moves, [[80, 0], [80, 0]]);
  ui.release();
  await settle();
  await ui.tick(500);
  assert.deepEqual(ui.moves, [[80, 0], [80, 0], [0, 0]]);
});

test("a slow refresh stays single-flight and losing focus puts stop next", async t => {
  let finishWrite;
  const slow = new Promise(resolve => { finishWrite = resolve; });
  const ui = await renderer(t, { beforeMove: count => count === 2 ? slow : undefined });
  await ui.chooseMode("walk");
  ui.press();
  await settle();
  await ui.tick(100);
  await ui.tick(1000);
  assert.deepEqual(ui.moves, [[80, 0], [80, 0]]);
  ui.window.fire("blur");
  assert.deepEqual(ui.moves, [[80, 0], [80, 0]]);
  finishWrite();
  await settle();
  assert.deepEqual(ui.moves, [[80, 0], [80, 0], [0, 0]]);
  await ui.tick(1000);
  assert.equal(ui.moves.length, 3);
});

test("a failed refresh triggers a zero frame and no further nonzero writes", async t => {
  const ui = await renderer(t, {
    beforeMove(count) { if (count === 2) throw new Error("Bluetooth write failed"); },
  });
  await ui.chooseMode("walk");
  ui.press();
  await settle();
  await ui.tick(100);
  await ui.tick(1000);
  assert.deepEqual(ui.moves, [[80, 0], [80, 0], [0, 0]]);
  assert.match(ui.document.getElementById("error").textContent, /Bluetooth write failed/);
});

test("release followed by another press cannot replace a queued stop", async t => {
  let finishWrite;
  const slow = new Promise(resolve => { finishWrite = resolve; });
  const ui = await renderer(t, { beforeMove: count => count === 1 ? slow : undefined });
  await ui.chooseMode("walk");
  ui.press();
  ui.release();
  ui.press();
  assert.deepEqual(ui.moves, [[80, 0]]);
  finishWrite();
  await settle();
  assert.deepEqual(ui.moves, [[80, 0], [0, 0], [80, 0]]);
  ui.release();
  await settle();
  await ui.tick(1000);
  assert.deepEqual(ui.moves, [[80, 0], [0, 0], [80, 0], [0, 0]]);
});

test("disconnecting during a hold cancels subsequent nonzero writes", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  ui.press();
  await settle();
  ui.document.getElementById("disconnect").click();
  await settle();
  await ui.tick(1000);
  assert.equal(ui.forward.disabled, true);
  assert.equal(ui.document.getElementById("disconnect").hidden, true);
  assert.deepEqual(ui.moves.filter(([vx, vyaw]) => vx || vyaw), [[80, 0]]);
});

test("the titlebar connection request waits for status and uses the existing single-robot flow", async t => {
  let finishStatus;
  const status = new Promise(resolve => { finishStatus = resolve; });
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] }, robotStatus: 1,
    beforeStatus: () => status,
    scanDevices: [{ id: "only-bumi", name: "Bumi", rssi: -40 }],
  });
  const choice = ui.document.getElementById("device-choice");
  assert.equal(choice.hidden, true);
  ui.window.fire("aichat:device-connect");
  await settle();
  assert.deepEqual(ui.calls, ["status"]);
  finishStatus();
  await settle();
  assert.equal(choice.hidden, true);
  assert.deepEqual(ui.calls.filter(call => call === "scan" || String(call).startsWith("connect:")), ["scan", "connect:only-bumi"]);
  assert.deepEqual(ui.actions, ["battery", "status"]);
  assert.equal(ui.document.getElementById("battery").textContent, "83%");
  assert.equal(ui.document.getElementById("robot-status").textContent, "准备（1）");
  assert.match(ui.document.getElementById("operation").textContent, /电量和状态已更新/);
  await ui.tick(80_000);
  assert.equal(ui.calls.filter(call => call === "scan").length, 1);
});

test("the Windows panel primary button opens Wi-Fi setup even with multiple BLE devices", async t => {
  const devices = [
    { id: "first-bumi", name: "Bumi 1", rssi: -40 },
    { id: "second-bumi", name: "Bumi 2", rssi: -50 },
  ];
  const ui = await renderer(t, {
    platform: "Win32",
    initial: { connected: null, devices, wifiControlVersion: 1 },
  });
  const panel = ui.document.getElementById("wifi-panel");
  assert.equal(panel.open, false);
  assert.equal(ui.document.getElementById("connect").disabled, false);
  ui.document.getElementById("connect").click();
  await settle();
  assert.equal(panel.open, true);
  assert.deepEqual(ui.calls, ["status"]);
});

test("the Windows secondary BLE button still connects directly", async t => {
  const ui = await renderer(t, {
    platform: "Win32",
    initial: { connected: null, devices: [], wifiControlVersion: 1 },
    scanDevices: [{ id: "only-bumi", name: "Bumi", rssi: -40 }],
  });
  assert.equal(ui.document.getElementById("connect-ble").hidden, false);
  ui.document.getElementById("connect-ble").click();
  await settle();
  assert.deepEqual(ui.calls.filter(call => call === "scan" || call.startsWith("connect:")), ["scan", "connect:only-bumi"]);
  assert.equal(ui.document.getElementById("wifi-panel").open, false);
});

test("Windows BLE displays native readings on connect and can refresh both manually", async t => {
  const ui = await renderer(t, {
    platform: "Win32",
    initial: { connected: null, devices: [], wifiControlVersion: 1 },
    scanDevices: [{ id: "only-bumi", name: "Bumi", rssi: -40 }],
    connectSnapshot: { transport: "ble", connectionId: "ble-1", battery: 0, status: 2,
      walkMode: true, locomotionMode: "walk", gaitConfirmed: true },
    readBattery: () => 28, robotStatus: 1,
  });
  await click(ui, "connect-ble");
  assert.equal(ui.document.getElementById("battery").textContent, "0%");
  assert.equal(ui.document.getElementById("robot-status").textContent, "行走（2）");
  assert.deepEqual(ui.actions, []);
  for (const action of ["battery", "status"]) {
    const control = ui.document.querySelectorAll("[data-query]").find(item => item.dataset.query === action);
    assert.equal(control.disabled, false);
    control.click();
    await settle();
  }
  assert.deepEqual(ui.actions, ["battery", "status"]);
  assert.equal(ui.document.getElementById("battery").textContent, "28%");
  assert.equal(ui.document.getElementById("robot-status").textContent, "准备（1）");
  assert.deepEqual(ui.moves, []);
});

test("the macOS panel primary button uses BLE even with Wi-Fi support", async t => {
  const ui = await renderer(t, {
    platform: "MacIntel",
    initial: { connected: null, devices: [], wifiControlVersion: 1 },
    scanDevices: [{ id: "only-bumi", name: "Bumi", rssi: -40 }],
  });
  assert.equal(ui.document.getElementById("connect-ble").hidden, true);
  ui.document.getElementById("connect").click();
  await settle();
  assert.deepEqual(ui.calls.filter(call => call === "scan" || call.startsWith("connect:")), ["scan", "connect:only-bumi"]);
  assert.equal(ui.document.getElementById("wifi-panel").open, false);
});

test("the Windows titlebar request opens Wi-Fi setup when support is known", async t => {
  let finishStatus;
  const status = new Promise(resolve => { finishStatus = resolve; });
  const ui = await renderer(t, {
    initial: { connected: null, devices: [], wifiControlVersion: 1 },
    beforeStatus: () => status,
  });
  const panel = ui.document.getElementById("wifi-panel");
  ui.window.fire("aichat:bumi-wifi-connect");
  assert.equal(panel.hidden, true);
  assert.equal(panel.open, false);
  finishStatus();
  await settle();
  assert.equal(panel.hidden, false);
  assert.equal(panel.open, true);
  assert.deepEqual(ui.calls, ["status"]);

  panel.open = false;
  ui.window.fire("aichat:bumi-wifi-connect");
  assert.equal(panel.open, true);
});

test("a toolbar connection starts RC003 in the hidden console", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    connected: null, connectionId: null, devices: [], remoteAutoRoute: true,
    remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
  } });
  ui.document.hidden = true;
  ui.document.hasFocus = () => false;
  assert.equal(ui.captures.length, 0);
  Object.assign(ui.robotSnapshot, {
    connected: { id: "toolbar-robot", name: "Bumi" }, connectionId: "toolbar-link",
    walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2,
  });
  ui.window.fire("bumi:toolbar-connected", { detail: "toolbar-link" });
  await settle();
  assert.deepEqual(ui.calls, ["status", "status"]);
  assert.equal(ui.captures.length, 1);
  const [capture] = ui.captures;
  assert.equal(capture.connectionId, "toolbar-link");
  assert.equal(capture.background, true);
  assert.equal(ui.document.getElementById("remote-shield").open, false);
  pushClassroomKeys(capture);
  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  pushClassroomKeys(capture);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]]);
});

test("a hidden console recovers its RC003 capture after a transient toolbar status read failure", async t => {
  let reads = 0;
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    connected: null, connectionId: null, devices: [], remoteAutoRoute: true,
    remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1, remoteNativeMotionVersion: 1,
  }, beforeStatus() { if (++reads === 2) throw "蓝牙操作超时，请检查机器人和系统蓝牙状态。"; } });
  ui.document.hidden = true;
  ui.document.hasFocus = () => false;
  Object.assign(ui.robotSnapshot, {
    connected: { id: "robot", name: "Bumi" }, connectionId: "toolbar-link",
    walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2,
  });
  ui.window.fire("bumi:toolbar-connected", { detail: "toolbar-link" });
  await settle();
  assert.equal(ui.captures.length, 0);
  await ui.tick(1_000);
  assert.deepEqual(ui.calls, ["status", "status", "status"]);
  assert.equal(ui.captures.length, 1);
  const [capture] = ui.captures;
  assert.equal(capture.connectionId, "toolbar-link");
  assert.equal(capture.nativeMotion, true);
  assert.equal(capture.voiceCommands, true);
  pushClassroomKeys(capture);
  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  assert.equal(ui.document.getElementById("listen-toggle").disabled, true);
  pushClassroomKeys(capture, [], null, null, true);
  await settle();
  assert.equal(ui.document.getElementById("listen-toggle").disabled, false);
  assert.deepEqual(ui.moves, [], "renderer never duplicates native movement");
  pushVoice(capture, "向前走一步");
  await settle();
  const [step] = ui.guidanceRequests;
  assert.equal(step.direction, "forward");
  assert.equal(step.captureId, capture.captureId);
  assert.equal(step.voiceId, capture.lastVoiceId);
});

test("toolbar status recovery drops a superseded link and does not retry permission failures", async t => {
  let reads = 0;
  const ui = await renderer(t, { remote: true, initial: {
    connected: null, connectionId: null, remoteAutoRoute: true,
    remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
  }, beforeStatus() {
    reads++;
    if (reads === 2) throw "蓝牙操作超时，请检查机器人和系统蓝牙状态。";
    if (reads === 3) throw "蓝牙权限未开启。请在系统设置中允许 Keepwork 使用蓝牙，然后重试。";
  } });
  ui.window.fire("bumi:toolbar-connected", { detail: "old-link" });
  await settle();
  ui.window.fire("bumi:toolbar-connected", { detail: "new-link" });
  await settle();
  await ui.tick(1_000);
  assert.equal(reads, 3);
  assert.deepEqual(ui.captures, []);
});

test("a battery timeout preserves the last status and the next query can report zero percent", async t => {
  let ready = false;
  const ui = await renderer(t, {
    initial: { status: 2 },
    readBattery() {
      if (!ready) throw new Error("4 秒内未收到 Bumi 的蓝牙通知。");
      return 0;
    },
  });
  const query = ui.document.querySelectorAll("[data-query]").find(item => item.dataset.query === "battery");
  query.click();
  await settle();
  assert.equal(ui.document.getElementById("battery").textContent, "—");
  assert.equal(ui.document.getElementById("robot-status").textContent, "行走（2）");
  assert.match(ui.document.getElementById("error").textContent, /未收到 Bumi 的蓝牙通知/);
  assert.equal(ui.document.getElementById("operation").textContent, "本次电量查询未完成。");
  ready = true;
  query.click();
  await settle();
  assert.equal(ui.document.getElementById("battery").textContent, "0%");
  assert.equal(ui.document.getElementById("error").textContent, "");
});

test("several robots wait for a choice and connect only the selected device", async t => {
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] },
    scanDevices: [
      { id: "a", name: "Bumi A", rssi: -40 },
      { id: "b", name: "NTXB B", rssi: -55 },
    ],
  });
  ui.document.getElementById("connect").click();
  await settle();
  const choice = ui.document.getElementById("device-choice");
  assert.equal(choice.hidden, false);
  assert.deepEqual(ui.calls.filter(call => String(call).startsWith("connect:")), []);
  assert.match(ui.document.getElementById("operation").textContent, /请选择/);
  await ui.tick(80_000);
  assert.equal(ui.calls.filter(call => call === "scan").length, 1);
  assert.equal(ui.calls.some(call => call.startsWith("connect:")), false);
  const picker = ui.document.getElementById("device-picker");
  picker.value = "b";
  picker.fire("change");
  await settle();
  assert.deepEqual(ui.calls.filter(call => String(call).startsWith("connect:")), ["connect:b"]);
  assert.deepEqual(ui.actions, ["battery", "status"]);
  assert.equal(choice.hidden, true);
});

test("an empty scan retries every 20 seconds and stops after three automatic retries", async t => {
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] },
    scanDevices: [],
  });
  await click(ui, "connect");
  const scanCount = () => ui.calls.filter(call => call === "scan").length;
  assert.equal(scanCount(), 1);
  for (let retry = 1; retry <= 3; retry++) {
    await ui.tick(19_999);
    assert.equal(scanCount(), retry);
    await ui.tick(1);
    assert.equal(scanCount(), retry + 1);
  }
  await ui.tick(80_000);
  assert.equal(scanCount(), 4);
  assert.equal(ui.document.getElementById("cancel-connect").hidden, true);
  assert.equal(ui.document.getElementById("device-choice").hidden, true);
  assert.equal(ui.calls.some(call => String(call).startsWith("connect:")), false);
  assert.deepEqual(ui.actions, []);
  await click(ui, "connect");
  assert.equal(scanCount(), 5, "the user can start another connection cycle after exhaustion");
});

test("a cancelled retry wait cannot start another scan, and a new click can connect", async t => {
  const devices = [];
  const ui = await renderer(t, { initial: { connected: null, devices: [] }, scanDevices: devices });
  await click(ui, "connect");
  await ui.tick(20_000);
  assert.equal(ui.calls.filter(call => call === "scan").length, 2);
  await ui.tick(19_999);
  await click(ui, "cancel-connect");
  await ui.tick(80_000);
  assert.equal(ui.calls.filter(call => call === "scan").length, 2);
  assert.equal(ui.document.getElementById("cancel-connect").hidden, true);
  devices.push({ id: "nearby", name: "Bumi", rssi: -40 });
  await click(ui, "connect");
  assert.deepEqual(ui.calls.filter(call => call.startsWith("connect:")), ["connect:nearby"]);
  assert.deepEqual(ui.actions, ["battery", "status"]);
});

test("a full native scan window counts towards the twenty-second retry interval", async t => {
  let finishScan;
  let scans = 0;
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] }, scanDevices: [],
    beforeScan() {
      if (++scans === 1) return new Promise(resolve => { finishScan = resolve; });
    },
  });
  await click(ui, "connect");
  await ui.tick(20_000);
  assert.equal(scans, 1, "a slow native scan must finish before starting another");
  finishScan();
  await settle();
  await ui.tick(0);
  assert.equal(scans, 2);
});

test("cancelling an in-flight retry ignores a device returned by the cancelled scan", async t => {
  let finishScan;
  const devices = [];
  let scans = 0;
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] }, scanDevices: devices,
    beforeScan() {
      if (++scans === 2) return new Promise(resolve => { finishScan = resolve; });
    },
  });
  await click(ui, "connect");
  await ui.tick(20_000);
  assert.equal(scans, 2);
  await click(ui, "cancel-connect");
  const scansSent = ui.connectionRequests.filter(request => request.operation === "scan");
  assert.ok(scansSent[1].attemptId, "cancellation targets the request in flight");
  const cancel = ui.connectionRequests.find(request => request.operation === "cancelConnection");
  assert.equal(cancel?.attemptId, scansSent[1].attemptId);
  devices.push({ id: "late", name: "Bumi", rssi: -40 });
  finishScan();
  await settle();
  await ui.tick(80_000);
  assert.equal(scans, 2);
  assert.equal(ui.calls.some(call => call.startsWith("connect:")), false);
  assert.deepEqual(ui.actions, []);
  assert.equal(ui.document.getElementById("connection-state").dataset.state, "offline");
  assert.equal(ui.document.getElementById("connect").disabled, false);
});

test("retrying an explicitly selected robot keeps that device and stops on success", async t => {
  let first = true;
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] },
    scanDevices: [
      { id: "a", name: "Bumi A", rssi: -35 }, { id: "b", name: "Bumi B", rssi: -60 },
    ],
    beforeConnect() {
      if (first) { first = false; throw new Error("temporarily unreachable"); }
    },
  });
  await click(ui, "connect");
  const picker = ui.document.getElementById("device-picker");
  picker.value = "b";
  picker.fire("change");
  await settle();
  const connections = () => ui.calls.filter(call => call.startsWith("connect:"));
  assert.deepEqual(connections(), ["connect:b"]);
  await ui.tick(19_999);
  assert.deepEqual(connections(), ["connect:b"]);
  await ui.tick(1);
  assert.deepEqual(connections(), ["connect:b", "connect:b"]);
  assert.deepEqual(ui.actions, ["battery", "status"]);
  await ui.tick(80_000);
  assert.deepEqual(connections(), ["connect:b", "connect:b"]);
  assert.equal(ui.document.getElementById("cancel-connect").hidden, true);
});

test("a late handshake after cancellation cannot show a connection or start device queries", async t => {
  let finishHandshake;
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] },
    scanDevices: [{ id: "late-link", name: "Bumi", rssi: -50 }],
    beforeConnect: () => new Promise(resolve => { finishHandshake = resolve; }),
  });
  await click(ui, "connect");
  assert.ok(ui.calls.includes("connect:late-link"));
  await click(ui, "cancel-connect");
  finishHandshake();
  await settle();
  await ui.tick(80_000);
  assert.equal(ui.document.getElementById("connection-state").dataset.state, "offline");
  assert.equal(ui.document.getElementById("connect").disabled, false);
  assert.equal(ui.calls.filter(call => call === "scan").length, 1);
  assert.deepEqual(ui.actions, []);
});

test("a voice phrase jogs in the selected gait and then stops", async t => {
  const ui = await renderer(t);
  await ui.chooseMode("walk");
  const input = ui.document.getElementById("voice-command");
  input.value = "前进。";
  ui.document.getElementById("voice-run").click();
  await settle();
  assert.ok(ui.moves.some(([vx, vyaw]) => vx === 80 && vyaw === 0));
  await ui.tick(800);
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 0]);
});

function pushKeys(capture, ...keys) {
  capture.events.onmessage({ keys, sampledAt: Date.now() });
}

function pushMenuSample(capture, strafe, ...keys) {
  capture.events.onmessage({ keys, strafe, sampledAt: Date.now() });
}

function pushClassroomKeys(capture, keys = [], motion = null, menuIndex = null, nativeStopped = false) {
  capture.events.onmessage({ keys, motion, menuIndex, nativeStopped, sampledAt: Date.now() });
}

function pushVoice(capture, voiceCommand, { sampledAt = Date.now(), voiceId = (capture.lastVoiceId || 0) + 1, ...flags } = {}) {
  capture.lastVoiceId = Math.max(capture.lastVoiceId || 0, voiceId);
  capture.events.onmessage({ keys: [], sampledAt, voiceId, voiceCommand, ...flags });
}

async function click(ui, id) {
  const button = ui.document.getElementById(id);
  assert.ok(button && !button.disabled && !button.hidden, id + " should be available");
  button.click();
  await settle();
}

test("Bumi hides unbind on an older host", async t => {
  const ui = await renderer(t, { legacy: true });
  assert.ok(ui.document.getElementById("unbind-panel").hidden);
});

for (const connected of [true, false]) {
  test("Bumi unbind prevents a write " + (connected ? "during a local connection" : "after verification expires"), async t => {
    const calls = [];
    const ui = await renderer(t, {
      initial: { robotUnbindVersion: 1, ...(connected ? {} : { connected: null }) },
      unbindAction(request) {
        calls.push(request.operation);
        return { ticket: "once", robots: [{ model: "Bumi", robotId: "NTXB001", shareCount: 0 }] };
      },
    });
    const field = name => ui.document.getElementById("unbind-" + name);
    field("panel").open = true;
    field("account").value = "demo@example.org";
    field("code").value = "123456";
    field("code").fire("input");
    await click(ui, "unbind-check");
    field("robot").value = "NTXB001";
    field("robot").fire("change");
    field("open").click();
    assert.equal(field("confirm").open, !connected);
    if (!connected) {
      await ui.tick(300001);
      assert.match(field("status").textContent, /已过期/);
      assert.equal(field("confirm").open, false);
    }
    field("submit").click();
    assert.deepEqual(calls, ["login"]);
  });
}

const firmwareOffer = {
  currentVersion: "3.1.0", serverVersion: "3.2.0", description: "<b>更新说明</b>",
  hasUpdate: true, phase: "idle", progress: null, revision: 1,
};

test("Bumi firmware requires confirmation, scopes progress to the Wi-Fi link and waits for success", async t => {
  const calls = [];
  const ui = await renderer(t, {
    initial: { firmwareUpdateVersion: 1, transport: "wifi", connectionId: "ota", firmware: firmwareOffer },
    firmwareAction(request) {
      calls.push(JSON.parse(JSON.stringify(request)));
      return { ...firmwareOffer, phase: request.operation === "firmwareCheck" ? "idle" : "requested" };
    },
  });
  const field = id => ui.document.getElementById("firmware-" + id);
  assert.equal(field("notes").textContent, "<b>更新说明</b>");
  await click(ui, "firmware-check");
  await click(ui, "firmware-update");
  assert.equal(field("confirm").open, true);
  await click(ui, "firmware-cancel");
  field("start").click();
  assert.equal(calls.length, 1);
  await click(ui, "firmware-update");
  await click(ui, "firmware-start");
  field("start").click();
  assert.deepEqual(calls, [
    { operation: "firmwareCheck", connectionId: "ota" },
    { operation: "firmwareUpdate", connectionId: "ota", currentVersion: "3.1.0", targetVersion: "3.2.0" },
  ]);
  assert.equal(field("check").disabled, true);
  assert.equal(ui.document.getElementById("walk-mode").disabled, true);
  ui.emit("bumi:firmware", { connectionId: "old", firmware: { ...firmwareOffer, phase: "succeeded" } });
  assert.match(field("status").textContent, /等待/);
  ui.emit("bumi:firmware", { connectionId: "ota", firmware: { ...firmwareOffer, revision: 3, phase: "installing", progress: 100 } });
  ui.emit("bumi:firmware", { connectionId: "ota", firmware: { ...firmwareOffer, revision: 2, phase: "downloading", progress: 20 } });
  assert.equal(field("progress").value, 99);
  assert.match(field("status").textContent, /正在安装/);
  t.mock.timers.tick(30000);
  assert.match(field("hint").textContent, /不要重复更新/);
  ui.emit("bumi:firmware", { connectionId: "ota", firmware: { ...firmwareOffer, revision: 4, phase: "succeeded" } });
  assert.match(field("status").textContent, /更新成功/);
  assert.equal(field("update").hidden, true);
  assert.equal(field("check").disabled, false);
});

test("Bumi firmware disconnect leaves the result unconfirmed and never replays a write", async t => {
  const ui = await renderer(t, {
    initial: { firmwareUpdateVersion: 1, transport: "wifi", connectionId: "ota",
      firmware: firmwareOffer, remoteAutoRoute: true },
    firmwareAction() { return { ...firmwareOffer, revision: 2, phase: "requested" }; },
  });
  await click(ui, "firmware-update");
  await click(ui, "firmware-start");
  ui.emit("bumi:disconnected", { id: "test-bumi", connectionId: "ota" });
  ui.emit("bumi:firmware", { connectionId: "ota", firmware: { ...firmwareOffer, revision: 3, phase: "succeeded" } });
  assert.equal(ui.document.getElementById("firmware-panel").hidden, true);
  assert.match(ui.document.getElementById("operation").textContent, /结果尚未确认/);
  assert.equal(ui.calls.filter(call => call === "firmwareUpdate").length, 1);
});

test("Bumi firmware withdraws stale offers and does not infer availability from versions", async t => {
  const ui = await renderer(t, {
    initial: { firmwareUpdateVersion: 1, transport: "wifi", connectionId: "ota", firmware: firmwareOffer },
  });
  await click(ui, "firmware-update");
  ui.emit("bumi:firmware", { connectionId: "ota", firmware: { ...firmwareOffer, hasUpdate: null } });
  assert.equal(ui.document.getElementById("firmware-confirm").open, false);
  assert.equal(ui.document.getElementById("firmware-update").hidden, true);
  ui.document.getElementById("firmware-start").click();
  assert.ok(!ui.calls.includes("firmwareUpdate"));
});

for (const transport of ["ble", "legacy"]) {
  test(`Bumi firmware cannot be started through ${transport}`, async t => {
    const ui = await renderer(t, {
      initial: { firmwareUpdateVersion: transport === "ble" ? 1 : undefined, transport: transport === "ble" ? "ble" : "wifi",
        connectionId: "link", firmware: firmwareOffer },
    });
    assert.equal(ui.document.getElementById("firmware-panel").hidden, transport === "legacy");
    assert.equal(ui.document.getElementById("firmware-update").disabled, true);
    assert.equal(ui.document.getElementById("firmware-check").disabled, true);
  });
}

test("Wi-Fi voice SET without a reply shows the write receipt and keeps the state unknown", async t => {
  const requests = [];
  const ui = await renderer(t, {
    initial: { robotVoiceVersion: 1, transport: "wifi", connectionId: "voice-link" },
    robotVoice(enabled) {
      requests.push(enabled);
      if (enabled === undefined) return false;
      if (enabled) throw new Error("Bumi Wi-Fi 连接已断开。");
    },
  });
  const status = ui.document.getElementById("robot-voice-status");
  await click(ui, "robot-voice-off");
  assert.equal(status.textContent, "关闭指令已发送，状态未确认");
  assert.match(ui.document.getElementById("operation").textContent, /未回报语音状态/);
  assert.equal(ui.document.getElementById("error").textContent, "");
  assert.equal(ui.document.getElementById("robot-voice-read").disabled, false);
  await click(ui, "robot-voice-read");
  assert.equal(status.textContent, "已关闭");
  await click(ui, "robot-voice-on");
  assert.equal(status.textContent, "状态未确认");
  assert.match(ui.document.getElementById("error").textContent, /已断开/);
  assert.deepEqual(requests, [false, undefined, true]);
});

test("Windows BLE voice interaction only sends explicit writes", async t => {
  const requests = [];
  const ui = await renderer(t, {
    initial: { robotVoiceVersion: 1, robotVoiceWriteOnly: true, transport: "ble", connectionId: "voice-link" },
    robotVoice(enabled) { requests.push(enabled); },
  });
  const read = ui.document.getElementById("robot-voice-read");
  assert.equal(read.disabled, true);
  read.dispatchEvent(new Event("click"));
  for (const action of ["off", "on"]) {
    await click(ui, "robot-voice-" + action);
    assert.match(ui.document.getElementById("operation").textContent, /已发送，无法通过蓝牙确认/);
    assert.match(ui.document.getElementById("robot-voice-status").textContent, /通过 Wi-Fi 读取/);
    assert.equal(ui.document.getElementById("error").textContent, "");
  }
  assert.deepEqual(requests, [false, true]);
});

for (const transport of ["ble", "wifi"]) {
  test(`Bumi voice interaction uses the ${transport} robot's confirmed state`, async t => {
    const requests = [];
    const ui = await renderer(t, {
      initial: { robotVoiceVersion: 1, transport, connectionId: "voice-link" },
      robotVoice(enabled) {
        requests.push(enabled);
        if (requests.length === 4) throw new Error("Bumi 未返回语音状态。");
        if (enabled === true) return false;
        return enabled ?? true;
      },
    });
    const status = ui.document.getElementById("robot-voice-status");
    assert.equal(status.textContent, "状态未确认");
    await click(ui, "robot-voice-read");
    assert.equal(status.textContent, "已开启");
    await click(ui, "robot-voice-off");
    assert.equal(status.textContent, "已关闭");
    await click(ui, "robot-voice-on");
    assert.equal(status.textContent, "已关闭");
    assert.match(ui.document.getElementById("error").textContent, /与设置不同/);
    await click(ui, "robot-voice-read");
    assert.equal(status.textContent, "状态未确认");
    assert.deepEqual(requests, [undefined, false, true, undefined]);
  });
}

async function beginRemote(ui) {
  await ui.chooseMode("walk");
  await click(ui, "remote-toggle");
  assert.equal(ui.captures.length, 1);
  return ui.captures[0];
}

test("classroom remote maps each native motion to its own signed axis and stops timed pulses", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteClassroomKeysVersion: 1, remoteMenuSwitch: true } });
  const capture = await beginRemote(ui);
  assert.equal(capture.classroomKeys, true);
  assert.equal(capture.menuSwitch, false);
  pushClassroomKeys(capture);
  for (const [key, motion, axes] of [
    ["left", "strafeLeft", [0, 0, 80]], ["right", "strafeRight", [0, 0, -80]],
    ["left", "turnLeft", [0, 80, 0]], ["right", "turnRight", [0, -80, 0]],
    ["up", "forward", [80, 0, 0]], ["down", "backward", [-80, 0, 0]],
  ]) {
    const from = ui.moves.length;
    pushClassroomKeys(capture, [key]);
    if (motion.startsWith("strafe")) {
      pushClassroomKeys(capture);
      assert.equal(ui.moves.length, from, "first tap sends no yaw frame");
      pushClassroomKeys(capture, [key], motion);
      pushClassroomKeys(capture, [], motion);
      await settle();
      assert.equal(ui.moves.length, from + 1, "the pulse continues after the second release");
    } else {
      pushClassroomKeys(capture, [key], motion);
      await settle();
    }
    assert.equal(ui.movementRequests.at(-1).remoteCaptureId, capture.captureId);
    pushClassroomKeys(capture);
    await settle();
    assert.deepEqual(ui.moves.slice(from), [axes, [0, 0, 0]]);
  }
});

test("native side steps need no renderer writes and confirm release of the previous turn", async t => {
  let finishTurn;
  const turnBlocked = new Promise(resolve => { finishTurn = resolve; });
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: { remoteClassroomKeysVersion: 1, remoteNativeStrafe: true },
    beforeMove: () => turnBlocked,
  });
  const capture = await beginRemote(ui);
  assert.equal(capture.nativeStrafe, true);
  pushClassroomKeys(capture);
  pushClassroomKeys(capture, ["left"], "turnLeft");
  await settle();
  assert.deepEqual(ui.moves, [[0, 80, 0]]);

  // Native can acknowledge zero before the earlier turn IPC result is rendered.
  pushClassroomKeys(capture, [], null, null, true);
  finishTurn();
  await settle();
  assert.deepEqual(ui.moves, [[0, 80, 0]], "no duplicate zero from the renderer");

  for (const [key, side, note] of [
    ["left", "strafeLeft", /向左侧移/], ["right", "strafeRight", /向右侧移/],
  ]) {
    pushClassroomKeys(capture, [key]);
    pushClassroomKeys(capture);
    pushClassroomKeys(capture, [key], side);
    pushClassroomKeys(capture, [], side);
    assert.match(ui.document.getElementById("remote-shield-status").textContent, note);
    await ui.tick(100);
    const strafeReport = key === "left" ? "左双击 · 侧移帧 6 条 · 首帧至零速 582 毫秒" :
      "右双击已识别 · 侧移帧 0 条 · 行走步态尚未确认";
    capture.events.onmessage({ keys: [], motion: null, menuIndex: null, nativeStopped: true, sampledAt: Date.now(), strafeReport });
    pushClassroomKeys(capture);
    const report = ui.document.getElementById("remote-strafe-report");
    assert.equal(report.hidden, false);
    assert.equal(report.textContent, strafeReport);
  }
  assert.deepEqual(ui.moves, [[0, 80, 0]], "the native executor owns every side-step frame");
  assert.deepEqual(ui.captureStops, []);
});

test("classroom remote opens and dismisses the menu, dispatches all four actions and greets from OK", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteClassroomKeysVersion: 1 } });
  const audio = ui.document.getElementById("remote-greeting");
  let greetings = 0;
  audio.paused = true;
  audio.play = async () => { greetings += 1; };
  const capture = await beginRemote(ui);
  const menu = ui.document.getElementById("remote-shield-actions");
  const press = (key, index = null) => {
    capture.events.onmessage({ keys: [key], motion: null, menuIndex: index, menuStopped: key === "menu", sampledAt: Date.now() });
    pushClassroomKeys(capture, [], null, index);
  };
  pushClassroomKeys(capture);
  press("menu", 0);
  assert.equal(menu.hidden, false);
  assert.equal(menu.children.length, 4);
  assert.equal(menu.children[0]["aria-current"], "true");
  press("menu");
  assert.equal(menu.hidden, true);
  for (const [index, action] of ["dance", "wave", "handshake", "cheer"].entries()) {
    press("menu", 0);
    for (let next = 1; next <= index; next += 1) press("down", next);
    assert.equal(menu.children[index]["aria-current"], "true");
    const count = ui.actions.filter(item => item === action).length;
    pushClassroomKeys(capture, ["ok"]);
    pushClassroomKeys(capture, ["ok"]);
    pushClassroomKeys(capture);
    if (action === "handshake") {
      await settle();
      await ui.tick(360);
      pushClassroomKeys(capture);
      await ui.tick(340);
    }
    await settle();
    assert.equal(ui.actions.filter(item => item === action).length, count + 1);
    assert.equal(menu.hidden, true);
  }
  press("ok");
  await settle();
  assert.equal(greetings, 2);
  assert.equal(ui.actions.filter(item => item === "wave").length, 2);
  assert.deepEqual(ui.moves.filter(nonzero), []);
  assert.deepEqual(ui.captureStops, []);
});

for (const [label, audioState] of [
  ["legacy box playback", { boxActionAudioStarted: true }],
  ["selected voice requested", { boxActionAudioRequested: true }],
  ["selected voice unavailable or busy", { boxActionAudioRequested: false }],
]) {
  test(`remote wave skips the bundled computer greeting for ${label}`, async t => {
    const ui = await renderer(t, { remote: true, robotStatus: 2,
      initial: { remoteClassroomKeysVersion: 1, ...audioState } });
    const audio = ui.document.getElementById("remote-greeting");
    let greetings = 0;
    audio.paused = true;
    audio.play = async () => { greetings += 1; };
    const capture = await beginRemote(ui);
    pushClassroomKeys(capture);
    pushClassroomKeys(capture, ["ok"]);
    pushClassroomKeys(capture);
    await settle();
    assert.equal(ui.actions.filter(item => item === "wave").length, 1);
    assert.equal(greetings, 0);
  });
}

test("classroom remote diagnostics show OK and never send an action or movement", async t => {
  const ui = await renderer(t, { remote: true, initial: { remoteClassroomKeysVersion: 1, connected: null, devices: [] } });
  await click(ui, "remote-diagnose");
  const capture = ui.captures[0];
  pushClassroomKeys(capture);
  pushClassroomKeys(capture, ["ok"]);
  await settle();
  assert.match(ui.document.getElementById("remote-status").textContent, /确认/);
  assert.deepEqual(ui.actions, []);
  assert.deepEqual(ui.moves, []);
});

test("connection actions appear immediately and remote OK plays the selected ID once", async t => {
  const teachActions = [{ id: 1, name: "测试" }, { id: 2, name: "测试" }];
  const connectSnapshot = { teachActions, walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2 };
  const ui = await renderer(t, {
    remote: true, scanDevices: [{ id: "robot", name: "Bumi", rssi: -50 }], connectSnapshot,
    initial: { connected: null, connectionId: null, teachVersion: 1, remoteAutoRoute: true, remoteClassroomKeysVersion: 1 },
  });
  await click(ui, "connect");
  assert.deepEqual(ui.document.getElementById("teach-list").children.map(item => item.children[1].children[0].dataset.teachPlay), ["1", "2"]);
  assert.equal(ui.actions.includes("teachList"), false, "the native connection already loaded the library");
  const [capture] = ui.captures;
  pushClassroomKeys(capture);
  capture.events.onmessage({ keys: ["menu"], motion: null, menuIndex: 0, menuStopped: true, menuTeachActions: teachActions, sampledAt: Date.now() });
  pushClassroomKeys(capture, [], null, 0);
  for (let index = 1; index <= 5; index++) {
    pushClassroomKeys(capture, ["down"], null, index);
    pushClassroomKeys(capture, [], null, index);
  }
  const menu = ui.document.getElementById("remote-action-menu");
  assert.deepEqual(menu.children.slice(4).map(item => [item.textContent, item["aria-current"]]), [["测试", "false"], ["测试", "true"]]);
  pushClassroomKeys(capture, ["ok"]);
  pushClassroomKeys(capture, ["ok"]);
  pushClassroomKeys(capture);
  await settle();
  assert.deepEqual(ui.commandRequests.filter(request => request.command.action === "playTeach"), [
    { operation: "send", command: { action: "playTeach", id: 2 }, connectionId: capture.connectionId },
  ]);
  assert.equal(menu.hidden, true);
  assert.deepEqual(ui.captureStops, []);

  await click(ui, "disconnect");
  connectSnapshot.teachActions = [{ id: 2, name: "新连接的动作" }];
  await click(ui, "connect");
  assert.equal(ui.document.getElementById("teach-list").children[0].children[0].children[0].textContent, "新连接的动作");
  assert.notEqual(ui.captures.at(-1).connectionId, capture.connectionId);
  pushClassroomKeys(capture, ["ok"]);
  await settle();
  assert.equal(ui.actions.filter(action => action === "playTeach").length, 1);
});

test("RC003 Menu stops active motion and a spoken step with the console hidden", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
    locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.equal(capture.background, true);
  ui.document.hasFocus = () => false;
  ui.document.hidden = true;
  ui.window.fire("blur");
  ui.document.fire("visibilitychange");
  pushClassroomKeys(capture);

  const menu = ui.document.getElementById("remote-action-menu");
  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0]]);
  pushClassroomKeys(capture, ["up", "menu"]);
  pushClassroomKeys(capture, ["up", "menu"]);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]]);
  assert.equal(menu.hidden, true);
  pushClassroomKeys(capture, ["up"]);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]], "held directions stay blocked until full release");
  pushClassroomKeys(capture);

  pushVoice(capture, "向前走一步");
  await settle();
  const [guide] = ui.guidanceRequests;
  assert.equal(guide.direction, "forward");
  pushClassroomKeys(capture, ["menu"], null, 0);
  pushClassroomKeys(capture, [], null, 0);
  await settle();
  await ui.tick(400);
  assert.deepEqual(ui.guidanceRequests, [guide, {
    operation: "guide", captureId: capture.captureId, pressId: guide.pressId,
  }]);
  assert.equal(menu.hidden, false);
  assert.equal(menu.children[0]["aria-current"], "true");
  const writes = ui.moves.length;
  pushClassroomKeys(capture, ["menu"]);
  pushClassroomKeys(capture, ["menu"]);
  pushClassroomKeys(capture);
  await settle();
  assert.equal(menu.hidden, true);
  assert.deepEqual(ui.moves.slice(writes), [[0, 0, 0]]);
  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  assert.deepEqual(ui.moves.at(-1), [80, 0, 0]);
  assert.equal(ui.movementRequests.at(-1).remoteCaptureId, capture.captureId);
  assert.deepEqual(ui.captureStops, []);
});

test("a connected RC003 keeps its native capture when the console hides or loses focus", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
    locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.equal(capture.background, true);
  pushClassroomKeys(capture);
  ui.document.hasFocus = () => false;
  ui.document.hidden = true;
  ui.window.fire("blur");
  ui.document.fire("visibilitychange");
  ui.window.fire("bumi:console-hidden");
  assert.deepEqual(ui.captureStops, []);
  assert.equal(ui.document.getElementById("remote-shield").open, false);

  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  await ui.tick(100);
  assert.deepEqual(ui.moves, [[80, 0, 0]], "background repeat does not rely on a renderer interval");
  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  pushClassroomKeys(capture);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [80, 0, 0], [0, 0, 0]]);
  pushVoice(capture, "看看垃圾桶");
  assert.match(ui.document.getElementById("voice-status").textContent, /打开控制台/);
  pushVoice(capture, "挥手");
  await settle();
  assert.deepEqual(ui.actions.filter(action => action !== "move"), ["wave"]);
  pushClassroomKeys(capture, ["back"]);
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 0, 0]);
  assert.ok(ui.captureStops.includes(capture.captureId));
  pushVoice(capture, "跳舞");
  await settle();
  assert.deepEqual(ui.actions.filter(action => action !== "move"), ["wave"], "a revoked capture cannot deliver a late voice action");
});

test("a console that starts hidden can execute an ordinary RC003 voice command", async t => {
  const ui = await renderer(t, { hiddenAtStart: true, remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
    locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.equal(capture?.background, true);
  assert.equal(ui.document.getElementById("remote-shield").open, false);
  pushClassroomKeys(capture);
  pushVoice(capture, "挥手");
  await settle();
  assert.deepEqual(ui.actions.filter(action => action !== "move"), ["wave"]);
  assert.deepEqual(ui.captureStops, []);
});

test("a fresh RC003 voice result waits for current direction state after the console stalls", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
    remoteNativeMotionVersion: 1, locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.equal(capture.nativeMotion, true);
  ui.document.hasFocus = () => false;
  ui.document.hidden = true;
  ui.window.fire("blur");
  ui.document.fire("visibilitychange");
  pushClassroomKeys(capture);

  await ui.tick(550);
  pushVoice(capture, "跳舞");
  await ui.tick(550);
  pushClassroomKeys(capture);
  await settle();
  assert.deepEqual(ui.actions, [], "expired voice never runs when direction samples resume");

  await ui.tick(550);
  pushVoice(capture, "挥手");
  await settle();
  assert.deepEqual(ui.actions, [], "wait for fresh direction state before acting");
  pushClassroomKeys(capture);
  await settle();
  assert.deepEqual(ui.actions, ["wave"]);
});

test("a Bumi link without a confirmed default gait stays connected and can select it manually", async t => {
  let finishConnect;
  const robot = { id: "test-bumi", name: "Bumi", rssi: -50 };
  const ui = await renderer(t, {
    remote: true, initial: { connected: null, connectionId: null, devices: [], remoteAutoRoute: true },
    scanDevices: [robot],
    connectSnapshot: { status: 26 },
    beforeConnect: () => new Promise(resolve => { finishConnect = resolve; }),
  });
  const shield = ui.document.getElementById("remote-shield");
  assert.equal(ui.captures.length, 0);
  await click(ui, "connect");
  assert.equal(ui.captures.length, 0, "a pending connection cannot enable robot input");
  finishConnect();
  await settle();
  assert.equal(ui.captures.length, 1);
  const [capture] = ui.captures;
  assert.equal(shield.open, false);
  assert.equal(ui.document.getElementById("remote-toggle").hidden, true);
  assert.equal(capture.connectionId, ui.robotSnapshot.connectionId);
  assert.equal(capture.voiceCommands, true);
  assert.equal(ui.forward.disabled, true);
  assert.equal(ui.document.getElementById("walk-mode").disabled, false);
  assert.match(ui.document.getElementById("gait-help").textContent, /手动选择步态/);
  pushKeys(capture);
  pushKeys(capture, "up");
  pushKeys(capture);
  assert.deepEqual(ui.moves, []);
  pushVoice(capture, "进入行走模式");
  await settle();
  pushKeys(capture, "up");
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0]]);

  const { connectionId } = ui.robotSnapshot;
  ui.robotSnapshot.connected = null;
  ui.robotSnapshot.connectionId = null;
  ui.emit("bumi:disconnected", { id: robot.id, connectionId });
  assert.equal(shield.open, false);
  assert.deepEqual(ui.captureStops, [capture.captureId]);
  pushKeys(capture);
  pushKeys(capture, "up");
  pushVoice(capture, "跳舞");
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0]]);
  assert.equal(ui.actions.includes("dance"), false);

  await click(ui, "connect");
  finishConnect();
  await settle();
  const next = ui.captures[1];
  assert.notEqual(next.connectionId, connectionId);
  assert.notEqual(next.captureId, capture.captureId);
  pushVoice(capture, "跳舞");
  await settle();
  assert.equal(ui.actions.includes("dance"), false);
});

test("a screen gait selection can recover a stale automatic RC003 capture before using the stick", async t => {
  let releaseCapture;
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1, remoteNativeMotionVersion: 1,
    gaitConfirmed: false, status: 1,
  }, beforeCaptureStop: () => new Promise(resolve => { releaseCapture = resolve; }) });
  const [old] = ui.captures;
  pushClassroomKeys(old);
  await ui.tick(750);
  const walk = ui.document.getElementById("walk-mode");
  assert.match(ui.document.getElementById("gait-help").textContent, /确认小布米已站稳，再选择行走模式/);
  assert.equal(walk.disabled, false);
  assert.equal(ui.forward.disabled, true);
  walk.click();
  await settle();
  assert.deepEqual(ui.captureStops, [old.captureId]);
  assert.deepEqual(ui.actions, []);
  releaseCapture();
  await settle();
  assert.deepEqual(ui.actions, ["walk", "status"]);
  assert.equal(ui.forward.disabled, false);
  ui.stick("pointerdown", 0, 0);
  ui.stick("pointermove", 0, -100);
  await settle();
  ui.stick("pointerup", 0, -100);
  await settle();
  assert.deepEqual(ui.moves, [[127, 0, 0], [0, 0, 0]]);
  await ui.tick(1_000);
  const fresh = ui.captures.at(-1);
  assert.notEqual(fresh.captureId, old.captureId);
  pushClassroomKeys(old, ["up"], "forward");
  assert.equal(ui.document.getElementById("listen-toggle").disabled, false);
  pushClassroomKeys(fresh);
  pushClassroomKeys(fresh, ["up"], "forward");
  assert.equal(ui.document.getElementById("listen-toggle").disabled, true);
  pushClassroomKeys(fresh, [], null, null, true);
  assert.equal(ui.document.getElementById("listen-toggle").disabled, false);
});

test("a held physical direction blocks a screen gait change and an unsuccessful change explains the locked stick", async t => {
  const ui = await renderer(t, { remote: true, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1, remoteNativeMotionVersion: 1,
    gaitConfirmed: false, status: 26,
  }, beforeMode() { throw "蓝牙操作超时"; } });
  const [capture] = ui.captures;
  pushClassroomKeys(capture);
  pushClassroomKeys(capture, ["up"]);
  const run = ui.document.getElementById("run-mode");
  assert.equal(run.disabled, true);
  run.click();
  assert.deepEqual(ui.actions, []);
  pushClassroomKeys(capture);
  assert.equal(run.disabled, false);
  run.click();
  await settle();
  assert.deepEqual(ui.actions, ["run"]);
  assert.deepEqual(ui.captureStops, []);
  assert.match(ui.document.getElementById("gait-help").textContent, /步态指令失败。蓝牙操作超时.*状态码为 26.*移动控制保持锁定/);
  assert.equal(ui.forward.disabled, true);
});

test("Bumi connection enables RC003 in confirmed walk mode without waiting for battery telemetry", async t => {
  let finishBattery;
  const robot = { id: "test-bumi", name: "Bumi", rssi: -50 };
  const ui = await renderer(t, {
    remote: true, scanDevices: [robot],
    initial: { connected: null, connectionId: null, devices: [], remoteAutoRoute: true },
    connectSnapshot: { walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2 },
    readBattery: () => new Promise(resolve => { finishBattery = resolve; }),
  });
  await click(ui, "connect");
  const [capture] = ui.captures;
  assert.equal(ui.captures.length, 1);
  assert.equal(capture.connectionId, ui.robotSnapshot.connectionId);
  assert.equal(ui.document.getElementById("remote-shield").open, false);
  assert.equal(ui.document.getElementById("remote-toggle").hidden, true);
  assert.deepEqual(ui.actions, []);
  assert.equal(ui.forward.disabled, false);
  assert.equal(ui.document.getElementById("walk-mode").textContent, "重发行走模式指令");
  assert.match(ui.document.getElementById("operation").textContent, /已进入行走模式/);

  // A direction already held while the capture starts must be released first.
  pushKeys(capture, "up");
  assert.deepEqual(ui.moves, []);
  pushKeys(capture);

  pushKeys(capture, "up");
  await settle();
  assert.equal(ui.movementRequests[0].remoteCaptureId, capture.captureId);
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]]);

  const queryBattery = ui.document.querySelectorAll("[data-query]").find(control => control.dataset.query === "battery");
  queryBattery.click();
  await settle();
  assert.equal(ui.actions.at(-1), "battery");
  finishBattery(83);
  await settle();
  assert.equal(ui.document.getElementById("battery").textContent, "83%");
});

test("Bumi with confirmed default walk and no RC003 reads only battery after connecting", async t => {
  const ui = await renderer(t, {
    initial: { connected: null, devices: [] },
    scanDevices: [{ id: "screen-bumi", name: "Bumi", rssi: -50 }],
    connectSnapshot: { walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2 },
  });
  await click(ui, "connect");
  assert.deepEqual(ui.actions, ["battery"]);
  assert.deepEqual(ui.moves, []);
  assert.equal(ui.forward.disabled, false);
  assert.equal(ui.document.getElementById("robot-status").textContent, "行走（2）");
});

test("RC003 becoming available on a live Bumi link enables controls automatically", async t => {
  let deviceReady = false;
  const ui = await renderer(t, {
    remote: true, robotStatus: 2, initial: { remoteAutoRoute: true, gaitConfirmed: false },
    beforeCapture() { if (!deviceReady) throw new Error("未找到可用的唯一 RC003 蓝牙遥控器。"); },
  });
  const shield = ui.document.getElementById("remote-shield");
  assert.equal(shield.open, false);
  assert.equal(ui.captures.length, 1);

  await ui.chooseMode("walk");
  deviceReady = true;
  await ui.tick(1_000);
  assert.equal(shield.open, false);
  assert.equal(ui.captures.length, 2);
  assert.equal(ui.captures[1].connectionId, ui.robotSnapshot.connectionId);
  pushKeys(ui.captures[1]);
  pushKeys(ui.captures[1], "up");
  await settle();
  pushKeys(ui.captures[1]);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]]);
});

test("reconnecting RC003 re-arms the confirmed gait and ignores the old capture", async t => {
  let deviceReady = true;
  const ui = await renderer(t, {
    remote: true, initial: { remoteAutoRoute: true, walkMode: true, locomotionMode: "walk", gaitConfirmed: true, status: 2 },
    beforeCapture() { if (!deviceReady) throw new Error("RC003 disconnected"); },
  });
  const [first] = ui.captures;
  deviceReady = false;
  first.events.onmessage({ keys: [], sampledAt: Date.now(), error: "RC003 disconnected", deviceUnavailable: true });
  await settle();
  assert.equal(ui.document.getElementById("remote-shield").open, false);
  pushKeys(first);
  pushKeys(first, "up");
  assert.deepEqual(ui.moves, []);

  deviceReady = true;
  await ui.tick(1_000);
  assert.equal(ui.document.getElementById("remote-shield").open, false);
  const current = ui.captures.at(-1);
  assert.notEqual(current.captureId, first.captureId);
  pushKeys(current);
  pushKeys(current, "down");
  await settle();
  pushKeys(current);
  await settle();
  assert.deepEqual(ui.moves, [[-80, 0, 0], [0, 0, 0]]);
});

test("connecting Bumi waits for the active key diagnostic to release its capture", async t => {
  let finishDiagnostic;
  const robot = { id: "test-bumi", name: "Bumi", rssi: -50 };
  const ui = await renderer(t, {
    remote: true, scanDevices: [robot], initial: { connected: null, connectionId: null, remoteAutoRoute: true },
    beforeCaptureStop: () => new Promise(resolve => { finishDiagnostic = resolve; }),
  });
  await click(ui, "remote-diagnose");
  assert.equal(ui.captures[0].drive, false);
  await click(ui, "connect");
  assert.deepEqual(ui.captureStops, [ui.captures[0].captureId]);
  assert.equal(ui.captures.length, 1);
  finishDiagnostic();
  await settle();
  assert.equal(ui.captures.length, 2);
  assert.equal(ui.captures[1].drive, true);
  assert.equal(ui.document.getElementById("remote-shield").open, false);
});

test("returning to the real panel re-arms RC003 on the same link after focus loss", async t => {
  let focused = true;
  const ui = await renderer(t, { remote: true, initial: { remoteAutoRoute: true, locomotionMode: "walk", status: 2 } });
  ui.document.hasFocus = () => focused;
  assert.equal(ui.captures.length, 1);
  const [first] = ui.captures;
  pushKeys(first);
  pushKeys(first, "up");
  await settle();
  focused = false;
  ui.window.dispatchEvent(new Event("blur"));
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]]);
  focused = true;
  ui.window.dispatchEvent(new Event("focus"));
  await settle();
  assert.equal(ui.captures.length, 2);
  pushKeys(first);
  pushKeys(first, "up");
  const current = ui.captures[1];
  pushKeys(current);
  pushKeys(current, "down");
  await settle();
  pushKeys(current);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0], [-80, 0, 0], [0, 0, 0]]);
  await click(ui, "disconnect");
  assert.equal(ui.document.getElementById("connection-state").dataset.state, "offline");
});

test("the real panel keeps screen and RC003 motion ownership separate", async t => {
  const ui = await renderer(t, {
    remote: true, initial: { remoteAutoRoute: true, locomotionMode: "walk", gaitConfirmed: true, status: 2 },
  });
  const [remote] = ui.captures;
  pushKeys(remote);
  ui.press();
  await settle();
  pushKeys(remote, "down");
  pushKeys(remote);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0]]);
  assert.equal(ui.movementRequests[0].remoteCaptureId, undefined);
  ui.release();
  await settle();
  pushKeys(remote, "down");
  await settle();
  ui.release();
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0], [-80, 0, 0]]);
  assert.equal(ui.movementRequests[2].remoteCaptureId, remote.captureId);
  pushKeys(remote);
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 0, 0]);
});

test("older hosts without a connection ID retain manually armed RC003 directions", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { connectionId: undefined } });
  assert.equal(ui.captures.length, 0);
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushKeys(capture, "up");
  await settle();
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], [0, 0, 0]]);
});

function assertRemotePaused(ui, reason) {
  const control = id => ui.document.getElementById("remote-shield" + id);
  assert.equal(control("").open, true);
  assert.equal(control("-title").textContent, "遥控已暂停");
  assert.match(control("-status").textContent, reason);
  assert.equal(control("-close").textContent, "返回控制面板");
}

const stopped = [0, 0, 0];
const nonzero = axes => axes.some(value => value !== 0);

function classroomScene(robotX) {
  return { status: "ready", confidence: 0.96, robot: { x: robotX, y: 0.5 },
    headingPoint: { x: robotX + 0.05, y: 0.5 }, target: { x: 0.6, y: 0.5 }, approach: { x: 0.2, y: 0.5 },
    pathClear: true, turnClear: true, rearClear: true };
}
async function classroomRenderer(t, remote, classroom, capabilities = {}, pulseProfile) {
  const ui = await renderer(t, { remote, robotStatus: 2,
    initial: { sceneVisionVersion: 1, connectionId: "test-link", visionVersion: 2, ...capabilities }, classroom });
  for (const [id, value] of Object.entries({ width: 2, height: 2, greeting: 0.8, step: 0.2, turn: 20 })) {
    ui.document.getElementById("class-" + id).value = String(value);
  }
  await click(ui, "vision-toggle");
  if (pulseProfile) {
    const select = ui.document.getElementById("class-pulse-profile");
    assert.ok(select && !select.disabled && !select.hidden);
    select.value = pulseProfile;
    select.fire("change");
  }
  let capture;
  if (remote) {
    capture = await beginRemote(ui);
    pushKeys(capture);
  } else await ui.chooseMode("walk");
  const say = async phrase => {
    if (capture) pushVoice(capture, phrase);
    else {
      ui.document.getElementById("voice-command").value = phrase;
      ui.document.getElementById("voice-run").click();
    }
    await settle();
  };
  const tick = async ms => {
    // A real held remote keeps supplying neutral samples while speech is idle.
    for (let remaining = ms; remaining > 0; remaining -= 200) {
      if (capture) pushKeys(capture);
      await ui.tick(Math.min(remaining, 200));
    }
  };
  return { ...ui, say, capture, tick,
    scenes: () => ui.classroomRequests.filter(r => r.operation === "locateVision"),
    steps: () => ui.classroomRequests.filter(r => r.operation === "classroomStep"),
  };
}

function selectRoute(ui) {
  const field = ui.document.getElementById("class-route-plan");
  assert.ok(!field.checked && !field.disabled);
  assert.equal(ui.document.getElementById("class-route-plan-setting").hidden, false);
  field.checked = true;
  field.fire("change");
}

async function routeRenderer(t, classroom = {}, remote = false) {
  const ui = await classroomRenderer(t, remote, classroom, { singleFrameDirectionsVersion: 1 });
  selectRoute(ui);
  return ui;
}

const executableRouteCapabilities = {
  singleFrameDirectionsVersion: 1, singleFramePulseDirectionsVersion: 1,
};

function pulsePlan(...segments) {
  return {
    directions: [...segments.map(part => part.direction), "stop"],
    directionSteps: [...segments.map(part => part.count), null],
    pulseDirections: segments,
  };
}

function straightRoute() {
  return pulsePlan({ direction: "forward", count: 2 });
}

async function classroomVoiceRoute(t, capabilities = {}, pulseDirections = straightRoute) {
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    classroom: { uncalibrated: true, pulseDirections },
    initial: {
      ...executableRouteCapabilities, sceneVisionVersion: 1, visionVersion: 2,
      remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
      remoteClassroomVoiceStepVersion: 1, remoteClassroomVoiceRouteVersion: 1,
      locomotionMode: "walk", gaitConfirmed: true, status: 2, ...capabilities,
    },
  });
  const [capture] = ui.captures;
  assert.ok(capture?.background, "the classroom is using the automatic RC003 capture");
  pushClassroomKeys(capture);
  await click(ui, "vision-toggle");
  const toggle = ui.document.getElementById("class-remote-voice-step");
  assert.equal(toggle.disabled, false);
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  assert.deepEqual(ui.voiceStepUpdates, [true]);
  return { ui, capture };
}

test("the Xiaomi classroom target prompt runs the same single-photo plan as the walk button", async t => {
  const { ui, capture } = await classroomVoiceRoute(t);
  const targetCommand = "走到灭火器的旁边。";
  const route = { voiceStep: true, voiceRoute: true };
  assert.equal(ui.document.getElementById("class-route-plan").checked, true);

  pushVoice(capture, targetCommand, { voiceStep: true });
  for (const phrase of ["你好", "跟着老师", "不要走到灭火器旁边", "走到灭火器旁边吗？", "走到灭火器旁边，然后后退"]) {
    pushVoice(capture, phrase, route);
  }
  pushVoice(capture, targetCommand, { ...route, sampledAt: Date.now() - 2_000 });
  await settle();
  assert.deepEqual(ui.classroomRequests, []);
  assert.deepEqual(ui.guidanceRequests, []);

  const baseline = ui.videoFramesRequested();
  pushVoice(capture, targetCommand, route);
  const voiceId = capture.lastVoiceId;
  await settle();
  for (let elapsed = 0; elapsed < 3000; elapsed += 200) {
    pushClassroomKeys(capture);
    await ui.tick(200);
  }
  const plans = ui.classroomRequests.filter(req => req.operation === "locateVision");
  assert.equal(plans.length, 1);
  assert.equal(ui.videoFramesRequested() - baseline, 1);
  assert.deepEqual(plans[0].inspection, {
    target: "灭火器", calibratedFloor: false, directionsOnly: true, pulseDirections: true,
  });
  const [begin] = ui.classroomRequests.filter(req => req.operation === "beginClassroom");
  assert.equal(begin.captureId, capture.captureId);
  assert.equal(begin.voiceId, voiceId);
  assert.equal(begin.connectionId, "test-link");
  assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep")
    .map(req => [req.taskId, req.action, req.sequence]), [
    [begin.taskId, "forward", 1], [begin.taskId, "forward", 2],
  ]);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves.filter(nonzero), []);

  const requestCount = ui.classroomRequests.length;
  pushVoice(capture, targetCommand, { ...route, voiceId });
  await settle();
  assert.equal(ui.classroomRequests.length, requestCount, "a spoken route is not replayed");
});

for (const scenario of ["single-photo disabled", "older host", "camera closed", "window unfocused", "console closed"]) {
  test(`the Xiaomi classroom target prompt stays still with ${scenario}`, async t => {
    const { ui, capture } = await classroomVoiceRoute(t,
      scenario === "older host" ? { remoteClassroomVoiceRouteVersion: undefined } : {});
    if (scenario === "single-photo disabled") {
      const mode = ui.document.getElementById("class-route-plan");
      mode.checked = false;
      mode.fire("change");
    }
    if (scenario === "camera closed") await click(ui, "vision-toggle");
    if (scenario === "window unfocused" || scenario === "console closed") {
      ui.document.hasFocus = () => false;
      ui.window.fire("blur");
    }
    if (scenario === "console closed") {
      ui.document.hidden = true;
      ui.document.fire("visibilitychange");
      ui.window.fire("bumi:console-hidden");
    }
    pushVoice(capture, "走到灭火器的旁边。", { voiceStep: true, voiceRoute: true });
    await settle();
    assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep" || req.operation === "locateVision"), []);
    assert.deepEqual(ui.guidanceRequests, []);
    assert.deepEqual(ui.moves.filter(nonzero), []);
  });
}

const modelRouteSample = { voiceStep: true, voiceRoute: true };
const modelRouteCapabilities = { remoteClassroomVoiceRouteVersion: 2 };
test("foreground RC003 gestures and gait commands use their original action without camera or visual planning", async t => {
  const { ui, capture } = await classroomVoiceRoute(t, { ...modelRouteCapabilities, remoteVoiceContinue: true, remoteVoiceGestures: true });
  await click(ui, "vision-toggle");
  const mode = ui.document.getElementById("class-route-plan");
  mode.checked = false;
  mode.fire("change");
  for (const [phrase, action] of [["小布米：挥手。", "wave"], ["进入行走模式吧！", "walk"]]) {
    pushClassroomKeys(capture);
    pushVoice(capture, phrase, { voiceStep: true, voicePosture: true });
    await settle();
    assert.equal(ui.actions.filter(item => item === action).length, 1);
    assert.equal(ui.document.getElementById("remote-transcript").textContent, "遥控器识别：" + phrase);
  }
  assert.equal(ui.classroomRequests.filter(req => req.operation === "locateVision").length, 0);
  assert.deepEqual(ui.guidanceRequests, []);
});
test("a foreground RC003 shows complete dictation and runs a single addressed step with single-photo planning off", async t => {
  const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities);
  const plan = ui.document.getElementById("class-route-plan");
  plan.checked = false;
  plan.fire("change");
  const draft = ui.document.getElementById("voice-command");
  draft.value = "问题：";
  const ordinary = "今天深圳的天气多少度？";
  pushVoice(capture, ordinary, { voiceStep: true, voiceDictation: true });
  pushVoice(capture, ordinary, { voiceStep: true, voiceDictation: true, voiceId: capture.lastVoiceId });
  await settle();
  assert.equal(draft.value, "问题：" + ordinary);
  assert.equal(ui.document.getElementById("remote-transcript").textContent, "遥控器识别：" + ordinary);
  assert.deepEqual(ui.guidanceRequests, []);
  const command = "小布米，向前走一步。";
  pushVoice(capture, command, { voiceStep: true, voiceForwardStep: true });
  await settle();
  const first = ui.guidanceRequests[0];
  assert.equal(first.direction, "forward");
  assert.equal(first.voiceId, capture.lastVoiceId);
  assert.equal(draft.value, "问题：" + ordinary);
  assert.equal(ui.document.getElementById("remote-transcript").textContent, "遥控器识别：" + command);
  await ui.tick(200);
  pushVoice(capture, "小布米，停下来", { voiceStep: true, voiceStop: true });
  await settle();
  await ui.tick(200);
  assert.equal(ui.guidanceRequests.at(-1).direction, undefined);
  assert.ok(ui.guidanceRequests.filter(req => req.direction).every(req => req.pressId === first.pressId));
  assert.equal(ui.classroomRequests.filter(req => req.operation === "locateVision").length, 0);
});
const spokenInspection = (spokenInstruction) => ({
  spokenInstruction, calibratedFloor: false, directionsOnly: true, pulseDirections: true,
});

test("the Xiaomi model route sends the full spoken destination, then executes only the validated plan", async t => {
  const spoken = "沿着左边的空地走，绕开椅子，停在红色箱子前大约一米。";
  const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities, ({ inspection }) => {
    assert.equal(inspection.spokenInstruction, spoken);
    return pulsePlan({ direction: "left", count: 1 }, { direction: "forward", count: 2 });
  });
  const baseline = ui.videoFramesRequested();
  pushVoice(capture, spoken, modelRouteSample);
  const voiceId = capture.lastVoiceId;
  await settle();
  for (let elapsed = 0; elapsed < 4200; elapsed += 200) {
    pushClassroomKeys(capture);
    await ui.tick(200);
  }
  const [plan, ...extraPlans] = ui.classroomRequests.filter(req => req.operation === "locateVision");
  assert.equal(extraPlans.length, 0);
  assert.deepEqual(plan.inspection, spokenInspection(spoken));
  assert.equal(ui.videoFramesRequested() - baseline, 1);
  const [begin] = ui.classroomRequests.filter(req => req.operation === "beginClassroom");
  assert.equal(begin.captureId, capture.captureId);
  assert.equal(begin.voiceId, voiceId);
  assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep")
    .map(req => [req.taskId, req.action, req.sequence]), [
    [begin.taskId, "left", 1], [begin.taskId, "forward", 2], [begin.taskId, "forward", 3],
  ]);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves.filter(nonzero), []);

  const requestCount = ui.classroomRequests.length;
  pushVoice(capture, spoken, { ...modelRouteSample, voiceId });
  await settle();
  assert.equal(ui.classroomRequests.length, requestCount, "the completed model route cannot be replayed");
});

test("the Xiaomi model route can walk a bounded estimate and show its limits", async t => {
  const spoken = "走到灭火器的10厘米处。";
  const reason = "地面反光，先按估算前进一步，当前画面无法确认 10 厘米的停靠距离。";
  const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities, ({ inspection }) => {
    assert.equal(inspection.spokenInstruction, spoken);
    return { ...pulsePlan({ direction: "forward", count: 1 }), reason };
  });
  pushVoice(capture, spoken, modelRouteSample);
  await settle();
  for (let elapsed = 0; elapsed < 2000; elapsed += 200) {
    pushClassroomKeys(capture);
    await ui.tick(200);
  }

  const plans = ui.classroomRequests.filter(req => req.operation === "locateVision");
  assert.equal(plans.length, 1);
  assert.deepEqual(plans[0].inspection, spokenInspection(spoken));
  assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep")
    .map(req => [req.action, req.sequence]), [["forward", 1]]);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.ok(ui.document.getElementById("voice-status").textContent.includes(reason));
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

for (const [spoken, reason] of [
  ["走到灭火器的10厘米处。", "无法仅从这一张画面确认 10 厘米的停靠距离。"],
  ["向前走一步", "前方通路被遮挡。"],
  ["你好", "没有发出行走指令。"],
  ["不要走到灭火器旁边。", "没有发出行走指令。"],
  ["能走到灭火器旁边吗？", "没有发出行走指令。"],
]) {
  test(`the Xiaomi model route passes through ${spoken} and honors a no-route decision`, async t => {
    const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities, () => ({
      directions: [], directionSteps: [], pulseDirections: [], reason,
    }));
    pushVoice(capture, spoken, modelRouteSample);
    await settle();
    const plans = ui.classroomRequests.filter(req => req.operation === "locateVision");
    assert.equal(plans.length, 1);
    assert.deepEqual(plans[0].inspection, spokenInspection(spoken));
    assert.ok(ui.document.getElementById("voice-status").textContent.includes(reason));
    assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep"), []);
    assert.deepEqual(ui.guidanceRequests, []);
    assert.deepEqual(ui.moves.filter(nonzero), []);
  });
}

test("stopping a Xiaomi model route while planning discards a later validated plan", async t => {
  let finishPlan;
  const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities,
    () => new Promise(resolve => { finishPlan = resolve; }));
  pushVoice(capture, "走到灭火器的10厘米处。", modelRouteSample);
  await settle();
  assert.equal(typeof finishPlan, "function", "the model request reached the planner");
  await click(ui, "classroom-stop");
  finishPlan(straightRoute());
  await settle();
  assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep"), []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

test("a Xiaomi model route exceeding the movement limit cannot release even its first pulse", async t => {
  const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities,
    () => pulsePlan({ direction: "left", count: 1 }, { direction: "forward", count: 10 }));
  pushVoice(capture, "从左侧绕过去，停在前方的纸箱附近。", modelRouteSample);
  await settle();
  assert.equal(ui.classroomRequests.filter(req => req.operation === "locateVision").length, 1);
  assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep"), []);
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

for (const scenario of ["single-photo disabled", "camera closed", "window unfocused"]) {
  test(`the Xiaomi model route does not plan or move with ${scenario}`, async t => {
    const { ui, capture } = await classroomVoiceRoute(t, modelRouteCapabilities);
    if (scenario === "single-photo disabled") {
      const mode = ui.document.getElementById("class-route-plan");
      mode.checked = false;
      mode.fire("change");
    }
    if (scenario === "camera closed") await click(ui, "vision-toggle");
    if (scenario === "window unfocused") {
      ui.document.hasFocus = () => false;
      ui.window.fire("blur");
    }
    pushVoice(capture, "走到灭火器的10厘米处。", modelRouteSample);
    await settle();
    assert.deepEqual(ui.classroomRequests.filter(req => req.operation === "classroomStep" || req.operation === "locateVision"), []);
    assert.deepEqual(ui.guidanceRequests, []);
    assert.deepEqual(ui.moves.filter(nonzero), []);
  });
}

async function executableRouteRenderer(t, pulseDirections, capabilities = executableRouteCapabilities) {
  const ui = await classroomRenderer(t, false, {
    uncalibrated: true, pulseDirections, directions: () => ["forward", "stop"],
  }, capabilities);
  const button = ui.document.getElementById("class-route-walk");
  const enabledByDefault = capabilities.singleFramePulseDirectionsVersion === 1;
  assert.equal(ui.document.getElementById("class-route-plan").checked, enabledByDefault);
  assert.equal(button.hidden, !enabledByDefault);
  const input = ui.document.getElementById("voice-command");
  input.value = "走到白色垃圾桶旁边";
  input.fire("input");
  for (const id of ["width", "height", "step", "left", "turn"]) ui.document.getElementById("class-" + id).value = "";
  return ui;
}

test("single-photo execution takes one photo and issues every planned pulse once, without replanning", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  assert.equal(ui.document.getElementById("voice-run").textContent, "预览走法");
  assert.deepEqual(ui.classroomRequests, []);
  const baseline = ui.videoFramesRequested();
  await click(ui, "class-route-walk");
  ui.document.getElementById("class-route-walk").click();
  await ui.tick(3000);
  assert.equal(ui.videoFramesRequested() - baseline, 1);
  assert.equal(ui.scenes().length, 1);
  const [request] = ui.scenes();
  assert.deepEqual(request.inspection, { target: "白色垃圾桶", calibratedFloor: false, directionsOnly: true, pulseDirections: true });
  assert.equal(request.singleFrameRoute, undefined);
  assert.deepEqual(ui.steps().map(step => [step.action, step.sequence]), [["forward", 1], ["forward", 2]]);
  const begins = ui.classroomRequests.filter(r => r.operation === "beginClassroom");
  assert.equal(begins.length, 1);
  assert.equal(begins[0].connectionId, "test-link");
  assert.ok(ui.steps().every(s => s.taskId === begins[0].taskId));
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
});

test("a pet route uses a fresh built-in camera frame for the named target", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  const robotCamera = { label: "Bumi 内置摄像头" };
  let pushFrame;
  ui.window.__keepworkRobotCamera = {
    current: () => robotCamera,
    async open(onFrame) {
      pushFrame = onFrame;
      onFrame("initial-robot-frame");
      return () => {};
    },
  };
  ui.window.__keepworkRobotCameraNotify(robotCamera);
  await settle();
  ui.window.fire("bumi:pet-route", { detail: { target: "灭火器", connection: "old-link" } });
  await settle();
  assert.equal(pushFrame, undefined);
  const toggle = ui.document.getElementById("class-route-plan");
  toggle.checked = false;
  toggle.fire("change");
  ui.window.fire("bumi:pet-route", { detail: { target: "灭火器", connection: "test-link" } });
  await settle();
  assert.equal(pushFrame, undefined);
  assert.match(ui.document.getElementById("voice-status").textContent, /已选择逐步观察/);
  toggle.checked = true;
  toggle.fire("change");
  ui.window.fire("bumi:pet-route", { detail: { target: "灭火器", connection: "test-link" } });
  await ui.tick(150);
  assert.equal(typeof pushFrame, "function");
  assert.deepEqual(ui.scenes(), []);
  pushFrame("fresh-robot-frame");
  await ui.tick(3000);
  const [request] = ui.scenes();
  assert.deepEqual(request.inspection, { target: "灭火器", calibratedFloor: false, directionsOnly: true, pulseDirections: true });
  assert.equal(request.searchView, "dominant");
  assert.deepEqual(ui.steps().map(step => step.action), ["forward", "forward"]);
});

test("a pet stop discards a late plan from the built-in camera", async t => {
  let finishPlan;
  const ui = await executableRouteRenderer(t, () => new Promise(resolve => { finishPlan = resolve; }));
  const robotCamera = { label: "Bumi 内置摄像头" };
  let pushFrame;
  ui.window.__keepworkRobotCamera = {
    current: () => robotCamera,
    async open(onFrame) {
      pushFrame = onFrame;
      onFrame("initial-robot-frame");
      return () => {};
    },
  };
  ui.window.__keepworkRobotCameraNotify(robotCamera);
  await settle();
  ui.window.fire("bumi:pet-route", { detail: { target: "灭火器", connection: "test-link" } });
  await ui.tick(150);
  pushFrame("fresh-robot-frame");
  await ui.tick(150);
  assert.equal(typeof finishPlan, "function");
  ui.window.fire("bumi:pet-route", { detail: { stop: true } });
  await settle();
  finishPlan(straightRoute());
  await ui.tick(3000);
  assert.deepEqual(ui.steps(), []);
  assert.ok(ui.classroomRequests.some(request => request.operation === "classroomStop"));
});

const petRouteId = "14da60ca-4edc-46d1-ba2d-5148bf9c6b72";

async function hiddenPetRoute(t, pulseDirections, snapshot = {}, options = {}, manualCamera = false) {
  const acknowledged = new Set();
  const ui = await renderer(t, {
    hiddenAtStart: !manualCamera,
    initial: {
      ...executableRouteCapabilities, sceneVisionVersion: 1, visionVersion: 2, connectionId: "test-link",
      transport: "wifi", walkMode: true, locomotionMode: "walk", status: 2, gaitConfirmed: true, ...snapshot,
    },
    classroom: { uncalibrated: true, pulseDirections, mediaDevices: {
      // A hidden webview can wait for visibility before exposing local devices.
      enumerateDevices: () => new Promise(() => {}),
      getUserMedia: () => { throw new Error("the pet must use Bumi's camera"); },
    }, ackPetRoute({ petRouteId }) {
      if (acknowledged.has(petRouteId)) throw new Error("已领取本次任务");
      acknowledged.add(petRouteId);
    }, ...options },
  });
  const camera = { label: "Bumi 内置摄像头" };
  let frame;
  let opens = 0;
  let closes = 0;
  ui.window.__keepworkRobotCamera = {
    current: () => camera,
    async open(onFrame) {
      opens++;
      frame = onFrame;
      if (!options.delayedCamera) onFrame("initial-robot-frame");
      return () => { closes++; };
    },
  };
  ui.window.__keepworkRobotCameraNotify(camera);
  await settle();
  if (manualCamera) {
    ui.document.getElementById("vision-device").value = "bumi-robot";
    await click(ui, "vision-toggle");
  }
  return {
    ...ui,
    cameraCalls: () => ({ opens, closes }),
    send(overrides = {}) {
      ui.window.fire("bumi:pet-route", { detail: { target: "灭火器", connection: "test-link", petRouteId, ...overrides } });
    },
    freshFrame() {
      assert.equal(typeof frame, "function", "the hidden planner subscribed to the built-in camera");
      frame("fresh-robot-frame");
    },
    requests(operation) { return ui.classroomRequests.filter(req => req.operation === operation); },
    async advance(ms) { for (let elapsed = 0; elapsed < ms; elapsed += 100) await ui.tick(100); },
  };
}

test("a hidden pet destination route takes a new robot frame and dispatches its validated turn and steps once", async t => {
  const ui = await hiddenPetRoute(t, () => pulsePlan({ direction: "left", count: 1 }, { direction: "forward", count: 2 }));
  assert.ok(ui.document.hidden && !ui.document.hasFocus());
  ui.send({ connection: "previous-link", petRouteId: "previous-grant" });
  await ui.advance(100);
  assert.deepEqual(ui.requests("beginClassroom"), []);
  ui.send();
  await ui.advance(200);
  ui.send(); // A duplicate delivery must never start a second route.
  assert.deepEqual(ui.requests("locateVision"), []);
  ui.window.fire("blur");
  ui.document.fire("visibilitychange");
  ui.freshFrame();
  await ui.advance(4000);
  const began = ui.requests("beginClassroom");
  assert.equal(began.length, 1);
  assert.equal(began[0].petRouteId, petRouteId);
  const plans = ui.requests("locateVision");
  assert.equal(plans.length, 1);
  assert.equal(plans[0].inspection.target, "灭火器");
  assert.equal(plans[0].searchView, "dominant");
  assert.deepEqual(ui.requests("classroomStep").map(req => [req.taskId, req.action, req.sequence]),
    [[began[0].taskId, "left", 1], [began[0].taskId, "forward", 2], [began[0].taskId, "forward", 3]]);
  assert.ok(ui.requests("classroomStep").every(req => req.petRouteId === petRouteId));
  assert.equal(ui.requests("endClassroom").length, 1);
  const statuses = ui.requests("petRouteStatus").filter(req => req.petRouteId === petRouteId);
  assert.ok(statuses.some(req => !req.done && req.message));
  assert.equal(statuses.at(-1).done, true);
  assert.deepEqual(ui.cameraCalls(), { opens: 1, closes: 1 });
  assert.ok(ui.document.hidden && !ui.document.hasFocus());
});

test("pet navigation reuses a user-opened robot camera and leaves it running", async t => {
  const ui = await hiddenPetRoute(t, () => pulsePlan({ direction: "forward", count: 1 }), {}, {
    mediaDevices: { enumerateDevices: async () => [] },
  }, true);
  assert.deepEqual(ui.cameraCalls(), { opens: 1, closes: 0 });
  ui.send();
  await ui.advance(200);
  ui.document.hidden = true;
  ui.document.fire("visibilitychange");
  ui.freshFrame();
  await ui.advance(4000);
  assert.equal(ui.requests("locateVision").length, 1);
  assert.equal(ui.requests("classroomStep").length, 1);
  assert.equal(ui.requests("petRouteStatus").at(-1).done, true);
  assert.deepEqual(ui.cameraCalls(), { opens: 1, closes: 0 });
  await click(ui, "vision-toggle");
  assert.deepEqual(ui.cameraCalls(), { opens: 1, closes: 1 });
});

for (const reply of ["clear", "blocked", "wrong count", "turn"]) {
  test(`a hidden pet forward count uses one photo and handles a ${reply} plan`, async t => {
    const ui = await hiddenPetRoute(t, () => reply === "blocked"
      ? { directions: [], directionSteps: [], pulseDirections: [], reason: "通路中有椅腿" }
      : pulsePlan({ direction: reply === "turn" ? "left" : "forward", count: reply === "wrong count" ? 2 : 3 }),
    { singleFrameForwardCountVersion: 1 });
    ui.send({ target: undefined, forwardSteps: 3 });
    await ui.advance(200);
    ui.freshFrame();
    await ui.advance(6000);
    const frames = ui.requests("locateVision");
    assert.equal(frames.length, 1);
    assert.equal(frames[0].searchView, "dominant");
    assert.equal(frames[0].inspection.forwardSteps, 3);
    assert.deepEqual(ui.requests("classroomStep").map(({ action, sequence }) => [action, sequence]),
      reply === "clear" ? [["forward", 1], ["forward", 2], ["forward", 3]] : []);
    assert.equal(ui.requests("petRouteStatus").at(-1).done, true);
  });
}

for (const interruption of ["pet stop", "robot disconnect", "camera loss"]) {
  test(`a hidden pet destination route discards the late plan after ${interruption}`, async t => {
    let resolvePlan;
    const ui = await hiddenPetRoute(t, () => new Promise(resolve => { resolvePlan = resolve; }));
    ui.send();
    await ui.advance(200);
    ui.freshFrame();
    await ui.advance(200);
    assert.equal(typeof resolvePlan, "function");
    if (interruption === "pet stop") ui.window.fire("bumi:pet-route", { detail: { stop: true, petRouteId } });
    if (interruption === "robot disconnect") ui.emit("bumi:disconnected", { id: "test-bumi", connectionId: "test-link" });
    if (interruption === "camera loss") ui.window.__keepworkRobotCameraNotify(null);
    await settle();
    resolvePlan(straightRoute());
    await ui.advance(3000);
    assert.deepEqual(ui.requests("classroomStep"), []);
  });
}

test("a hidden pet destination route refuses an unconfirmed walking gait", async t => {
  const ui = await hiddenPetRoute(t, straightRoute, { gaitConfirmed: false });
  ui.send();
  await ui.advance(1000);
  assert.deepEqual(ui.requests("beginClassroom"), []);
  assert.deepEqual(ui.requests("locateVision"), []);
  assert.deepEqual(ui.requests("classroomStep"), []);
  assert.match(ui.requests("petRouteStatus").at(-1)?.message ?? "", /步态|行走模式/);
});

test("a rejected native pet authorization cannot start hidden planning or movement", async t => {
  const ui = await hiddenPetRoute(t, straightRoute, {}, { ackPetRoute() { throw new Error("已过期"); } });
  ui.send();
  await ui.advance(1000);
  assert.equal(ui.requests("ackPetRoute").length, 1);
  assert.deepEqual(ui.requests("beginClassroom"), []);
  assert.deepEqual(ui.requests("locateVision"), []);
  assert.deepEqual(ui.requests("classroomStep"), []);
});

test("an older pet event without native route authorization stays foreground-only", async t => {
  const ui = await hiddenPetRoute(t, straightRoute);
  ui.send({ petRouteId: undefined });
  await ui.advance(9000);
  assert.deepEqual(ui.requests("ackPetRoute"), []);
  assert.deepEqual(ui.requests("beginClassroom"), []);
  assert.deepEqual(ui.requests("locateVision"), []);
  assert.deepEqual(ui.requests("classroomStep"), []);
});

test("a hidden pet route waits for real camera geometry when the first Wi-Fi image is delayed", async t => {
  const ui = await hiddenPetRoute(t, straightRoute, {}, { delayedCamera: true });
  ui.send();
  await ui.advance(400);
  assert.deepEqual(ui.requests("beginClassroom"), []);
  ui.freshFrame();
  await ui.advance(150);
  ui.freshFrame();
  await ui.advance(3000);
  assert.equal(ui.requests("locateVision").length, 1);
  assert.deepEqual(ui.requests("classroomStep").map(step => step.action), ["forward", "forward"]);
});

test("a blocked robot write reports the error in the pet and never attempts the next route step", async t => {
  const ui = await hiddenPetRoute(t, straightRoute, {}, {
    step() { throw new Error("机器人运动指令写入失败。"); },
  });
  ui.send();
  await ui.advance(200);
  ui.freshFrame();
  await ui.advance(3000);
  assert.equal(ui.requests("classroomStep").length, 1);
  const result = ui.requests("petRouteStatus").at(-1);
  assert.equal(result?.done, true);
  assert.match(result.message, /运动指令写入失败/);
});

test("the Bumi settings renderer ignores native desktop pet forward commands", async t => {
  const ui = await classroomRenderer(t, false, {}, { walkContinueVersion: 1 });
  assert.equal(ui.document.getElementById("class-walk-continue").checked, true);
  ui.window.fire("bumi:pet-route", { detail: { forwardStep: true, connection: "old-link" } });
  await settle();
  assert.deepEqual(ui.steps(), []);
  ui.window.fire("bumi:pet-route", { detail: { forwardStep: true, connection: "test-link" } });
  ui.window.fire("bumi:pet-route", { detail: { forwardStep: true, connection: "test-link" } });
  await ui.tick(2500);
  assert.deepEqual(ui.steps(), []);
  assert.deepEqual(ui.scenes(), []);
});

test("preview remains read-only when executable routes are supported", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  await click(ui, "voice-run");
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
  assert.equal(ui.scenes()[0].inspection.directionsOnly, true);
});

test("a 5 cm stand-off cannot use a single-photo preview or walk", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  await click(ui, "voice-run");
  const command = ui.document.getElementById("voice-command");
  command.value = "走到距离灭火器5厘米处。";
  command.fire("input");
  for (const id of ["voice-run", "class-route-walk"]) {
    await click(ui, id);
    assert.match(ui.document.getElementById("voice-status").textContent, /单图无法可靠核对 0.05 米/);
  }
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
  const singlePhoto = ui.document.getElementById("class-route-plan");
  singlePhoto.checked = false;
  singlePhoto.fire("change");
  await click(ui, "voice-run");
  assert.match(ui.document.getElementById("voice-status").textContent, /标定固定摄像头的地面/);
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
});

test("single-photo distance commands distinguish straight travel from a named stand-off", async t => {
  const ui = await executableRouteRenderer(t, straightRoute, { ...executableRouteCapabilities, ...modelRouteCapabilities });
  const command = ui.document.getElementById("voice-command");
  for (const [phrase, expected] of [
    ["走到2米处", "沿当前朝向直行约 2 米并停下"],
    ["走到灭火器0.8米旁边", "走到距离灭火器约 0.8 米的位置"],
  ]) {
    command.value = phrase;
    command.fire("input");
    await click(ui, "class-route-walk");
    await ui.tick(3000);
    assert.equal(ui.scenes().at(-1).inspection.spokenInstruction, expected);
  }
  assert.deepEqual(ui.steps().map(step => step.action), ["forward", "forward", "forward", "forward"]);
});

test("single-photo straight distance rejects a route beyond the requested range", async t => {
  const ui = await executableRouteRenderer(t, straightRoute, { ...executableRouteCapabilities, ...modelRouteCapabilities });
  const command = ui.document.getElementById("voice-command");
  command.value = "走到0.4米旁边";
  command.fire("input");
  await click(ui, "class-route-walk");
  await ui.tick(3000);
  assert.deepEqual(ui.steps(), []);
  assert.match(ui.document.getElementById("voice-status").textContent, /超出指定的直行范围/);
});

test("progressive stand-off uses calibrated geometry and rejects a distance smaller than the step", async t => {
  let robotX = 0.25;
  const ui = await classroomRenderer(t, false, { observe: () => ({
    ...classroomScene(robotX), approach: { x: 0.35, y: 0.5 },
  }), step: request => { if (request.action === "forward") robotX = 0.35; } });
  await ui.say("走到距离灭火器5厘米处。");
  assert.match(ui.document.getElementById("voice-status").textContent, /小于当前档位的一步距离/);
  assert.deepEqual(ui.classroomRequests, []);
  await ui.say("走到距离灭火器50厘米处。");
  await ui.tick(3000);
  assert.equal(ui.scenes()[0].sceneTarget, "灭火器");
  assert.equal(ui.scenes()[0].sceneScale.greetingM, 0.5);
  assert.equal(ui.scenes().length, 2);
  assert.deepEqual(ui.steps().map(step => step.action), ["forward"]);
  assert.match(ui.document.getElementById("voice-status").textContent, /地面标定估算距离约 0.50 米/);
});

test("an unknown pulse route shows the planning reason and issues no motion", async t => {
  const ui = await executableRouteRenderer(t, () => ({
    directions: [], directionSteps: [], pulseDirections: [], reason: "剩余通路不足一步",
  }));
  await click(ui, "voice-run");
  assert.match(ui.document.getElementById("voice-status").textContent, /剩余通路不足一步/);
  await click(ui, "class-route-walk");
  assert.match(ui.document.getElementById("voice-status").textContent, /剩余通路不足一步/);
  assert.deepEqual(ui.steps(), []);
});

test("a fresh local preview dispatches its displayed pulses with no second photo or plan", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  const command = ui.document.getElementById("voice-command");
  const original = command.value;
  const baseline = ui.videoFramesRequested();
  await click(ui, "voice-run");
  assert.equal(command.value, original);
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
  const [preview] = ui.scenes();
  assert.equal(preview.inspection.pulseDirections, true);
  assert.match(ui.document.getElementById("voice-status").textContent, /直走.*2.*停下/);
  assert.equal(ui.videoFramesRequested() - baseline, 1);
  await click(ui, "class-route-walk");
  await ui.tick(3000);
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.videoFramesRequested() - baseline, 1);
  assert.deepEqual(ui.steps().map(s => s.action), ["forward", "forward"]);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
});

for (const change of ["timeout", "new target", "new connection", "manual movement", "camera restart", "stop"]) {
  test(`single-photo walking obtains a new plan after ${change} invalidates the preview`, async t => {
    let plans = 0;
    const ui = await executableRouteRenderer(t, () => ++plans === 1
      ? pulsePlan({ direction: "left", count: 1 })
      : pulsePlan({ direction: "right", count: 1 }));
    await click(ui, "voice-run");
    assert.deepEqual(ui.steps(), []);
    if (change === "timeout") await ui.tick(16_000);
    if (change === "new target") {
      const input = ui.document.getElementById("voice-command");
      input.value = "走到讲台旁边";
      input.fire("input");
    }
    if (change === "new connection") {
      ui.robotSnapshot.connectionId = "another-connection";
      await ui.chooseMode("walk");
    }
    if (change === "manual movement") {
      ui.press();
      await settle();
      ui.release();
      await settle();
      assert.ok(ui.moves.some(axes => nonzero(axes)));
    }
    if (change === "camera restart") {
      await click(ui, "vision-toggle");
      await click(ui, "vision-toggle");
    }
    if (change === "stop") await click(ui, "stop-move");
    await click(ui, "class-route-walk");
    await ui.tick(1500);
    assert.equal(ui.scenes().length, 2);
    assert.deepEqual(ui.steps().map(s => s.action), ["right"]);
  });
}

test("single-photo execution consumes the preview once", async t => {
  let plans = 0;
  const ui = await executableRouteRenderer(t, () => ++plans === 1
    ? pulsePlan({ direction: "left", count: 1 })
    : pulsePlan({ direction: "right", count: 1 }));
  await click(ui, "voice-run");
  await click(ui, "class-route-walk");
  await ui.tick(1000);
  await click(ui, "class-route-walk");
  await ui.tick(1000);
  assert.equal(ui.scenes().length, 2);
  assert.deepEqual(ui.steps().map(s => s.action), ["left", "right"]);
});

test("single-photo signals preserve turn and step counts without measured angles or scale", async t => {
  const ui = await executableRouteRenderer(t, () =>
    pulsePlan({ direction: "right", count: 2 }, { direction: "forward", count: 2 }));
  await click(ui, "class-route-walk");
  await ui.tick(4000);
  assert.deepEqual(ui.steps().map(s => s.action), ["right", "right", "forward", "forward"]);
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.scenes()[0].inspection.calibratedFloor, false);
});

for (const floor of ["saved", "partially calibrated"]) {
  test(`a pulse-only host previews and walks from one raw photo on a ${floor} floor`, async t => {
    const ui = await classroomRenderer(t, false, { pulseDirections: straightRoute }, {
      singleFramePulseDirectionsVersion: 1, sceneVisionVersion: undefined,
    });
    if (floor === "partially calibrated") {
      await click(ui, "vision-calibrate");
      const overlay = ui.document.getElementById("vision-overlay");
      overlay.getBoundingClientRect = () => ({ left: 0, top: 0, width: 320, height: 240 });
      overlay.fire("click", { clientX: 14, clientY: 18 });
      assert.match(ui.document.getElementById("vision-corner-hint").textContent, /2\/4/);
    }
    ui.document.getElementById("voice-command").value = "走到白色垃圾桶旁边";
    await click(ui, "voice-run");
    assert.deepEqual(ui.steps(), []);
    await click(ui, "class-route-walk");
    await ui.tick(1600);
    assert.deepEqual(ui.encodedFrameSizes, [[640, 480]], "original camera dimensions, without the overhead floor projection");
    assert.equal(ui.scenes().length, 1);
    assert.equal(ui.scenes()[0].inspection.calibratedFloor, false);
    assert.deepEqual(ui.steps().map(r => r.action), ["forward", "forward"]);
  });
}

test("single-photo walking from an onboard camera uses robot-relative directions", async t => {
  const ui = await renderer(t, {
    robotStatus: 2,
    initial: { ...executableRouteCapabilities, sceneVisionVersion: 1, searchViewVersion: 1, connectionId: "test-link" },
    classroom: { uncalibrated: true, pulseDirections: () => pulsePlan({ direction: "left", count: 1 }, { direction: "forward", count: 1 }) },
  });
  const onFrame = await openForwardBoxCamera(ui);
  ui.document.getElementById("voice-command").value = "走到白色垃圾桶旁边";
  await click(ui, "class-route-walk");
  onFrame("frame-1");
  await settle();
  await ui.tick(750);
  await ui.tick(750);
  const queries = ui.classroomRequests.filter(r => r.operation === "locateVision");
  assert.equal(queries.length, 1);
  assert.equal(queries[0].searchView, "dominant");
  assert.equal(queries[0].inspection.calibratedFloor, false);
  assert.deepEqual(ui.classroomRequests.filter(r => r.operation === "classroomStep").map(r => r.action), ["left", "forward"]);
});

for (const version of [undefined, 2]) {
  test(`single-photo execution requires the pulse contract with old or unknown version ${version}`, async t => {
    const ui = await executableRouteRenderer(t, straightRoute, {
      singleFrameDirectionsVersion: 1, singleFrameEstimatedStepVersion: 1,
      singleFrameRouteVersion: 1, singleFramePulseDirectionsVersion: version,
    });
    const button = ui.document.getElementById("class-route-walk");
    assert.ok(button.disabled || button.hidden);
    button.fire("click");
    await settle();
    assert.deepEqual(ui.classroomRequests, []);
    selectRoute(ui);
    await click(ui, "voice-run");
    assert.equal(ui.scenes()[0].inspection.directionsOnly, true);
    assert.equal(ui.scenes()[0].inspection.pulseDirections, undefined);
    assert.deepEqual(ui.steps(), []);
  });
}

for (const invalid of [
  { direction: "faceTarget", count: 1 }, { direction: "forward" },
  { direction: "right", count: 0.5 }, { direction: "forward", count: 10 },
]) {
  test(`a malformed or over-budget single-photo suffix cancels the full route (${JSON.stringify(invalid)})`, async t => {
    const ui = await executableRouteRenderer(t, () => pulsePlan({ direction: "forward", count: 1 }, invalid));
    await click(ui, "class-route-walk");
    await ui.tick(3000);
    assert.equal(ui.scenes().length, 1);
    assert.deepEqual(ui.steps(), []);
  });
}

for (const response of [
  { directions: ["faceTarget", "forward", "stop"], directionSteps: [null, 2, null] },
  { directions: [], directionSteps: [], pulseDirections: [] },
  { directions: ["stop"], directionSteps: [null], pulseDirections: [] },
  { ...straightRoute(), directions: ["left", "stop"] },
]) {
  test(`display-only, unknown and stop-only single-photo results create no motor pulses (${response.directions})`, async t => {
    const ui = await executableRouteRenderer(t, () => response);
    await click(ui, "class-route-walk");
    await ui.tick(2000);
    assert.equal(ui.scenes().length, 1);
    assert.deepEqual(ui.steps(), []);
  });
}

test("stopping single-photo execution between pulses discards the remaining plan", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  await click(ui, "class-route-walk");
  assert.deepEqual(ui.steps().map(s => s.action), ["forward"]);
  await click(ui, "classroom-stop");
  await ui.tick(3000);
  assert.deepEqual(ui.steps().map(s => s.action), ["forward"]);
  assert.equal(ui.scenes().length, 1);
  assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop"));
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
});

test("a late single-photo execution reply cannot restart a stopped task", async t => {
  let resolvePlan;
  const ui = await executableRouteRenderer(t, () => new Promise(resolve => { resolvePlan = resolve; }));
  await click(ui, "class-route-walk");
  assert.equal(ui.scenes().length, 1);
  await click(ui, "classroom-stop");
  resolvePlan(straightRoute());
  await settle();
  await ui.tick(3000);
  assert.deepEqual(ui.steps(), []);
});

test("single-photo execution abandons remaining pulses after a prolonged delay", async t => {
  const ui = await executableRouteRenderer(t, straightRoute);
  await click(ui, "class-route-walk");
  assert.equal(ui.steps().length, 1);
  t.mock.timers.setTime(Date.now() + 60_000);
  await ui.tick(1000);
  assert.equal(ui.steps().length, 1);
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
});

test("single-photo execution never starts from an expired initial photograph", async t => {
  let finishPlan;
  const ui = await executableRouteRenderer(t, () => new Promise(resolve => { finishPlan = resolve; }));
  await click(ui, "class-route-walk");
  await ui.tick(15_001);
  finishPlan(straightRoute());
  await settle();
  assert.deepEqual(ui.steps(), []);
  assert.equal(ui.scenes().length, 1);
});

test("a timely single-photo plan can finish all ten pulses without requesting a new picture", async t => {
  const started = [];
  let finishPlan;
  const ui = await classroomRenderer(t, false, {
    uncalibrated: true, pulseDirections: () => new Promise(resolve => { finishPlan = resolve; }),
    step: () => {
      started.push(Date.now());
      return new Promise(resolve => setTimeout(resolve, 800)); // Standard native timed pulse.
    },
  }, { ...executableRouteCapabilities, classroomPulseVersion: 1 }, "standard");
  ui.document.getElementById("voice-command").value = "走到白色垃圾桶旁边";
  const captureTime = Date.now();
  const baseline = ui.videoFramesRequested();
  await click(ui, "class-route-walk");
  await ui.tick(12_000);
  finishPlan(pulsePlan({ direction: "forward", count: 10 }));
  await settle();
  assert.equal(started.length, 1);
  await ui.tick(17_000);
  assert.equal(started.length, 10);
  assert.ok(started.at(-1) - captureTime > 15_000);
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.videoFramesRequested() - baseline, 1);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
});

test("single-frame directions work from an uncalibrated camera with no robot or gait selected", async t => {
  const ui = await renderer(t, {
    initial: { connected: null, visionVersion: 2, singleFrameDirectionsVersion: 1 },
    classroom: { uncalibrated: true, directions: () => ["left", "forward", "stop"], timingMs: { headers: 330, body: 1980 } },
  });
  await click(ui, "vision-toggle");
  selectRoute(ui);
  ui.document.getElementById("voice-command").value = "走到白色垃圾桶旁边";
  await click(ui, "voice-run");
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
  const [request] = ui.classroomRequests;
  assert.deepEqual(request.inspection, { target: "白色垃圾桶", calibratedFloor: false, directionsOnly: true });
  assert.match(request.imageDataUrl, /^data:image\/jpeg;base64,/);
  assert.equal(ui.document.getElementById("voice-status").textContent, "左转 → 直走 → 停下");
  assert.deepEqual(ui.actions, []);
  assert.deepEqual(ui.guidanceRequests, []);
});

test("remote speech returns single-frame directions without moving a connected robot", async t => {
  const ui = await routeRenderer(t, { directions: () => ["stop"] }, true);
  await ui.say("走到垃圾桶旁边");
  assert.equal(ui.scenes().length, 1);
  assert.deepEqual(ui.scenes()[0].inspection, { target: "垃圾桶", calibratedFloor: true, directionsOnly: true });
  assert.equal(ui.document.getElementById("voice-status").textContent, "停下");
  assert.deepEqual(ui.steps(), []);
  assert.ok(ui.moves.every(axes => !nonzero(axes)));
  assert.deepEqual(ui.guidanceRequests, []);
});

test("single-frame directions use the photographed route's estimated steps independently of manual calibration", async t => {
  const ui = await classroomRenderer(t, false, {
    directions: () => ["left", "forward", "right", "forward", "stop"],
    directionSteps: [6, 3, null, null, null],
  }, { singleFrameDirectionsVersion: 1 });
  const calibration = ui.document.getElementById("class-manual-calibration");
  assert.equal(calibration.tagName, "DETAILS");
  for (const [id, value] of [["class-step", "0.73"], ["class-turn", "58"]]) {
    const input = ui.document.getElementById(id);
    assert.ok(calibration.contains(input), id);
    input.value = value;
  }
  selectRoute(ui);
  assert.equal(calibration.hidden, true);
  await ui.say("走到垃圾桶旁边");
  assert.deepEqual(ui.scenes().map(({ imageDataUrl, ...query }) => query), [{
    operation: "locateVision", inspection: { target: "垃圾桶", calibratedFloor: true, directionsOnly: true },
  }]);
  assert.equal(ui.document.getElementById("voice-status").textContent, "左转 → 直走约 3 步 → 右转 → 直走 → 停下");
  assert.deepEqual(ui.steps(), []);
});

for (const [description, directionSteps] of [["invalid", [-4, 1.5, "2", null]], ["misaligned", [3]]]) {
  test(`${description} forward-step estimates leave the directions readable`, async t => {
    const ui = await routeRenderer(t, {
      directions: () => ["forward", "forward", "forward", "stop"], directionSteps,
    });
    await ui.say("走到垃圾桶旁边");
    assert.equal(ui.document.getElementById("voice-status").textContent, "直走 → 直走 → 直走 → 停下");
    assert.deepEqual(ui.steps(), []);
  });
}

test("single-frame directions use the onboard camera's forward perspective", async t => {
  const ui = await renderer(t, {
    initial: { singleFrameDirectionsVersion: 1, searchViewVersion: 1 },
    classroom: { uncalibrated: true, directions: () => ["right", "forward", "stop"] },
  });
  const onFrame = await openForwardBoxCamera(ui);
  selectRoute(ui);
  ui.document.getElementById("voice-command").value = "走到垃圾桶旁边";
  ui.document.getElementById("voice-run").click();
  await settle();
  onFrame("frame-1");
  await settle();
  const [request] = ui.classroomRequests;
  assert.equal(request.searchView, "dominant");
  assert.equal(request.inspection.calibratedFloor, false);
  assert.equal(ui.document.getElementById("voice-status").textContent, "右转 → 直走 → 停下");
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
});

test("unrecognized direction values cannot appear as extra model text after a valid turn", async t => {
  const ui = await routeRenderer(t, { directions: () => ["left", "请检查桌沿和地面尺度"] });
  await ui.say("走到垃圾桶旁边");
  const note = ui.document.getElementById("voice-status").textContent;
  assert.match(note, /路线/);
  assert.doesNotMatch(note, /左转|桌沿/);
  assert.deepEqual(ui.steps(), []);
});

test("a manual trial after an empty single-frame plan sends one pulse even with automatic continuation enabled", async t => {
  const ui = await classroomRenderer(t, false, { directions: () => [] },
    { singleFrameDirectionsVersion: 1, walkContinueVersion: 1, classroomPulseVersion: 1 });
  selectRoute(ui);
  await ui.say("走到垃圾桶旁边");
  assert.equal(ui.document.getElementById("voice-status").textContent, "未识别到路线");
  assert.deepEqual(ui.steps(), []);
  assert.equal(ui.document.getElementById("class-walk-continue").checked, true);
  const button = ui.document.getElementById("class-trial-step");
  assert.ok(!button.disabled && !button.hidden);
  button.click();
  button.click();
  await settle();
  await ui.tick(2000);
  assert.deepEqual(ui.steps().map(s => s.action), ["forward"]);
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
});

test("a local trial needs walk mode and can run with the camera off and no chat grant", async t => {
  const ui = await renderer(t, {
    initial: { sceneVisionVersion: 1, connectionId: "test-link" },
    classroom: {},
  });
  const trial = ui.document.getElementById("class-trial-step");
  assert.ok(trial.disabled);
  trial.click();
  await ui.chooseMode("walk");
  await click(ui, "class-trial-step");
  await ui.tick(700);
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["beginClassroom", "classroomStep", "endClassroom"]);
});

for (const interrupt of ["stop", "camera change"]) {
  test(`a late single-frame directions reply is discarded after ${interrupt}`, async t => {
    let finish;
    const ui = await routeRenderer(t, { directions: () => new Promise(resolve => { finish = resolve; }) });
    await ui.say("走到垃圾桶旁边");
    assert.equal(ui.scenes().length, 1);
    if (interrupt === "stop") await ui.say("停下来");
    else await click(ui, "vision-toggle");
    finish(["left", "forward", "stop"]);
    await settle();
    assert.doesNotMatch(ui.document.getElementById("voice-status").textContent, /左转/);
    assert.deepEqual(ui.steps(), []);
  });
}

for (const capabilities of [{}, { singleFrameRouteVersion: 1 }, { singleFrameDirectionsVersion: 2 }, { singleFrameDirectionsVersion: 1 }]) {
  test(`approach without opting into directions keeps using scene observations with ${JSON.stringify(capabilities)}`, async t => {
    const ui = await classroomRenderer(t, false, { observe: () => classroomScene(0.2) }, capabilities);
    assert.equal(ui.document.getElementById("class-route-plan-setting").hidden, capabilities.singleFrameDirectionsVersion !== 1);
    await ui.say("走到垃圾桶旁边");
    assert.deepEqual(ui.scenes().map(r => r.sceneTarget), ["垃圾桶"]);
    assert.equal(ui.scenes()[0].inspection, undefined);
    assert.deepEqual(ui.steps(), []);
  });
}

test("selecting a single-frame route keeps following and greetings on fresh observations", async t => {
  const ui = await routeRenderer(t, { observe: () => classroomScene(0.2) });
  await ui.say("跟着穿粉色上衣的人");
  assert.deepEqual(ui.scenes().map(r => r.sceneTarget), ["穿粉色上衣的人"]);
  await click(ui, "classroom-stop");
  await ui.say("走到穿粉色上衣的人旁边打招呼");
  await ui.tick(300);
  assert.ok(ui.scenes().slice(1).every(r => r.sceneTarget === "穿粉色上衣的人" && !r.inspection));
  assert.deepEqual(ui.steps().map(r => r.action), ["wave", "greet"]);
});

for (const auto of [false, true]) {
  test(`a classroom walk uses the selected joint confidence for ${auto ? "automatic" : "calibrated"} navigation`, async t => {
    const ui = await classroomRenderer(t, false, {
      uncalibrated: auto,
      observe: () => ({
        ...classroomScene(0.1), confidence: 0.63,
        ...(auto ? { distanceM: 1, approachDistanceM: 0.2, turnDeg: 0, atGreeting: false } : {}),
      }),
    }, { sceneConfidenceVersion: 1 });
    assert.equal(ui.document.getElementById("class-confidence-setting").hidden, false);
    const field = ui.document.getElementById("class-confidence-threshold");
    field.value = "0.63";
    field.fire("change");
    await ui.say("走到讲台");
    assert.equal(ui.scenes()[0].sceneScale.minConfidence, 0.63);
    assert.ok(ui.snapshotPaint.labels.includes("目标：讲台"));
    assert.deepEqual(ui.steps().map(s => s.action), ["forward"]);
    assert.equal(ui.scenes().length, 1);
    await ui.tick(700);
    assert.equal(ui.scenes()[1].sceneScale.minConfidence, 0.63);
  });
}

test("a saved custom threshold on an older host can be restored to enable legacy navigation", async t => {
  const storage = new Map([["keepwork.bumi.vision-calibration.v1", JSON.stringify({ minSceneConfidence: 0.63 })]]);
  const ui = await classroomRenderer(t, false, { storage, uncalibrated: true, observe: () => ({
    ...classroomScene(0.2), distanceM: 0.8, approachDistanceM: 0, turnDeg: 0, atGreeting: true,
  }) });
  assert.equal(ui.document.getElementById("class-confidence-setting").hidden, false);
  const field = ui.document.getElementById("class-confidence-threshold");
  assert.equal(Number(field.value), 0.63);
  await ui.say("走到讲台");
  assert.deepEqual(ui.scenes(), []);
  assert.deepEqual(ui.steps(), []);
  field.value = "0.75";
  field.fire("change");
  await ui.say("走到讲台");
  assert.equal(ui.scenes().length, 1);
  assert.ok(ui.scenes().every(request => !Object.hasOwn(request.sceneScale, "minConfidence")));
  assert.match(ui.document.getElementById("voice-status").textContent, /已停在讲台旁/);
});

for (const scenario of ["a raised threshold", "a blocked path", "the default threshold on a legacy host"]) {
  test(`a classroom walk stops before taking a step with ${scenario}`, async t => {
    const legacy = scenario === "the default threshold on a legacy host";
    const blocked = scenario === "a blocked path";
    const ui = await classroomRenderer(t, false, {
      observe: () => ({ ...classroomScene(0.1), confidence: legacy || blocked ? 0.63 : 0.88, pathClear: !blocked }),
    }, legacy ? {} : { sceneConfidenceVersion: 1 });
    assert.equal(ui.document.getElementById("class-confidence-setting").hidden, legacy);
    const threshold = blocked ? 0.60 : 0.90;
    if (!legacy) {
      const field = ui.document.getElementById("class-confidence-threshold");
      field.value = String(threshold);
      field.fire("change");
    }
    await ui.say("走到讲台");
    const { sceneScale } = ui.scenes()[0];
    if (legacy) assert.equal(Object.hasOwn(sceneScale, "minConfidence"), false);
    else assert.equal(sceneScale.minConfidence, threshold);
    await ui.tick(300);
    assert.deepEqual(ui.steps(), []);
    assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop"));
    assert.deepEqual(ui.snapshotPaint.labels, []);
  });
}

// Model the native ticket/receipt transport; the camera, task controller and
// renderer are the production modules, with video and BLE provided by fixtures.
async function authorizedChat(t, vision, capabilities, pulseProfile, walkPath, interpret) {
  const tickets = new Map();
  const receipts = new Map();
  const local = [];
  const ui = await classroomRenderer(t, false, { ...(typeof vision === "function" ? { observe: vision } : vision), walkPath, interpret, handoff(req) {
    local.push(req.operation);
    if (req.operation === "claim") return tickets.get(req.ticket);
    if (req.operation === "reply") receipts.get(req.ticket)(req.result);
  } }, capabilities, pulseProfile);
  const grant = ui.document.getElementById("chat-classroom-grant");
  grant.checked = true;
  grant.fire("change");
  await settle();
  assert.ok(local.includes("enable"));
  function chat(request, document = "main-one") {
    const ticket = String(tickets.size + 1);
    tickets.set(ticket, { request, document, connection: "test-link" });
    const result = new Promise(resolve => receipts.set(ticket, resolve));
    ui.emit("bumi:classroom-request", ticket);
    return result;
  }
  return { ...ui, chat, local };
}
test("a chat destination uses single-photo execution by default", async t => {
  const ui = await authorizedChat(t, { uncalibrated: true, pulseDirections: straightRoute }, executableRouteCapabilities);
  const taskId = "route-default";
  await ui.chat({ operation: "start", taskId, command: "走到红色灭火器处" });
  await ui.tick(3000);
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.scenes()[0].inspection.target, "红色灭火器");
  assert.deepEqual(ui.steps().map(step => step.action), ["forward", "forward"]);
  assert.equal((await ui.chat({ operation: "status", taskId })).status, "completed");
});
test("stopping and restarting a single-frame route in chat discards the old result and never replays a task ID", async t => {
  const replies = [];
  const ui = await authorizedChat(t, { directions: () => new Promise(resolve => replies.push(resolve)) }, { singleFrameDirectionsVersion: 1 });
  selectRoute(ui);
  const first = { operation: "start", taskId: "route-old", command: "走到垃圾桶旁边" };
  const second = { ...first, taskId: "route-new" };
  const status = taskId => ui.chat({ operation: "status", taskId });
  assert.equal((await ui.chat(first)).status, "running");
  await settle();
  assert.equal((await ui.chat({ operation: "stop", taskId: first.taskId })).status, "stopped");
  assert.equal((await ui.chat(second)).status, "running");
  await settle();
  assert.equal(replies.length, 2);
  replies[0](["stop"]);
  await settle();
  assert.equal((await status(first.taskId)).status, "stopped");
  assert.equal((await status(second.taskId)).status, "running");
  assert.deepEqual(ui.steps(), []);
  replies[1](["left", "forward", "stop"]);
  await settle();
  const receipt = await status(second.taskId);
  assert.equal(receipt.status, "completed");
  assert.equal(receipt.message, "左转 → 直走 → 停下");
  assert.equal((await ui.chat(first)).status, "stopped");
  assert.equal((await ui.chat(second)).status, "completed");
  assert.equal(ui.scenes().length, 2);
  assert.deepEqual(ui.steps(), []);
});
test("main classroom camera handoff, inert ambiguity across focus change, explicit resumption and scoped receipts", async t => {
  let ambiguous = true;
  const ui = await authorizedChat(t, () => ambiguous
    ? { ...classroomScene(0.2), status: "ambiguous", reason: "靠门和靠讲台各有一人" }
    : classroomScene(0.2));
  const shot = await ui.chat({ operation: "observe" });
  assert.equal(shot.status, "completed");
  assert.match(shot.imageDataUrl, /^data:image\/jpeg;base64,/);
  const start = { operation: "start", taskId: "one", command: "走到穿粉色上衣的人旁边打招呼" };
  assert.ok(["running", "awaitingChoice"].includes((await ui.chat(start)).status));
  await settle();
  const status = { operation: "status", taskId: "one" };
  assert.equal((await ui.chat(status)).status, "awaitingChoice");
  assert.equal((await ui.chat(status, "main-two")).status, "unavailable");
  ui.window.fire("blur");
  await settle();
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.equal((await ui.chat(status)).status, "awaitingChoice");
  ambiguous = false;
  const choice = await ui.chat({ operation: "clarify", taskId: "one", command: "靠门的那位" });
  assert.equal(choice.status, "running");
  await settle();
  await ui.tick(300);
  assert.deepEqual(ui.steps().map(step => step.action), ["wave", "greet"]);
  assert.ok(ui.scenes().at(-1).sceneTarget.includes("靠门的那位"));
  assert.equal((await ui.chat(status)).status, "completed");
  assert.equal((await ui.chat(start)).status, "completed");
  assert.equal(ui.classroomRequests.filter(r => r.operation === "beginClassroom").length, 2);
});
test("scoped cancellation suppresses a delayed start, preserves the current owner, and explicit global stop writes zero", async t => {
  let release;
  const ui = await authorizedChat(t, () => new Promise(resolve => { release = resolve; }));
  await ui.chat({ operation: "start", taskId: "follow", command: "跟着穿粉色上衣的人" });
  assert.equal((await ui.chat({ operation: "stop", taskId: "overtaken" })).status, "stopped");
  assert.equal(ui.local.includes("stopConnection"), false, "unknown scoped task must not interrupt the foreground owner");
  assert.equal((await ui.chat({ operation: "status", taskId: "follow" })).status, "running");
  assert.equal((await ui.chat({operation: "stop", global: true, taskId: "also-overtaken"})).status, "stopped");
  assert.ok(ui.local.includes("stopConnection"));
  assert.equal((await ui.chat({operation: "start", taskId: "also-overtaken", command: "往前走一步"})).status, "stopped");
  assert.equal((await ui.chat({ operation: "status", taskId: "follow" })).status, "stopped");
  assert.equal((await ui.chat({ operation: "start", taskId: "overtaken", command: "往前走一步" })).status, "stopped");
  release(classroomScene(0.1));
  await ui.tick(1600);
  assert.deepEqual(ui.steps(), []);
  const writes = ui.local.filter(op => op === "stopConnection").length;
  assert.equal((await ui.chat({operation: "stop", taskId: "idle-cancel"})).status, "stopped");
  assert.equal(ui.local.filter(op => op === "stopConnection").length, writes + 1);
  ui.emit("bumi:classroom-revoked", null);
  await settle();
  const start = await ui.chat({operation: "start", taskId: "new", command: "往前走一步"}, "new-document");
  assert.equal(start.status, "failed");
  assert.equal((await ui.chat({operation: "stop"}, "new-document")).status, "stopped");
});
for (const cancel of [false, true]) {
  test(`a main-chat handshake names its own confirmed step and ${cancel ? "is cancelled by stop" : "waits for the pulse and posture confirmation"}`, async t => {
    const ui = await authorizedChat(t, () => classroomScene(0.2));
    const stepping = ui.chat({operation: "start", taskId: "step", command: "往前走一步"});
    await settle();
    assert.deepEqual(ui.steps().map(req => req.action), ["forward"]);
    const followup = {operation: "start", taskId: "greeting", afterTaskId: "step", command: "握个手"};
    assert.equal((await ui.chat(followup, "unrelated-owner")).status, "failed");
    const greeting = ui.chat(followup);
    await settle();
    assert.equal(ui.actions.includes("handshake"), false);
    if (cancel) assert.equal((await ui.chat({operation: "stop", taskId: "greeting", global: true})).status, "stopped");
    await ui.tick(700);
    await stepping;
    assert.equal(ui.actions.includes("handshake"), false);
    await ui.tick(700);
    const result = await greeting;
    assert.ok(cancel ? ["stopping", "stopped"].includes(result.status) : result.status === "completed");
    assert.equal(ui.actions.filter(a => a === "handshake").length, cancel ? 0 : 1);
    assert.equal((await ui.chat(followup)).status, cancel ? "stopped" : "completed");
    assert.equal(ui.actions.filter(a => a === "handshake").length, cancel ? 0 : 1);
  });
}
test("switching the fixed camera after a main chat screenshot requires a fresh preflight for the scene", async t => {
  const ui = await authorizedChat(t, () => classroomScene(0.2));
  await ui.chat({operation: "observe"});
  await click(ui, "vision-toggle");
  await click(ui, "vision-toggle");
  const start = {operation: "start", taskId: "new", command: "走到穿粉色上衣的人旁边"};
  assert.match((await ui.chat(start)).message, /重新拍摄/);
  assert.equal(ui.steps().length, 0);
  assert.equal((await ui.chat({operation: "observe"})).status, "completed");
  assert.equal((await ui.chat(start)).status, "running");
  await settle();
  await ui.tick(300);
  assert.equal((await ui.chat({operation: "status", taskId: "new"})).status, "completed");
});
for (const remote of [false, true]) {
  test(`classroom ${remote ? "remote greeting" : "text handshake"} uses fresh scene frames and waits for the native pulse stop`, async t => {
    let finishPulse;
    let robotX = 0.1;
    const ui = await classroomRenderer(t, remote, {
      observe: () => classroomScene(robotX),
      step: async req => {
        if (req.action === "forward") await new Promise(resolve => { finishPulse = resolve; });
        else assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop" && r.taskId === req.taskId),
          "a stop scoped to this task must precede each gesture");
      },
    });
    await ui.say("走到穿粉色上衣的人旁边" + (remote ? "打招呼" : "握个手"));
    const begin = ui.classroomRequests[0];
    assert.equal(begin?.operation, "beginClassroom", ui.document.getElementById("voice-status").textContent);
    assert.equal(begin.connectionId, "test-link");
    if (remote) {
      assert.equal(begin.captureId, ui.capture.captureId);
      assert.equal(begin.voiceId, ui.capture.lastVoiceId);
    } else assert.equal(Object.hasOwn(begin, "voiceId"), false);
    assert.equal(ui.scenes().length, 1);
    assert.deepEqual(ui.steps().map(r => r.action), ["forward"]);
    await ui.tick(800);
    assert.equal(ui.scenes().length, 1, "no camera-based continuation until the motor reply confirms stop");
    robotX = 0.2;
    finishPulse();
    await settle();
    await ui.tick(699);
    assert.equal(ui.scenes().length, 1);
    await ui.tick(1);
    assert.equal(ui.scenes().length, 2);
    assert.deepEqual(ui.steps().map(r => r.action), ["forward"], "wait for the arrival check before greeting");
    await ui.tick(300);
    const scenes = ui.scenes();
    assert.equal(scenes.length, 3);
    assert.equal(new Set(scenes.map(r => r.imageDataUrl)).size, 3);
    assert.ok(scenes.every(r => r.sceneTarget === "穿粉色上衣的人"));
    assert.deepEqual(scenes[0].sceneScale, { widthM: 2, heightM: 2, greetingM: 0.8, stepM: 0.2 });
    const expected = remote ? ["forward", "wave", "greet"] : ["forward", "handshake"];
    assert.deepEqual(ui.steps().map(r => r.action), expected);
    assert.deepEqual(ui.steps().map(r => r.sequence), expected.map((_, i) => i + 1));
    assert.ok(ui.steps().every(r => r.taskId === begin.taskId));
    assert.deepEqual(ui.classroomRequests.at(-1), { operation: "endClassroom", taskId: begin.taskId });
    assert.match(ui.document.getElementById("voice-status").textContent, /画面确认已停在穿粉色上衣的人旁/);
  });
}

test("a Xiaomi stop during pending classroom scene inference revokes the task and late frames cannot restart it", async t => {
  let answer;
  const ui = await classroomRenderer(t, true, {
    observe: () => new Promise(resolve => { answer = resolve; }),
  });
  await ui.say("跟着穿粉色上衣的人");
  assert.equal(ui.scenes().length, 1);
  await ui.say("停下来");
  const taskId = ui.classroomRequests[0].taskId;
  assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop" && r.taskId === taskId));
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  answer(classroomScene(0.1));
  await settle();
  await ui.tick(1800);
  assert.deepEqual(ui.steps(), []);
  assert.equal(ui.scenes().length, 1);
});

test("camera inspection marks the actual still and partial detections without BLE or map setup", async t => {
  const matches = [{ robot: { x: 0.2, y: 0.8 }, target: { x: 0.8, y: 0.6 } },
    { robot: { x: 0.1, y: 0.8 }, reason: "画面中有两位穿粉色上衣的人。" },
    { target: { x: 0.7, y: 0.8 } }];
  const ui = await renderer(t, {
    initial: { connected: null, visionVersion: 2, sceneInspectionVersion: 1 },
    classroom: { uncalibrated: true, inspect: () => matches.shift() },
  });
  await click(ui, "vision-toggle");
  const field = ui.document.getElementById("voice-command");
  field.value = "穿粉色上衣的人";
  field.fire("input");
  await click(ui, "vision-inspect-classroom");
  const [request] = ui.classroomRequests;
  assert.deepEqual(request.inspection, { target: field.value, calibratedFloor: false });
  assert.equal(ui.snapshotPaint.images.at(-1), request.imageDataUrl);
  assert.ok(ui.snapshotPaint.labels.includes("小布米") && ui.snapshotPaint.labels.includes("目标：穿粉色上衣的人"));
  field.value = "走到穿粉色上衣的人旁边";
  field.fire("input");
  await click(ui, "vision-inspect-classroom");
  assert.equal(ui.classroomRequests[1].inspection.target, "穿粉色上衣的人");
  assert.ok(ui.snapshotPaint.labels.includes("小布米") && !ui.snapshotPaint.labels.includes("目标：穿粉色上衣的人"));
  assert.match(ui.document.getElementById("vision-inspect-status").textContent, /只识别到小布米.*两位/);
  field.value = "看看垃圾桶";
  field.fire("input");
  await click(ui, "voice-run");
  assert.equal(ui.classroomRequests.at(-1).inspection.target, "垃圾桶");
  assert.ok(ui.snapshotPaint.labels.includes("目标：垃圾桶"));
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision", "locateVision", "locateVision"]);
  assert.deepEqual(ui.moves, []);
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.actions, []);
});

for (const interrupt of ["stop", "edited target"]) {
  test(`a disconnected classroom camera discards a late inspection after ${interrupt}`, async t => {
    let finish;
    const ui = await renderer(t, {
      initial: { connected: null, sceneInspectionVersion: 1 },
      classroom: { uncalibrated: true, inspect: () => new Promise(resolve => { finish = resolve; }) },
    });
    await click(ui, "vision-toggle");
    const field = ui.document.getElementById("voice-command");
    field.value = "看看讲台";
    field.fire("input");
    field.fire("keydown", { key: "Enter", isComposing: true });
    field.fire("keydown", { key: "Enter", repeat: true });
    await settle();
    assert.equal(ui.classroomRequests.length, 0);
    field.fire("keydown", { key: "Enter" });
    await settle();
    assert.equal(ui.classroomRequests[0].inspection.target, "讲台");
    if (interrupt === "stop") {
      await click(ui, "classroom-stop");
    } else {
      field.value = "看看椅子";
      field.fire("input");
    }
    finish({ robot: { x: 0.3, y: 0.5 }, target: { x: 0.8, y: 0.6 } });
    await settle();
    assert.equal(ui.snapshotPaint.images.length, 0);
    assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
    assert.deepEqual(ui.moves, []);
    assert.equal(ui.document.getElementById("vision-inspect-classroom").disabled, false);
  });
}

test("the same classroom panel follows the Xiaomi shield, accepts read-only speech, and gives stop priority over late inference", async t => {
  let finishScene;
  const ui = await classroomRenderer(t, true, {
    inspect: () => ({ target: { x: 0.5, y: 0.4 } }),
    observe: () => new Promise(resolve => { finishScene = resolve; }),
  }, { sceneInspectionVersion: 1 });
  const get = id => ui.document.getElementById(id);
  const panel = get("classroom-panel"), field = get("voice-command");
  assert.equal(panel.parentElement, get("classroom-shield"));
  assert.ok(panel.contains(field) && panel.contains(get("vision-video")) && panel.contains(get("classroom-stop")));
  assert.ok(get("manual-controls").contains(get("remote-toggle")));
  assert.ok(get("manual-controls").contains(get("remote-diagnose")));
  await ui.say("看看垃圾桶");
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"]);
  assert.equal(ui.classroomRequests[0].inspection.target, "垃圾桶");
  field.value = "往前走一步";
  field.fire("input");
  await click(ui, "voice-run");
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["locateVision"], "local text cannot borrow an armed remote voice ID");
  await ui.say("走到讲台");
  assert.equal(typeof finishScene, "function");
  assert.equal(ui.scenes().at(-1).sceneTarget, "讲台");
  await click(ui, "classroom-stop");
  assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop"));
  finishScene(classroomScene(0.1));
  await ui.tick(1500);
  assert.deepEqual(ui.steps(), []);
  if (get("remote-shield").open) await click(ui, "remote-shield-close");
  assert.equal(panel.parentElement, get("classroom-home"));
  assert.equal(get("voice-command"), field);
});

test("an older vision host receives no unnegotiated inspection request", async t => {
  const ui = await renderer(t, { initial: { sceneVisionVersion: 1, visionVersion: 2 }, classroom: {} });
  await click(ui, "vision-toggle");
  const field = ui.document.getElementById("voice-command");
  field.value = "垃圾桶";
  field.fire("input");
  assert.equal(ui.document.getElementById("vision-inspect-classroom").disabled, true);
  assert.deepEqual(ui.classroomRequests, []);
});

test("the shared classroom input can ask Bumi to speak without opening the camera or starting a motion task", async t => {
  const ui = await renderer(t);
  const field = ui.document.getElementById("voice-command");
  const accepted = ["你好呀", "你好吗？", "好".repeat(40)];
  for (const [index, message] of accepted.entries()) {
    field.value = (index === 0 ? "说：" : "说") + message;
    field.fire("input");
    await click(ui, "voice-run");
  }
  field.value = "说" + "好".repeat(41);
  field.fire("input");
  await click(ui, "voice-run");
  assert.match(ui.document.getElementById("voice-status").textContent, /120.*字节/);
  assert.deepEqual(ui.commandRequests.map(r => r.command), accepted.map(text => ({ action: "speak", text })));
  assert.deepEqual(ui.classroomRequests, []);
  assert.deepEqual(ui.moves, []);
  assert.equal(ui.calls.includes("locateVision"), false);
});

test("the shared camera controls reject invalid target descriptions before capturing or calling the model", async t => {
  const ui = await renderer(t, { initial: { connected: null, sceneInspectionVersion: 1 },
    classroom: { uncalibrated: true, inspect: () => ({ target: { x: 0.7, y: 0.8 } }) } });
  await click(ui, "vision-toggle");
  const field = ui.document.getElementById("voice-command");
  const video = ui.document.getElementById("vision-video");
  const exposure = t.mock.method(video, "requestVideoFrameCallback");
  for (const target of ["物".repeat(81), "垃圾\u0001桶"]) {
    field.value = target;
    field.fire("input");
    await click(ui, "vision-inspect-classroom");
    assert.match(ui.document.getElementById("vision-inspect-status").textContent, /1 至 80/);
  }
  assert.deepEqual(ui.classroomRequests, []);
  assert.equal(exposure.mock.callCount(), 0);
  field.value = "包".repeat(79) + "🎒";
  field.fire("input");
  await click(ui, "vision-inspect-classroom");
  assert.equal(ui.classroomRequests.length, 1);
  assert.equal(exposure.mock.callCount(), 1);
  assert.equal(ui.classroomRequests[0].inspection.target, field.value);
  assert.deepEqual(ui.moves, []);
});

test("the classroom command paints the recognized robot and named target, with no markers on model frames or after stop", async t => {
  let count = 0, finish;
  const scene = classroomScene(0.2);
  const ui = await classroomRenderer(t, false, {
    observe: () => ++count === 1 ? scene : new Promise(resolve => { finish = resolve; }),
  });
  await ui.say("跟着穿蓝色衣服的人");
  assert.equal(ui.scenes().length, 1);
  await ui.tick(1200);
  assert.equal(typeof finish, "function");
  assert.ok(ui.previewLabels.includes("小布米"));
  assert.ok(ui.previewLabels.includes("目标：穿蓝色衣服的人"));
  assert.equal(ui.snapshotPaint.images.at(-1), ui.scenes()[0].imageDataUrl);
  assert.ok(ui.snapshotPaint.labels.includes("目标：穿蓝色衣服的人"));
  assert.deepEqual(ui.steps(), []);
  assert.ok(!ui.capturedLabels.includes("目标：穿蓝色衣服的人"));
  await ui.say("停下来");
  finish(scene);
  await ui.tick(1500);
  assert.ok(!ui.previewLabels.includes("目标：穿蓝色衣服的人"));
  assert.equal(ui.document.getElementById("vision-snapshot").hidden, true, "a pending result cannot restore a snapshot after stopping");
  assert.deepEqual(ui.steps(), []);
});

test("the text command for one step issues exactly one native pulse, and a handshake uses the existing gesture", async t => {
  const ui = await renderer(t, { initial: { connectionId: "test-link", sceneVisionVersion: 1 }, classroom: {} });
  await ui.chooseMode("walk");
  const input = ui.document.getElementById("voice-command");
  input.value = "往前走一步";
  await click(ui, "voice-run");
  const [begin, pulse] = ui.classroomRequests;
  assert.equal(begin?.operation, "beginClassroom");
  assert.equal(Object.hasOwn(begin, "pulseProfile"), false, "legacy hosts must never receive a profile field");
  assert.deepEqual(pulse, { operation: "classroomStep", taskId: begin.taskId, sequence: 1, action: "forward" });
  await ui.tick(700);
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["beginClassroom", "classroomStep", "endClassroom"]);
  assert.equal(ui.classroomRequests.at(-1).taskId, begin.taskId);
  input.value = "握个手";
  await click(ui, "voice-run");
  await ui.tick(699);
  assert.deepEqual(ui.actions, ["walk", "status", "move"]);
  assert.deepEqual(ui.moves, [[0, 0]]);
  await ui.tick(1);
  assert.deepEqual(ui.actions, ["walk", "status", "move", "status", "handshake"]);
  assert.equal(ui.classroomRequests.length, 3);
});

for (const entry of ["text", "Xiaomi", "main chat"]) {
  test(`one step through ${entry} uses one negotiated classroom pulse with the chosen profile`, async t => {
    const capabilities = { classroomPulseVersion: 1 };
    const profile = entry === "text" ? undefined : "strong";
    const ui = entry === "main chat" ? await authorizedChat(t, () => classroomScene(0.2), capabilities, profile)
      : await classroomRenderer(t, entry === "Xiaomi", {}, capabilities, profile);
    const task = entry === "main chat" ? ui.chat({ operation: "start", taskId: "step1", command: "往前走一步" })
      : ui.say("往前走一步");
    await settle();
    const [begin, step] = ui.classroomRequests;
    assert.equal(begin?.operation, "beginClassroom");
    assert.equal(begin.pulseProfile, profile ?? "standard");
    assert.deepEqual(step, { operation: "classroomStep", action: "forward", taskId: begin.taskId, sequence: 1 });
    if (entry === "Xiaomi") {
      assert.equal(begin.captureId, ui.capture.captureId);
      assert.equal(begin.voiceId, ui.capture.lastVoiceId);
      assert.deepEqual(ui.guidanceRequests, []);
    }
    await ui.tick(700);
    await task;
    assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["beginClassroom", "classroomStep", "endClassroom"]);
  });
}

const countedWalkCapabilities = { sceneWalkPathVersion: 1, classroomPulseVersion: 1 };
function floorObservation(x, clear = true) {
  return { robot: { x, y: 0.5 }, headingPoint: { x: x + 0.05, y: 0.5 }, clear };
}

for (const [kind, label] of [["obstacle", "疑似障碍"], ["occluded", "看不清处"], [undefined, undefined]]) {
  test(`a counted walk archives ${kind ?? "legacy"} stop evidence only on the submitted exposure`, async t => {
    const evidence = kind ? { issueKind: kind, issuePoint: { x: 0.49, y: 0.51 } } : {};
    const ui = await classroomRenderer(t, false, {
      walkPath: () => ({ ...floorObservation(0.4, false), reason: "请核对右侧桌腿", ...evidence }),
    }, countedWalkCapabilities);
    await ui.say("前进两步");
    assert.equal(ui.scenes().length, 1);
    assert.deepEqual(ui.steps(), []);
    assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop"));
    assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
    assert.equal(ui.snapshotPaint.images.at(-1), ui.scenes()[0].imageDataUrl);
    assert.equal(ui.document.getElementById("vision-snapshot").hidden, false);
    assert.match(ui.document.getElementById("voice-status").textContent, /右侧桌腿/);
    const issueLabels = ["疑似障碍", "看不清处"];
    assert.deepEqual(ui.snapshotPaint.labels.filter(mark => issueLabels.includes(mark)), label ? [label] : []);
    assert.ok(ui.previewLabelHistory.every(mark => !issueLabels.includes(mark)));
  });
}

for (const [scenario, options, expected] of [
  ["a calibrated floor without a measured step", {}, { width: 3.7, depth: 2.1 }],
  ["a host without metric floor support", { legacy: true }, undefined],
  ["an uncalibrated fixed camera", { uncalibrated: true }, undefined],
  ["incomplete dimensions", { depth: "" }, undefined],
  ["out-of-range dimensions", { depth: "1001" }, undefined],
]) {
  test(`counted walk sends applicable floor dimensions with ${scenario}`, async t => {
    const ui = await classroomRenderer(t, false, {
      uncalibrated: options.uncalibrated, walkPath: () => floorObservation(0.4, false),
    }, { ...countedWalkCapabilities, automaticWalkClearanceVersion: 1,
      ...(!options.legacy && { walkFloorScaleVersion: 1 }) });
    ui.document.getElementById("class-width").value = "3.7";
    ui.document.getElementById("class-height").value = options.depth ?? "2.1";
    ui.document.getElementById("class-step").value = "";
    await ui.say("前进两步");
    const [request] = ui.scenes();
    assert.equal(request?.walkPath.calibratedFloor, !options.uncalibrated);
    assert.deepEqual(request.walkPath.floorSizeM, expected);
    assert.equal(Object.hasOwn(request.walkPath, "stepM"), false);
    assert.deepEqual(ui.steps(), []);
  });
}

test("a 9.74-second uncertain classroom result identifies the failed check and retains only its submitted photo", async t => {
  let answer;
  const ui = await classroomRenderer(t, false, { uncalibrated: true, timingMs: { headers: 2510, body: 7150 },
    observe: () => new Promise(resolve => { answer = resolve; }) });
  await ui.say("走到讲台");
  await ui.tick(9740);
  answer({ status: "uncertain", reason: "无法确认小布米双脚中心。", confidence: 0, pathClear: false });
  await settle();
  assert.equal(ui.scenes().length, 1);
  assert.equal(ui.snapshotPaint.images.at(-1), ui.scenes()[0].imageDataUrl);
  assert.equal(ui.document.getElementById("vision-snapshot").hidden, false);
  assert.deepEqual(ui.previewLabels, []);
  assert.deepEqual(ui.snapshotPaint.labels, []);
  assert.deepEqual(ui.steps(), []);
  assert.ok(ui.classroomRequests.some(request => request.operation === "classroomStop"));
  const note = ui.document.getElementById("voice-status").textContent;
  for (const detail of ["9.74 秒", "2.51 秒", "7.15 秒", "双脚中心", "识别原图"]) assert.ok(note.includes(detail), note);
});

for (const kind of ["target navigation", "counted walk"]) {
  test(`${kind} uses an 8.271-second observation without a confirmation exposure or recognition retry`, async t => {
    const target = kind === "target navigation";
    let answer;
    const recognize = () => new Promise(resolve => { answer = resolve; });
    const ui = await classroomRenderer(t, false, { observe: recognize, walkPath: recognize }, countedWalkCapabilities);
    const shutter = t.mock.method(ui.document.getElementById("vision-video"), "requestVideoFrameCallback");
    await ui.say(target ? "走到讲台" : "向前走两步");
    const captureTime = new Date().toISOString();
    await ui.tick(8271);
    assert.deepEqual(ui.steps(), []);
    answer(target ? classroomScene(0.1) : floorObservation(0.1));
    await settle();
    assert.equal(shutter.mock.callCount(), 1);
    assert.equal(ui.scenes().length, 1);
    assert.equal(ui.snapshotPaint.images.at(-1), ui.scenes()[0].imageDataUrl);
    assert.equal(ui.document.getElementById("vision-snapshot-time").datetime, captureTime);
    assert.deepEqual(ui.steps().map(step => step.action), ["forward"]);
    await ui.say("停下来");
  });

  for (const outcome of ["deadline", "stop", "focus loss", "camera close"]) {
    test(`${kind} discards the single recognition result on ${outcome}`, async t => {
      const target = kind === "target navigation";
      let reply;
      const recognize = () => new Promise(resolve => { reply = resolve; });
      const ui = await classroomRenderer(t, false, { observe: recognize, walkPath: recognize }, countedWalkCapabilities);
      const shutter = t.mock.method(ui.document.getElementById("vision-video"), "requestVideoFrameCallback");
      await ui.say(target ? "走到讲台" : "向前走两步");
      await ui.tick(outcome === "deadline" ? 15001 : 8271);
      if (outcome === "stop") await ui.say("停下来");
      if (outcome === "focus loss") ui.window.fire("blur");
      if (outcome === "camera close") await click(ui, "vision-toggle");
      reply(target ? classroomScene(0.1) : floorObservation(0.1));
      await ui.tick(1000);
      assert.deepEqual(ui.steps(), []);
      assert.equal(shutter.mock.callCount(), 1);
      assert.equal(ui.scenes().length, 1);
      assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
      if (outcome === "deadline") {
        assert.match(ui.document.getElementById("voice-status").textContent, /15\s*秒/);
        assert.equal(ui.snapshotPaint.images.at(-1), ui.scenes()[0].imageDataUrl);
        assert.deepEqual(ui.snapshotPaint.labels, []);
        assert.deepEqual(ui.previewLabels, []);
      } else {
        assert.deepEqual(ui.snapshotPaint.images, []);
        assert.equal(ui.document.getElementById("vision-snapshot").hidden, true);
      }
    });
  }

  test(`${kind} stops on an obstructed observation even if the recognition was slow`, async t => {
    let answer;
    const recognize = () => new Promise(resolve => { answer = resolve; });
    const ui = await classroomRenderer(t, false, { observe: recognize, walkPath: recognize }, countedWalkCapabilities);
    const targetNavigation = kind === "target navigation";
    await ui.say(targetNavigation ? "走到讲台" : "向前走两步");
    await ui.tick(5500);
    const blocked = targetNavigation ? { ...classroomScene(0.1), status: "blocked", pathClear: false } : floorObservation(0.1, false);
    answer({ ...blocked, reason: "通路被椅子挡住了" });
    await settle();
    assert.deepEqual(ui.steps(), []);
    assert.equal(ui.scenes().length, 1);
    assert.ok(ui.classroomRequests.some(request => request.operation === "classroomStop"));
    assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
    assert.match(ui.document.getElementById("voice-status").textContent, /通路被椅子挡住了/);
  });
}

for (const entry of ["text", "Xiaomi", "main chat"]) {
  test(`counted walking through ${entry} checks each landing, including the final one, with one native pulse at a time`, async t => {
    const direction = entry === "text" ? "forward" : "backward";
    const count = entry === "text" ? 3 : 2;
    const command = direction === "forward" ? "向前走三步" : "向后走两步";
    let frame = 0;
    const walkPath = () => {
      const x = direction === "forward" ? 0.2 + 0.1 * frame : 0.65 - 0.1 * frame;
      return floorObservation(x, frame++ < count);
    };
    const ui = entry === "main chat" ? await authorizedChat(t, undefined, countedWalkCapabilities, undefined, walkPath)
      : await classroomRenderer(t, entry === "Xiaomi", { walkPath }, countedWalkCapabilities);
    ui.document.getElementById("class-backward").value = "0.2";
    const request = {operation: "start", taskId: "finite-walk", command};
    if (entry === "main chat") {
      assert.equal((await ui.chat({operation: "observe"})).status, "completed");
      assert.ok(["accepted", "running"].includes((await ui.chat(request)).status));
    } else await ui.say(command);
    await settle();
    const begin = ui.classroomRequests.filter(r => r.operation === "beginClassroom");
    assert.equal(begin.length, 1);
    if (entry === "Xiaomi") {
      assert.equal(begin[0].voiceId, ui.capture.lastVoiceId);
      assert.equal(begin[0].captureId, ui.capture.captureId);
      pushVoice(ui.capture, command, {voiceId: ui.capture.lastVoiceId});
    } else if (entry === "main chat") assert.equal((await ui.chat(request)).status, "running");
    for (let step = 1; step <= count; step++) {
      assert.equal(ui.scenes().length, step, "only a new observation permits a pulse");
      assert.deepEqual(ui.steps().map(r => [r.taskId, r.sequence, r.action]),
        Array.from({length: step}, (_, i) => [begin[0].taskId, i + 1, direction]));
      await ui.tick(699);
      assert.equal(ui.scenes().length, step, "do not observe again before the robot settles");
      await ui.tick(1);
    }
    assert.equal(ui.steps().length, count);
    const exposures = ui.scenes();
    assert.equal(exposures.length, count + 1);
    assert.equal(new Set(exposures.map(r => r.imageDataUrl)).size, count + 1);
    assert.ok(exposures.every(r => r.walkPath.direction === direction && r.walkPath.stepM === 0.2));
    assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
    if (entry === "main chat") {
      assert.equal((await ui.chat({operation:"status",taskId:request.taskId})).status, "completed");
      assert.equal((await ui.chat(request)).status, "completed");
      assert.equal(ui.steps().length, count, "redelivering the same ticket cannot replay the walk");
    }
    assert.deepEqual(ui.guidanceRequests, []);
    assert.equal(ui.moves.filter(nonzero).length, 0);
  });
}

const aiWalkCapabilities = { ...countedWalkCapabilities, walkIntentVersion: 1 };

for (const entry of ["text", "Xiaomi", "main chat"]) {
  for (const count of [1, 2]) {
    test(`AI confirms ${count} step(s) through ${entry} before the first pulse`, async t => {
      const command = count === 1 ? "往前面挪动一步" : "往前挪一下，一共两步";
      let confirm, frame = 0;
      const transcripts = [];
      const interpret = text => {
        transcripts.push(text);
        return new Promise(resolve => { confirm = resolve; });
      };
      const walkPath = () => floorObservation(0.2 + 0.1 * frame++);
      const ui = entry === "main chat"
        ? await authorizedChat(t, undefined, aiWalkCapabilities, undefined, walkPath, interpret)
        : await classroomRenderer(t, entry === "Xiaomi", { walkPath, interpret }, aiWalkCapabilities);
      const start = { operation: "start", taskId: "ai-steps", command };
      if (count === 1) {
        await click(ui, "vision-toggle");
        ui.document.getElementById("class-step").value = "";
      } else if (entry === "main chat") {
        assert.equal((await ui.chat({ ...start, taskId: "no-preflight" })).status, "failed");
        assert.deepEqual(transcripts, []);
        assert.equal((await ui.chat({ operation: "observe" })).status, "completed");
      }
      if (entry === "main chat") await ui.chat(start);
      else await ui.say(command);
      await settle();
      assert.deepEqual(transcripts, [command]);
      assert.deepEqual(ui.scenes(), []);
      assert.equal(ui.classroomRequests.some(r => r.operation === "beginClassroom"), false);
      assert.deepEqual(ui.steps(), []);
      if (entry === "Xiaomi") pushVoice(ui.capture, command, { voiceId: ui.capture.lastVoiceId });
      if (entry === "main chat") await ui.chat(start);
      confirm({ direction: "forward", count });
      await settle();
      const [begin] = ui.classroomRequests;
      assert.equal(begin.operation, "beginClassroom");
      if (entry === "Xiaomi") {
        assert.equal(begin.voiceId, ui.capture.lastVoiceId);
        assert.equal(begin.captureId, ui.capture.captureId);
      }
      for (let i = 1; i <= count; i++) {
        assert.equal(ui.scenes().length, count === 1 ? 0 : i);
        assert.equal(ui.steps().length, i);
        assert.deepEqual(ui.steps()[i - 1], { operation: "classroomStep", taskId: begin.taskId, sequence: i, action: "forward" });
        await ui.tick(700);
      }
      assert.equal(ui.scenes().length, count === 1 ? 0 : count + 1);
      assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
      if (entry === "main chat") assert.equal((await ui.chat(start)).status, "completed");
      assert.deepEqual(transcripts, [command]);
      assert.equal(ui.steps().length, count);
    });
  }
}

for (const [kind, result] of [
  ["different direction", { direction: "backward", count: 2 }],
  ["different count", { direction: "forward", count: 1 }],
  ["unrecognized", null], ["missing capability", undefined],
]) {
  test(`AI step interpretation leaves the robot still on ${kind}`, async t => {
    const transcripts = [];
    const capability = kind === "missing capability" ? countedWalkCapabilities : aiWalkCapabilities;
    const ui = await classroomRenderer(t, false, { interpret(text) { transcripts.push(text); return result; } }, capability);
    const command = "朝前面挪动两步";
    await ui.say(command);
    assert.deepEqual(transcripts, kind === "missing capability" ? [] : [command]);
    assert.equal(ui.classroomRequests.some(r => r.operation === "beginClassroom"), false);
    assert.deepEqual(ui.steps(), []);
    assert.deepEqual(ui.scenes(), []);
    assert.equal(ui.moves.filter(nonzero).length, 0);
    assert.match(ui.document.getElementById("voice-status").textContent, /AI|方向和步数/);
  });
}

test("a newer remote voice ID supersedes pending AI interpretation without acting on the stale ID", async t => {
  let confirm;
  const ui = await classroomRenderer(t, true, {
    interpret: () => new Promise(resolve => { confirm = resolve; }),
  }, aiWalkCapabilities);
  await ui.say("往前面挪动两步");
  assert.equal(typeof confirm, "function");
  await ui.say("看看讲台");
  confirm({ direction: "forward", count: 2 });
  await ui.tick(700);
  assert.ok(!ui.classroomRequests.some(req => req.operation === "beginClassroom"));
  assert.deepEqual(ui.steps(), []);
});

test("stopping a pending AI analysis settles its main-chat receipt and rejects a late match without replay", async t => {
  let confirm, requests = 0;
  const ui = await authorizedChat(t, undefined, aiWalkCapabilities, undefined, undefined, () => {
    requests++;
    return new Promise(resolve => { confirm = resolve; });
  });
  const start = { operation: "start", taskId: "ai-stop", command: "往前挪一下，一共两步" };
  await ui.chat({ operation: "observe" });
  await ui.chat(start);
  await settle();
  assert.equal(typeof confirm, "function");
  await click(ui, "classroom-stop");
  assert.equal((await ui.chat({ operation: "status", taskId: start.taskId })).status, "stopped");
  confirm({ direction: "forward", count: 2 });
  await ui.tick(1400);
  assert.equal((await ui.chat(start)).status, "stopped");
  assert.equal(requests, 1);
  assert.equal(ui.classroomRequests.some(r => r.operation === "beginClassroom"), false);
  assert.deepEqual(ui.scenes(), []);
  assert.deepEqual(ui.steps(), []);
});

test("a local stop settles the main-chat counted-walk receipt without awaiting its cloud request", async t => {
  let release;
  const ui = await authorizedChat(t, undefined, countedWalkCapabilities, undefined,
    () => new Promise(done => { release = done; }));
  const command = {operation: "start", taskId: "cancel-a-walk", command: "向前走三步"};
  assert.equal((await ui.chat({...command, taskId: "missing-preflight"})).status, "failed",
    "main chat must acquire the classroom camera first");
  assert.deepEqual(ui.classroomRequests, []);
  await ui.chat({operation: "observe"});
  await ui.chat(command);
  await settle();
  assert.equal(typeof release, "function");
  await click(ui, "classroom-stop");
  assert.equal((await ui.chat({operation: "status", taskId: command.taskId})).status, "stopped");
  release(floorObservation(0.2));
  await settle();
  assert.equal((await ui.chat(command)).status, "stopped");
  assert.deepEqual(ui.steps(), []);
});

for (const interruption of ["stop", "blur", "disconnect", "camera", "manual direction"]) {
  test(`a counted walk discards late floor inference after ${interruption} and never starts its next step`, async t => {
    let reply, frames = 0;
    const remote = interruption === "manual direction";
    const ui = await classroomRenderer(t, remote, { walkPath() {
      return ++frames === 1 ? floorObservation(0.25) : new Promise(done => { reply = done; });
    } }, countedWalkCapabilities);
    await ui.say("往前走三步");
    await ui.tick(700);
    assert.equal(typeof reply, "function");
    if (interruption === "stop") await ui.say("停下来");
    if (interruption === "blur") ui.window.fire("blur");
    if (interruption === "disconnect") ui.emit("bumi:disconnected", {connectionId:"test-link",id:"test-bumi"});
    if (interruption === "camera") await click(ui, "vision-toggle");
    if (interruption === "manual direction") pushKeys(ui.capture, "right");
    await settle();
    assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop"));
    reply(floorObservation(0.35));
    await ui.tick(1400);
    assert.deepEqual(ui.steps().map(r => r.action), ["forward"]);
    assert.equal(ui.scenes().length, 2);
  });
}

for (const hazard of ["rear blocked", "lost feet", "no displacement", "wrong direction", "stale observation"]) {
  test(`a backward counted walk stops on ${hazard}`, async t => {
    let frames = 0, delayed;
    const ui = await classroomRenderer(t, false, { walkPath() {
      if (++frames === 1) return floorObservation(0.65);
      if (hazard === "stale observation") return new Promise(done => { delayed = done; });
      if (hazard === "rear blocked") return floorObservation(0.55, false);
      if (hazard === "lost feet") return {clear: true};
      return floorObservation(hazard === "wrong direction" ? 0.75 : 0.65);
    } }, countedWalkCapabilities);
    ui.document.getElementById("class-backward").value = "0.2";
    await ui.say("向后走两步");
    await ui.tick(700);
    if (hazard === "stale observation") {
      assert.equal(frames, 2);
      await ui.tick(16000);
      delayed(floorObservation(0.55));
      await settle();
      assert.equal(frames, 2, "the expired landing observation ends the walk immediately");
    }
    assert.deepEqual(ui.steps().map(r => r.action), ["backward"]);
    assert.ok(ui.classroomRequests.some(r => r.operation === "classroomStop"));
    assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  });
}

for (const setup of ["missing capability", "missing rear measurement", "camera off", "blocked from the outset"]) {
  test(`a two-step command emits no movement given ${setup}`, async t => {
    const caps = setup === "missing capability" ? {classroomPulseVersion: 1} : countedWalkCapabilities;
    const ui = await classroomRenderer(t, false, {walkPath: () => floorObservation(0.65, false)}, caps);
    if (setup !== "missing rear measurement") ui.document.getElementById("class-backward").value = "0.2";
    if (setup === "camera off") await click(ui, "vision-toggle");
    await ui.say("向后走两步");
    await ui.tick(1000);
    assert.deepEqual(ui.steps(), []);
    assert.deepEqual(ui.guidanceRequests, []);
    assert.equal(ui.moves.filter(nonzero).length, 0);
    if (setup !== "blocked from the outset") assert.deepEqual(ui.scenes(), []);
    else assert.equal(ui.scenes().length, 1);
  });
}

for (const direction of ["forward", "backward"]) {
  test(`an unmeasured ${direction} counted walk checks visual clearance before each pulse`, async t => {
    const command = direction === "forward" ? "向前走两步" : "向后走两步";
    let frame = 0;
    const walkPath = () => floorObservation(0.4 + frame++ * (direction === "forward" ? 0.05 : -0.05));
    const ui = await classroomRenderer(t, false, { walkPath }, {
      ...countedWalkCapabilities, automaticWalkClearanceVersion: 1,
    });
    for (const name of ["step", "backward", "left", "turn"]) ui.document.getElementById("class-" + name).value = "";
    await ui.say(command);
    assert.deepEqual(ui.steps().map(r => r.action), [direction]);
    await ui.tick(700);
    await ui.tick(700);
    assert.deepEqual(ui.steps().map(r => r.action), [direction, direction]);
    assert.equal(ui.scenes().length, 3);
    assert.ok(ui.scenes().every(r => r.walkPath.direction === direction && !Object.hasOwn(r.walkPath, "stepM")));
    assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  });
}

for (const nativeOutcome of ["acknowledged", "uncertain write"]) {
  test(`a counted walk waits for the native stop acknowledgement and never retries a pulse: ${nativeOutcome}`, async t => {
    let finish, fail, frame = 0;
    const ui = await classroomRenderer(t, false, {
      walkPath: () => floorObservation(0.2 + 0.1 * frame++),
      step: request => request.sequence === 1 && new Promise((resolve, reject) => { finish = resolve; fail = reject; }),
    }, countedWalkCapabilities);
    await ui.say("前进两步");
    assert.equal(typeof finish, "function");
    await ui.tick(1000);
    assert.deepEqual(ui.steps().map(r => r.action), ["forward"]);
    assert.equal(ui.scenes().length, 1);
    if (nativeOutcome === "uncertain write") fail(new Error("停止帧未获确认"));
    else finish();
    await settle();
    await ui.tick(699);
    assert.equal(ui.scenes().length, 1);
    await ui.tick(1);
    assert.equal(ui.steps().length, nativeOutcome === "acknowledged" ? 2 : 1);
    await ui.tick(700);
    assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  });
}

test("a vague stroll, a directionless number, and out-of-range or non-imperative counts do not move", async t => {
  const ui = await classroomRenderer(t, true, {}, countedWalkCapabilities);
  for (const phrase of ["散步", "三步", "向后走零步", "向后走11步", "不要向后走两步", "我该怎么说向后走两步？"]) {
    await ui.say(phrase);
    if (phrase === "散步" || phrase === "三步") assert.match(ui.document.getElementById("voice-status").textContent, /方向|向前|向后/);
  }
  assert.deepEqual(ui.classroomRequests, []);
  assert.deepEqual(ui.guidanceRequests, []);
  assert.equal(ui.moves.filter(nonzero).length, 0);
});

test("averaging a series of pulses uses the selected direction and converts travel to meters", async t => {
  const ui = await classroomRenderer(t, false, {}, { classroomPulseVersion: 1 });
  const field = suffix => ui.document.getElementById("class-" + suffix);
  const expected = { step: "0.2", backward: "", left: "", turn: "20" };
  for (const [direction, count, total, mean] of [
    ["step", 5, 75, 0.15], ["backward", 4, 44, 0.11],
    ["left", 3, 93, 31], ["turn", 4, 90, 22.5],
  ]) {
    const select = field("estimate-direction");
    select.value = direction;
    select.fire("change");
    field("estimate-count").value = String(count);
    field("estimate-total").value = String(total);
    field("estimate-apply").click();
    assert.equal(Number(field(direction).value), mean, direction);
    expected[direction] = field(direction).value;
    for (const [other, value] of Object.entries(expected)) assert.equal(field(other).value, value, other);
  }
  assert.deepEqual(ui.steps(), []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

test("invalid pulse samples preserve the existing value and do not issue motion", async t => {
  const ui = await classroomRenderer(t, false, {}, { classroomPulseVersion: 1 });
  const field = suffix => ui.document.getElementById("class-" + suffix);
  field("estimate-direction").value = "turn";
  field("estimate-direction").fire("change");
  for (const [count, total] of [["", "30"], ["0", "30"], ["1.5", "30"], ["2", ""], ["2", "-5"], ["2", "360"]]) {
    field("estimate-count").value = count;
    field("estimate-total").value = total;
    field("estimate-apply").click();
    assert.equal(field("turn").value, "20");
    assert.ok(field("estimate-result").textContent);
  }
  assert.deepEqual(ui.steps(), []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

test("changing pulse profile invalidates dependent distance and turn measurements while preserving the room geometry", async t => {
  const ui = await classroomRenderer(t, false, {}, { classroomPulseVersion: 1 });
  const field = suffix => ui.document.getElementById("class-" + suffix);
  for (const id of ["step", "backward", "turn", "left"]) field(id).value = "11";
  const select = field("pulse-profile");
  field("estimate-total").value = "200";
  select.value = "gentle";
  select.fire("change");
  for (const id of ["step", "backward", "turn", "left"]) assert.equal(field(id).value, "", id);
  assert.equal(field("estimate-total").value, "");
  assert.deepEqual(["width", "height", "greeting"].map(key => field(key).value), ["2", "2", "0.8"]);
  assert.deepEqual(ui.steps(), []);
});

test("losing a known classroom pulse capability removes profile controls and measurements before the next one-step command", async t => {
  const ui = await classroomRenderer(t, false, {}, { classroomPulseVersion: 1 }, "strong");
  const field = suffix => ui.document.getElementById("class-" + suffix);
  field("step").value = "0.22";
  ui.robotSnapshot.classroomPulseVersion = 2;
  const status = ui.document.querySelectorAll("[data-query]").find(button => button.dataset.query === "status");
  status.click();
  await settle();
  assert.equal(field("pulse-setting").hidden, true);
  assert.equal(field("pulse-profile").disabled, true);
  assert.equal(field("step").value, "");
  await ui.say("往前走一步");
  assert.equal(ui.classroomRequests[0].operation, "beginClassroom");
  assert.equal(Object.hasOwn(ui.classroomRequests[0], "pulseProfile"), false);
  assert.deepEqual(ui.steps().map(step => step.action), ["forward"]);
  await ui.tick(700);
});

test("an empty calibration form lets the classroom turn left and learn its forward step from fresh frames", async t => {
  const scene = (x, headingY, distanceM, approachDistanceM, turnDeg) => ({
    ...classroomScene(x), headingPoint: { x: x + 0.06, y: headingY },
    approach: { x: 0.4, y: 0.5 }, distanceM, approachDistanceM, turnDeg,
    atGreeting: approachDistanceM === 0,
  });
  const frames = [
    scene(0.2, 0.535, 1.8, 1, -30),
    scene(0.2, 0.5, 1.8, 1, 0),
    scene(0.3, 0.5, 1.3, 0.5, 0),
    scene(0.4, 0.5, 0.8, 0, 0),
  ];
  const ui = await renderer(t, {
    robotStatus: 2, initial: { sceneVisionVersion: 1, connectionId: "auto-link", visionVersion: 2 },
    classroom: { uncalibrated: true, observe: () => frames.shift() },
  });
  for (const name of ["step", "backward", "left", "turn", "width", "height"]) {
    assert.equal(ui.document.getElementById("class-" + name).value, "", name);
  }
  await click(ui, "vision-toggle");
  await ui.chooseMode("walk");
  ui.document.getElementById("voice-command").value = "走到垃圾桶旁边";
  await click(ui, "voice-run");
  const steps = () => ui.classroomRequests.filter(r => r.operation === "classroomStep").map(r => r.action);
  assert.deepEqual(steps(), ["left"]);
  await ui.tick(700);
  assert.deepEqual(steps(), ["left", "forward"]);
  await ui.tick(700);
  assert.deepEqual(steps(), ["left", "forward", "forward"]);
  await ui.tick(700);
  const scenes = ui.classroomRequests.filter(r => r.operation === "locateVision");
  assert.equal(new Set(scenes.map(r => r.imageDataUrl)).size, 4);
  assert.deepEqual(scenes[0].sceneScale, { auto: true, calibratedFloor: false, greetingM: 0.8 });
  assert.equal(scenes.at(-1).sceneScale.stepM, 0.5);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.match(ui.document.getElementById("voice-status").textContent, /已停在垃圾桶旁/);
});

test("classroom navigation with measured pulses needs no floor dimensions or camera calibration", async t => {
  let step = 0;
  const ui = await renderer(t, {
    robotStatus: 2,
    initial: { sceneVisionVersion: 1, connectionId: "auto-link", visionVersion: 2 },
    classroom: {
      uncalibrated: true,
      observe: () => {
        if (step === 0) {
          return {
            status: "ready", confidence: 0.92,
            robot: { x: 0.3, y: 0.7 }, headingPoint: { x: 0.35, y: 0.68 },
            target: { x: 0.6, y: 0.4 }, approach: { x: 0.5, y: 0.48 },
            distanceM: 1.0, approachDistanceM: 0.2, turnDeg: 28, atGreeting: false,
            pathClear: true, turnClear: true, rearClear: true,
          };
        }
        if (step === 1) {
          return {
            status: "ready", confidence: 0.92,
            robot: { x: 0.3, y: 0.7 }, headingPoint: { x: 0.36, y: 0.64 },
            target: { x: 0.6, y: 0.4 }, approach: { x: 0.5, y: 0.48 },
            distanceM: 1.0, approachDistanceM: 0.2, turnDeg: 4, atGreeting: false,
            pathClear: true, turnClear: true, rearClear: true,
          };
        }
        return {
          status: "ready", confidence: 0.94,
          robot: { x: 0.38, y: 0.62 }, headingPoint: { x: 0.43, y: 0.58 },
          target: { x: 0.6, y: 0.4 }, approach: { x: 0.38, y: 0.62 },
          distanceM: 0.82, approachDistanceM: 0.0, turnDeg: 2, atGreeting: true,
          pathClear: true, turnClear: true, rearClear: true,
        };
      },
      step: async req => {
        if (req.action === "right" || req.action === "forward") step++;
      },
    },
  });
  ui.document.getElementById("class-step").value = "0.15";
  ui.document.getElementById("class-turn").value = "20";
  await click(ui, "vision-toggle");
  await ui.chooseMode("walk");
  ui.document.getElementById("voice-command").value = "走到穿粉色上衣的人旁边打招呼";
  await click(ui, "voice-run");
  for (let i = 0; i < 12; i++) await ui.tick(300);
  const scenes = ui.classroomRequests.filter(r => r.operation === "locateVision");
  const steps = ui.classroomRequests.filter(r => r.operation === "classroomStep");
  assert.equal(scenes.length, 4, "one observation per turn and forward pulse, then check arrival before waving");
  assert.deepEqual(scenes[0].sceneScale, { auto: true, calibratedFloor: false, greetingM: 0.8, stepM: 0.15 });
  assert.deepEqual(steps.map(r => r.action), ["right", "forward", "wave", "greet"]);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.match(ui.document.getElementById("voice-status").textContent, /画面确认已停在穿粉色上衣的人旁/);
});

test("older hosts keep ordinary gestures available and receive no classroom IPC for scene or following commands", async t => {
  const ui = await renderer(t, { initial: { connectionId: "legacy" } });
  await ui.chooseMode("walk");
  const input = ui.document.getElementById("voice-command");
  const previous = ui.calls.length;
  for (const phrase of ["跟着穿粉色上衣的人", "走到穿粉色上衣的人旁边打招呼"]) {
    input.value = phrase;
    await click(ui, "voice-run");
    assert.match(ui.document.getElementById("voice-status").textContent, /桌面宿主.*课堂/);
  }
  assert.equal(ui.calls.length, previous);
  input.value = "握个手";
  await click(ui, "voice-run");
  await ui.tick(700);
  assert.deepEqual(ui.actions, ["walk", "status", "move", "status", "handshake"]);
});

for (const outcome of ["settled", "stop", "blur", "disconnect", "failed step"]) {
  test(`a handshake spoken during one classroom step awaits that step's result: ${outcome}`, async t => {
    let finish, fail;
    const ui = await renderer(t, { initial: { connectionId: "step-link", sceneVisionVersion: 1 },
      classroom: { step: () => new Promise((resolve, reject) => { finish = resolve; fail = reject; }) } });
    await ui.chooseMode("walk");
    const say = async phrase => {
      ui.document.getElementById("voice-command").value = phrase;
      await click(ui, "voice-run");
    };
    await say("往前走一步");
    await say("握个手");
    await ui.tick(1000);
    assert.deepEqual(ui.actions, ["walk", "status"]);
    if (outcome === "stop") await say("停下来");
    if (outcome === "blur") ui.window.fire("blur");
    if (outcome === "disconnect") ui.emit("bumi:disconnected", { connectionId: "step-link", id: "test-bumi" });
    if (outcome === "failed step") fail(new Error("BLE 写入失败"));
    else finish();
    await settle();
    await ui.tick(700);
    assert.equal(ui.actions.includes("handshake"), false);
    await ui.tick(700);
    assert.equal(ui.actions.filter(action => action === "handshake").length, outcome === "settled" ? 1 : 0);
  });
}

test("an older host confirms the end of its timed jog before a requested handshake", async t => {
  let finishStop;
  const ui = await renderer(t, {
    beforeMove() {
      if (!finishStop && ui.moves.at(-1).every(axis => axis === 0)) {
        return new Promise(resolve => { finishStop = resolve; });
      }
    },
  });
  await ui.chooseMode("walk");
  const input = ui.document.getElementById("voice-command");
  input.value = "往前走一步";
  await click(ui, "voice-run");
  input.value = "握个手";
  await click(ui, "voice-run");
  await ui.tick(800);
  assert.equal(ui.actions.includes("handshake"), false);
  finishStop();
  await settle();
  await ui.tick(700);
  assert.equal(ui.actions.filter(action => action === "handshake").length, 1);
  assert.ok(ui.moves.at(-1).every(axis => axis === 0));
});

for (const abort of [false, true]) {
  test(`Xiaomi handshake during a spoken step waits for its native stop and respects takeover=${abort}`, async t => {
    let finish;
    const ui = await renderer(t, { remote: true, robotStatus: 2,
      beforeGuide: req => req.direction ? undefined : new Promise(resolve => { finish = resolve; }),
    });
    const capture = await beginRemote(ui);
    pushKeys(capture);
    pushVoice(capture, "往前走一步");
    await settle();
    pushVoice(capture, "握个手");
    await settle();
    assert.equal(ui.guidanceRequests.at(-1).direction, undefined);
    assert.equal(ui.actions.includes("handshake"), false);
    if (abort) { pushKeys(capture, "up"); pushKeys(capture); }
    finish();
    await settle();
    await ui.tick(350);
    pushKeys(capture);
    await ui.tick(350);
    assert.equal(ui.actions.filter(action => action === "handshake").length, abort ? 0 : 1);
  });
}

for (const outcome of ["operator stop", "lost focus", "robot not ready", "unconfirmed zero"]) {
  test(`single handshake never plays after ${outcome}`, async t => {
    const ui = await renderer(t, {
      robotStatus: outcome === "robot not ready" ? 26 : 1,
      beforeMove() { if (outcome === "unconfirmed zero") throw new Error("写入超时"); },
    });
    const input = ui.document.getElementById("voice-command");
    input.value = "握个手";
    await click(ui, "voice-run");
    if (outcome === "operator stop") {
      input.value = "停下来";
      await click(ui, "voice-run");
    } else if (outcome === "lost focus") ui.window.fire("blur");
    await ui.tick(800);
    assert.equal(ui.actions.includes("handshake"), false);
    assert.ok(ui.moves.length > 0 && ui.moves.every(axes => !nonzero(axes)));
  });
}

const spokenPostures = [
  ["跳舞", "dance"], ["挥手", "wave"], ["握手", "handshake"], ["欢呼", "cheer"],
];

test("Xiaomi voice steps work without a route and stop after 400 ms for each direction", async t => {
  const ui = await renderer(t, {
    remote: true, robotStatus: 2, initial: { remoteVoiceStepDirections: true },
  });
  const capture = await beginRemote(ui);
  for (const [phrase, direction] of [
    ["向前走一步", "forward"], ["后退一步", "backward"],
    ["向左移一步", "strafeLeft"], ["向右移一步", "strafeRight"],
    ["向左转一下", "left"], ["向右转一下", "right"],
  ]) {
    const before = ui.guidanceRequests.length;
    pushKeys(capture);
    pushVoice(capture, phrase + "。");
    await settle();
    const first = ui.guidanceRequests[before];
    assert.equal(first?.direction, direction, phrase);
    assert.equal(first.voiceId, capture.lastVoiceId);
    assert.equal(first.captureId, capture.captureId);
    assert.ok(first.pressId > 0);
    await ui.tick(399);
    const writes = ui.guidanceRequests.slice(before);
    assert.ok(writes.every(req => req.direction === direction && req.pressId === first.pressId &&
      req.voiceId === first.voiceId && req.captureId === first.captureId));
    await ui.tick(1);
    assert.deepEqual(ui.guidanceRequests.at(-1), {
      operation: "guide", captureId: first.captureId, pressId: first.pressId,
    });
    const stoppedAt = ui.guidanceRequests.length;
    pushKeys(capture);
    pushVoice(capture, phrase, { voiceId: first.voiceId });
    await ui.tick(100);
    assert.equal(ui.guidanceRequests.length, stoppedAt);
    assert.equal(ui.document.getElementById("remote-shield").open, true);
    assert.deepEqual(ui.captureStops, []);
  }
  assert.deepEqual(ui.moves, [], "a spoken step never uses a free-running move");
});

test("classroom Xiaomi voice runs exactly one forward pulse for the selected command", async t => {
  const ui = await renderer(t, {
    remote: true, robotStatus: 2, microphone: true, initial: { remoteClassroomVoiceStepVersion: 1 },
  });
  const toggle = ui.document.getElementById("class-remote-voice-step");
  assert.equal(toggle.disabled, true);
  const capture = await beginRemote(ui);
  pushKeys(capture);
  assert.equal(toggle.disabled, false);
  assert.ok(!toggle.checked);
  pushVoice(capture, "向前走一步", { voiceStep: true });
  assert.deepEqual(ui.guidanceRequests, [], "a marked result cannot arm the control");

  toggle.checked = true;
  toggle.fire("change");
  await settle();
  assert.deepEqual(ui.voiceStepUpdates, [true]);
  for (const phrase of [
    "你好", "不要向前走一步", "向前走一步？", "请向前走一步",
    "我说的是向前走一步", "向前走一步再后退", "向前走两步", "后退一步", "跳舞",
  ]) pushVoice(capture, phrase, { voiceStep: true });
  pushVoice(capture, "向前走一步");
  pushVoice(capture, "向前走一步", { voiceStep: true, sampledAt: Date.now() - 2_000 });
  await settle();
  assert.deepEqual(ui.guidanceRequests, []);
  assert.ok(!ui.actions.includes("dance"));
  assert.ok(ui.moves.every(axes => !nonzero(axes)));

  await click(ui, "voice-input");
  pushVoice(capture, "向前走一步", { voiceStep: true });
  await settle();
  assert.deepEqual(ui.guidanceRequests, [], "an active microphone keeps the result from moving the robot");
  await click(ui, "voice-input");
  ui.finishTranscription("向前走一步");
  await settle();
  assert.deepEqual(ui.microphoneRequests.map(req => req.operation), ["start", "stop"]);
  assert.equal(ui.document.getElementById("voice-command").value, "向前走一步");
  assert.deepEqual(ui.guidanceRequests, []);
  assert.ok(ui.moves.every(axes => !nonzero(axes)));

  pushVoice(capture, "向前走一步。", { voiceStep: true });
  await settle();
  const first = ui.guidanceRequests[0];
  assert.equal(first?.direction, "forward");
  assert.equal(first.captureId, capture.captureId);
  assert.equal(first.voiceId, capture.lastVoiceId);
  await ui.tick(399);
  assert.ok(ui.guidanceRequests.every(req => req.direction === "forward" && req.pressId === first.pressId));
  await ui.tick(1);
  assert.deepEqual(ui.guidanceRequests.at(-1), {
    operation: "guide", captureId: capture.captureId, pressId: first.pressId,
  });
  const stoppedAt = ui.guidanceRequests.length;
  pushKeys(capture);
  pushVoice(capture, "向前走一步", { voiceStep: true, voiceId: first.voiceId });
  await settle();
  assert.equal(ui.guidanceRequests.length, stoppedAt, "a final result cannot be replayed");

  toggle.checked = false;
  toggle.fire("change");
  await settle();
  assert.deepEqual(ui.voiceStepUpdates, [true, false]);
  pushVoice(capture, "向前走一步", { voiceStep: true });
  await settle();
  assert.equal(ui.guidanceRequests.length, stoppedAt);
  pushVoice(capture, "跳舞");
  await settle();
  assert.equal(ui.actions.filter(action => action === "dance").length, 1, "the legacy voice route remains usable");
});

test("the classroom voice checkbox is unavailable on hosts without the capability", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteClassroomVoiceStepVersion: 2 } });
  const capture = await beginRemote(ui);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  assert.ok(toggle.disabled || toggle.hidden);
  pushKeys(capture);
  pushVoice(capture, "向前走一步");
  await settle();
  assert.equal(ui.guidanceRequests[0]?.direction, "forward");
  assert.deepEqual(ui.voiceStepUpdates, []);
});

test("classroom remote voice reports native microphone and recognition states only while enabled", async t => {
  let status = { state: "scanning", error: "" };
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: { remoteClassroomVoiceStepVersion: 1, remoteClassroomVoiceStatusVersion: 1 },
    readRemoteVoiceStatus: () => status,
  });
  const capture = await beginRemote(ui);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  const feedback = ui.document.getElementById("class-remote-voice-status");
  assert.ok(feedback, "the classroom displays its own remote microphone status");
  async function pollStatus() {
    pushKeys(capture);
    await ui.tick(500);
  }
  await pollStatus();
  assert.deepEqual(ui.remoteVoiceStatusRequests, []);
  assert.equal(feedback.textContent ?? "", "");

  toggle.checked = true;
  toggle.fire("change");
  await settle();
  assert.deepEqual(ui.voiceStepUpdates, [true]);
  await pollStatus();
  assert.match(feedback.textContent, /查找|搜索|连接/);

  for (const [state, message] of [
    ["ready", /就绪/],
    ["preparing-microphone", /准备.*麦克风|打开.*麦克风/],
    ["recording", /录音|正在听/],
    ["transcribing", /识别/],
    ["no-audio", /音频|声音|收音/],
  ]) {
    status = { state, error: "" };
    await pollStatus();
    assert.match(feedback.textContent, message, state);
  }
  status = { state: "cloud-error", error: "语音识别服务暂时无法连接" };
  await pollStatus();
  assert.match(feedback.textContent, /语音识别服务暂时无法连接/);
  assert.deepEqual(ui.guidanceRequests, [], "connection and recognition statuses cannot move the robot");

  toggle.checked = false;
  toggle.fire("change");
  await settle();
  assert.deepEqual(ui.voiceStepUpdates, [true, false]);
  const readsBeforeDisable = ui.remoteVoiceStatusRequests.length;
  await pollStatus();
  await pollStatus();
  assert.equal(ui.remoteVoiceStatusRequests.length, readsBeforeDisable);
  assert.equal(feedback.textContent ?? "", "");
});

test("a rejected classroom microphone start is visible and leaves the checkbox available for retry", async t => {
  let failStart = true;
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: { remoteClassroomVoiceStepVersion: 1, remoteClassroomVoiceStatusVersion: 1 },
    beforeVoiceStep(step) {
      if (step && failStart) throw new Error("蓝牙语音输入暂不可用");
    },
    readRemoteVoiceStatus: () => ({ state: "ready", error: "" }),
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  assert.equal(toggle.checked, false);
  assert.equal(toggle.disabled, false);
  assert.match(ui.document.getElementById("voice-status").textContent, /蓝牙语音输入暂不可用/);
  assert.deepEqual(ui.remoteVoiceStatusRequests, []);

  failStart = false;
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  pushKeys(capture);
  await ui.tick(500);
  assert.deepEqual(ui.voiceStepUpdates, [true, true]);
  assert.equal(toggle.checked, true);
  assert.match(ui.document.getElementById("class-remote-voice-status").textContent, /就绪/);
});

test("an old microphone status does not overwrite feedback after toggling classroom voice back on", async t => {
  let finishOldRead;
  const oldRead = new Promise(resolve => { finishOldRead = resolve; });
  let reads = 0;
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: { remoteClassroomVoiceStepVersion: 1, remoteClassroomVoiceStatusVersion: 1 },
    readRemoteVoiceStatus: () => ++reads === 1 ? oldRead : { state: "ready", error: "" },
  });
  const capture = await beginRemote(ui);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  const feedback = ui.document.getElementById("class-remote-voice-status");
  for (const checked of [true, false, true]) {
    pushKeys(capture);
    toggle.checked = checked;
    toggle.fire("change");
    await settle();
    await ui.tick(500);
    assert.equal(toggle.checked, checked);
  }
  assert.match(feedback.textContent, /就绪/);
  finishOldRead({ state: "cloud-error", error: "第一次录音识别失败" });
  await settle();
  assert.match(feedback.textContent, /就绪/);
});

test("a host with classroom voice steps and no status capability still runs the existing step command", async t => {
  const ui = await renderer(t, {
    remote: true, robotStatus: 2, initial: { remoteClassroomVoiceStepVersion: 1 },
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  assert.deepEqual(ui.voiceStepUpdates, [true]);
  pushKeys(capture);
  await ui.tick(500);
  pushKeys(capture);
  pushVoice(capture, "向前走一步", { voiceStep: true });
  await settle();
  assert.equal(ui.guidanceRequests[0]?.direction, "forward");
  assert.deepEqual(ui.remoteVoiceStatusRequests, []);
});

test("a validated classroom stop still requests zero while the voice checkbox update is pending", async t => {
  let finishDisable;
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    initial: { remoteVoiceContinue: true, remoteClassroomVoiceStepVersion: 1 },
    beforeVoiceStep: step => step ? undefined : new Promise(resolve => { finishDisable = resolve; }),
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  toggle.checked = false;
  toggle.fire("change");
  await settle();
  assert.equal(typeof finishDisable, "function");
  const baseline = ui.moves.length;
  pushVoice(capture, "小布米，停下来", { voiceStep: true, voiceStop: true });
  await settle();
  assert.ok(ui.moves.slice(baseline).some(axes => axes.every(axis => axis === 0)));
  finishDisable();
  await settle();
});

test("Xiaomi classroom voice keeps the built-in camera open during and after a spoken step", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, classroom: {}, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
    remoteClassroomVoiceStepVersion: 1, locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.ok(capture?.background);
  pushClassroomKeys(capture);
  const camera = ui.document.getElementById("vision-toggle");
  const toggle = ui.document.getElementById("class-remote-voice-step");
  const robotCamera = { label: "Bumi 内置摄像头" };
  let closeCount = 0;
  ui.window.__keepworkRobotCamera = {
    current: () => robotCamera,
    async open(onFrame) {
      onFrame("robot-camera-frame");
      return () => { closeCount++; };
    },
  };
  ui.window.__keepworkRobotCameraNotify(robotCamera);
  await settle();
  ui.document.getElementById("vision-device").value = "bumi-robot";

  assert.equal(toggle.disabled, false);
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  await click(ui, "vision-toggle");
  assert.equal(camera.textContent, "关闭摄像头");
  pushVoice(capture, "向前走一步", { voiceStep: true });
  await settle();
  const first = ui.guidanceRequests[0];
  assert.equal(first?.direction, "forward");
  assert.equal(closeCount, 0);
  await ui.tick(400);
  assert.deepEqual(ui.guidanceRequests.at(-1), {
    operation: "guide", captureId: capture.captureId, pressId: first.pressId,
  });
  assert.equal(camera.textContent, "关闭摄像头");
  assert.equal(closeCount, 0, "the original robot camera session remains open");

  await click(ui, "vision-toggle");
  assert.equal(camera.textContent, "开启摄像头");
  assert.equal(closeCount, 1);
});

test("closing the Bumi console ends classroom voice motion and keeps ordinary RC003 control", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: {
    remoteAutoRoute: true, remoteClassroomKeysVersion: 1, remoteBackgroundVersion: 1,
    remoteClassroomVoiceStepVersion: 1, locomotionMode: "walk", gaitConfirmed: true, status: 2,
  } });
  const [capture] = ui.captures;
  assert.equal(capture.background, true);
  pushClassroomKeys(capture);
  const toggle = ui.document.getElementById("class-remote-voice-step");
  assert.equal(toggle.disabled, false);
  toggle.checked = true;
  toggle.fire("change");
  await settle();
  pushVoice(capture, "向前走一步", { voiceStep: true });
  await settle();
  const first = ui.guidanceRequests[0];
  assert.equal(first?.direction, "forward");

  ui.document.hasFocus = () => false;
  ui.document.hidden = true;
  ui.window.fire("blur");
  ui.document.fire("visibilitychange");
  ui.window.fire("bumi:console-hidden");
  await settle();
  assert.deepEqual(ui.guidanceRequests.at(-1), {
    operation: "guide", captureId: capture.captureId, pressId: first.pressId,
  });
  const stoppedAt = ui.guidanceRequests.length;
  pushClassroomKeys(capture);
  pushVoice(capture, "向前走一步", { voiceStep: true });
  await settle();
  assert.equal(ui.guidanceRequests.length, stoppedAt);
  assert.deepEqual(ui.captureStops, []);
  pushClassroomKeys(capture, ["up"], "forward");
  await settle();
  assert.deepEqual(ui.moves.at(-1), [80, 0, 0]);
  pushClassroomKeys(capture);
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 0, 0]);
  // A fresh recording while hidden uses the ordinary Bumi voice route.
  pushVoice(capture, "向前走一步");
  await settle();
  assert.equal(ui.guidanceRequests.at(-1)?.direction, "forward");
  assert.notEqual(ui.guidanceRequests.at(-1)?.pressId, first.pressId);
});

test("Xiaomi step commands require a complete imperative, fresh speech, and released directions", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  for (const phrase of ["不要向前走一步", "向前走一步？", "向前走一步再后退", "向前走十步"]) {
    pushVoice(capture, phrase);
  }
  pushVoice(capture, "向前走一步", { sampledAt: Date.now() - 2_000 });
  pushKeys(capture, "up");
  await settle();
  pushVoice(capture, "向前走一步");
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves, [[80, 0, 0], stopped]);
});

test("a failed spoken step keeps the native error visible after revoking the capture", async t => {
  const ui = await renderer(t, {
    remote: true, robotStatus: 2,
    beforeGuide: request => { if (request.direction) throw new Error("GATT write failed"); },
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushVoice(capture, "向前走一步");
  await settle();
  assert.deepEqual(ui.captureStops, [capture.captureId]);
  capture.events.onmessage({ keys: [], sampledAt: Date.now(), error: "方向键监听已停止。" });
  pushVoice(capture, "向前走一步");
  await ui.tick(500);
  assertRemotePaused(ui, /GATT write failed/);
  assert.equal(ui.guidanceRequests.filter(request => request.direction).length, 1);
});

for (const interruption of ["blur", "direction key", "spoken stop"]) {
  test(`an in-progress Xiaomi voice step stops immediately on ${interruption}`, async t => {
    const ui = await renderer(t, { remote: true, robotStatus: 2 });
    const capture = await beginRemote(ui);
    pushKeys(capture);
    pushVoice(capture, "向前走一步");
    await settle();
    assert.equal(ui.guidanceRequests[0]?.direction, "forward");
    if (interruption === "blur") ui.window.fire("blur");
    if (interruption === "direction key") pushKeys(capture, "left");
    if (interruption === "spoken stop") pushVoice(capture, "停止");
    await settle();
    assert.deepEqual(ui.guidanceRequests.at(-1), {
      operation: "guide", captureId: capture.captureId, pressId: ui.guidanceRequests[0].pressId,
    });
    const stoppedAt = ui.guidanceRequests.length;
    await ui.tick(450);
    assert.equal(ui.guidanceRequests.length, stoppedAt);
    assert.deepEqual(ui.moves.filter(nonzero), []);
  });
}

test("Xiaomi steps negotiate the host's supported directions independently of the remote keys", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  for (const phrase of ["后退一步", "向左移一步", "向右移一步"]) pushVoice(capture, phrase);
  await settle();
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves, []);
  pushVoice(capture, "向前走一步");
  await settle();
  assert.equal(ui.guidanceRequests[0]?.direction, "forward");
  await ui.tick(400);
  pushKeys(capture, "down");
  await settle();
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.moves, [[-80, 0, 0], stopped]);
});

test("Xiaomi steps are unavailable without guided motion and leave key control available", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { guidedMotionVersion: undefined } });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushVoice(capture, "向前走一步");
  await settle();
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves, []);
  pushKeys(capture, "up");
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0]]);
});

for (const [phrase, action] of spokenPostures) {
  test(`a final Xiaomi ${action} command clears the gait and keeps listening in the same remote`, async t => {
    const ui = await renderer(t, { remote: true, robotStatus: 2 });
    const capture = await beginRemote(ui);
    pushKeys(capture);
    assert.equal(capture.voiceCommands, true);
    pushVoice(capture, phrase + "。");
    pushVoice(capture, phrase + "。", { voiceId: 1 });
    await settle();
    if (action === "handshake") {
      await ui.tick(350);
      pushKeys(capture);
      await ui.tick(350);
    }
    const issued = ui.commandRequests.filter(request => request.voiceId !== undefined);
    assert.deepEqual(issued, [{
      operation: "send", command: { action }, remoteCaptureId: capture.captureId, voiceId: 1,
    }]);
    assert.equal(ui.robotSnapshot.locomotionMode, null);
    assert.equal(ui.document.getElementById("remote-shield-close").textContent, "关闭遥控");
    assert.equal(ui.document.getElementById("remote-shield-voice").hidden, false);
    pushKeys(capture, "up");
    await settle();
    pushKeys(capture);
    pushVoice(capture, "向前走一步");
    await settle();
    assert.deepEqual(ui.guidanceRequests, []);
    assert.deepEqual(ui.moves.filter(nonzero), []);
    const preparation = action === "handshake" ? ["status", "move"] : [];
    assert.deepEqual(ui.actions, ["walk", "status", ...preparation, "status", action], "a step never implicitly restores the gait");

    pushVoice(capture, "握手");
    await settle();
    await ui.tick(350);
    pushKeys(capture);
    await ui.tick(350);
    assert.deepEqual(ui.commandRequests.at(-1), {
      operation: "send", command: { action: "handshake" }, remoteCaptureId: capture.captureId, voiceId: capture.lastVoiceId,
    });
    assert.deepEqual(ui.captureStops, []);
    assert.equal(ui.captures.length, 1);
    assert.equal(ui.document.getElementById("remote-shield").open, true);
  });
}

for (const [phrase, mode] of [["进入行走模式", "walk"], ["进入全身行走模式", "run"]]) {
  test(`the operator can select ${mode} by voice after waving and then send a fresh step`, async t => {
    const ui = await renderer(t, { remote: true, robotStatus: 2 });
    const capture = await beginRemote(ui);
    pushKeys(capture);
    pushVoice(capture, "挥手");
    await settle();
    pushVoice(capture, phrase);
    await settle();
    assert.deepEqual(ui.commandRequests.at(-1), {
      operation: "send", command: { action: mode }, remoteCaptureId: capture.captureId, voiceId: capture.lastVoiceId,
    });
    const before = ui.commandRequests.length;
    pushVoice(capture, phrase, { voiceId: capture.lastVoiceId });
    pushVoice(capture, "向前走一步");
    await settle();
    assert.equal(ui.commandRequests.length, before);
    assert.equal(ui.guidanceRequests[0]?.direction, "forward");
    assert.equal(ui.guidanceRequests[0].voiceId, capture.lastVoiceId);
    assert.equal(ui.guidanceRequests[0].captureId, capture.captureId);
    await ui.tick(400);
    assert.equal(ui.guidanceRequests.at(-1).direction, undefined);
    assert.deepEqual(ui.captureStops, []);
  });
}

test("a slow, unconfirmed spoken gait never drives with the previous gait or replays queued input", async t => {
  let report;
  const reading = new Promise(resolve => { report = resolve; });
  const ui = await renderer(t, { remote: true, robotStatus: 2, readVoiceModeStatus: () => reading });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushVoice(capture, "进入全身行走模式");
  await settle();
  assert.equal(ui.commandRequests.at(-1).command.action, "run");
  pushVoice(capture, "向前走一步");
  pushKeys(capture, "up");
  pushKeys(capture);
  report(26);
  await settle();
  pushKeys(capture, "up");
  pushKeys(capture);
  pushVoice(capture, "向前走一步");
  await settle();
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

test("an older voice host never receives unsupported spoken gait changes", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteVoiceContinue: undefined } });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushVoice(capture, "进入全身行走模式");
  await settle();
  pushVoice(capture, "挥手");
  await settle();
  assert.equal(ui.document.getElementById("remote-shield-close").textContent, "关闭遥控");
  pushVoice(capture, "握手");
  await settle();
  pushVoice(capture, "进入行走模式");
  await settle();
  assert.deepEqual(ui.actions, ["walk", "status", "status", "wave"]);
  assert.match(ui.document.getElementById("voice-status").textContent, /步态|行走模式/);
  assert.deepEqual(ui.captureStops, []);
});

test("negated, questioning, and compound Xiaomi gesture phrases keep the robot idle", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  const before = ui.actions.length;
  for (const phrase of ["不要挥手", "握手？", "挥手再欢呼"]) {
    pushVoice(capture, phrase);
    await settle();
  }
  assert.deepEqual(ui.actions.slice(before), []);
  assert.deepEqual(ui.moves.filter(nonzero), []);
  assert.equal(ui.document.getElementById("remote-shield").open, true);
});

test("Xiaomi voice on a host without the gesture capability still supports dance", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteVoiceGestures: undefined } });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  const before = ui.actions.length;
  for (const phrase of ["挥手", "握手", "欢呼"]) {
    pushVoice(capture, phrase);
    await settle();
  }
  assert.deepEqual(ui.actions.slice(before), []);
  assert.equal(ui.document.getElementById("remote-shield").open, true);
  pushVoice(capture, "跳个舞");
  await settle();
  assert.deepEqual(ui.actions.slice(before), ["dance"]);
});

test("directions held during speech never become release events and a spoken stop preempts an in-flight turn", async t => {
  let finish;
  const firstWrite = new Promise(resolve => { finish = resolve; });
  const ui = await renderer(t, {
    remote: true, robotStatus: 2, beforeMove: count => count === 1 ? firstWrite : undefined,
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushKeys(capture, "left");
  pushVoice(capture, "跳舞");
  pushVoice(capture, "挥手");
  pushVoice(capture, "走到讲台");
  await settle();
  assert.equal(ui.document.getElementById("remote-shield").open, true);
  assert.equal(ui.actions.includes("dance"), false);
  assert.equal(ui.actions.includes("wave"), false);
  assert.deepEqual(ui.moves, [[0, 80, 0]]);
  pushVoice(capture, "停止");
  pushKeys(capture, "right");
  finish();
  await settle();
  assert.deepEqual(ui.moves, [[0, 80, 0], stopped]);
  pushKeys(capture, "right");
  pushVoice(capture, "挥手");
  await settle();
  assert.equal(ui.actions.includes("wave"), false);
  assert.deepEqual(ui.moves, [[0, 80, 0], stopped]);
  pushKeys(capture);
  pushVoice(capture, "挥手");
  await settle();
  assert.equal(ui.actions.at(-1), "wave");
  assert.deepEqual(ui.captureStops, []);
  assert.equal(ui.captures.length, 1);
});

test("diagnostic, stale, and superseded Xiaomi voice events cannot dispatch robot actions", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  await click(ui, "remote-diagnose");
  const diagnostic = ui.captures[0];
  pushKeys(diagnostic);
  pushVoice(diagnostic, "跳舞");
  assert.equal(ui.actions.includes("dance"), false);
  await click(ui, "remote-diagnose");
  await ui.chooseMode("walk");
  await click(ui, "remote-toggle");
  const previous = ui.captures[1];
  pushKeys(previous);
  ui.window.fire("blur");
  await settle();
  assertRemotePaused(ui, /前台|焦点/);
  await click(ui, "remote-shield-close");
  assert.equal(ui.document.getElementById("remote-shield").open, false);
  await click(ui, "remote-toggle");
  const active = ui.captures[2];
  await ui.tick(0); // The previous dialog's queued close event arrives after reopening.
  assert.equal(ui.document.getElementById("remote-shield").open, true);
  assert.ok(!ui.captureStops.includes(active.captureId));
  pushKeys(active);
  pushVoice(previous, "跳舞");
  active.events.onmessage({ keys: [], sampledAt: Date.now(), voiceId: 1, voiceError: "无法确认遥控器来源。" });
  assert.match(ui.document.getElementById("voice-status").textContent, /来源/);
  pushVoice(active, "跳舞", { voiceId: 1 });
  pushVoice(active, "不要跳舞");
  pushVoice(active, "跳舞", { sampledAt: Date.now() - 2_000 });
  await settle();
  assert.equal(ui.actions.includes("dance"), false);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

test("recognized speech cannot keep an expired Xiaomi direction listener armed", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  for (let i = 0; i < 7; i++) {
    await ui.tick(100);
    pushVoice(capture, "不要动");
  }
  assertRemotePaused(ui, /超时/);
  assert.deepEqual(ui.captureStops, [capture.captureId]);
  pushVoice(capture, "跳舞");
  assert.equal(ui.actions.includes("dance"), false);
});

test("retired route commands and replayed Xiaomi samples cannot issue movement or confirm arrival", async t => {
  const ui = await classroomRenderer(t, true, {}, { classroomPulseVersion: 1 });
  for (const phrase of ["执行本段", "已到位", "下一段", "不要向前走一步"]) await ui.say(phrase);
  assert.deepEqual(ui.classroomRequests, []);
  assert.deepEqual(ui.guidanceRequests, []);
  assert.deepEqual(ui.moves, []);
  await ui.say("往前走一步");
  await ui.tick(700);
  pushVoice(ui.capture, "往前走一步", { voiceId: ui.capture.lastVoiceId });
  await settle();
  assert.deepEqual(ui.steps().map(r => r.action), ["forward"]);
});

test("a failed Xiaomi step stop pauses the remote and blocks the old capture's next gesture", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2,
    beforeGuide: request => { if (!request.direction) throw new Error("stop not confirmed"); },
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushVoice(capture, "向前走一步");
  await settle();
  await ui.tick(400);
  assertRemotePaused(ui, /停止未确认/);
  assert.match(ui.document.getElementById("error").textContent, /stop not confirmed/);
  pushVoice(capture, "跳舞");
  assert.equal(ui.actions.includes("dance"), false);
});

test("an older Bumi host can still drive with keys while voice actions remain unavailable", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteVoiceCommandVersion: undefined } });
  const capture = await beginRemote(ui);
  assert.notEqual(capture.voiceCommands, true);
  pushKeys(capture);
  pushVoice(capture, "跳舞");
  await settle();
  assert.equal(ui.actions.includes("dance"), false);
  pushKeys(capture, "up");
  await settle();
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.moves, [[80, 0, 0], stopped]);
});

test("driving opens a shield that swallows remote keyboard events and closes on explicit dismissal", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteMenuSwitch: true } });
  const shield = ui.document.getElementById("remote-shield");
  assert.equal(shield.open, false);
  await ui.chooseMode("walk");
  ui.document.getElementById("remote-diagnose").click();
  await settle();
  assert.equal(shield.open, false, "key check does not cover the page");
  ui.window.fire("blur");
  await settle();
  assert.equal(shield.open, false, "interrupting a diagnostic does not show a paused drive");
  await ui.chooseMode("walk");
  await click(ui, "remote-toggle");
  assert.equal(shield.open, true);
  for (const key of ["Enter", "ContextMenu"]) {
    const event = new Event("keydown", { cancelable: true });
    event.key = key;
    ui.window.dispatchEvent(event);
    assert.equal(event.defaultPrevented, true);
  }
  const contextMenu = new Event("contextmenu", { cancelable: true });
  shield.dispatchEvent(contextMenu);
  assert.equal(contextMenu.defaultPrevented, true);
  ui.document.getElementById("remote-shield-close").click();
  await settle();
  assert.equal(shield.open, false);
  assert.equal(ui.captures.length, 2);
  assert.equal(ui.captureStops.length, 2);
});

test("remote diagnostics display the direction and menu keys without connecting or sending motion", async t => {
  const ui = await renderer(t, { remote: true, initial: { remoteMenuSwitch: true, connected: null, devices: [] } });
  await click(ui, "remote-diagnose");
  const capture = ui.captures[0];
  assert.equal(capture.menuSwitch, true);
  pushMenuSample(capture, false);
  pushMenuSample(capture, false, "left");
  await settle();
  assert.match(ui.document.getElementById("remote-status").textContent, /左|left/i);
  pushMenuSample(capture, false);
  pushMenuSample(capture, true, "menu");
  await settle();
  assert.match(ui.document.getElementById("remote-status").textContent, /菜单/);
  pushMenuSample(capture, true);
  assert.deepEqual(ui.moves, []);
});

test("remote driving queries the robot's actual walking state before enabling any movement", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 1, initial: { gaitConfirmed: false } });
  await ui.chooseMode("walk", false);
  await click(ui, "remote-toggle");
  assert.ok(ui.actions.includes("status"));
  if (ui.captures.length) {
    pushKeys(ui.captures[0]);
    pushKeys(ui.captures[0], "up");
  }
  await ui.tick(500);
  assert.deepEqual(ui.moves.filter(nonzero), []);
  assert.equal(ui.document.getElementById("remote-shield").open, false, "an unconfirmed gait never armed driving");
});

test("driving accepts a fresh single remote key, keeps forward/backward straight and waits for neutral after a chord", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture, "down");
  await ui.tick(200);
  assert.deepEqual(ui.moves.filter(nonzero), [], "a key already held when arming must not start motion");
  pushKeys(capture);
  pushKeys(capture, "up");
  await settle();
  const forward = ui.moves.at(-1);
  assert.ok(forward[0] > 0);
  assert.equal(ui.movementRequests.at(-1).remoteCaptureId, capture.captureId);
  assert.deepEqual(forward.slice(1), [0, 0]);
  pushKeys(capture, "up");
  await settle();
  assert.equal(ui.moves.filter(nonzero).length, 1, "duplicate key state must not write again");
  pushKeys(capture, "up", "down");
  await settle();
  assert.deepEqual(ui.moves.at(-1), stopped);
  const stoppedAt = ui.moves.length;
  pushKeys(capture, "down");
  await ui.tick(250);
  assert.equal(ui.moves.length, stoppedAt);
  pushKeys(capture);
  pushKeys(capture, "down");
  await settle();
  assert.deepEqual(ui.moves.at(-1), [-forward[0], 0, 0]);
  assert.equal(ui.movementRequests.at(-1).remoteCaptureId, capture.captureId);
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.moves.at(-1), stopped);
  assert.equal(Object.hasOwn(ui.movementRequests.at(-1), "remoteCaptureId"), false);
});

test("a host without menu switching keeps remote left and right on yaw even with the screen stick set to lateral", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  await ui.chooseMode("walk");
  const horizontal = ui.document.getElementById("stick-horizontal");
  assert.equal(horizontal.disabled, false);
  selectStickMode(ui, "lateral");
  await click(ui, "remote-toggle");
  assert.equal(horizontal.disabled, true);
  assert.equal(ui.document.getElementById("stick-lateral").checked, true);
  const capture = ui.captures[0];
  assert.ok(!capture.menuSwitch);
  pushKeys(capture);
  for (const [key, yaw] of [["left", 80], ["right", -80]]) {
    const start = ui.moves.length;
    pushKeys(capture, key);
    await settle();
    for (let i = 0; i < 6; i++) {
      pushKeys(capture, key);
      await ui.tick(100);
    }
    const frames = ui.moves.slice(start);
    assert.ok(frames.length > 1);
    for (const frame of frames) assert.deepEqual(frame, [0, yaw, 0]);
    assert.ok(ui.movementRequests.slice(start).every(request => request.remoteCaptureId === capture.captureId));
    pushKeys(capture);
    await settle();
    assert.deepEqual(ui.moves.at(-1), stopped);
  }
});

test("the Xiaomi menu switches only the horizontal axis, keeps a held menu stationary and switches back", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteMenuSwitch: true } });
  const capture = await beginRemote(ui);
  assert.equal(capture.menuSwitch, true);
  pushMenuSample(capture, false);
  for (const strafe of [true, false]) {
    const beforeMenu = ui.moves.length;
    pushMenuSample(capture, strafe, "menu");
    for (let i = 0; i < 3; i++) {
      await ui.tick(100);
      pushMenuSample(capture, strafe, "menu");
    }
    pushMenuSample(capture, strafe);
    await settle();
    assert.deepEqual(ui.moves.slice(beforeMenu), []);
    assert.match(ui.document.getElementById("remote-shield-status").textContent,
      strafe ? /平移|侧移/ : /转向|旋转/);
    for (const [key, vector] of [
      ["left", strafe ? [0, 0, 80] : [0, 80, 0]],
      ["right", strafe ? [0, 0, -80] : [0, -80, 0]],
      ["up", [80, 0, 0]], ["down", [-80, 0, 0]],
    ]) {
      const start = ui.moves.length;
      pushMenuSample(capture, strafe, key);
      await settle();
      assert.equal(ui.movementRequests.at(-1).remoteCaptureId, capture.captureId);
      pushMenuSample(capture, strafe);
      await settle();
      assert.deepEqual(ui.moves.slice(start), [vector, stopped]);
    }
  }
});

test("a Xiaomi menu and direction chord stops motion and requires full release before a new turn", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2, initial: { remoteMenuSwitch: true } });
  const capture = await beginRemote(ui);
  pushMenuSample(capture, false);
  pushMenuSample(capture, false, "left");
  await settle();
  pushMenuSample(capture, false, "left", "menu");
  await settle();
  pushMenuSample(capture, false, "left");
  await ui.tick(250);
  assert.deepEqual(ui.moves, [[0, 80, 0], stopped]);
  pushMenuSample(capture, false);
  pushMenuSample(capture, false, "right");
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, -80, 0]);
});

for (const end of ["blur", "device removal", "close remote", "page hidden"]) {
  test(end + " queues stop behind an in-flight remote write and rejects stale input", async t => {
    let finish;
    const busy = new Promise(resolve => { finish = resolve; });
    const ui = await renderer(t, { remote: true, robotStatus: 2, beforeMove: count => count === 1 ? busy : undefined });
    const capture = await beginRemote(ui);
    pushKeys(capture);
    pushKeys(capture, "up");
    if (end === "blur") ui.window.fire("blur");
    if (end === "device removal") capture.events.onmessage({ keys: [], sampledAt: Date.now(), error: "RC003 disconnected" });
    if (end === "close remote") ui.document.getElementById("remote-shield-close").click();
    if (end === "page hidden") {
      ui.document.hidden = true;
      ui.document.fire("visibilitychange");
    }
    pushKeys(capture);
    pushKeys(capture, "down");
    await ui.tick(200);
    assert.equal(ui.moves.length, 1, "a zero frame waits for the current write");
    finish();
    await settle();
    await ui.tick(500);
    assert.equal(ui.moves.length, 2);
    assert.deepEqual(ui.moves[1], stopped);
  });
}

test("stale or missing remote heartbeats cancel movement until a new capture", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushKeys(capture, "up");
  await settle();
  assert.ok(ui.moves.at(-1)[0] > 0);
  for (let i = 0; i < 8; i++) await ui.tick(100);
  assert.deepEqual(ui.moves.at(-1), stopped, "holding a key cannot keep moving without native samples");
  const stoppedAt = ui.moves.length;
  capture.events.onmessage({ keys: ["down"], sampledAt: Date.now() - 3000 });
  pushKeys(capture);
  pushKeys(capture, "up");
  await ui.tick(200);
  assert.equal(ui.moves.length, stoppedAt);
});

test("ordinary keyboard arrows cannot drive or turn the robot while the remote owns motion", async t => {
  const ui = await renderer(t, { remote: true, robotStatus: 2 });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  const stick = ui.document.getElementById("motion-stick");
  stick.fire("keydown", { key: "ArrowLeft" });
  stick.fire("keyup", { key: "ArrowLeft" });
  await ui.tick(100);
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

for (const version of [undefined, 3]) {
  test(`missing or unknown motion capability (${version}) keeps ordinary yaw and disables lateral and remote driving`, async t => {
    const ui = await renderer(t, { remote: true, initial: { remoteMotionVersion: version } });
    await ui.chooseMode("walk");
    assert.equal(ui.document.getElementById("stick-horizontal").disabled, true);
    assert.equal(ui.document.getElementById("remote-toggle").disabled, true);
    ui.stick("pointerdown");
    ui.stick("pointermove", -30, -40);
    await settle();
    ui.stick("pointerup");
    await settle();
    assert.deepEqual(ui.moves, [[51, 38, 0], stopped]);
    assert.ok(ui.movementRequests.every(request => !Object.hasOwn(request, "remoteCaptureId")));
  });
}

test("losing three-axis support clears lateral selection before the next gesture", async t => {
  const ui = await renderer(t, { remote: true });
  await ui.chooseMode("walk");
  const horizontal = ui.document.getElementById("stick-horizontal");
  selectStickMode(ui, "lateral");
  delete ui.robotSnapshot.remoteMotionVersion;
  const status = ui.document.querySelectorAll("[data-query]").find(button => button.dataset.query === "status");
  status.click();
  await settle();
  assert.equal(horizontal.disabled, true);
  assert.equal(ui.document.getElementById("stick-yaw").checked, true);
  assert.equal(ui.document.getElementById("stick-lateral").checked, false);
  assertDirectionLabels(ui, yawLabels);
  ui.stick("pointerdown");
  ui.stick("pointermove", -50, 0);
  await settle();
  ui.stick("pointerup");
  await settle();
  assert.deepEqual(ui.moves, [[0, 64, 0], stopped]);
});

test("the original three-axis host supports screen lateral motion but cannot arm remote yaw", async t => {
  const ui = await renderer(t, { remote: true, initial: { remoteMotionVersion: 1 } });
  await ui.chooseMode("walk");
  assert.equal(ui.document.getElementById("remote-toggle").disabled, true);
  const horizontal = ui.document.getElementById("stick-horizontal");
  assert.equal(horizontal.disabled, false);
  selectStickMode(ui, "lateral");
  ui.stick("pointerdown");
  ui.stick("pointermove", 50, 0);
  await settle();
  ui.stick("pointerup");
  await settle();
  assert.deepEqual(ui.moves, [[0, 0, -64], stopped]);
  assert.ok(ui.movementRequests.every(request => !Object.hasOwn(request, "remoteCaptureId")));
});

test("a capture completing after blur cannot re-enable an old session", async t => {
  let finish;
  const registration = new Promise(resolve => { finish = resolve; });
  const ui = await renderer(t, { remote: true, robotStatus: 2, beforeCapture: () => registration });
  await ui.chooseMode("walk");
  await click(ui, "remote-toggle");
  assert.equal(ui.captures.length, 1);
  const old = ui.captures[0];
  ui.window.fire("blur");
  finish();
  await settle();
  pushKeys(old);
  pushKeys(old, "down");
  await ui.tick(250);
  assert.ok(ui.captureStops.includes(old.captureId));
  assert.equal(ui.document.getElementById("remote-shield").open, false, "no ready capture to pause");
  assert.deepEqual(ui.moves.filter(nonzero), []);
});

test("disconnecting and reconnecting a robot requires a new remote session and a fresh press", async t => {
  const robot = { id: "test-bumi", name: "Bumi", rssi: -50 };
  const ui = await renderer(t, { remote: true, robotStatus: 2, scanDevices: [robot] });
  const old = await beginRemote(ui);
  pushKeys(old);
  pushKeys(old, "up");
  await settle();
  await click(ui, "remote-shield-close");
  await click(ui, "disconnect");
  await ui.tick(100);
  await click(ui, "connect");
  await ui.chooseMode("walk");
  const start = ui.moves.length;
  pushKeys(old);
  pushKeys(old, "down");
  await ui.tick(200);
  assert.deepEqual(ui.moves.slice(start).filter(nonzero), []);
  await click(ui, "remote-toggle");
  const current = ui.captures.at(-1);
  assert.notEqual(current.captureId, old.captureId);
  pushKeys(current);
  pushKeys(current, "left");
  await settle();
  assert.deepEqual(ui.moves.at(-1), [0, 80, 0]);
  assert.equal(ui.movementRequests.at(-1).remoteCaptureId, current.captureId);
  pushKeys(current);
  await settle();
  assert.deepEqual(ui.moves.at(-1), stopped);
  pushKeys(current, "up");
  await settle();
  assert.ok(ui.moves.at(-1)[0] > 0);
  pushKeys(current);
  await settle();
  assert.deepEqual(ui.moves.at(-1), stopped);
});

test("opening a camera with saved grid data remains local until a named visual task starts", async t => {
  const oldMap = JSON.stringify(Array.from({ length: 25 }, (_, i) =>
    ({ terrain: "floor", name: i === 1 ? "讲台" : "" })));
  const stored = new Map([["keepwork.bumi.floor-map.v1", oldMap]]);
  let seen = 0;
  const ui = await classroomRenderer(t, false, { storage: stored, observe: () => ++seen === 1
    ? classroomScene(0.1) : classroomScene(0.2) });
  await ui.tick(8000);
  assert.equal(ui.calls.includes("locateVision"), false);
  assert.deepEqual(ui.moves, []);
  await ui.say("走到讲台");
  await ui.tick(700);
  assert.deepEqual(ui.steps().map(r => r.action), ["forward"]);
  const scenes = ui.scenes();
  assert.equal(scenes.length, 2);
  assert.equal(new Set(scenes.map(r => r.imageDataUrl)).size, 2);
  assert.ok(scenes.every(r => r.sceneTarget === "讲台" && !Object.hasOwn(r, "gridSize") && !Object.hasOwn(r, "goalCell")));
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.equal(stored.get("keepwork.bumi.floor-map.v1"), oldMap);
  assert.deepEqual(ui.guidanceRequests, []);
});

test("BLE link loss discards only the matching connection and a late movement response cannot restore it", async t => {
  let finish;
  const firstWrite = new Promise(resolve => { finish = resolve; });
  const ui = await renderer(t, {
    initial: { connectionId: "current-link" }, remote: true, robotStatus: 2,
    beforeMove: count => count === 1 ? firstWrite : undefined,
  });
  const capture = await beginRemote(ui);
  assert.ok([...ui.listeners].some(listener => listener.event === "bumi:disconnected" && listener.target === "bumi-control"));
  ui.emit("bumi:disconnected", { id: "test-bumi", connectionId: "older-link" });
  ui.emit("bumi:disconnected", { id: "different-robot", connectionId: "current-link" });
  pushKeys(capture);
  pushKeys(capture, "down");
  assert.equal(ui.movementRequests.length, 1);
  assert.equal(ui.movementRequests[0].remoteCaptureId, capture.captureId);
  ui.emit("bumi:disconnected", { id: "test-bumi", connectionId: "current-link" });
  assert.ok(ui.captureStops.includes(capture.captureId));
  pushKeys(capture);
  pushKeys(capture, "up");
  finish();
  await settle();
  await ui.tick(500);
  assert.deepEqual(ui.document.getElementById("connection-state").dataset.state, "offline");
  assert.match(ui.document.getElementById("remote-status").textContent, /停止状态未知/);
  assertRemotePaused(ui, /停止状态未知/);
  assert.equal(ui.movementRequests.length, 1, "the disconnected transport cannot be sent stop or replayed movement");
});

test("a native release that overtakes a short tap sends stop and leaves the remote ready for a fresh press", async t => {
  let rejectMove;
  const write = new Promise((_, reject) => { rejectMove = reject; });
  const ui = await renderer(t, {
    remote: true, robotStatus: 2, beforeMove: count => count === 1 ? write : undefined,
  });
  const capture = await beginRemote(ui);
  pushKeys(capture);
  pushKeys(capture, "up");
  pushKeys(capture);
  rejectMove("遥控方向键已释放或遥控会话已结束。");
  await settle();
  assert.deepEqual(ui.moves[1], stopped);
  assert.equal(ui.captureStops.length, 0);
  pushKeys(capture, "down");
  await settle();
  assert.ok(ui.moves.at(-1)[0] < 0);
  assert.equal(ui.movementRequests.at(-1).remoteCaptureId, capture.captureId);
  pushKeys(capture);
  await settle();
  assert.deepEqual(ui.moves.at(-1), stopped);
});

test("legacy hosts without teachVersion hide the teach panel and keep ordinary actions working", async t => {
  const ui = await renderer(t);
  assert.equal(ui.document.getElementById("teach-panel").hidden, true);
  const wave = ui.document.querySelectorAll("[data-command]").find(item => item.dataset.command === "wave");
  assert.equal(wave.disabled, false);
  wave.click();
  await settle();
  assert.deepEqual(ui.actions, ["wave"]);
});

test("teach recording locks motion, counts down, saves the name, refreshes, plays, and deletes custom actions", async t => {
  const ui = await renderer(t, { initial: { teachVersion: 1, teachActions: [] } });
  const doc = ui.document;
  assert.equal(doc.getElementById("teach-panel").hidden, false);
  await ui.chooseMode("run");
  assert.equal(ui.forward.disabled, false);

  doc.getElementById("teach-start").click();
  await settle();
  assert.equal(ui.actions.at(-1), "startTeach");
  assert.equal(doc.getElementById("teach-start").hidden, true);
  assert.equal(doc.getElementById("teach-stop").hidden, false);
  assert.equal(doc.getElementById("teach-timer").hidden, false);
  assert.equal(doc.getElementById("teach-timer").textContent, "录制中 · 剩余 60 秒");
  assert.equal(ui.forward.disabled, true);
  assert.equal(doc.getElementById("walk-mode").disabled, true);
  assert.equal(doc.getElementById("run-mode").disabled, true);

  await ui.tick(5000);
  assert.equal(doc.getElementById("teach-timer").textContent, "录制中 · 剩余 55 秒");

  doc.getElementById("teach-stop").click();
  await settle();
  assert.equal(ui.actions.at(-1), "startTeach", "naming leaves the recording available to save");
  assert.equal(ui.robotSnapshot.teachRecording, true);
  assert.equal(doc.getElementById("walk-mode").disabled, true);
  assert.equal(doc.getElementById("run-mode").disabled, true);
  assert.equal(doc.getElementById("teach-save-box").hidden, false);
  assert.equal(doc.getElementById("teach-save").disabled, true);

  const nameInput = doc.getElementById("teach-name");
  nameInput.value = "左摆臂";
  nameInput.fire("input");
  assert.equal(doc.getElementById("teach-save").disabled, false);

  nameInput.fire("keydown", { key: "Enter", isComposing: true });
  await settle();
  assert.equal(ui.actions.at(-1), "startTeach", "confirming an IME candidate keeps the recording open");
  nameInput.fire("keydown", { key: "Enter", isComposing: false });
  await settle();
  assert.deepEqual(ui.actions.slice(-2), ["saveTeach", "teachList"]);
  assert.equal(ui.actions.includes("stopTeach"), false);
  assert.deepEqual(ui.commandRequests.at(-2).command, { action: "saveTeach", name: "左摆臂" });
  assert.equal(doc.getElementById("teach-save-box").hidden, true);

  const list = doc.getElementById("teach-list");
  assert.equal(list.children.length, 1);
  const buttons = list.children[0].children[1].children;
  const playBtn = buttons[0];
  const deleteBtn = buttons[1];
  assert.equal(playBtn.dataset.teachPlay, "1");
  assert.equal(deleteBtn.dataset.teachDelete, "1");

  await ui.chooseMode("walk");
  playBtn.click();
  await settle();
  assert.deepEqual(ui.commandRequests.at(-1).command, { action: "playTeach", id: 1 });
  assert.equal(ui.forward.disabled, true, "playing a custom teach action clears the selected gait");

  let confirmed = false;
  ui.window.confirm = () => { confirmed = true; return false; };
  deleteBtn.click();
  await settle();
  assert.equal(confirmed, true);
  assert.equal(ui.actions.includes("deleteTeach"), false);

  ui.window.confirm = () => true;
  deleteBtn.click();
  await settle();
  assert.deepEqual(ui.commandRequests.at(-1).command, { action: "deleteTeach", id: 1 });
  assert.equal(list.children.length, 1);
  assert.match(list.children[0].textContent, /暂无已加载的自定义动作/);
});

test("consecutive recordings keep both Chinese names when the second save takes another list read to appear", async t => {
  let secondReady = false;
  const ui = await renderer(t, {
    initial: { teachVersion: 1, teachActions: [] },
    readTeachList: actions => secondReady ? actions : actions.slice(0, 1),
  });
  const control = id => ui.document.getElementById("teach-" + id);
  const names = () => control("list").children.map(row => row.children[0].children[0].textContent);
  for (const name of ["测试", "挥手"]) {
    control("start").click();
    await settle();
    await ui.tick(4000);
    control("stop").click();
    await settle();
    assert.equal(ui.robotSnapshot.teachRecording, true);
    assert.equal(control("save-box").hidden, false);
    control("name").value = name;
    control("name").fire("input");
    control("save").click();
    await settle();
    assert.deepEqual(ui.commandRequests.at(-2).command, { action: "saveTeach", name });
    assert.equal(ui.actions.at(-1), "teachList");
    assert.deepEqual(names(), ["测试"]);
  }
  assert.match(control("status").textContent, /未|尚|暂|稍后/);

  secondReady = true;
  control("refresh").click();
  await settle();
  assert.deepEqual(names(), ["测试", "挥手"]);
  assert.match(control("status").textContent, /挥手.*#2/);
  control("list").children[1].children[1].children[0].click();
  await settle();
  assert.deepEqual(ui.commandRequests.at(-1).command, { action: "playTeach", id: 2 });
  assert.equal(ui.actions.filter(action => action === "saveTeach").length, 2);
});

test("discard while naming sends the stop command and releases the teaching lock", async t => {
  const ui = await renderer(t, { initial: { teachVersion: 1, teachActions: [] } });
  const control = id => ui.document.getElementById("teach-" + id);
  control("start").click();
  await settle();
  control("stop").click();
  await settle();
  control("discard").click();
  await settle();
  assert.deepEqual(ui.actions, ["startTeach", "stopTeach"]);
  assert.equal(control("save-box").hidden, true);
  assert.equal(control("start").disabled, false);
  assert.equal(ui.document.getElementById("walk-mode").disabled, false);
});

test("the 60-second limit still stops an active recording while it is being named", async t => {
  const ui = await renderer(t, { initial: { teachVersion: 1, teachActions: [] } });
  const control = id => ui.document.getElementById("teach-" + id);
  control("start").click();
  await settle();
  await ui.tick(58_000);
  control("stop").click();
  await settle();
  assert.deepEqual(ui.actions, ["startTeach"]);
  control("name").value = "招手";
  control("name").fire("input");
  await ui.tick(2000);
  assert.deepEqual(ui.actions, ["startTeach", "stopTeach"]);
  assert.equal(control("save-box").hidden, false);
  assert.equal(control("name").value, "招手");
  assert.equal(control("save").disabled, false);
  control("save").click();
  await settle();
  assert.deepEqual(ui.actions, ["startTeach", "stopTeach", "saveTeach", "teachList"]);
  assert.deepEqual(ui.commandRequests.at(-2).command, { action: "saveTeach", name: "招手" });
});

test("teach recording auto-stops at 60 seconds and voice box supports teach commands", async t => {
  const ui = await renderer(t, { initial: { teachVersion: 1, teachActions: [{ id: 2, name: "招手", duration: 4, time: null }] } });
  const doc = ui.document;
  doc.getElementById("voice-command").value = "开始示教";
  doc.getElementById("voice-run").click();
  await settle();
  assert.equal(ui.actions.at(-1), "startTeach");
  await ui.tick(60_000);
  assert.equal(ui.actions.at(-1), "stopTeach");
  assert.equal(doc.getElementById("teach-save-box").hidden, false);
  doc.getElementById("teach-discard").click();
  await settle();
  assert.equal(ui.actions.filter(action => action === "stopTeach").length, 1);
  assert.equal(doc.getElementById("teach-save-box").hidden, true);

  doc.getElementById("voice-command").value = "回放招手";
  doc.getElementById("voice-run").click();
  await settle();
  assert.deepEqual(ui.commandRequests.at(-1).command, { action: "playTeach", id: 2 });
});

test("after a forward step with the classroom camera open, AI inspects a fresh frame and continues until it says stop", async t => {
  const replies = [
    { continue: true, reason: "前方地面畅通" },
    { continue: false, reason: "前方出现课桌" },
  ];
  const ui = await classroomRenderer(t, false, {
    walkContinue: () => replies.shift(),
  }, { walkContinueVersion: 1, classroomPulseVersion: 1 });
  assert.equal(ui.document.getElementById("class-walk-continue-setting").hidden, false);
  assert.equal(ui.document.getElementById("class-walk-continue").checked, true);

  await ui.say("向前走一步");
  assert.deepEqual(ui.steps().map(s => s.action), ["forward"]);
  assert.equal(ui.scenes().length, 0, "the first step runs before the post-step frame check");

  await ui.tick(700);
  assert.equal(ui.scenes().length, 1);
  assert.deepEqual(ui.scenes()[0].walkContinue, { calibratedFloor: true, stepM: 0.2 });
  assert.equal(Object.hasOwn(ui.scenes()[0], "searchView"), false, "fixed classroom camera uses passive view");
  assert.deepEqual(ui.steps().map(s => s.action), ["forward", "forward"]);

  await ui.tick(700);
  assert.equal(ui.scenes().length, 2);
  assert.notEqual(ui.scenes()[0].imageDataUrl, ui.scenes()[1].imageDataUrl);
  assert.deepEqual(ui.steps().map(s => s.action), ["forward", "forward"]);
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.match(ui.document.getElementById("voice-status").textContent, /已前进 2 步，AI 判断停止继续行走（前方出现课桌）/);
});

async function openForwardBoxCamera(ui) {
  let onBoxFrame;
  ui.window.__keepworkBoxCamera = {
    current: () => ({ label: "xiaozhi-box" }),
    open(onFrame) {
      onBoxFrame = onFrame;
      return Promise.resolve(() => {});
    },
  };
  ui.window.__keepworkBoxCameraNotify({ label: "xiaozhi-box" });
  await settle();
  ui.document.getElementById("vision-device").value = "xiaozhi-box";
  await click(ui, "vision-toggle");
  onBoxFrame("frame-0");
  await settle();
  await ui.chooseMode("walk");
  return onBoxFrame;
}

for (const supported of [true, false]) {
  test(`counted walking with the box camera ${supported ? "tracks a forward ground reference" : "requires a fixed camera on an older host"}`, async t => {
    let frames = 0;
    const ui = await renderer(t, {
      robotStatus: 2,
      initial: { ...countedWalkCapabilities, sceneVisionVersion: 1, automaticWalkClearanceVersion: 1,
        walkFloorScaleVersion: 1, ...(supported && { searchViewVersion: 1 }), connectionId: "test-link", visionVersion: 2 },
      classroom: { uncalibrated: true, walkPath() {
        const y = 0.6 + 0.04 * frames++;
        return { robot: { x: 0.5, y }, headingPoint: { x: 0.5, y: y - 0.1 },
          clear: frames === 1, reason: "下一步内有椅腿" };
      } },
    });
    const onBoxFrame = await openForwardBoxCamera(ui);
    ui.document.getElementById("voice-command").value = "向前走两步";
    ui.document.getElementById("voice-run").click();
    await settle();
    onBoxFrame("frame-1");
    await settle();
    const scenes = () => ui.classroomRequests.filter(r => r.operation === "locateVision");
    const steps = () => ui.classroomRequests.filter(r => r.operation === "classroomStep");
    if (!supported) {
      assert.deepEqual(scenes(), []);
      assert.deepEqual(steps(), []);
      assert.match(ui.document.getElementById("voice-status").textContent, /固定/);
      return;
    }
    assert.equal(scenes().length, 1);
    assert.equal(scenes()[0].searchView, "dominant");
    assert.deepEqual(scenes()[0].walkPath, { direction: "forward", calibratedFloor: false });
    assert.equal(ui.snapshotPaint.images.at(-1), scenes()[0].imageDataUrl);
    assert.deepEqual(ui.snapshotPaint.labels, []);
    assert.deepEqual(ui.previewLabels, []);
    assert.deepEqual(steps().map(step => step.action), ["forward"]);
    await ui.tick(700);
    onBoxFrame("frame-2");
    await settle();
    assert.equal(scenes().length, 2);
    assert.equal(scenes()[1].searchView, "dominant");
    assert.deepEqual(scenes()[1].walkPath.priorAnchor, { x: 0.5, y: 0.6 });
    assert.equal(steps().length, 1);
    assert.match(ui.document.getElementById("voice-status").textContent, /下一步内有椅腿/);
  });
}

test("after a forward step with the built-in forward box camera open, AI captures from the box camera using dominant view", async t => {
  const replies = [
    { continue: true, reason: "正前方空旷" },
    { continue: false, reason: "前方靠近墙面" },
  ];
  const ui = await renderer(t, {
    robotStatus: 2,
    initial: { sceneVisionVersion: 1, walkContinueVersion: 1, searchViewVersion: 1, classroomPulseVersion: 1, connectionId: "test-link", visionVersion: 2 },
    classroom: { uncalibrated: true, walkContinue: () => replies.shift() },
  });
  const onBoxFrame = await openForwardBoxCamera(ui);

  ui.document.getElementById("voice-command").value = "前进";
  ui.document.getElementById("voice-run").click();
  await settle();
  assert.deepEqual(ui.classroomRequests.filter(r => r.operation === "classroomStep").map(s => s.action), ["forward"]);

  const settleFirst = ui.tick(700);
  await settle();
  onBoxFrame("frame-1");
  await settleFirst;
  await settle();
  const visions1 = ui.classroomRequests.filter(r => r.operation === "locateVision");
  assert.equal(visions1.length, 1);
  assert.equal(visions1[0].searchView, "dominant", "built-in forward camera automatically uses dominant forward prompt");
  assert.deepEqual(visions1[0].walkContinue, { calibratedFloor: false });
  assert.deepEqual(ui.classroomRequests.filter(r => r.operation === "classroomStep").map(s => s.action), ["forward", "forward"]);

  const settleSecond = ui.tick(700);
  await settle();
  onBoxFrame("frame-2");
  await settleSecond;
  await settle();
  const visions2 = ui.classroomRequests.filter(r => r.operation === "locateVision");
  assert.equal(visions2.length, 2);
  assert.equal(visions2[1].searchView, "dominant");
  assert.equal(ui.classroomRequests.at(-1).operation, "endClassroom");
  assert.match(ui.document.getElementById("voice-status").textContent, /已前进 2 步，AI 判断停止继续行走（前方靠近墙面）/);
});

test("walk-continue check respects its toggle, ignores non-forward steps, and stays hidden on legacy hosts", async t => {
  const ui = await classroomRenderer(t, false, {
    walkContinue: () => { throw new Error("should not call walkContinue"); },
  }, { walkContinueVersion: 1, classroomPulseVersion: 1 });
  // Non-forward steps do not invoke walkContinue even when enabled.
  await ui.say("后退一步");
  await ui.tick(700);
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["beginClassroom", "classroomStep", "endClassroom"]);

  // Unchecking the toggle restores single-step forward without vision calls.
  ui.classroomRequests.length = 0;
  const toggle = ui.document.getElementById("class-walk-continue");
  toggle.checked = false;
  toggle.fire("change");
  await ui.say("向前走一步");
  await ui.tick(700);
  assert.deepEqual(ui.classroomRequests.map(r => r.operation), ["beginClassroom", "classroomStep", "endClassroom"]);
});

test("legacy hosts without walkContinueVersion hide the walk-continue toggle and keep single-step behavior unchanged", async t => {
  const legacyUi = await classroomRenderer(t, false, {}, { classroomPulseVersion: 1 });
  assert.equal(legacyUi.document.getElementById("class-walk-continue-setting").hidden, true);
  await legacyUi.say("向前走一步");
  await legacyUi.tick(700);
  assert.deepEqual(legacyUi.classroomRequests.map(r => r.operation), ["beginClassroom", "classroomStep", "endClassroom"]);
});

test("classroom blocks run locally by default and cancel the active twin step on disconnect", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const ids = new Map(Array.from(read("bumi-classroom.html").matchAll(/\bid="(blocks-[^"]+|block-editor)"/g),
    ([, id]) => [id, new Control()]));
  const get = id => ids.get("blocks-" + id);
  get("target").append(new Control(), new Control());
  get("target").value = "virtual";
  Object.assign(get("repeat"), { valueAsNumber: 1, validity: { valid: true }, reportValidity: () => true });
  get("palette").querySelectorAll = () => get("palette").children;
  new Control().append(get("sequence"));
  const document = Object.assign(new Control(), {
    documentElement: { toggleAttribute(name, enabled) { this[name] = enabled; } },
    getElementById: id => ids.get(id),
    querySelector: selector => ids.get(selector.slice(1)),
    createElement: () => new Control(),
  });
  const exports = {};
  vm.runInNewContext(compileRenderer("bumi-classroom-blocks"), {
    exports, document, window: Object.assign(new Control(), { setTimeout, clearTimeout }), AbortController,
  });
  const virtual = [];
  const physical = [];
  let finish;
  const editor = exports.bindClassroomBlocks({
    ready: () => true,
    prepare: async () => {},
    changed() {},
    virtual: motion => virtual.push(motion),
    physical(step, motion, epoch) {
      physical.push({ step, motion, epoch });
      if (motion) return new Promise(resolve => { finish = resolve; });
      return Promise.resolve();
    },
    nextStep: () => 1,
  });
  const start = () => {
    const event = new Event("click");
    Object.defineProperty(event, "isTrusted", { value: true });
    get("run").dispatchEvent(event);
  };
  const palette = get("palette").children;
  assert.equal(palette.filter(block => !block.hidden).length, 4);
  get("flow").click();
  assert.deepEqual(palette.filter(block => !block.hidden).map(block => block.dataset.block), ["wait"]);
  get("motion").click();
  palette[0].click();
  start();
  await settle();
  assert.deepEqual(virtual, ["forward"]);
  t.mock.timers.tick(400);
  await settle();
  assert.equal(editor.running, false);
  assert.equal(virtual.at(-1), null);
  assert.deepEqual(physical, []);
  get("palette").children[2].click();
  editor.connection(42, "Bumi");
  get("target").value = "twin";
  get("target").fire("change");
  assert.equal(document.documentElement["data-twin-mode"], true);
  assert.equal(get("safety-toast").hidden, false);
  start();
  await settle();
  assert.deepEqual(physical, [{ step: 1, motion: "forward", epoch: 42 }]);
  editor.connection();
  assert.equal(get("target").value, "virtual");
  assert.equal(document.documentElement["data-twin-mode"], false);
  assert.equal(get("safety-toast").hidden, true);
  assert.deepEqual(physical.at(-1), { step: 1, motion: null, epoch: undefined });
  finish();
  await settle();
  assert.equal(physical.length, 2);
  assert.equal(editor.running, false);
  assert.match(get("status").textContent, /已停止/);
});
