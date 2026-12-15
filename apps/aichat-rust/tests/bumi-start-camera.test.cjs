const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");

const sources = new Map(["bumi-embodied", "bumi-vision", "bumi-start-camera"].map(name => {
  const file = path.join(__dirname, "../src", name + ".ts");
  const js = ts.transpileModule(fs.readFileSync(file, "utf8"), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  return [name, js];
}));
function load(name, globals = {}) {
  const api = {};
  vm.runInNewContext(sources.get(name), {
    exports: api, require: id => id === "./bumi-robot-camera" ? { openRobotCamera: globals.openRobotCamera } : load(id.slice(2), globals), ...globals,
  });
  return api;
}

const room = { roomWidth: 10, roomDepth: 8 };
const entireFloor = { left: 0, front: 0, width: 10, depth: 8 };
// A perspective view. The center of the floor is at the intersection of the
// diagonals, not at the bounding box center.
const corners = [{ x: .3, y: .25 }, { x: .7, y: .25 }, { x: .9, y: .85 }, { x: .1, y: .85 }];
const feet = { x: .5, y: .45 };
const forward = { x: .5, y: .35 };

test("projects robot feet and heading through a perspective camera onto the chosen floor rectangle", () => {
  const { cameraFloorPose } = load("bumi-start-camera");
  const points = [...corners, feet, forward];
  const pose = cameraFloorPose(points, room, { left: 2, front: 1, width: 4, depth: 2 });
  assert.ok(Math.abs(pose.x - (-1)) < 1e-10);
  assert.ok(Math.abs(pose.z - (-2)) < 1e-10);
  assert.ok(Math.abs(Math.abs(pose.yaw) - Math.PI) < 1e-10);
  // A camera facing the opposite direction reverses the screen ordering.
  const mirrored = points.map(p => ({ x: 1 - p.x, y: p.y }));
  assert.ok(Math.abs(cameraFloorPose(mirrored, room, entireFloor).z) < 1e-10);
});

test("rejects ambiguous ground references and points outside the selected floor", () => {
  const { cameraFloorPose } = load("bumi-start-camera");
  assert.throws(() => cameraFloorPose([corners[0], corners[2], corners[1], corners[3]], room, entireFloor), /四个角/);
  assert.throws(() => cameraFloorPose([...corners.slice(0, 3), corners[1]], room, entireFloor), /四个角/);
  assert.throws(() => cameraFloorPose([...corners, { x: .5, y: .1 }], room, entireFloor), /区域内/);
  assert.throws(() => cameraFloorPose([...corners, feet, feet], room, entireFloor), /朝向点/);
  assert.throws(() => cameraFloorPose(corners, room, { ...entireFloor, width: Infinity }), /教室范围/);
  assert.throws(() => cameraFloorPose(corners, room, { ...entireFloor, left: .1 }), /教室范围/);
});

function cameraFixture(openStream, { locate, localStorage, deviceId = "test", jpeg = "dGVzdA==", forceSetup = false } = {}) {
  class Element {
    children = new Map();
    hidden = false;
    videoWidth = 640;
    videoHeight = 480;
    readyState = 2;
    querySelector(key) {
      if (!this.children.has(key)) this.children.set(key, new Element());
      return this.children.get(key);
    }
    getContext() { return new Proxy({}, { get: () => () => {} }); }
    toDataURL() { return "data:image/jpeg;base64," + jpeg; }
    getBoundingClientRect() { return { left: 30, top: 20, width: 320, height: 240 }; }
    setAttribute() {}
    focus() {}
    showModal() {}
    remove() {}
    replaceChildren() {}
    play() { return Promise.resolve(); }
  }
  let dialog, requests = 0, stops = 0;
  const track = { stop() { stops++; }, getSettings: () => ({ deviceId }) };
  const stream = { getTracks: () => [track], getVideoTracks: () => [track] };
  const document = Object.assign(new EventTarget(), {
    createElement: () => new Element(),
    body: { appendChild: el => { dialog = el; } },
  });
  const api = load("bumi-start-camera", { document, window: Object.assign(new EventTarget(), {
    setTimeout, clearTimeout, localStorage,
  }), HTMLElement: Element,
    navigator: { mediaDevices: {
      async getUserMedia(options) {
        assert.equal(options.audio, false);
        requests++;
        if (openStream) await openStream();
        return stream;
      },
      enumerateDevices: async () => [],
    } },
  });
  const controller = new AbortController();
  const result = locate ? api.syncStartPose(room, controller.signal, locate, forceSetup) : api.captureStartPose(room, controller.signal);
  return { result, controller, el: key => dialog.querySelector(key), requests: () => requests, stops: () => stops };
}

test("a user gesture opens the camera, freezing a frame releases it before any placement is confirmed", async () => {
  const camera = cameraFixture();
  assert.equal(camera.requests(), 0);
  camera.el("[data-open]").onclick();
  await new Promise(setImmediate);
  assert.equal(camera.requests(), 1);
  camera.el("[data-snap]").onclick();
  assert.equal(camera.stops(), 1);
  for (const p of [...corners, feet, forward]) {
    camera.el("canvas").onclick({ clientX: 30 + p.x * 320, clientY: 20 + p.y * 240 });
  }
  assert.equal(camera.el("[data-use]").hidden, false);
  camera.el("[data-use]").onclick();
  const pose = await camera.result;
  assert.ok(Math.abs(pose.x) < 1e-10 && Math.abs(pose.z) < 1e-10);
  assert.equal(camera.stops(), 1);
});

test("a registered floor supports a fresh one-click sync and rejects uncertain or mismatched camera observations", { timeout: 5000 }, async () => {
  const entries = new Map(), submissions = [];
  const localStorage = {
    getItem: key => entries.get(key),
    setItem: (key, value) => entries.set(key, value),
    removeItem: key => entries.delete(key),
  };
  const next = (callback, options) => cameraFixture(undefined, {
    localStorage, locate: async jpeg => { submissions.push(jpeg); return callback(); }, ...options,
  });
  const tick = () => new Promise(setImmediate);
  const board = () => ({ robot: feet, headingPoint: forward });
  const first = next(board);
  await tick();
  first.el("[data-snap]").onclick();
  for (const point of corners) first.el("canvas").onclick({ clientX: 30 + 320 * point.x, clientY: 20 + 240 * point.y });
  assert.equal(submissions.length, 0);
  first.el("[data-use]").onclick();
  const pose = await first.result;
  assert.equal(pose.reconfigured, true);
  assert.ok(Math.abs(pose.x) < 1e-8 && Math.abs(pose.z) < 1e-8 && Math.abs(Math.abs(pose.yaw) - Math.PI) < 1e-8);
  assert.equal(entries.size, 1);
  for (const [x, yaw] of [[.4, -Math.PI / 2], [.6, Math.PI / 2]]) {
    const live = next(() => ({ robot: feet, headingPoint: { x, y: feet.y } }), { jpeg: "bmV3" + x });
    live.el("video").readyState = 1;
    await tick();
    live.el("video").readyState = 2;
    const turned = await live.result;
    assert.equal(turned.reconfigured, undefined);
    assert.equal(live.requests(), 1);
    assert.equal(live.stops(), 1);
    assert.equal(submissions.at(-1), "data:image/jpeg;base64,bmV3" + x);
    assert.ok(Math.abs(turned.x - pose.x) < 1e-8 && Math.abs(turned.z - pose.z) < 1e-8);
    assert.ok(Math.abs(turned.yaw - yaw) < 1e-8);
  }
  const uncertain = next(() => ({ robot: feet, reason: "朝向被遮挡" }));
  await tick();
  assert.match(uncertain.el(".camera-note").textContent, /朝向被遮挡/);
  uncertain.controller.abort();
  assert.equal(await uncertain.result, null);
  let done;
  const cancelled = next(() => new Promise(resolve => { done = resolve; }));
  await tick();
  cancelled.controller.abort();
  done(board());
  assert.equal(await cancelled.result, null);
  const count = submissions.length;
  const changed = next(board, { deviceId: "another" });
  await tick();
  assert.equal(submissions.length, count, "a different camera must be registered before sending a frame");
  assert.equal(changed.el("[data-snap]").hidden, false);
  changed.controller.abort();
  const moved = next(board, { forceSetup: true });
  await tick();
  moved.controller.abort();
  assert.equal(entries.size, 1, "canceling setup preserves the committed reference");
});

test("canceling while camera permission is pending releases a late stream and returns no pose", async () => {
  let ready;
  const camera = cameraFixture(() => new Promise(resolve => { ready = resolve; }));
  camera.el("[data-open]").onclick();
  camera.controller.abort();
  assert.equal(await camera.result, null);
  ready();
  await new Promise(setImmediate);
  assert.equal(camera.stops(), 1);
});

test("camera denial allows retry and cancel without creating a pose", async () => {
  const camera = cameraFixture(async () => { throw new Error("permission denied"); });
  camera.el("[data-open]").onclick();
  await new Promise(setImmediate);
  assert.match(camera.el(".camera-note").textContent, /相机权限/);
  assert.equal(camera.el("[data-open]").disabled, false);
  camera.el("[data-cancel]").onclick();
  assert.equal(await camera.result, null);
  assert.equal(camera.stops(), 0);
});
