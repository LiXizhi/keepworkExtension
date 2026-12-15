const test = require("node:test");
const assert = require("node:assert/strict");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const { execFile } = require("node:child_process");
const { promisify } = require("node:util");

const origin = "http://127.0.0.1:1430";
const browserOptions = { skip: process.env.KEEPWORK_CLASSROOM_BROWSER_TESTS !== "1", timeout: 120_000 };

async function prepareClassroom(t, { fakeCamera = false, hasTouch = false } = {}) {
  const { chromium } = require("playwright-core");
  const useD3D = process.platform === "win32" && process.env.KEEPWORK_CLASSROOM_D3D11 === "1";
  const browser = await chromium.launch({
    channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || "chrome",
    args: ["--enable-webgl", "--use-gl=angle",
      ...(useD3D ? ["--use-angle=d3d11"] : ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"]),
      "--autoplay-policy=no-user-gesture-required",
      ...(fakeCamera ? ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"] : [])],
  });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1040, height: 700 }, hasTouch });
  // The gait checks measure displacement per frame. On 120/144 Hz panels a
  // 0.32 m/s reverse step travels <3 mm per frame. Sample at most 60 Hz on
  // the hardware path, using browser timestamps and real rendered frames.
  if (useD3D) await page.addInitScript(() => {
    if (window === top) return;
    const request = window.requestAnimationFrame.bind(window);
    const callbacks = new Map();
    let next = 0, last = -Infinity, queued = false;
    function tick(now) {
      if (now - last < 16) { request(tick); return; }
      last = now;
      queued = false;
      for (const id of [...callbacks.keys()]) {
        const fn = callbacks.get(id);
        callbacks.delete(id);
        fn?.(now);
      }
    }
    window.requestAnimationFrame = fn => {
      if (!queued) { queued = true; request(tick); }
      callbacks.set(++next, fn);
      return next;
    };
    window.cancelAnimationFrame = id => callbacks.delete(id);
  });
  if (fakeCamera) await page.context().grantPermissions(["camera"], { origin });
  const errors = [];
  page.on("pageerror", error => errors.push(error.stack || error.message));
  page.on("console", message => {
    if (message.type() === "error") console.error("Classroom console:", message.text());
  });
  page.on("requestfailed", request => console.error("Classroom request failed:", request.url(), request.failure()));
  const app = path.join(__dirname, "..");
  const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html", ".mp3": "audio/mpeg" };
  await page.route(origin + "/**", async route => {
    const name = new URL(route.request().url()).pathname.slice(1);
    if (!name) return route.fulfill({ contentType: "text/html", body: `
      <!doctype html><style>body { margin: 0 } iframe { display: block; width: 100vw; height: min(100vh, 640px); border: 0 }</style>
      <iframe sandbox="allow-scripts" src="/bumi-simulator.html" title="Classroom"></iframe>` });
    if (name === "closed") return route.fulfill({ contentType: "text/html", body: "<title>Classroom closed</title>" });
    if (name === "tauri-core.js") return route.fulfill({ contentType: "text/javascript", body: `
      export class Channel {}
      export async function invoke(command, args) {
        (window.classroomCalls ??= []).push(command);
        if (command === "bumi_robot_camera" && window.robotCamera) return window.robotCamera(args);
        if (command === "bumi_simulator_locate") {
          if (!args.imageDataUrl?.startsWith("data:image/jpeg;base64,")) throw new Error("Expected a fresh camera JPEG");
          const result = window.cameraObservations?.shift();
          if (!result) throw new Error("模拟视觉未能确认机器人朝向。");
          return result;
        }
        if (command === "bumi_simulator_twin" && args === undefined) {
          if (window.twinUnavailable) throw new Error("command unavailable");
          return window.twinSnapshot ?? { connected: false, deviceName: null, battery: null, status: null };
        }
        if (command === "bumi_simulator_program" && window.programStep) return window.programStep(args);
        if (command === "bumi_remote_input" && window.openRemote) {
          if (args.enabled) return window.openRemote();
          return;
        }
        if (command === "bumi_simulator_layout" && args.request?.operation === "list") {
          return { schemaVersion: 1, revision: 0, layouts: [] };
        }
        if (command !== "bumi_simulator_close") throw new Error("Unexpected native call: " + command);
        location.assign("/closed");
      }
    ` });
    if (["src/bumi-simulator.ts", "src/bumi-classroom-blocks", "src/bumi-workspace", "src/bumi-start-camera", "src/bumi-robot-camera", "src/bumi-vision", "src/bumi-embodied"].includes(name)) {
      const ts = require("typescript");
      const source = (await readFile(path.join(app, name.endsWith(".ts") ? name : name + ".ts"), "utf8"))
        .replace('"@tauri-apps/api/core"', '"/tauri-core.js"');
      const { outputText } = ts.transpileModule(source, {
        compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
      });
      return route.fulfill({ contentType: "text/javascript", body: outputText });
    }
    const contentType = types[path.extname(name)];
    if (["bumi-classroom.html", "src/typography.css", "src/bumi-classroom.css", "src/bumi-start-camera.css"].includes(name)) {
      return route.fulfill({ contentType, body: await readFile(path.join(app, name)) });
    }
    if (!name.startsWith("bumi-")) return route.abort();
    return route.fulfill({ contentType, body: await readFile(path.join(app, "public", name)) });
  });
  await page.route("https://**/*", route => route.abort());
  await page.addInitScript(() => {
    if (window === top) {
      window.petMenuSelections = [];
      window.screenshotRequests = 0;
      window.addEventListener("message", event => {
        const state = event.data?.bumiSimulator;
        if (location.pathname === "/" && state === "layout-request") {
          event.source.postMessage({ bumiSimulator: "layout-load", layout: null }, "*");
        } else if (location.pathname === "/" && state === "layout-save") {
          event.source.postMessage({ bumiSimulator: "layout-save-result", saved: true }, "*");
        }
        if (["ready", "missing-assets", "unavailable", "no-webgl"].includes(state)) window.simulatorStatus = state;
        if (state === "screenshot-request") window.screenshotRequests++;
        if (state === "pet-menu") {
          window.petMenu = event.data;
          window.petMenuSelections.push(event.data.selection);
        }
      });
      return;
    }
    window.addEventListener("message", event => {
      if (event.source === parent && event.data?.bumiSimulator === "sync-apply") {
        window.appliedSync = event.data;
      }
    });
    Object.defineProperty(window, "mountClassroomSimulator", { configurable: true, set(mount) {
      Object.defineProperty(window, "mountClassroomSimulator", { value: (...args) => {
        const simulator = mount(...args);
        window.setClassroomMode = simulator.setMode;
        return simulator;
      } });
    } });
    // Inspect the scene sent to the real renderer and use its active camera to
    // drive real browser pointer events at projected 3D coordinates.
    Object.defineProperty(window, "THREE", { configurable: true, set(three) {
      Object.defineProperty(window, "THREE", { value: three, writable: true });
      Object.defineProperty(three, "WebGLRenderer", { configurable: true, set(ctor) {
        Object.defineProperty(three, "WebGLRenderer", { value: new Proxy(ctor, { construct(target, args) {
          const renderer = Reflect.construct(target, args);
          const render = renderer.render.bind(renderer);
          // Keep software WebGL fast enough to sample the gait while rendering real frames.
          const setPixelRatio = renderer.setPixelRatio.bind(renderer);
          renderer.setPixelRatio = ratio => setPixelRatio(Math.min(ratio, 0.5));
          renderer.render = (scene, camera) => {
            renderer.shadowMap.enabled = false;
            render(scene, camera);
            window.classroom = { scene, camera, canvas: renderer.domElement };
            window.observeClassroomRender?.();
          };
          return renderer;
        } }) });
      } });
    } });
  });
  async function openClassroom(pathname = "/") {
    await page.goto(origin + pathname);
    try {
      await page.waitForFunction(() => window.simulatorStatus);
    } catch (error) {
      console.error("Classroom initialization", { errors, status: await page.evaluate(() => ({
        url: location.href, body: document.body?.innerText, simulatorStatus: window.simulatorStatus,
      })),
        frames: await Promise.all(page.frames().map(async frame => {
          try {
            return await frame.evaluate(() => ({ url: location.href, body: document.body?.innerText,
              mount: typeof window.mountClassroomSimulator, three: typeof window.THREE,
              controls: typeof window.THREE?.OrbitControls, stylesheet: Boolean(document.querySelector("#classroom-style")?.sheet) }));
          } catch (cause) { return { url: frame.url(), error: cause.message }; }
        })) });
      throw error;
    }
    assert.equal(await page.evaluate(() => window.simulatorStatus), "ready");
    assert.equal(await page.locator("iframe").getAttribute("sandbox"), "allow-scripts");
    const frame = page.frames().find(item => item.url().endsWith("/bumi-simulator.html"));
    assert.ok(frame);
    try {
      await frame.waitForFunction(() => Boolean(window.classroom));
    } catch (error) {
      assert.deepEqual(errors, [], "the first classroom render must not throw");
      throw error;
    }
    return frame;
  }

  return { page, errors, openClassroom };
}

async function openBlockEditor(page, frame) {
  await page.locator("#blocks-open").click();
  // Let Chrome commit the narrower WebGL surface before sending pointer
  // events to the palette in the area previously occupied by the iframe.
  const width = await page.locator("iframe").evaluate(el => el.clientWidth);
  await frame.waitForFunction(expected => window.innerWidth === expected, width);
  await frame.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
}

test("classroom blocks snap into one aligned stack and reorder by pointer", browserOptions, async t => {
  const { page, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom("/bumi-classroom.html");
  await openBlockEditor(page, frame);
  const canvas = await page.locator(".blocks-script").boundingBox();
  const rows = page.locator("#blocks-sequence li");
  const order = () => rows.evaluateAll(items => items.map(row => row.dataset.block));
  async function drag(source, x, y) {
    const box = await source.boundingBox();
    await page.mouse.move(box.x + 15, box.y + 10);
    await page.mouse.down();
    await page.mouse.move(x, y, { steps: 10 });
    assert.equal(await page.locator(".block-drag-preview").count(), 1);
    await page.mouse.up();
  }
  await drag(page.locator("#blocks-palette [data-block=forward]"), canvas.x + 80, canvas.y + 180);
  const first = await rows.first().boundingBox();
  await drag(page.locator("#blocks-palette [data-block=backward]"), canvas.x + 100, first.y + 2);
  assert.deepEqual(await order(), ["backward", "forward"]);
  await drag(rows.first().locator(".block-piece"), canvas.x + 100, canvas.y + 240);
  assert.deepEqual(await order(), ["forward", "backward"]);
  await drag(page.locator("#blocks-palette [data-block=turnLeft]"), canvas.x - 5, canvas.y + 180);
  assert.deepEqual(await order(), ["forward", "backward"]);
  assert.equal(await page.locator(".block-drag-preview").count(), 0);
  const stack = await page.locator(".blocks-script").evaluate(el => {
    const rect = selector => el.querySelector(selector).getBoundingClientRect();
    const event = rect(".blocks-event"), loop = rect(".blocks-loop"), end = rect(".blocks-loop-end");
    const [first, second] = Array.from(el.querySelectorAll("#blocks-sequence .block-piece"), node => node.getBoundingClientRect());
    return [loop.x - event.x, loop.y - event.bottom, first.y - loop.bottom,
      second.x - first.x, second.y - first.bottom, end.x - loop.x, end.y - second.bottom];
  });
  assert.deepEqual(stack, [0, 0, 0, 0, 0, 0, 0]);

  const event = await page.locator(".blocks-event").boundingBox();
  const tools = await rows.last().locator(".block-tools").boundingBox();
  await page.mouse.move(event.x + 25, event.y + 15);
  await page.mouse.down();
  await page.mouse.move(tools.x + 15, tools.y + 5, { steps: 10 });
  await page.mouse.up();
  assert.equal(await page.evaluate(() => window.getSelection().toString()), "");
  const repeat = page.locator("#blocks-repeat");
  assert.equal(await repeat.evaluate(input => getComputedStyle(input).userSelect), "text");
  await repeat.fill("2");
  assert.equal(await repeat.inputValue(), "2");
});

test("linked classroom blocks warn on entry and separate both forward/backward passes", browserOptions, async t => {
  const { page, openClassroom, errors } = await prepareClassroom(t);
  await page.addInitScript(() => {
    if (window !== top) return;
    document.addEventListener("DOMContentLoaded", () => { document.documentElement.dataset.programSupported = "true"; });
    window.twinSnapshot = { connected: true, deviceName: "Bumi A", status: 2,
      commandPose: { epoch: 17, x: 0, z: 0, yaw: 0, moving: false } };
    window.moves = [];
    window.programStep = args => { window.moves.push({ ...args, at: performance.now() }); };
  });
  const frame = await openClassroom("/bumi-classroom.html");
  await openBlockEditor(page, frame);
  const target = page.locator("#blocks-target");
  const warning = page.locator("#blocks-safety-toast");
  const border = () => page.evaluate(() => {
    const style = getComputedStyle(document.documentElement, "::after");
    return [style.position, style.inset, style.border, style.pointerEvents];
  });
  const original = await border();
  assert.equal(await target.inputValue(), "virtual");
  for (const block of ["forward", "backward"]) await page.locator(`#blocks-palette [data-block=${block}]`).click();
  await page.locator("#blocks-repeat").fill("2");
  assert.deepEqual(await page.locator("#blocks-sequence li").evaluateAll(rows => rows.map(r => r.dataset.block)),
    ["forward", "backward"]);
  assert.equal(await page.locator("#blocks-repeat").inputValue(), "2");
  await target.selectOption("twin");
  assert.equal(await warning.isVisible(), true);
  assert.match(await warning.textContent(), /成人监督.*机器人周围是否空旷/);
  assert.deepEqual(await border(), ["fixed", "0px", "5px solid rgb(227, 34, 48)", "none"]);
  assert.deepEqual(await page.evaluate(() => window.moves), []);
  await page.locator("#blocks-run").click();
  await page.locator("#blocks-status").filter({ hasText: "运行完成" }).waitFor();
  const moves = await page.evaluate(() => window.moves);
  assert.deepEqual(moves.map(m => m.motion), ["forward", "backward", "forward", "backward"]);
  assert.ok(moves.every((m, i) => m.epoch === 17 && (!i ||
    (m.step > moves[i - 1].step && m.at - moves[i - 1].at >= 390))));
  await warning.waitFor({ state: "hidden", timeout: 10000 });
  assert.equal((await border())[0], "fixed");
  await target.selectOption("virtual");
  assert.deepEqual(await border(), original);
  await target.selectOption("twin");
  assert.equal(await warning.isVisible(), true);
  await page.locator("#blocks-run").click();
  await page.locator("#blocks-status").filter({ hasText: "真机动作间隔" }).waitFor();
  await page.locator("#blocks-stop").click();
  await page.locator("#blocks-status").filter({ hasText: "积木已停止" }).waitFor();
  assert.equal(await page.evaluate(() => window.moves.length), 5);
  await page.evaluate(() => { window.twinSnapshot.commandPose.epoch++; });
  await page.waitForFunction(() => document.querySelector("#blocks-target").value === "virtual");
  assert.deepEqual(await border(), original);
  assert.equal(await warning.isVisible(), false);
  await target.selectOption("twin");
  await page.evaluate(() => { window.twinSnapshot = { connected: false }; });
  await page.waitForFunction(() => document.querySelector("#blocks-target").value === "virtual");
  assert.deepEqual(await border(), original);
  assert.equal(await warning.isVisible(), false);
  assert.deepEqual(errors, []);
});

test("classroom viewport stays stable while the Xiaomi remote retries", browserOptions, async t => {
  const { page, openClassroom } = await prepareClassroom(t);
  await page.setViewportSize({ width: 640, height: 520 });
  await page.addInitScript(() => {
    if (window !== top) return;
    let attempts = 0;
    window.twinSnapshot = { connected: true, deviceName: "Bumi A", remotePhase: "connected", battery: 77, status: 2 };
    window.openRemote = () => {
      if (++attempts <= 2) throw new Error("Remote unavailable. Turn on the paired remote and try again.");
      return new Promise(resolve => { window.connectRemote = () => resolve("RC003"); });
    };
    document.addEventListener("DOMContentLoaded", () => {
      document.documentElement.dataset.remoteSupported = "true";
      const status = document.querySelector("#simulator-status");
      window.waitingChanges = [];
      const observer = new MutationObserver(() => window.waitingChanges.push(status.textContent));
      const start = new MutationObserver(() => {
        if (!status.title.includes("Remote unavailable") || !status.textContent.includes("正在恢复按键控制")) return;
        start.disconnect();
        window.waitingHeight = document.querySelector("iframe").clientHeight;
        observer.observe(status, { childList: true });
      });
      start.observe(status, { childList: true, attributes: true, attributeFilter: ["title"] });
    });
  });
  await openClassroom("/bumi-classroom.html");
  await page.waitForFunction(() => typeof window.connectRemote === "function");
  const label = await page.locator("#simulator-status").textContent();
  assert.match(label, /Bumi 已连接.*遥控器已连接.*恢复按键控制/);
  assert.doesNotMatch(label, /Remote unavailable|未连接|等待小米/);
  assert.match(await page.locator("#blocks-device").textContent(), /真机已连接.*暂不支持积木联动/);
  assert.equal(await page.locator('#blocks-target option[value="twin"]').evaluate(option => option.disabled), true);
  assert.deepEqual(await page.evaluate(() => window.waitingChanges), []);
  assert.equal(await page.locator("iframe").evaluate(frame => frame.clientHeight), await page.evaluate(() => window.waitingHeight));
  await page.evaluate(() => window.connectRemote());
  await page.waitForFunction(() => document.querySelector("#simulator-status").textContent.includes("遥控器已就绪"));
});

test("sandbox switches in place, preserves poses and objects, and isolates classroom-only commands", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t, { hasTouch: true });
  const frame = await openClassroom("/bumi-classroom.html");
  const select = page.locator("#scene-select");
  const reset = page.locator("#scene-reset");
  const scene = async name => {
    await select.selectOption(name);
    await frame.waitForFunction(name => window.classroom.scene.name === name, name);
    await page.waitForFunction(() => !document.querySelector("#scene-reset").disabled);
  };
  const pose = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    const robot = window.classroom.scene.getObjectByName("bumi");
    return [robot.position.x, robot.position.z, robot.rotation.y];
  });
  const items = () => frame.evaluate(() => window.classroom.scene.getObjectByName("sandbox-items")
    .children.map(item => ({ ...item.userData, x: item.position.x, z: item.position.z })));
  assert.equal(await select.inputValue(), "classroom");
  const original = await pose();
  await scene("sandbox");
  const start = await pose();
  assert.deepEqual(start.slice(0, 2), [0, 2.5]);
  assert.equal(await frame.locator("#classroom-calibrate").isVisible(), false);
  assert.equal(await page.locator("#cloud-layouts").isVisible(), false);
  assert.equal(await page.locator("#sync-baseline").isVisible(), false);
  assert.deepEqual((await items()).map(i => i.key), ["red", "blue", "green", "duck"]);
  await frame.locator("[data-rc-dir=up]").click();
  await frame.locator("body").press("b");
  assert.equal(await page.evaluate(() => window.classroomCalls.includes("bumi_simulator_screenshot")), false);
  assert.equal(await frame.locator("#classroom-calibration").isVisible(), false);
  await frame.locator('[data-item="boy"]').click();
  await frame.locator('[data-item="girl"]').tap();
  assert.equal((await items()).length, 6);
  await frame.locator("[data-remove]").click();
  assert.equal((await items()).length, 5);
  const before = await items();
  assert.ok(before.every(i => i.id && i.kind && i.color && i.size.every(n => n > 0)));
  for (const cam of ["follow", "first-person", "overview"]) {
    await frame.locator('[data-sim-cam="' + cam + '"]').click();
    assert.equal(await frame.locator('[data-sim-cam="' + cam + '"]').getAttribute("aria-pressed"), "true");
  }
  await frame.locator("body").press("w", { delay: 450 });
  await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.z < 2.49);
  await scene("classroom");
  assert.deepEqual(await pose(), original);
  assert.equal(await page.locator("#cloud-layouts").isVisible(), true);
  await scene("sandbox");
  assert.ok((await pose())[1] < start[1]);
  assert.deepEqual(await items(), before);
  await reset.click();
  await page.locator("#scene-reset:enabled").waitFor();
  await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.z === 2.5);
  assert.deepEqual(await items(), before);
  await openBlockEditor(page, frame);
  await page.locator("#blocks-palette [data-block=forward]").click();
  await page.locator("#blocks-sequence li").waitFor();
  await page.locator("#blocks-repeat").fill("5");
  await page.bringToFront();
  await page.locator("#blocks-run").click();
  await page.locator("#blocks-status").filter({ hasText: "正在运行" }).waitFor();
  await scene("classroom");
  assert.match(await page.locator("#blocks-status").textContent(), /积木已停止/);
  assert.equal(await page.locator("#blocks-sequence li").count(), 1);
  await scene("sandbox");
  await frame.locator("[data-clear]").click();
  assert.equal((await items()).length, 0);
  await page.setViewportSize({ width: 450, height: 440 });
  for (const locator of [select, reset, frame.locator(".sandbox-tray"), frame.locator('[data-item="girl"]'), frame.locator(".sim-canvas")]) {
    const box = await locator.boundingBox();
    assert.ok(box && box.width > 0 && box.height > 0 && box.x >= 0 && box.x + box.width <= 451);
    assert.ok(box.y >= 0 && box.y + box.height <= 441, "the stage and tray must be visible above the block editor");
  }
  assert.deepEqual(errors, []);
});

test("a live twin only advances the active scene and reset consumes no past movement", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom("/bumi-classroom.html");
  const readZ = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    return window.classroom.scene.getObjectByName("bumi").position.z;
  });
  const sample = async (z, battery) => {
    await page.evaluate(({ z, battery }) => {
      window.twinSnapshot = { connected: true, battery, status: 2, deviceName: "Bumi",
        commandPose: { epoch: 12, x: 0, z, yaw: Math.PI, moving: false } };
    }, { z, battery });
    await frame.locator("#bumi-twin-status").filter({ hasText: battery + "%" }).waitFor();
  };
  const switchTo = async name => {
    await page.locator("#scene-select").selectOption(name);
    await frame.waitForFunction(name => window.classroom.scene.name === name, name);
    await page.locator("#scene-reset:enabled").waitFor();
  };
  await sample(1, 92);
  const initial = await readZ();
  await sample(0.8, 91);
  assert.ok(Math.abs(await readZ() - initial + 0.2) < 1e-6);
  await switchTo("sandbox");
  assert.equal(await readZ(), 2.5);
  await sample(0.6, 90);
  assert.ok(Math.abs(await readZ() - 2.3) < 1e-6);
  await page.locator("#scene-reset").click();
  await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.z === 2.5);
  await sample(0.6, 89);
  assert.equal(await readZ(), 2.5);
  await switchTo("classroom");
  await sample(0.6, 88);
  assert.ok(Math.abs(await readZ() - initial + 0.2) < 1e-6);
  assert.equal(await page.evaluate(() => window.classroomCalls.includes("bumi_simulator_program")), false);
  assert.deepEqual(errors, []);
});

test("sandbox palette and items support real mouse and touch drag, collision rejection and deletion", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t, { hasTouch: true });
  const frame = await openClassroom("/bumi-classroom.html");
  await page.locator("#scene-select").selectOption("sandbox");
  await frame.locator("[data-clear]").click();
  const cdp = await page.context().newCDPSession(page);
  const ground = async (x, z, height = 0) => {
    const rect = await frame.locator(".sim-canvas").boundingBox();
    const p = await frame.evaluate(([x, y, z]) => new THREE.Vector3(x, y, z).project(window.classroom.camera).toArray(), [x, height, z]);
    return { x: rect.x + (1 + p[0]) * rect.width / 2, y: rect.y + (1 - p[1]) * rect.height / 2 };
  };
  const positions = () => frame.evaluate(() => window.classroom.scene.getObjectByName("sandbox-items")
    .children.map(o => [o.position.x, o.position.z]));
  const from = await frame.locator('[data-item="yellow"]').boundingBox();
  const drag = async (a, b) => {
    await page.mouse.move(a.x, a.y);
    await page.mouse.down();
    await page.mouse.move(b.x, b.y, { steps: 5 });
    await page.mouse.up();
  };
  await drag({ x: from.x + 10, y: from.y + 12 }, await ground(-1, 0));
  const [first] = await positions();
  assert.ok(first && Math.abs(first[0] + 1) < 0.04 && Math.abs(first[1]) < 0.04);
  await drag({ x: from.x + 10, y: from.y + 12 }, await ground(-1, 0));
  await drag({ x: from.x + 10, y: from.y + 12 }, await ground(0, 2.5));
  assert.deepEqual(await positions(), [first]);
  const touch = (type, p) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: p ? [p] : [] });
  await touch("touchStart", await ground(first[0], first[1], 0.17));
  await touch("touchMove", await ground(1, 0, 0.17));
  await touch("touchEnd");
  assert.ok((await positions())[0][0] > 0.9);
  await frame.locator("[data-remove]").click();
  assert.deepEqual(await positions(), []);
  await drag({ x: from.x + 12, y: from.y + 12 }, await ground(0, 2));
  await frame.locator("body").press("w", { delay: 1300 });
  const z = await frame.evaluate(() => window.classroom.scene.getObjectByName("bumi").position.z);
  assert.ok(z > 2.29 && z < 2.49, "the ball must block forward motion");
  assert.deepEqual(errors, []);
});

function readClassroomScene(frame) {
  return frame.evaluate(async () => {
    await new Promise(resolve => requestAnimationFrame(resolve));
    const { scene } = window.classroom;
    const readPosition = object => new THREE.Vector3().setFromMatrixPosition(object.matrixWorld).toArray();
    const color = object => "#" + object.material.color.getHexString();
    const part = name => scene.getObjectByName("classroom-" + name);
    return {
      room: {
        floor: part("floor").scale.toArray(),
        front: readPosition(part("front-wall")),
        left: readPosition(part("left-wall")),
        right: readPosition(part("right-wall")),
        board: readPosition(part("smartboard")),
        door: readPosition(part("door")),
        window: readPosition(part("window-1")),
        podium: readPosition(part("podium")),
        teacher: readPosition(part("teacher")),
      },
      furniture: Array.from({ length: scene.children.filter(node => /^desk-\d+$/.test(node.name)).length }, (_, index) => {
        const desk = scene.getObjectByName("desk-" + (index + 1));
        const seat = scene.getObjectByName("seat-" + (index + 1));
        const student = seat.getObjectByName("seated-student");
        const landmark = desk.getObjectByName("english-landmark");
        const scroll = desk.getObjectByName("chinese-scroll");
        return {
          desk: readPosition(desk),
          seat: readPosition(seat),
          student: student.visible ? readPosition(student) : null,
          shyMarkerVisible: student.visible && Boolean(student.getObjectByName("shy-student-marker")?.visible),
          deskColor: color(desk.getObjectByName("desk-surface")),
          seatColor: color(seat.getObjectByName("seat-surface")),
          backrest: seat.getObjectByName("seat-backrest").visible,
          landmark: landmark?.visible ? readPosition(landmark) : null,
          scroll: scroll.visible ? readPosition(scroll) : null,
        };
      }),
      robot: readPosition(scene.getObjectByName("bumi")),
      camera: readPosition(window.classroom.camera),
    };
  });
}

test("classroom start calibration previews only the virtual pose and restores the confirmed start", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const shell = "/bumi-classroom.html";
  const storageKey = "keepwork.bumi-classroom.layout.v1";
  let frame = await openClassroom(shell);
  const click = selector => frame.locator(selector).click();
  const open = () => click("#classroom-calibrate");
  const step = direction => click(`[data-calibration-step="${direction}"]`);
  const pose = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    const robot = window.classroom.scene.getObjectByName("bumi");
    return { x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y };
  });
  const stored = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), storageKey);
  const original = await pose();
  const before = await stored();
  const callsBefore = await page.evaluate(() => window.classroomCalls.length);
  await open();
  await step("front");
  await step("turn-left");
  const preview = await pose();
  assert.notEqual(preview.z, original.z);
  assert.notEqual(preview.yaw, original.yaw);
  assert.deepEqual(await stored(), before, "previewing must not write storage");
  await page.evaluate(() => {
    const write = Storage.prototype.setItem;
    Storage.prototype.setItem = function () {
      Storage.prototype.setItem = write;
      throw new DOMException("Storage full", "QuotaExceededError");
    };
  });
  await click("#classroom-calibration-save");
  await frame.locator("#classroom-calibration-status").filter({ hasText: /失败|未能|无法|未保存/ }).waitFor();
  assert.deepEqual(await stored(), before);
  await click("#classroom-calibration-cancel");
  assert.deepEqual(await pose(), original);
  assert.deepEqual(await stored(), before);

  await open();
  await click("#classroom-calibration-camera");
  const camera = page.locator("dialog#bumi-start-camera");
  await camera.getByRole("button", { name: "取消" }).click();
  assert.deepEqual(await pose(), original, "dismissing the camera must not commit a position");
  await step("front");
  await step("turn-right");
  const confirmed = await pose();
  await click("#classroom-calibration-save");
  await page.waitForFunction(key => Boolean(JSON.parse(localStorage.getItem(key))?.initialPose), storageKey);
  const saved = await stored();
  assert.ok(Math.abs(saved.initialPose.x - confirmed.x) < 0.001);
  assert.ok(Math.abs(saved.initialPose.z - confirmed.z) < 0.001);
  assert.ok(Math.abs(Math.sin((saved.initialPose.yaw - confirmed.yaw) / 2)) < 0.001);
  const calls = await page.evaluate(index => window.classroomCalls.slice(index), callsBefore);
  assert.ok(calls.every(cmd => ["bumi_simulator_twin", "bumi_simulator_menu"].includes(cmd)),
    `calibration issued a native command: ${calls}`);

  frame = await openClassroom(shell);
  const restored = await pose();
  assert.ok(Math.abs(confirmed.x - restored.x) < 0.001 && Math.abs(confirmed.z - restored.z) < 0.001);
  assert.ok(Math.abs(Math.sin((confirmed.yaw - restored.yaw) / 2)) < 0.001);
  await page.evaluate(() => document.querySelector("iframe").focus());
  await page.keyboard.down("w");
  try {
    await frame.waitForFunction(({ x, z }) => {
      const robot = window.classroom.scene.getObjectByName("bumi");
      return Math.hypot(robot.position.x - x, robot.position.z - z) > 0.04;
    }, restored);
  } finally {
    await page.keyboard.up("w");
  }
  await click('[data-rc-pose="reset"]');
  assert.deepEqual(await pose(), restored);
  assert.deepEqual(errors, []);
});

test("camera calibration uses a captured video frame to locate the robot on the classroom floor", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t, { fakeCamera: true });
  const frame = await openClassroom("/bumi-classroom.html");
  await frame.locator("#classroom-calibrate").click();
  await frame.locator("#classroom-calibration-camera").click();
  const camera = page.locator("dialog#bumi-start-camera");
  await camera.getByRole("button", { name: "开启摄像头" }).click();
  const video = camera.locator("video");
  await camera.locator("video:visible").or(camera.getByRole("button", { name: "重新开启摄像头" })).waitFor();
  assert.ok(await video.isVisible(), await camera.getByRole("status").textContent());
  await video.evaluate(el => {
    window.calibrationVideo = el.srcObject.getVideoTracks()[0];
  });
  await camera.getByRole("button", { name: "拍照", exact: true }).click();
  const photo = camera.locator("canvas");
  await photo.waitFor({ state: "visible" });
  assert.equal(await page.evaluate(() => window.calibrationVideo.readyState), "ended");
  const { width, height } = await photo.boundingBox();
  // The middle of the four floor corners is the room origin. Pointing
  // toward the rear wall is +Z (yaw 0).
  for (const [u, v] of [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9], [0.5, 0.5], [0.5, 0.7]]) {
    await photo.click({ position: { x: width * u, y: height * v } });
  }
  await camera.getByRole("button", { name: "采用此位置" }).click();
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    return Math.hypot(robot.position.x, robot.position.z) < 0.08 && Math.abs(robot.rotation.y) < 0.03;
  });
  const key = "keepwork.bumi-classroom.layout.v1";
  assert.equal(await page.evaluate(key => JSON.parse(localStorage.getItem(key))?.initialPose, key), undefined);
  await frame.locator("#classroom-calibration-save").click();
  await page.waitForFunction(key => {
    const saved = JSON.parse(localStorage.getItem(key))?.initialPose;
    return saved && Math.hypot(saved.x, saved.z) < 0.08 && Math.abs(saved.yaw) < 0.03;
  }, key);
  assert.deepEqual(errors, []);
});

test("B pins a twin baseline and camera deltas sync both signed turns across the yaw boundary", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t, { fakeCamera: true, hasTouch: true });
  const frame = await openClassroom("/bumi-classroom.html");
  const sync = page.locator("#sync-simulator");
  const baseline = page.locator("#sync-baseline");
  const status = page.locator("#sync-status");
  const waitForSync = async () => {
    await page.waitForFunction(() => !document.querySelector("#sync-simulator").disabled);
  };
  const waitForObservations = remaining => page.waitForFunction(remaining =>
    window.cameraObservations.length === remaining, remaining);
  const key = "keepwork.bumi-classroom.layout.v1";
  const readSaved = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), key);
  const readRobot = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    const robot = window.classroom.scene.getObjectByName("bumi");
    return { x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y };
  });
  await frame.locator("#classroom-calibrate").click();
  await frame.locator('[data-calibration-step="right"]').click();
  await frame.locator('[data-calibration-step="back"]').click();
  await frame.locator('[data-calibration-step="turn-left"]').click();
  await frame.locator("#classroom-calibration-save").click();
  await page.waitForFunction(key => Boolean(JSON.parse(localStorage.getItem(key))?.initialPose), key);
  const origin = await readRobot();
  const room = { width: 10.6, depth: 8.6 };
  // Coordinates are observations of a standing robot in a newly captured photo.
  const photoPoint = ({ x, z }) => ({ x: 0.5 + 0.8 * x / room.width, y: 0.5 + 0.8 * z / room.depth });
  const observation = ({ x, z, yaw }) => {
    const a = yaw * Math.PI / 180;
    return { robot: photoPoint({ x, z }), headingPoint: photoPoint({ x: x + 2 * Math.sin(a), z: z + 2 * Math.cos(a) }) };
  };
  const physical = { x: -0.45, z: 0.6, yaw: 170 };
  const nextPhysical = { x: 0.35, z: 1.3, yaw: -160 };
  const finalPhysical = { x: -0.45, z: 0.6, yaw: 155 };
  const observations = [physical, physical, nextPhysical, nextPhysical, finalPhysical, physical].map(observation);
  await page.evaluate(samples => { window.cameraObservations = samples; }, observations);
  const signedDegrees = rad => Math.atan2(Math.sin(rad), Math.cos(rad)) * 180 / Math.PI;
  const nearPose = (actual, expected) => {
    assert.ok(Math.hypot(actual.x - expected.x, actual.z - expected.z) < 0.08,
      `position error ${Math.hypot(actual.x - expected.x, actual.z - expected.z)} scene units`);
    assert.ok(Math.abs(signedDegrees(actual.yaw - expected.yaw * Math.PI / 180)) < 1.5,
      `heading error ${signedDegrees(actual.yaw - expected.yaw * Math.PI / 180)}°; actual ${JSON.stringify(actual)}, expected ${JSON.stringify(expected)}`);
  };

  await frame.locator("#classroom-calibrate").focus();
  await page.keyboard.press("b");
  const setup = page.locator("#bumi-start-camera");
  await setup.getByRole("button", { name: "拍照", exact: true }).tap();
  const canvas = setup.locator("canvas");
  await canvas.waitFor({ state: "visible" });
  const { width, height } = await canvas.boundingBox();
  for (const [u, v] of [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]) {
    await canvas.tap({ position: { x: width * u, y: height * v } });
  }
  await setup.getByRole("button", { name: "建立参照并同步" }).tap();
  await status.filter({ hasText: /已固化数字孪生基准/ }).waitFor();
  assert.equal(await baseline.getAttribute("aria-pressed"), "true");
  assert.equal(await sync.textContent(), "同步增量");
  const initialBaseline = (await readSaved()).twinBaseline;
  nearPose(initialBaseline.physical, physical);
  assert.deepEqual(initialBaseline.virtual, origin);
  assert.deepEqual(await readRobot(), origin, "pinning a baseline must preserve the virtual position");
  for (const button of [baseline, sync]) {
    const size = await button.boundingBox();
    assert.ok(size.width >= 44 && size.height >= 44, "both sync controls must fit a fingertip");
  }

  await baseline.tap();
  await status.filter({ hasText: /已固化数字孪生基准/ }).waitFor();
  assert.equal(await page.evaluate(() => window.classroomCalls.filter(command => command === "bumi_simulator_locate").length), 2);
  assert.deepEqual(await readRobot(), origin, "a repeated B baseline keeps the virtual anchor");
  assert.deepEqual((await readSaved()).twinBaseline, initialBaseline);

  const syncIncrement = async (remaining) => {
    await waitForSync();
    await sync.tap();
    await waitForObservations(remaining);
    await waitForSync();
  };
  await syncIncrement(4);
  await status.filter({ hasText: /ΔX 0.80，ΔZ 0.70，左转 30°/ }).waitFor();
  nearPose(await readRobot(), { x: origin.x + 0.8, z: origin.z + 0.7, yaw: origin.yaw * 180 / Math.PI + 30 });
  await syncIncrement(3);
  await status.filter({ hasText: /ΔX 0.80，ΔZ 0.70，左转 30°/ }).waitFor();
  await status.filter({ hasText: /本次校正 0.00 个场景单位、0.0°/ }).waitFor();
  const unchanged = (await readSaved()).initialPose;
  assert.deepEqual(await readRobot(), unchanged, "the same observation needs no further virtual correction");
  await syncIncrement(2);
  await status.filter({ hasText: /ΔX 0.00，ΔZ 0.00，右转 15°/ }).waitFor();
  nearPose(await readRobot(), { x: origin.x, z: origin.z, yaw: origin.yaw * 180 / Math.PI - 15 });
  await syncIncrement(1);
  await status.filter({ hasText: /ΔX 0.00，ΔZ 0.00，0°/ }).waitFor();
  nearPose(await readRobot(), { x: origin.x, z: origin.z, yaw: origin.yaw * 180 / Math.PI });
  assert.deepEqual((await readSaved()).twinBaseline, initialBaseline, "ordinary sync retains the pinned baseline");

  await sync.tap();
  const failure = page.locator("#bumi-start-camera");
  await failure.getByRole("status").filter({ hasText: /同步失败/ }).waitFor();
  await failure.getByRole("button", { name: "取消" }).tap();
  await status.filter({ hasText: /本次同步已取消/ }).waitFor();
  nearPose(await readRobot(), { x: origin.x, z: origin.z, yaw: origin.yaw * 180 / Math.PI });
  assert.deepEqual((await readSaved()).twinBaseline, initialBaseline);
  await page.keyboard.press("b");
  await page.locator("#bumi-start-camera").getByRole("button", { name: "取消" }).click();
  await status.filter({ hasText: /本次同步已取消/ }).waitFor();
  assert.deepEqual((await readSaved()).twinBaseline, initialBaseline);
  assert.deepEqual(errors, []);
});

test("camera increments restore their baseline and reject failed saves, obstacles and stale references", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t, { fakeCamera: true, hasTouch: true });
  const shell = "/bumi-classroom.html";
  let frame = await openClassroom(shell);
  const sync = page.locator("#sync-simulator");
  const baseline = page.locator("#sync-baseline");
  const status = page.locator("#sync-status");
  const key = "keepwork.bumi-classroom.layout.v1";
  const floorKey = "keepwork.bumi-classroom.camera-floor.v1";
  const readSaved = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), key);
  const readRobot = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    const robot = window.classroom.scene.getObjectByName("bumi");
    return { x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y };
  });
  const nearPose = (actual, expected) => {
    const degrees = rad => Math.atan2(Math.sin(rad), Math.cos(rad)) * 180 / Math.PI;
    assert.ok(Math.hypot(actual.x - expected.x, actual.z - expected.z) < 0.001,
      `position mismatch: ${JSON.stringify({ actual, expected })}`);
    assert.ok(Math.abs(degrees(actual.yaw - expected.yaw)) < 0.1,
      `heading mismatch: ${JSON.stringify({ actual, expected })}`);
  };
  const room = { width: 10.6, depth: 8.6 };
  const photoPoint = ({ x, z }) => ({ x: 0.5 + 0.8 * x / room.width, y: 0.5 + 0.8 * z / room.depth });
  const observation = ({ x, z, yaw }) => {
    const angle = yaw * Math.PI / 180;
    return { robot: photoPoint({ x, z }),
      headingPoint: photoPoint({ x: x + 2 * Math.sin(angle), z: z + 2 * Math.cos(angle) }) };
  };
  const physical = { x: -0.45, z: 0.6, yaw: 170 };
  const moved = { x: 0.35, z: 1.3, yaw: -160 };
  const nearDegrees = (actual, expected, tolerance = 0.01) => {
    assert.ok(Math.abs(Math.atan2(Math.sin(actual - expected), Math.cos(actual - expected))) < tolerance,
      `heading mismatch: actual ${actual}, expected ${expected}`);
  };
  const nearPhysical = (actual, expected) => {
    assert.ok(Math.hypot(actual.x - expected.x, actual.z - expected.z) < 0.02,
      `physical observation mismatch: ${JSON.stringify({ actual, expected })}`);
    nearDegrees(actual.yaw, expected.yaw * Math.PI / 180, Math.PI / 180);
  };
  const observe = pose => page.evaluate(sample => { window.cameraObservations = [sample]; }, observation(pose));
  const observePhysical = async pose => {
    const sample = observation(pose);
    await page.evaluate(sample => { window.cameraObservations = [sample]; }, sample);
    return page.evaluate(async ({ sample, key }) => {
      const { cameraFloorPose } = await import("/src/bumi-start-camera");
      const reference = JSON.parse(localStorage.getItem(key));
      return cameraFloorPose([...reference.corners, sample.robot, sample.headingPoint],
        { roomWidth: reference.roomWidth, roomDepth: reference.roomDepth }, reference.region);
    }, { sample, key: floorKey });
  };
  const syncOnce = async () => {
    await page.waitForFunction(() => !document.querySelector("#sync-simulator").disabled);
    await sync.tap();
    await page.waitForFunction(() => window.cameraObservations?.length === 0);
    await page.waitForFunction(() => !document.querySelector("#sync-simulator").disabled);
  };

  assert.equal(await sync.textContent(), "同步并建基准");
  assert.equal(await baseline.getAttribute("aria-pressed"), "false");
  await observe(physical);
  await sync.tap();
  const camera = page.locator("#bumi-start-camera");
  await camera.getByRole("button", { name: "拍照", exact: true }).tap();
  const canvas = camera.locator("canvas");
  await canvas.waitFor({ state: "visible" });
  const { width, height } = await canvas.boundingBox();
  for (const [u, v] of [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]) {
    await canvas.tap({ position: { x: width * u, y: height * v } });
  }
  await camera.getByRole("button", { name: "建立参照并同步" }).tap();
  await status.filter({ hasText: /已固化数字孪生基准/ }).waitFor();
  const origin = await readRobot();
  const first = await readSaved();
  nearPhysical(first.twinBaseline.physical, physical);
  nearPose(first.twinBaseline.virtual, origin);
  nearPose(first.initialPose, origin);
  assert.equal(await sync.textContent(), "同步增量");

  frame = await openClassroom(shell);
  await page.waitForFunction(() => document.querySelector("#sync-simulator").textContent === "同步增量");
  assert.equal(await baseline.getAttribute("aria-pressed"), "true");
  nearPose(await readRobot(), origin);
  const movedPhysical = await observePhysical(moved);
  nearPhysical(movedPhysical, moved);
  await syncOnce();
  await status.filter({ hasText: /ΔX 0.80，ΔZ 0.70，左转 30°/ }).waitFor();
  const yawDelta = (to, from) => Math.atan2(Math.sin(to - from), Math.cos(to - from));
  const movedVirtual = {
    x: origin.x + movedPhysical.x - first.twinBaseline.physical.x,
    z: origin.z + movedPhysical.z - first.twinBaseline.physical.z,
    yaw: yawDelta(origin.yaw + yawDelta(movedPhysical.yaw, first.twinBaseline.physical.yaw), 0),
  };
  const applied = await frame.evaluate(() => window.appliedSync);
  nearPose(applied.pose, movedVirtual);
  assert.deepEqual(applied.twinBaseline, first.twinBaseline);
  nearPose(await readRobot(), movedVirtual);
  const confirmed = await readSaved();
  nearPose(confirmed.initialPose, movedVirtual);
  assert.deepEqual(confirmed.twinBaseline, first.twinBaseline);

  await page.evaluate(() => {
    const write = Storage.prototype.setItem;
    Storage.prototype.setItem = function () {
      Storage.prototype.setItem = write;
      throw new DOMException("Storage full", "QuotaExceededError");
    };
  });
  await observe(physical);
  await syncOnce();
  await status.filter({ hasText: /位置和基准未能保存到本机.*原有基准保持不变/ }).waitFor();
  nearPose(await readRobot(), movedVirtual);
  assert.deepEqual(await readSaved(), confirmed, "a failed save retains the last confirmed pose and baseline");

  await observe({ x: 5, z: 0, yaw: -160 });
  await syncOnce();
  await status.filter({ hasText: /超出可站立区域或与家具重叠/ }).waitFor();
  nearPose(await readRobot(), movedVirtual);
  assert.deepEqual(await readSaved(), confirmed, "an obstacle retains the last confirmed pose and baseline");
  assert.equal(await baseline.getAttribute("aria-pressed"), "true");

  await page.evaluate(key => {
    const reference = JSON.parse(localStorage.getItem(key));
    reference.corners[0].x += 0.02;
    localStorage.setItem(key, JSON.stringify(reference));
  }, floorKey);
  const changedReferencePhysical = await observePhysical(moved);
  await syncOnce();
  await status.filter({ hasText: /已固化数字孪生基准/ }).waitFor();
  const reanchored = await readSaved();
  nearPose(reanchored.initialPose, movedVirtual);
  nearPose(reanchored.twinBaseline.physical, changedReferencePhysical);
  nearPose(reanchored.twinBaseline.virtual, movedVirtual);
  nearPose((await frame.evaluate(() => window.appliedSync)).twinBaseline.physical, changedReferencePhysical);
  assert.notEqual(reanchored.twinBaseline.reference, confirmed.twinBaseline.reference);

  await frame.locator("#classroom-calibrate").click();
  await frame.locator('[data-calibration-step="right"]').click();
  await frame.locator("#classroom-calibration-save").click();
  await page.waitForFunction(() => document.querySelector("#sync-simulator").textContent === "同步并建基准");
  assert.equal(await baseline.getAttribute("aria-pressed"), "false");
  assert.equal((await readSaved()).twinBaseline, undefined, "a manually saved start invalidates the old physical anchor");

  for (const viewport of [{ width: 1040, height: 700 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(viewport);
    const controls = await page.locator("#sync-baseline, #sync-simulator, #sync-options summary, #close-simulator").evaluateAll(elements =>
      elements.map(element => {
        const rect = element.getBoundingClientRect();
        return { left: rect.left, right: rect.right, width: rect.width, height: rect.height };
      }));
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "the footer must not overflow horizontally");
    for (const rect of controls) {
      assert.ok(rect.left >= 0 && rect.right <= viewport.width, `control must fit the ${viewport.width}px viewport`);
      assert.ok(rect.width >= 44 && rect.height >= 44, "all primary sync actions remain touch sized");
    }
    await page.locator("#sync-options summary").tap();
    assert.equal(await page.locator("#sync-options").getAttribute("open"), "");
    const settings = await page.locator("#sync-setup").boundingBox();
    assert.ok(settings.x >= 0 && settings.x + settings.width <= viewport.width && settings.y >= 0,
      "the camera setup action must stay inside the viewport");
    await page.locator("#sync-options summary").tap();
  }
  assert.deepEqual(errors, []);
});

test("the classroom mirrors left and right cumulative BLE turns from a calibrated pose", {
  skip: browserOptions.skip || !["darwin", "win32"].includes(process.platform), timeout: 600_000,
}, async t => {
  const { stdout } = await promisify(execFile)("cargo", [
    "test", "--manifest-path", path.join(__dirname, "../src-tauri/Cargo.toml"), "--features", "dev-bins",
    "--lib", "wire_turn_samples_reach_the_classroom", "--", "--nocapture",
  ], { timeout: 540_000 });
  const poses = Array.from(stdout.matchAll(/^BUMI_TURN_SAMPLE (.+)$/gm), match => JSON.parse(match[1]));
  assert.equal(poses.length, 4);
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom("/bumi-classroom.html");
  await frame.locator("#classroom-calibrate").click();
  for (const step of ["right", "front", "turn-right"]) {
    await frame.locator(`[data-calibration-step="${step}"]`).click();
  }
  await frame.locator("#classroom-calibration-save").click();
  await frame.locator("#classroom-calibration").waitFor({ state: "hidden" });
  const displayed = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    const robot = window.classroom.scene.getObjectByName("bumi");
    return { x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y };
  });
  const origin = await displayed();
  assert.ok(origin.x !== 0 && origin.z !== 0 && origin.yaw !== Math.PI);
  const degrees = radians => Math.atan2(Math.sin(radians), Math.cos(radians)) * 180 / Math.PI;
  let previous = origin;
  for (const [i, expectedTurn] of [0, 30, -45, 0].entries()) {
    const battery = 80 - i;
    await page.evaluate(({ battery, commandPose }) => {
      window.twinSnapshot = { connected: true, deviceName: "Command fixture", status: 2, battery,
        commandPose };
    }, { battery, commandPose: poses[i] });
    await frame.locator("#bumi-twin-status").filter({ hasText: `${battery}%` }).waitFor();
    const robot = await displayed();
    assert.ok(Math.hypot(robot.x - origin.x, robot.z - origin.z) < 1e-6, "a turn must not displace the robot");
    const turn = degrees(robot.yaw - previous.yaw);
    assert.ok(Math.abs(turn - expectedTurn) < .01, `commanded ${expectedTurn}°, rendered ${turn}°`);
    if (expectedTurn) t.diagnostic(`Command fixture ${expectedTurn}°, rendered ${turn.toFixed(2)}°, zero displacement`);
    previous = robot;
  }
  assert.deepEqual(errors, []);
});

test("BLE notifications update the classroom readout and the rendered Bumi", {
  skip: browserOptions.skip || !["darwin", "win32"].includes(process.platform), timeout: 600_000,
}, async t => {
  // Feed the desktop's actual Rust notification decoder and IPC serialization
  // into the webview. Only GATT delivery and the Tauri invoke transport are simulated.
  const { stdout } = await promisify(execFile)("cargo", [
    "test", "--manifest-path", path.join(__dirname, "../src-tauri/Cargo.toml"), "--features", "dev-bins",
    "--lib", "ble_fixture_emits_classroom_ipc_snapshots", "--", "--nocapture",
  ], { timeout: 540_000 });
  const snapshots = Array.from(stdout.matchAll(/^BUMI_TWIN_IPC (.+)$/gm), match => JSON.parse(match[1]));
  const fixture = require("./fixtures/bumi-twin-notifications.json");
  assert.deepEqual(snapshots.map(({ commandPose, ...telemetry }) => {
    assert.ok(commandPose.epoch > 0);
    assert.equal(commandPose.moving, false);
    return telemetry;
  }), fixture.map(item => item.expected));
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom("/bumi-classroom.html");
  const status = frame.locator("#bumi-twin-status");
  const setSnapshot = snapshot => page.evaluate(value => { window.twinSnapshot = value; }, snapshot);
  const readRing = () => frame.evaluate(() => {
    const bumi = window.classroom.scene.getObjectByName("bumi");
    const ring = bumi.getObjectByName("bumi-twin-ring");
    return { visible: ring.visible, color: ring.material.color.getHex(), position: bumi.position.toArray() };
  });
  const expectText = async text => {
    await status.filter({ hasText: text }).waitFor({ state: "visible", timeout: 10_000 });
    return status.textContent();
  };

  await expectText("实体 Bumi 未连接");
  const initial = await readRing();
  assert.equal(initial.visible, false);
  await setSnapshot(snapshots[0]);
  assert.match(await expectText("83%"), /NTXB-A.*运行状态 待上报/);
  await setSnapshot(snapshots[1]);
  const walking = await expectText("行走（2）");
  assert.match(walking, /NTXB-A.*83%/);
  const walkingRing = await readRing();
  assert.equal(walkingRing.visible, true);
  assert.deepEqual(walkingRing.position, initial.position, "a gait report is not odometry");
  await setSnapshot(snapshots[2]);
  assert.match(await expectText("电量 0%"), /行走（2）/);
  await setSnapshot(snapshots[3]);
  assert.match(await expectText("保护（26）"), /NTXB-A.*0%/);
  assert.notEqual((await readRing()).color, walkingRing.color);
  await setSnapshot({ ...snapshots[4], addedField: "future" });
  await expectText("状态码（87）");
  await setSnapshot({ connected: false, deviceName: null, battery: null, status: null });
  assert.doesNotMatch(await expectText("未连接"), /NTXB-A|0%|87/);
  assert.equal((await readRing()).visible, false);
  await setSnapshot({ connected: true, deviceName: "NTXB-B", status: null, battery: null });
  assert.match(await expectText("NTXB-B"), /电量 待上报.*运行状态 待上报/);
  assert.equal((await readRing()).visible, true);
  await page.evaluate(() => { window.twinUnavailable = true; });
  assert.doesNotMatch(await expectText("状态暂不可用"), /NTXB-B/);
  assert.equal((await readRing()).visible, false);
  await page.evaluate(() => { window.twinUnavailable = false; });
  await setSnapshot({ connected: true, deviceName: "NTXB-B", status: 0, battery: 91 });
  assert.match(await expectText("未启动（0）"), /91%/);
  assert.deepEqual(errors, []);
});

test("touch dragging Bumi follows the finger and turns gradually along the ground path", browserOptions,
  t => checkBumiDrag(t, "touch"));
test("mouse dragging Bumi follows the cursor and turns gradually along the ground path", browserOptions,
  t => checkBumiDrag(t, "mouse"));

async function checkBumiDrag(t, pointerType) {
  const hasTouch = pointerType === "touch";
  const { page, errors, openClassroom } = await prepareClassroom(t, { hasTouch });
  const frame = await openClassroom();
  const cdp = hasTouch ? await page.context().newCDPSession(page) : null;
  const closeTo = (actual, expected, tolerance = 0.015) => {
    assert.ok(Math.abs(actual - expected) < tolerance, `expected ${actual} within ${tolerance} of ${expected}`);
  };
  const angleDifference = (a, b) => Math.abs(Math.atan2(Math.sin(a - b), Math.cos(a - b)));
  const waitForHeading = yaw => frame.waitForFunction(expected => {
    const difference = window.classroom.scene.getObjectByName("bumi").rotation.y - expected;
    return Math.abs(Math.atan2(Math.sin(difference), Math.cos(difference))) < 1e-8;
  }, yaw, { timeout: 8000 });
  const readCamera = () => frame.evaluate(() => {
    const { camera } = window.classroom;
    return [...camera.position.toArray(), ...camera.quaternion.toArray()];
  });
  const readPose = () => frame.evaluate(async () => {
    await new Promise(requestAnimationFrame);
    const robot = window.classroom.scene.getObjectByName("bumi");
    // The shoe is an independent, visible +Z landmark on this model.
    const shoe = robot.getObjectByName("bumi-shoe");
    const toe = shoe.localToWorld(new THREE.Vector3(0, -0.02, 0.074));
    const heel = shoe.localToWorld(new THREE.Vector3(0, -0.02, -0.045));
    const forward = toe.sub(heel).setY(0).normalize();
    return { x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y,
      front: { x: forward.x, z: forward.z },
      touchAction: getComputedStyle(window.classroom.canvas).touchAction };
  });
  assert.equal((await readPose()).touchAction, "none");

  async function dragBumi(destination, { release = "end", bend = 0, allowBlocked = false, reverse = false } = {}) {
    const points = await frame.evaluate(async destination => {
      // Reset and entity-sync commands update the model on the next rendered frame.
      await new Promise(requestAnimationFrame);
      const { scene, camera, canvas } = window.classroom;
      const robot = scene.getObjectByName("bumi");
      const raycaster = new THREE.Raycaster();
      const rect = canvas.getBoundingClientRect();
      const screen = point => {
        const projected = point.clone().project(camera);
        return { x: rect.left + (projected.x + 1) * rect.width / 2,
          y: rect.top + (1 - projected.y) * rect.height / 2 };
      };
      const grab = [0.72, 0.88, 0.55].map(height => robot.localToWorld(new THREE.Vector3(0, height, 0)))
        .find(point => {
          const { x, y } = screen(point);
          if (document.elementFromPoint(x, y) !== canvas) return false;
          raycaster.setFromCamera(point.clone().project(camera), camera);
          return raycaster.intersectObject(robot, true).some(({ object }) => object.isMesh &&
            object.visible && !object.material.transparent);
        });
      if (!grab) throw new Error("No visible grab point on Bumi");
      const ground = raycaster.ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), new THREE.Vector3());
      return {
        from: screen(grab),
        to: screen(new THREE.Vector3(destination[0] + ground.x - robot.position.x, 0,
          destination[1] + ground.z - robot.position.z)),
      };
    }, destination);
    const frameBox = await (await frame.frameElement()).boundingBox();
    assert.ok(frameBox);
    const from = { x: frameBox.x + points.from.x, y: frameBox.y + points.from.y };
    const to = { x: frameBox.x + points.to.x, y: frameBox.y + points.to.y };
    const before = await readPose();
    const touch = (x, y) => [{ x, y, id: 0, radiusX: 8, radiusY: 8, force: 1 }];
    if (hasTouch) {
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: touch(from.x, from.y) });
    } else {
      await page.mouse.move(from.x, from.y);
      await page.mouse.down();
    }
    await frame.locator(".classroom-bumi-dragging").waitFor({ timeout: 3000 });
    assert.deepEqual(await readPose(), before, "grabbing a body part must preserve its pointer offset");
    const { sequence, offset } = await frame.evaluate(() => ({
      sequence: window.bumiPointerSequence, offset: window.bumiGrabOffset,
    }));
    const heldCamera = await readCamera();
    let previous = before;
    let expectedYaw = before.yaw;
    let beforeReversal;
    let reversedPosition;
    for (let step = 1; step <= (reverse ? 9 : 8); step++) {
      const amount = step === 9 ? 7 / 8 : step / 8;
      if (step === 9) {
        await waitForHeading(expectedYaw);
        beforeReversal = await readPose();
        await frame.evaluate(() => { window.bumiDragFrames = []; });
      }
      const arc = Math.sin(amount * Math.PI) * bend;
      const x = from.x + (to.x - from.x) * amount - (to.y - from.y) * arc / 160;
      const y = from.y + (to.y - from.y) * amount + (to.x - from.x) * arc / 160;
      if (hasTouch) await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: touch(x, y) });
      else await page.mouse.move(x, y);
      await frame.waitForFunction(expected => window.bumiPointerGround?.sequence === expected, sequence + step, { timeout: 3000 });
      const ground = await frame.evaluate(() => window.bumiPointerGround.point);
      const pose = await readPose();
      const dx = pose.x - previous.x, dz = pose.z - previous.z;
      if (!allowBlocked || Math.hypot(dx, dz) > 1e-5) {
        closeTo(pose.x, ground[0] + offset[0]);
        closeTo(pose.z, ground[1] + offset[1]);
      }
      if (Math.hypot(dx, dz) > 1e-5) {
        expectedYaw = Math.atan2(dx, dz);
        // Each shoe has a deliberate 0.04-radian outward stance around the body's heading.
        assert.ok(pose.front.x * Math.sin(pose.yaw) + pose.front.z * Math.cos(pose.yaw) > 0.999,
          "the rendered shoes must agree with the model heading at every movement");
      }
      if (step === 9) reversedPosition = [ground[0] + offset[0], ground[1] + offset[1]];
      previous = pose;
    }
    assert.deepEqual(await readCamera(), heldCamera, "the camera must stay steady during a robot drag");
    const released = await readPose();
    if (release === "lost") {
      await frame.evaluate(() => {
        const { canvas } = window.classroom;
        canvas.releasePointerCapture(window.bumiPointerGround.pointerId);
      });
    }
    if (hasTouch) {
      await cdp.send("Input.dispatchTouchEvent", { type: release === "cancel" ? "touchCancel" : "touchEnd", touchPoints: [] });
    } else await page.mouse.up();
    await frame.locator(".classroom-bumi-dragging").waitFor({ state: "detached", timeout: 3000 });
    if (release === "lost") {
      const events = await frame.evaluate(() => window.bumiPointerEvents.slice(-8));
      assert.equal(events.find(event => event.type === "lostpointercapture")?.dragging, false);
    }
    if (release === "end") await waitForHeading(expectedYaw);
    else await frame.waitForTimeout(150);
    const after = await readPose();
    closeTo(after.x, released.x, 1e-8);
    closeTo(after.z, released.z, 1e-8);
    if (reverse) {
      const { frames, yawAtRelease } = await frame.evaluate(() => {
        const frames = window.bumiDragFrames;
        window.bumiDragFrames = null;
        return { frames, yawAtRelease: window.bumiPointerEvents.findLast(event => event.type === "pointerup")?.yaw };
      });
      const firstMove = frames.findIndex(({ x, z }) => Math.hypot(x - beforeReversal.x, z - beforeReversal.z) > 1e-5);
      assert.ok(firstMove !== -1, "the reversal must translate Bumi");
      closeTo(frames[firstMove].x, reversedPosition[0]);
      closeTo(frames[firstMove].z, reversedPosition[1]);
      assert.ok(angleDifference(beforeReversal.yaw, expectedYaw) > 3, "the drag must reverse direction sharply");
      const maximumFrameTurn = 2 * Math.PI * 0.033 + 1e-8;
      let lastYaw = beforeReversal.yaw;
      for (const { yaw } of frames.slice(firstMove)) {
        assert.ok(angleDifference(yaw, lastYaw) <= maximumFrameTurn, "turn speed must stay bounded across frames");
        assert.ok(angleDifference(yaw, expectedYaw) <= angleDifference(lastYaw, expectedYaw) + 1e-8,
          "Bumi must turn along the shortest arc");
        lastYaw = yaw;
      }
      assert.ok(angleDifference(yawAtRelease, expectedYaw) > 0.2, "the heading must still be turning at release");
      closeTo(angleDifference(after.yaw, expectedYaw), 0, 1e-8);
    }
    return { before, after, heldCamera };
  }

  await frame.evaluate(pointerType => {
    const canvas = window.classroom.canvas;
    const raycaster = new THREE.Raycaster();
    const plane = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);
    window.bumiPointerSequence = 0;
    window.bumiPointerEvents = [];
    window.observeClassroomRender = () => {
      const robot = window.classroom.scene.getObjectByName("bumi");
      window.bumiDragFrames?.push({ x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y });
    };
    function projectPointer(event) {
      const rect = canvas.getBoundingClientRect();
      raycaster.setFromCamera(new THREE.Vector2((event.clientX - rect.left) / rect.width * 2 - 1,
        -(event.clientY - rect.top) / rect.height * 2 + 1), window.classroom.camera);
      return raycaster.ray.intersectPlane(plane, new THREE.Vector3());
    }
    document.addEventListener("pointerdown", event => {
      if (event.pointerType !== pointerType || event.target !== canvas) return;
      const point = projectPointer(event);
      const { position } = window.classroom.scene.getObjectByName("bumi");
      window.bumiGrabOffset = point && [position.x - point.x, position.z - point.z];
    }, true);
    for (const type of ["pointerdown", "pointermove", "pointerup", "pointercancel", "gotpointercapture", "lostpointercapture"]) {
      canvas.addEventListener(type, event => {
        if (event.pointerType !== pointerType) return;
        const robot = window.classroom.scene.getObjectByName("bumi");
        window.bumiPointerEvents.push({ type, id: event.pointerId, primary: event.isPrimary, button: event.button,
          x: event.clientX, y: event.clientY, robot: robot.position.toArray(), yaw: robot.rotation.y,
          dragging: document.querySelector(".classroom-bumi-dragging") !== null });
        if (type !== "pointermove") {
          window.bumiPointerGround = null;
          return;
        }
        const point = projectPointer(event);
        window.bumiPointerGround = {
          pointerId: event.pointerId, sequence: ++window.bumiPointerSequence,
          point: point && [point.x, point.z],
        };
      });
    }
  }, pointerType);

  for (const [destination, bend] of [[[0.85, 2.85], 70], [[-0.45, 2.85], -50]]) {
    const { after } = await dragBumi(destination, { bend });
    closeTo(after.x, destination[0]);
    closeTo(after.z, destination[1]);
  }

  const ended = await readPose();
  await frame.waitForTimeout(220);
  assert.deepEqual(await readPose(), ended, "releasing the pointer must not leave click navigation running");
  await dragBumi([0.4, 2.75], { reverse: true });
  const interruptions = hasTouch ? [["cancel", 0.7], ["lost", 0.95]] : [["lost", 0.7]];
  for (const [release, x] of interruptions) {
    const { after } = await dragBumi([x, 2.9], { release });
    closeTo(after.x, x);
    closeTo(after.z, 2.9);
    await frame.waitForTimeout(150);
    const settled = await readPose();
    closeTo(settled.x, after.x, 1e-8);
    closeTo(settled.z, after.z, 1e-8);
  }
  await frame.locator('[data-rc-pose="reset"]').click();

  const desk = await frame.evaluate(() => window.classroom.scene.getObjectByName("desk-1").position.toArray());
  const blocked = await dragBumi([desk[0], desk[2]], { allowBlocked: true });
  assert.ok(Math.hypot(blocked.after.x - desk[0], blocked.after.z - desk[2]) > 0.3,
    "a dragged robot must not enter a desk");

  // Use the clear central aisle to check that pressing the floor still navigates.
  await frame.locator('[data-rc-pose="reset"]').click();
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    return Math.abs(robot.position.x) < 1e-8 && Math.abs(robot.position.z - 2.15) < 1e-8;
  }, undefined, { timeout: 5000 });
  const floorPoint = () => frame.evaluate(() => {
    const { camera, canvas } = window.classroom;
    const point = new THREE.Vector3(0, 0, 1.4).project(camera);
    const rect = canvas.getBoundingClientRect();
    return { x: rect.left + (point.x + 1) * rect.width / 2,
      y: rect.top + (1 - point.y) * rect.height / 2 };
  });
  const frameBox = await (await frame.frameElement()).boundingBox();
  const clicked = await floorPoint();
  if (hasTouch) await page.touchscreen.tap(frameBox.x + clicked.x, frameBox.y + clicked.y);
  else await page.mouse.click(frameBox.x + clicked.x, frameBox.y + clicked.y);
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    return Math.hypot(robot.position.x, robot.position.z - 1.4) < 0.16;
  }, undefined, { timeout: 6000 });
  await frame.locator('[data-rc-pose="reset"]').click();
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    return Math.abs(robot.position.x) < 1e-8 && Math.abs(robot.position.z - 2.15) < 1e-8;
  });
  await dragBumi([0.6, 2.8]);
  await frame.locator("#classroom-layout-toggle").click();
  await dragClassroomFurniture(page, frame, "seat", 1, [0.12, 0.65, 0.16], [-4.3, 0.3]);
  assert.ok(Math.abs((await readClassroomScene(frame)).furniture[0].seat[0] + 4.3) < 0.03);
  await frame.locator("#classroom-layout-toggle").click();
  if (!hasTouch) {
    await frame.locator('[data-rc-pose="reset"]').click();
    const beforeFollow = await readCamera();
    await frame.locator('[data-sim-cam="follow"]').click();
    await frame.waitForFunction(before => {
      const { scene, camera } = window.classroom;
      const robot = scene.getObjectByName("bumi");
      const target = robot.position.clone().setY(0.75).project(camera);
      return camera.position.distanceTo(new THREE.Vector3().fromArray(before)) > 1 &&
        Math.hypot(target.x, target.y) < 0.015;
    }, beforeFollow);
    const { before, after, heldCamera } = await dragBumi([0.55, 2.55]);
    assert.ok(Math.hypot(after.x - before.x, after.z - before.z) > 0.25,
      "Bumi must move while the follow camera is held steady");
    assert.notDeepEqual(await readCamera(), heldCamera, "the follow camera must resume after release");

    await frame.locator('[data-sim-cam="overview"]').click();
    await frame.locator('[data-rc-pose="reset"]').click();
    const beforeRobot = await readPose();
    const ground = await floorPoint();
    const x = frameBox.x + ground.x, y = frameBox.y + ground.y;
    const beforeOrbit = await readCamera();
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 35, y, { steps: 4 });
    await page.mouse.up();
    assert.notDeepEqual(await readCamera(), beforeOrbit, "dragging the floor must still orbit the camera");
    assert.deepEqual(await readPose(), beforeRobot, "orbiting the camera must leave Bumi in place");
  }
  assert.deepEqual(errors, []);
}

async function dragClassroomFurniture(page, frame, kind, index, fromOffset, destination, cancel = false) {
  const [from, to] = await frame.evaluate(({ kind, index, fromOffset, destination }) => {
    const { scene, camera, canvas } = window.classroom;
    const furniture = scene.getObjectByName(kind === "podium" ? "classroom-podium" : kind + "-" + index);
    const rect = canvas.getBoundingClientRect();
    const toScreen = point => ({
      x: rect.left + (point.x + 1) * rect.width / 2,
      y: rect.top + (1 - point.y) * rect.height / 2,
    });
    const origin = new THREE.Vector3().fromArray(fromOffset).add(furniture.position).project(camera);
    const raycaster = new THREE.Raycaster();
    raycaster.setFromCamera(origin, camera);
    const ground = raycaster.ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), new THREE.Vector3());
    ground.x += destination[0] - furniture.position.x;
    ground.z += destination[1] - furniture.position.z;
    return [toScreen(origin), toScreen(ground.project(camera))];
  }, { kind, index, fromOffset, destination });
  const frameBox = await (await frame.frameElement()).boundingBox();
  assert.ok(frameBox);
  const seatIndex = frame.locator('[name="seatIndex"]');
  const expectedSeat = kind === "podium" ? await seatIndex.inputValue() : String(index - 1);
  await page.mouse.move(frameBox.x + from.x, frameBox.y + from.y);
  await page.mouse.down();
  assert.equal(await seatIndex.inputValue(), expectedSeat);
  await page.mouse.move(frameBox.x + to.x, frameBox.y + to.y, { steps: 8 });
  if (cancel) await page.keyboard.press("Escape");
  await page.mouse.up();
}

test("virtual classroom animates Bumi and updates its TV, configuration and furniture in WebGL", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom();
  const readScene = () => readClassroomScene(frame);
  const closeTo = (actual, expected, tolerance = 0.02) => {
    assert.ok(Math.abs(actual - expected) < tolerance, `expected ${actual} within ${tolerance} of ${expected}`);
  };
  const field = name => frame.locator(`[name="${name}"]`);
  const status = frame.locator("#classroom-layout-status");
  const toggle = frame.locator("#classroom-layout-toggle");
  const reset = frame.getByRole("button", { name: "恢复默认" });
  const numberGrip = name => frame.locator(`[data-numeric-grip="${name}"]`);

  async function dragNumber(name, deltaY, expected, cancel = false) {
    const grip = numberGrip(name);
    await grip.scrollIntoViewIfNeeded();
    const box = await grip.boundingBox();
    assert.ok(box);
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x, y + deltaY, { steps: 4 });
    assert.equal(await field(name).inputValue(), expected);
    if (cancel) await page.keyboard.press("Escape");
    await page.mouse.up();
  }

  const remoteReset = frame.locator('.mi-remote [data-rc-pose="reset"]');
  await t.test("focusing the iframe enables keyboard movement before any mouse click", async () => {
    const initialZ = (await readScene()).robot[2];
    const focused = await page.evaluate(() => {
      const iframe = document.querySelector("iframe");
      iframe.focus({ preventScroll: true });
      return document.activeElement === iframe;
    });
    assert.equal(focused, true);
    await page.keyboard.down("w");
    try {
      await frame.waitForFunction(z =>
        Math.abs(window.classroom.scene.getObjectByName("bumi").position.z - z) > 0.05, initialZ);
    } finally {
      await page.keyboard.up("w");
    }
    await remoteReset.evaluate(button => button.click());
  });
  await t.test("the TV displays a fresh frame per screen remote press", async () => {
    assert.equal(await frame.locator('[data-sim-mode]').count(), 0);
    const remoteButton = frame.locator('.mi-remote [data-rc-dir="up"]');
    const sendScreenshot = color => page.evaluate(async color => {
      const canvas = document.createElement("canvas");
      canvas.width = 80;
      canvas.height = 80;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = color;
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      const jpeg = await (await new Promise(resolve => canvas.toBlob(resolve, "image/jpeg"))).arrayBuffer();
      document.querySelector("iframe").contentWindow.postMessage({ bumiSimulator: "screenshot", jpeg }, "*", [jpeg]);
    }, color);
    const waitForTV = channel => frame.waitForFunction(channel => {
      const image = window.classroom.scene.getObjectByName("classroom-smartboard").material.map.image;
      const ctx = image.getContext("2d");
      const center = ctx.getImageData(image.width / 2, image.height / 2, 1, 1).data;
      const edge = ctx.getImageData(1, image.height / 2, 1, 1).data;
      return center[channel] > 245 && center[1 - channel] < 8 && edge[0] === 15 && edge[1] === 23;
    }, channel);
    assert.equal(await page.evaluate(() => window.screenshotRequests), 0);
    await remoteButton.click();
    await page.waitForFunction(() => window.screenshotRequests === 1);
    await sendScreenshot("#ff0000");
    await waitForTV(0);
    await remoteReset.press("Enter");
    await page.waitForFunction(() => window.screenshotRequests === 2);
    await sendScreenshot("#00ff00");
    await waitForTV(1);
    await remoteReset.evaluate(button => button.click());
    assert.equal(await page.evaluate(() => window.screenshotRequests), 2);
  });
  await t.test("upper-primary pupils fit the furniture and the shy pupil raises her pencil", async () => {
    const models = await frame.evaluate(() => {
      const { scene, camera, canvas } = window.classroom;
      const bounds = object => new THREE.Box3().setFromObject(object);
      const teacher = scene.getObjectByName("classroom-teacher");
      const teacherHead = teacher.getObjectByName("teacher-head");
      const seat = scene.getObjectByName("seat-2");
      const desk = scene.getObjectByName("desk-2");
      const student = seat.getObjectByName("seated-student");
      const studentHead = student.getObjectByName("student-head");
      const hips = student.getObjectByName("student-hips");
      const pencil = scene.getObjectByName("shy-student-pencil");
      const marker = scene.getObjectByName("shy-student-marker");
      const teacherBody = bounds(teacher);
      const studentBody = bounds(student);
      const seatSurface = bounds(seat.getObjectByName("seat-surface"));
      const desktop = bounds(desk.getObjectByName("desk-surface"));
      const cubby = bounds(desk.getObjectByName("desk-cubby"));
      const feet = [], kneeClearances = [], sleeves = [];
      const forEachVertexOverDesk = (mesh, visit) => {
        const vertices = mesh.geometry.attributes.position;
        const point = new THREE.Vector3();
        for (let i = 0; i < vertices.count; i++) {
          point.fromBufferAttribute(vertices, i).applyMatrix4(mesh.matrixWorld);
          if (point.x >= desktop.min.x && point.x <= desktop.max.x &&
              point.z >= desktop.min.z && point.z <= desktop.max.z) visit(point);
        }
      };
      student.traverse(object => {
        if (object.name === "student-shoe") feet.push(bounds(object).min.y);
        if (object.name === "student-leg") {
          let highest = -Infinity;
          forEachVertexOverDesk(object, point => { highest = Math.max(highest, point.y); });
          kneeClearances.push(cubby.min.y - highest);
        }
        if (object.name === "student-sleeve") {
          let lowest = Infinity, reach = 0;
          forEachVertexOverDesk(object, point => {
            lowest = Math.min(lowest, point.y);
            reach = Math.max(reach, desktop.max.z - point.z);
          });
          sleeves.push({ clearance: lowest - desktop.max.y, reach });
        }
      });
      const headHeight = object => bounds(object).getSize(new THREE.Vector3()).y;
      // Click the open part of the aisle alongside the shy student's desk.
      const point = marker.getWorldPosition(new THREE.Vector3()).project(camera);
      const rect = canvas.getBoundingClientRect();
      return {
        teacherHeight: teacherBody.max.y,
        teacherHeadHeight: headHeight(teacherHead),
        teacherFloor: teacherBody.min.y,
        studentHeightAboveSeat: studentBody.max.y - seatSurface.max.y,
        studentHeadHeight: headHeight(studentHead),
        studentSeatGap: bounds(hips).min.y - seatSurface.max.y,
        desktopHeight: desktop.max.y,
        seatHeight: seatSurface.max.y,
        furnitureGap: seatSurface.min.z - desktop.max.z,
        feet,
        kneeClearances,
        sleeves,
        pencilHeight: pencil.getWorldPosition(new THREE.Vector3()).y,
        destination: [rect.left + (1 + point.x) * rect.width / 2, rect.top + (1 - point.y) * rect.height / 2],
      };
    });
    closeTo(models.teacherHeight, 1.69, 0.13);
    const teacherHeadCount = models.teacherHeight / models.teacherHeadHeight;
    assert.ok(teacherHeadCount >= 7 && teacherHeadCount <= 8, `teacher is ${teacherHeadCount} heads tall`);
    closeTo(models.teacherFloor, 0, 0.006);
    closeTo(models.studentHeightAboveSeat, 0.695, 0.02);
    closeTo(models.studentHeadHeight, 0.205, 0.012);
    closeTo(models.studentSeatGap, 0, 0.009);
    closeTo(models.desktopHeight, 0.65, 0.002);
    closeTo(models.seatHeight, 0.39, 0.002);
    closeTo(models.furnitureGap, 0.045, 0.002);
    assert.equal(models.feet.length, 2);
    models.feet.forEach(height => closeTo(height, 0, 0.006));
    assert.equal(models.kneeClearances.length, 2);
    for (const clearance of models.kneeClearances) {
      assert.ok(Number.isFinite(clearance) && clearance > 0.045, `knee clearance ${clearance} m`);
    }
    assert.equal(models.sleeves.length, 2);
    for (const { clearance, reach } of models.sleeves) {
      assert.ok(clearance >= -0.002 && clearance < 0.015, `forearm clearance ${clearance} m`);
      assert.ok(reach > 0.055, `forearm reach ${reach} m`);
    }

    try {
      await page.mouse.click(...models.destination);
      await frame.waitForFunction(initialHeight => {
        const { scene } = window.classroom;
        const marker = scene.getObjectByName("shy-student-marker");
        const pencil = scene.getObjectByName("shy-student-pencil");
        return marker.material.color.getHex() === 0xeab308 &&
          pencil.getWorldPosition(new THREE.Vector3()).y > initialHeight + 0.12;
      }, models.pencilHeight);
    } finally {
      await remoteReset.evaluate(button => button.click());
    }
    await frame.waitForFunction(initialHeight => {
      const pencil = window.classroom.scene.getObjectByName("shy-student-pencil");
      return Math.abs(pencil.getWorldPosition(new THREE.Vector3()).y - initialHeight) < 0.05;
    }, models.pencilHeight);
  });
  const initial = await readScene();
  assert.deepEqual(initial.furniture[0].desk, [-3, 0, -0.95]);
  assert.deepEqual(initial.furniture[4].seat, [-3, 0, 1.76]);
  const actionToggle = frame.locator("#bumi-actions-toggle");
  const actions = frame.locator("#bumi-actions");
  await actionToggle.click();
  const firstAction = await actions.getByRole("button", { name: "跳舞" }).boundingBox();
  const lastAction = await actions.getByRole("button", { name: "挥手" }).boundingBox();
  assert.ok(firstAction && lastAction);
  await page.mouse.move(firstAction.x + firstAction.width / 2, firstAction.y + firstAction.height / 2);
  await page.mouse.down();
  await page.mouse.move(lastAction.x + lastAction.width / 2, lastAction.y + lastAction.height / 2, { steps: 8 });
  await page.mouse.up();
  assert.equal(await frame.evaluate(() => window.getSelection().toString()), "");
  assert.equal(await actionToggle.getAttribute("aria-expanded"), "true");
  await actionToggle.click();
  assert.equal(await actionToggle.getAttribute("aria-expanded"), "false");
  assert.deepEqual(await frame.locator(".mi-remote, #bumi-actions").evaluateAll(elements => {
    // The remote and its menu must block selection independently of the CDN stage style.
    const stage = elements[0].closest(".sim3d-stage");
    const previous = stage.style.userSelect;
    stage.style.userSelect = "text";
    try {
      return elements.map(element => getComputedStyle(element).userSelect);
    } finally {
      stage.style.userSelect = previous;
    }
  }), ["none", "none"]);
  const send = (bumiSimulator, payload = {}) => page.evaluate(message => {
    document.querySelector("iframe").contentWindow.postMessage(message, "*");
  }, { bumiSimulator, ...payload });
  const selection = async value => {
    await page.waitForFunction(value => window.petMenu?.selection === value, value);
    return page.evaluate(() => window.petMenu.revision);
  };
  const opacity = value => frame.waitForFunction(value => (
    getComputedStyle(document.getElementById("bumi-actions")).opacity === value
  ), value);
  await actions.evaluate(menu => menu.addEventListener("click", event => {
    window.confirmedAction = event.target.dataset.rcPose;
  }));
  await send("remote", { enabled: true });
  await send("menu");
  await send("pet-menu-result", { revision: await selection("dance"), presented: true });
  await opacity("0");
  // A native keyboard event may arrive alongside RC003's device-scoped event.
  await actions.getByRole("button", { name: "跳舞" }).press("ArrowDown");
  const pressRemote = async code => {
    await send("key", { code, pressed: true });
    await send("key", { code, pressed: false });
  };
  for (const code of [
    "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
    "ArrowDown", "ArrowDown", "ArrowDown", "ArrowDown", "ArrowUp",
  ]) {
    await pressRemote(code);
  }
  await send("ok");
  await selection(null);
  assert.deepEqual(await page.evaluate(() => window.petMenuSelections), [
    "dance", "wave", "handshake", "cheer", "handshake", null,
  ]);
  assert.equal(await frame.evaluate(() => window.confirmedAction), "handshake");
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    const pitch = name => robot.getObjectByName(`bumi-${name}`).rotation.x;
    return pitch("shoulder-right") < -0.4 && pitch("elbow-right") < -0.45 &&
      Math.abs(pitch("shoulder-left")) < 0.3;
  });
  assert.equal(await actions.isHidden(), true);

  await send("menu");
  await send("pet-menu-result", { revision: await selection("dance"), presented: false });
  await opacity("1");
  await pressRemote("ArrowRight");
  await selection("wave");
  await pressRemote("ArrowDown");
  await selection("cheer");
  await send("remote", { enabled: false });
  await selection(null);

  await send("remote", { enabled: true });
  await send("remote-state", { motion: null, menuIndex: 0, action: "stop" });
  await send("pet-menu-result", { revision: await selection("dance"), presented: false });
  await send("remote-state", { motion: null, menuIndex: 2 });
  await selection("handshake");
  await frame.evaluate(() => { window.confirmedAction = undefined; });
  await send("remote-state", { motion: null, menuIndex: null, action: "handshake" });
  await selection(null);
  assert.equal(await frame.evaluate(() => window.confirmedAction), "handshake");
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    return robot.getObjectByName("bumi-shoulder-right").rotation.x < -0.4;
  });
  await send("remote-state", { motion: null, menuIndex: null, action: "stop" });
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    return Math.abs(robot.getObjectByName("bumi-shoulder-right").rotation.x) < 0.3;
  }, undefined, { timeout: 600 });
  await send("remote", { enabled: false });

  const startAction = async action => {
    await remoteReset.click();
    await actionToggle.click();
    await actions.locator(`[data-rc-pose="${action}"]`).click();
  };
  await startAction("wave");
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    const arm = robot.getObjectByName("bumi-shoulder-right").rotation;
    const elbow = robot.getObjectByName("bumi-elbow-right").rotation.x;
    return arm.x < -1.5 && arm.y < -0.8 && elbow < -0.35;
  });
  await startAction("dance");
  await frame.waitForFunction(() => {
    const robot = window.classroom.scene.getObjectByName("bumi");
    const ankle = side => robot.getObjectByName(`bumi-ankle-${side}`).getWorldPosition(new THREE.Vector3());
    const width = Math.abs(ankle("right").x - ankle("left").x);
    return width > 0.18 && Math.abs(robot.getObjectByName("bumi-waist").rotation.y) > 0.12;
  });
  await actionToggle.click();
  assert.deepEqual(await actions.getByRole("button").allTextContents(), ["跳舞", "挥手", "握手", "欢呼"]);
  assert.equal(await actions.isVisible(), true);
  await frame.waitForFunction(() => {
    const waist = window.classroom.scene.getObjectByName("bumi-waist");
    return Math.abs(waist.rotation.y) < 0.05;
  }, undefined, { timeout: 600 });
  await actionToggle.click();
  assert.equal(await actions.isHidden(), true);

  async function recordWalk({ key, button, taps = 1, hold = 0, duration }) {
    await remoteReset.click();
    return frame.evaluate(async ({ key, button, taps, hold, duration }) => {
      const robot = window.classroom.scene.getObjectByName("bumi");
      const soles = ["left", "right"].map(side => {
        const sole = robot.getObjectByName(`bumi-ankle-${side}`).getObjectByName("bumi-sole");
        sole.geometry.computeBoundingBox();
        const { min, max } = sole.geometry.boundingBox;
        return {
          sole,
          contact: new THREE.Vector3((min.x + max.x) / 2, min.y, (min.z + max.z) / 2),
        };
      });
      const frames = [];
      const sample = () => frames.push({
        x: robot.position.x,
        z: robot.position.z,
        yaw: robot.rotation.y,
        feet: soles.map(({ sole, contact }) => sole.localToWorld(contact.clone()).toArray()),
      });
      const emit = type => document.body.dispatchEvent(new KeyboardEvent(type, { code: key, bubbles: true }));
      await new Promise(resolve => requestAnimationFrame(resolve));
      sample();
      if (key) {
        emit("keydown");
        setTimeout(() => emit("keyup"), hold);
      } else {
        const control = document.querySelector(`[data-rc-dir="${button}"]`);
        for (let i = 0; i < taps; i++) control.click();
      }
      const start = performance.now();
      await new Promise(resolve => requestAnimationFrame(function collect(now) {
        sample();
        if (now - start < duration) requestAnimationFrame(collect);
        else resolve();
      }));
      return frames;
    }, { key, button, taps, hold, duration });
  }

  function assertGroundedSteps(frames, direction, advancing = true) {
    // The classroom floor surface is y = 0 and the mesh has 2 mm of clearance.
    const lift = (frame, index) => frame.feet[index][1] - 0.002;
    for (const frame of frames) {
      const heights = [lift(frame, 0), lift(frame, 1)];
      assert.ok(heights.every(height => height > -0.012), `${direction} has a foot under the floor`);
      assert.ok(Math.min(...heights) < 0.014, `${direction} has no support foot`);
    }
    for (const side of [0, 1]) {
      assert.ok(frames.some(frame => lift(frame, side) > 0.012), `${direction} never lifts foot ${side}`);
      const planted = frames.slice(1).some((frame, index) => {
        const previous = frames[index];
        if (lift(frame, 1 - side) < 0.012 || lift(previous, 1 - side) < 0.012) return false;
        const [x, , z] = frame.feet[side];
        const [prevX, , prevZ] = previous.feet[side];
        return (!advancing || Math.hypot(frame.x - previous.x, frame.z - previous.z) > 0.003) &&
          Math.hypot(x - prevX, z - prevZ) < 0.003;
      });
      assert.ok(planted, `${direction} should keep foot ${side} planted as the other foot swings`);
    }
    assert.ok(frames.at(-1).feet.every((_, index) => Math.abs(lift(frames.at(-1), index)) < 0.012),
      `${direction} should put both feet down after input ends`);
  }

  const forwardSteps = await recordWalk({ key: "ArrowUp", hold: 1300, duration: 2200 });
  const forwardDistance = forwardSteps[0].z - forwardSteps.at(-1).z;
  assert.ok(forwardDistance > 0.3);
  assertGroundedSteps(forwardSteps, "forward walk");
  const reverse = await recordWalk({ key: "ArrowDown", hold: 1300, duration: 2200 });
  const reverseDistance = reverse.at(-1).z - reverse[0].z;
  assert.ok(reverseDistance > 0.18 && reverseDistance < forwardDistance);
  assertGroundedSteps(reverse, "reverse walk");

  const side = await recordWalk({ button: "left", taps: 2, duration: 1200 });
  assert.ok(side.at(-1).x < side[0].x - 0.06);
  closeTo(side.at(-1).z, side[0].z);
  closeTo(side.at(-1).yaw, side[0].yaw);
  assertGroundedSteps(side, "side step", false);

  const turn = await recordWalk({ button: "right", duration: 1250 });
  // A tap commands 80/127 rad/s for 250 ms. The 130 ms rise and 90 ms
  // brake subtract and add half their durations to the integrated turn.
  const tapYaw = (80 / 127) * (0.25 - 0.13 / 2 + 0.09 / 2);
  assert.ok(Math.abs(turn[0].yaw - turn.at(-1).yaw - tapYaw) < 0.005,
    "a single right tap must match the RC003 angular speed and acceleration profile");
  closeTo(turn.at(-1).x, turn[0].x);
  closeTo(turn.at(-1).z, turn[0].z);
  assert.ok(turn.some(frame => frame.feet.some((foot, i) => foot[1] - turn[0].feet[i][1] > 0.012)),
    "turn should lift a foot as it pivots");
  await remoteReset.click();

  await frame.locator('[data-sim-cam="first-person"]').click();
  await toggle.click();
  assert.equal(await frame.locator('[data-sim-cam="overview"]').getAttribute("aria-pressed"), "true");
  const capacity = frame.locator(".classroom-capacity");
  const seatCount = capacity.locator("#classroom-seat-count");
  const applyGrid = capacity.getByRole("button", { name: "应用布局" });
  const roomSettings = frame.locator("summary").filter({ hasText: "尺寸与桌椅布局" });
  const seatSettings = frame.locator("summary").filter({ hasText: "单个座位" });
  assert.ok(await capacity.getByRole("heading", { name: "座位数量（当前 8 个）" }).isVisible());
  await page.setViewportSize({ width: 450, height: 440 });
  assert.equal(await frame.locator(".classroom-settings[open]").count(), 0);
  const panel = await frame.locator("#classroom-layout").boundingBox();
  assert.ok(panel);
  for (const control of [field("rowCount"), field("columnCount"), field("studentCount"), applyGrid]) {
    const box = await control.boundingBox();
    assert.ok(box && box.y >= panel.y && box.y + box.height <= panel.y + panel.height);
  }
  await page.setViewportSize({ width: 1040, height: 700 });
  await roomSettings.click();
  const layoutSummary = await roomSettings.boundingBox();
  const widthLabel = await frame.locator('label[for="classroom-roomWidth"]').boundingBox();
  assert.ok(layoutSummary && widthLabel);
  await page.mouse.move(layoutSummary.x + 30, layoutSummary.y + 8);
  await page.mouse.down();
  await page.mouse.move(widthLabel.x + 35, widthLabel.y + 8, { steps: 8 });
  await page.mouse.up();
  assert.equal(await frame.evaluate(() => window.getSelection().toString()), "");
  await dragNumber("roomWidth", -24, "10.9");
  await dragNumber("roomDepth", 16, "8.4");
  await dragNumber("roomDepth", -32, "8.8", true);
  assert.equal(await field("roomDepth").inputValue(), "8.4");
  await numberGrip("roomWidth").click({ position: { x: 10, y: 5 } });
  assert.equal(await field("roomWidth").inputValue(), "10.91");
  await field("roomWidth").press("ArrowDown");
  assert.equal(await field("roomWidth").inputValue(), "10.9");
  assert.deepEqual((await readScene()).room, initial.room);
  await frame.getByRole("button", { name: "应用布局" }).click();
  assert.deepEqual((await readScene()).room.floor, [10.9, 0.12, 8.4]);
  await reset.press("Enter");
  for (const [name, value] of Object.entries({
    rowSpacing: "2.4", columnSpacing: "1.8", aisleWidth: "2.08", deskColor: "#18729c",
  })) await field(name).fill(value);
  await frame.getByRole("button", { name: "应用布局" }).click();
  assert.match(await status.textContent(), /布局已更新/);
  let updated = await readScene();
  assert.deepEqual(updated.furniture[0].desk, [-3.3, 0, -1.05]);
  assert.deepEqual(updated.furniture[5].desk, [-1.5, 0, 1.35]);
  assert.deepEqual(updated.furniture[4].landmark.slice(0, 2), [-3.3, 0.65]);
  closeTo(updated.furniture[4].landmark[2], 1.17);
  assert.ok(updated.furniture.every(item => item.deskColor === "#18729c"));

  await seatSettings.click();
  assert.equal(await frame.locator(".classroom-settings[open]").count(), 1);
  await field("seatIndex").selectOption("5");
  await field("kind").selectOption("stool");
  await field("color").fill("#de773f");
  await field("z").fill("2");
  await frame.getByRole("button", { name: "应用座位" }).click();
  updated = await readScene();
  assert.equal(updated.furniture[5].backrest, false);
  assert.equal(updated.furniture[5].seatColor, "#de773f");
  assert.deepEqual(updated.furniture[5].seat, [-1.5, 0, 2]);
  assert.equal(updated.furniture[4].backrest, true);

  const dragFurniture = (...args) => dragClassroomFurniture(page, frame, ...args);

  const chairBack = [0.12, 0.65, 0.16];
  const stoolSurface = [0.19, 0.39, 0.12];
  await dragFurniture("seat", 5, chairBack, [0, 1.1]);
  updated = await readScene();
  let chair = updated.furniture[4];
  closeTo(chair.seat[0], 0);
  closeTo(chair.seat[2], 1.1);
  assert.deepEqual(chair.student, chair.seat);
  assert.deepEqual(chair.desk, [-3.3, 0, 1.35]);
  assert.equal(Number(await field("z").inputValue()), chair.seat[2]);
  closeTo(updated.camera[0], 0);

  await dragFurniture("seat", 6, stoolSurface, [-0.62, 2.5]);
  updated = await readScene();
  const stool = updated.furniture[5];
  closeTo(stool.seat[0], -0.62);
  closeTo(stool.seat[2], 2.5);
  assert.deepEqual(stool.student, stool.seat);
  assert.equal(stool.backrest, false);
  await dragFurniture("seat", 6, stoolSurface, [-1.5, 1.35]);
  assert.match(await status.textContent(), /重叠/);
  assert.deepEqual((await readScene()).furniture[5].seat, stool.seat);
  await dragFurniture("seat", 6, stoolSurface, [-0.65, 2.86], true);
  assert.match(await status.textContent(), /取消拖动/);
  assert.deepEqual((await readScene()).furniture[5].seat, stool.seat);

  await roomSettings.click();
  await field("columnSpacing").fill("1.9");
  await field("columnSpacing").press("Enter");
  assert.match(await status.textContent(), /布局已更新/);
  const respaced = (await readScene()).furniture[4];
  closeTo(respaced.seat[0] - respaced.desk[0], chair.seat[0] - chair.desk[0]);
  assert.equal(respaced.seat[2], chair.seat[2]);
  chair = respaced;

  await frame.evaluate(() => window.setClassroomMode("chinese"));
  updated = await readScene();
  assert.deepEqual(updated.furniture[4].seat, chair.seat);
  assert.equal(updated.furniture[4].landmark, null);
  closeTo(updated.furniture[4].scroll[0], updated.furniture[4].desk[0] + 0.18);
  closeTo(updated.furniture[4].scroll[2], updated.furniture[4].desk[2] + 0.12);

  await toggle.click();
  const forward = async callback => {
    const button = frame.locator('[data-rc-dir="up"]');
    await button.hover();
    await page.mouse.down();
    try { await callback(); } finally { await page.mouse.up(); }
  };
  const chairStopZ = chair.seat[2] + 0.335;
  await forward(async () => {
    await frame.waitForFunction(z => window.classroom.scene.getObjectByName("bumi").position.z < z + 0.025, chairStopZ);
    const blocked = await readScene();
    closeTo(blocked.robot[2], chairStopZ, 0.09);
  });

  await toggle.click();
  await seatSettings.click();
  await field("seatIndex").selectOption("4");
  await field("x").fill("5.2");
  await frame.getByRole("button", { name: "应用座位" }).click();
  assert.match(await status.textContent(), /超出教室/);
  assert.deepEqual((await readScene()).furniture[4].seat, chair.seat);
  await field("x").fill("0.76");
  await field("x").press("Enter");
  assert.match(await status.textContent(), /座位已更新/);
  chair = (await readScene()).furniture[4];
  closeTo(chair.seat[0], 0.76);
  await toggle.click();
  const target = await frame.evaluate(() => {
    const { camera, canvas } = window.classroom;
    camera.updateMatrixWorld();
    // The robot stopped at the chair. Aim past its silhouette so the
    // pointer goes to floor navigation, not the body drag handler.
    const point = new THREE.Vector3(0, 0, -0.4).project(camera);
    const ray = new THREE.Raycaster();
    ray.setFromCamera(point, camera);
    if (ray.intersectObject(window.classroom.scene.getObjectByName("bumi"), true)
      .some(hit => hit.object.isMesh && !hit.object.material.transparent)) throw new Error("Bumi obscures the floor target");
    const rect = canvas.getBoundingClientRect();
    return [rect.left + (1 + point.x) * rect.width / 2, rect.top + (1 - point.y) * rect.height / 2];
  });
  await page.mouse.click(...target);
  await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.z < 0.95);
  await toggle.click();
  await reset.press("Enter");
  assert.match(await status.textContent(), /已恢复默认/);
  await frame.evaluate(() => window.setClassroomMode("english"));
  assert.deepEqual((await readScene()).furniture, initial.furniture);

  const applySeat = frame.getByRole("button", { name: "应用座位" });
  await field("studentCount").fill("3");
  await applyGrid.click();
  updated = await readScene();
  assert.equal(updated.furniture.filter(item => item.student).length, 3);
  assert.deepEqual(updated.furniture[5].seat, initial.furniture[5].seat);
  assert.equal(updated.furniture[5].shyMarkerVisible, false);
  await field("seatIndex").selectOption("5");
  await field("kind").selectOption("stool");
  await field("z").fill("1.92");
  await applySeat.click();
  const beforeRows = (await readScene()).furniture;
  const deskSurface = [0.33, 0.645, -0.14];

  function checkTranslation(actual, original, selected, expectedX, expectedZ) {
    const first = actual.findIndex((_, index) => selected(index));
    const dx = actual[first].desk[0] - original[first].desk[0];
    const dz = actual[first].desk[2] - original[first].desk[2];
    closeTo(dx, expectedX);
    closeTo(dz, expectedZ);
    actual.forEach((item, i) => {
      const old = original[i];
      if (!selected(i)) {
        assert.deepEqual(item, old);
        return;
      }
      assert.equal(item.backrest, old.backrest);
      for (const part of ["desk", "seat", "student", "landmark", "scroll"]) {
        if (!old[part]) assert.equal(item[part], null);
        else {
          closeTo(item[part][0] - old[part][0], dx, 0.002);
          closeTo(item[part][2] - old[part][2], dz, 0.002);
        }
      }
    });
  }

  await dragFurniture("desk", 3, deskSurface, [0, -0.4]);
  assert.match(await status.textContent(), /第 1 行桌椅已移动/);
  const afterFront = (await readScene()).furniture;
  checkTranslation(afterFront, beforeRows, index => index < 4, -1.35, 0.55);
  closeTo(Number(await field("rowSpacing").inputValue()), afterFront[4].desk[2] - afterFront[0].desk[2], 0.002);

  await dragFurniture("desk", 7, deskSurface, [1.2, 1.53]);
  assert.match(await status.textContent(), /第 2 行桌椅已移动/);
  const afterBack = (await readScene()).furniture;
  checkTranslation(afterBack, afterFront, index => index >= 4, -0.15, 0.28);
  await dragFurniture("desk", 7, deskSurface, [1.2, -0.1]);
  assert.match(await status.textContent(), /行距/);
  assert.deepEqual((await readScene()).furniture, afterBack);
  await dragFurniture("desk", 7, deskSurface, [1.2, 1.8], true);
  assert.match(await status.textContent(), /取消拖动/);
  assert.deepEqual((await readScene()).furniture, afterBack);

  await roomSettings.click();
  await field("rowSpacing").fill("2.000");
  await field("studentCount").fill("0");
  await applyGrid.click();
  updated = await readScene();
  assert.ok(updated.furniture.every(item => !item.student));
  closeTo(updated.furniture[4].desk[2] - updated.furniture[0].desk[2], 2, 0.002);
  assert.equal(updated.furniture[2].desk[0], afterBack[2].desk[0]);
  assert.equal(updated.furniture[5].seat[0], afterBack[5].seat[0]);
  closeTo(updated.furniture[5].seat[2] - updated.furniture[5].desk[2], afterBack[5].seat[2] - afterBack[5].desk[2], 0.002);
  await frame.evaluate(() => window.setClassroomMode("chinese"));
  const chinese = (await readScene()).furniture;
  assert.deepEqual(chinese.map(item => item.desk), updated.furniture.map(item => item.desk));
  assert.ok(chinese.every(item => !item.student && item.scroll));

  await toggle.click();
  const stoppingPoint = chinese[2].seat[2] + 0.335;
  await forward(async () => {
    await frame.waitForFunction(z => window.classroom.scene.getObjectByName("bumi").position.z < z + 0.09, stoppingPoint);
    closeTo((await readScene()).robot[2], stoppingPoint, 0.1);
  });
  await toggle.click();
  await reset.press("Enter");
  await frame.evaluate(() => window.setClassroomMode("english"));
  assert.deepEqual((await readScene()).furniture, initial.furniture);
  assert.equal(await field("studentCount").inputValue(), "8");

  const size = edge => frame.locator(`[data-room-edge="${edge}"]`);
  const readSize = async () => (await readScene()).room.floor.filter((_, index) => index !== 1);
  async function dragRoomEdge(edge, displacement, cancel = false) {
    const box = await size(edge).boundingBox();
    assert.ok(box, `${edge} resize handle is visible`);
    const from = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    const to = await frame.evaluate(({ from, displacement }) => {
      const { camera, canvas } = window.classroom;
      const rect = canvas.getBoundingClientRect();
      const pointer = new THREE.Vector2((from.x - rect.left) / rect.width * 2 - 1, 1 - (from.y - rect.top) / rect.height * 2);
      const ray = new THREE.Raycaster();
      ray.setFromCamera(pointer, camera);
      const point = ray.ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), new THREE.Vector3());
      point.x += displacement[0];
      point.z += displacement[1];
      point.project(camera);
      return [rect.left + (1 + point.x) * rect.width / 2, rect.top + (1 - point.y) * rect.height / 2];
    }, { from, displacement });
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(...to, { steps: 6 });
    if (cancel) await page.keyboard.press("Escape");
    await page.mouse.up();
  }

  await field("roomWidth").fill("12.4");
  await field("roomDepth").fill("10.2");
  await applyGrid.click();
  updated = await readScene();
  assert.deepEqual(await readSize(), [12.4, 10.2]);
  closeTo(updated.room.left[0], -6.2);
  closeTo(updated.room.right[0], 6.2);
  closeTo(updated.room.front[2], -5.1);
  closeTo(updated.room.board[2], -4.8);
  closeTo(updated.room.door[0], 6.2);
  closeTo(updated.room.door[2], -3.85);
  closeTo(updated.room.window[0], -6.2);
  closeTo(updated.room.podium[2], -3.95);
  closeTo(updated.room.teacher[0], 4.95);
  assert.deepEqual(updated.furniture, initial.furniture);

  await dragRoomEdge("right", [0.36, 0]);
  assert.match(await status.textContent(), /尺寸已更新/);
  let [width, depth] = await readSize();
  closeTo(width, 13.12, 0.03);
  assert.equal(await field("roomWidth").inputValue(), String(width));
  await dragRoomEdge("rear", [0, -0.35]);
  assert.match(await status.textContent(), /尺寸已更新/);
  [width, depth] = await readSize();
  closeTo(depth, 9.5, 0.04);
  assert.equal(await field("roomDepth").inputValue(), String(depth));
  await dragRoomEdge("left", [0.3, 0], true);
  assert.match(await status.textContent(), /取消拖动/);
  assert.deepEqual(await readSize(), [width, depth]);

  await seatSettings.click();
  await field("seatIndex").selectOption("7");
  await field("x").fill("5.6");
  await applySeat.click();
  closeTo((await readScene()).furniture[7].seat[0], 5.6);
  await roomSettings.click();
  await field("roomWidth").fill("10.6");
  await applyGrid.click();
  assert.match(await status.textContent(), /超出教室/);
  assert.deepEqual(await readSize(), [width, depth]);

  await toggle.click();
  assert.equal(await size("rear").isVisible(), false);
  const backward = frame.locator('[data-rc-dir="down"]');
  await backward.hover();
  await page.mouse.down();
  try {
    await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.z > 4.32);
  } finally {
    await page.mouse.up();
  }
  await toggle.click();
  await field("roomDepth").fill("7");
  await applyGrid.click();
  assert.match(await status.textContent(), /先将小布米移到/);
  assert.deepEqual(await readSize(), [width, depth]);
  await reset.click();
  await frame.waitForFunction(() => document.getElementById("classroom-layout-status").textContent.includes("已恢复默认"),
    null, { timeout: 3000 });
  assert.deepEqual((await readScene()).room, initial.room);
  assert.deepEqual((await readScene()).furniture, initial.furniture);

  await dragNumber("rowCount", -8, "3");
  await dragNumber("columnCount", -8, "5");
  await dragNumber("studentCount", -32, "12");
  assert.equal(await seatCount.textContent(), "8");
  await applyGrid.click();
  assert.match(await status.textContent(), /15 套桌椅/);
  assert.equal(await seatCount.textContent(), "15");
  const expanded = (await readScene()).furniture;
  assert.equal(expanded.length, 15);
  assert.deepEqual(await readSize(), [10.6, 8.6]);
  assert.equal(expanded.filter(item => item.student).length, 12);
  assert.equal(await field("seatIndex").locator("option").count(), 15);
  closeTo(expanded[10].desk[2] - expanded[5].desk[2], 2.2);

  await dragFurniture("desk", 4, deskSurface, [expanded[3].desk[0] + 0.2, expanded[3].desk[2] + 0.32]);
  assert.match(await status.textContent(), /第 1 行桌椅已移动/);
  const afterRow = (await readScene()).furniture;
  checkTranslation(afterRow, expanded, index => index < 5, 0.2, 0.32);
  assert.equal(await field("rowSpacing").inputValue(), "");

  await field("deskDragMode").selectOption("columns");
  const columnTarget = [afterRow[8].desk[0] + 0.23, afterRow[8].desk[2] - 0.18];
  await dragFurniture("desk", 9, deskSurface, columnTarget);
  assert.match(await status.textContent(), /第 4 列桌椅已移动/);
  const afterColumn = (await readScene()).furniture;
  checkTranslation(afterColumn, afterRow, index => index % 5 === 3, 0.23, -0.18);
  await dragFurniture("desk", 9, deskSurface, [afterColumn[9].desk[0], afterColumn[9].desk[2]]);
  assert.match(await status.textContent(), /重叠/);
  assert.deepEqual((await readScene()).furniture, afterColumn);

  await seatSettings.click();
  await field("seatIndex").selectOption("6");
  await field("kind").selectOption("stool");
  await field("color").fill("#218971");
  await field("z").press("Enter");
  assert.match(await status.textContent(), /座位已更新/);
  await field("seatIndex").selectOption("14");
  await dragNumber("rowCount", 8, "2");
  await dragNumber("columnCount", 16, "3");
  await applyGrid.click();
  assert.match(await status.textContent(), /6 套桌椅.*6 人/);
  assert.equal(await seatCount.textContent(), "6");
  const reduced = (await readScene()).furniture;
  assert.equal(reduced.length, 6);
  assert.equal(reduced.filter(item => item.student).length, 6);
  assert.equal(await field("seatIndex").inputValue(), "5");
  assert.equal(await field("seatIndex").locator("option").count(), 6);
  assert.equal(reduced[4].backrest, false);
  assert.equal(reduced[4].seatColor, "#218971");
  closeTo(reduced[0].desk[2], afterRow[0].desk[2], 0.002);

  await field("rowCount").fill("1");
  await field("columnCount").fill("1");
  await applyGrid.click();
  assert.equal((await readScene()).furniture.length, 1);

  await reset.click();
  await roomSettings.click();
  await field("roomWidth").fill("10");
  await field("rowCount").fill("5");
  await field("columnCount").fill("8");
  await applyGrid.click();
  assert.match(await status.textContent(), /超出教室/);
  assert.deepEqual((await readScene()).furniture, initial.furniture);
  assert.equal(await seatCount.textContent(), "8");

  await reset.click();
  await roomSettings.click();
  await field("rowCount").fill("5");
  await field("columnCount").fill("8");
  await applyGrid.click();
  assert.match(await status.textContent(), /40 套桌椅.*自动调整教室尺寸和桌椅位置/);
  assert.equal(await seatCount.textContent(), "40");
  const full = (await readScene()).furniture;
  assert.equal(full.length, 40);
  assert.equal(full.filter(item => item.student).length, 8);
  assert.equal(await field("seatIndex").locator("option").count(), 40);
  assert.equal(await field("rowSpacing").inputValue(), "2.2");
  assert.deepEqual(await readSize(), [Number(await field("roomWidth").inputValue()), Number(await field("roomDepth").inputValue())]);

  await field("studentCount").fill("40");
  await applyGrid.click();
  assert.equal((await readScene()).furniture.filter(item => item.student).length, 40);
  await field("rowCount").fill("2");
  await field("columnCount").fill("3");
  await applyGrid.click();
  assert.equal(await seatCount.textContent(), "6");
  assert.equal((await readScene()).furniture.filter(item => item.student).length, 6);
  assert.equal(await field("seatIndex").locator("option").count(), 6);
  await reset.press("Enter");
  assert.equal(await field("rowCount").inputValue(), "2");
  assert.equal(await field("columnCount").inputValue(), "4");
  assert.equal(await seatCount.textContent(), "8");
  assert.deepEqual((await readScene()).furniture, initial.furniture);
  assert.deepEqual(errors, []);

  await t.test("Bumi plays the bundled greeting from the wave menu and RC003 confirmation", async () => {
    await toggle.click();
    const greeting = frame.locator("#bumi-greeting");
    await greeting.evaluate(audio => audio.addEventListener("playing", () => {
      audio.dataset.playCount = String(Number(audio.dataset.playCount || 0) + 1);
    }));
    await actionToggle.click();
    await actions.getByRole("button", { name: "挥手" }).click();
    await frame.waitForFunction(() => document.getElementById("bumi-greeting").ended, null, { timeout: 5000 });
    assert.equal(await greeting.getAttribute("data-play-count"), "1");
    await send("remote", { enabled: true });
    await send("ok");
    await frame.waitForFunction(() => document.getElementById("bumi-greeting").dataset.playCount === "2", null, { timeout: 5000 });
    await send("remote", { enabled: false });
  });
});

test("classroom remote accelerates from rest, turns on hold, and brakes on release", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom();
  const button = dir => frame.locator(`[data-rc-dir="${dir}"]`);
  const reset = frame.locator('.mi-remote [data-rc-pose="reset"]');
  await page.evaluate(() => document.querySelector("iframe").focus());

  async function trace(drive, settle = 550) {
    await reset.evaluate(control => control.click());
    await frame.evaluate(async () => {
      const robot = window.classroom.scene.getObjectByName("bumi");
      const feet = ["left", "right"].map(side => robot.getObjectByName(`bumi-ankle-${side}`));
      const events = [];
      const frames = [];
      const controller = new AbortController();
      for (const type of ["keydown", "keyup", "pointerdown", "pointerup", "message", "blur"]) {
        window.addEventListener(type, event => {
          if (type === "message" && !["key", "remote"].includes(event.data?.bumiSimulator)) return;
          if (type === "blur" && event.target !== window) return;
          events.push({ type, time: performance.now() });
        }, { capture: true, signal: controller.signal });
      }
      let raf;
      function sample() {
        frames.push({
          time: performance.now(), x: robot.position.x, z: robot.position.z, yaw: robot.rotation.y,
          feet: feet.map(foot => foot.getWorldPosition(new THREE.Vector3()).y),
        });
        raf = requestAnimationFrame(sample);
      }
      window.finishRemoteTrace = () => {
        cancelAnimationFrame(raf);
        controller.abort();
        return { frames, events };
      };
      await new Promise(resolve => {
        let warmupFrames = 4;
        requestAnimationFrame(function warmup() {
          if (--warmupFrames > 0) requestAnimationFrame(warmup);
          else {
            sample();
            resolve();
          }
        });
      });
    });
    await drive();
    return frame.evaluate(async settle => {
      await new Promise(resolve => setTimeout(resolve, settle));
      return window.finishRemoteTrace();
    }, settle);
  }

  function verifyHold(trace, distance, holdDelay, maxBrake) {
    const { frames, events } = trace;
    assert.ok(frames.length > 8, "enough rendered frames to measure motion");
    const [press, release] = events.filter(event => event.type !== "blur");
    assert.ok(press && release, `the classroom received down and up events: ${JSON.stringify(events)}`);
    const origin = distance(frames[0]);
    const end = distance(frames.at(-1));
    const onset = frames.find(sample => distance(sample) - origin > 0.002);
    // Software WebGL can miss display frames. Measure against the next frame
    // available after the input window and keep the wall-clock time for diagnostics.
    const readyFrame = frames.findIndex(sample => sample.time >= press.time + holdDelay);
    assert.ok(onset && frames.indexOf(onset) <= readyFrame + 2,
      `motion onset: ${onset ? Math.round(onset.time - press.time) + " ms" : "no movement"}`);
    const speeds = frames.slice(1).map((sample, index) =>
      (distance(sample) - distance(frames[index])) / (sample.time - frames[index].time));
    assert.ok(speeds[frames.indexOf(onset) - 1] < Math.max(...speeds) * 0.85, "movement accelerates from rest");
    const atRelease = frames.findLast(sample => sample.time <= release.time);
    const brakeTravel = end - distance(atRelease);
    assert.ok(brakeTravel > 0.002 && brakeTravel < maxBrake, `bounded braking travel: ${brakeTravel}`);
    const stopped = frames.find(sample => sample.time >= release.time && Math.abs(distance(sample) - end) < 1e-5);
    const brakeFrame = frames.findIndex(sample => sample.time >= release.time + 130);
    assert.ok(stopped && frames.indexOf(stopped) <= brakeFrame + 1,
      `brake time: ${stopped ? Math.round(stopped.time - release.time) + " ms" : "never stopped"}`);
    assert.ok(frames.filter(sample => sample.time >= stopped.time).every(sample => Math.abs(distance(sample) - end) < 1e-5));
    assert.ok(frames.at(-1).feet.every((height, index) => Math.abs(height - frames[0].feet[index]) < 0.006),
      "both feet return to the floor");
    return { response: Math.round(onset.time - press.time), brake: Math.round(stopped.time - release.time) };
  }

  const forward = await trace(async () => {
    await page.keyboard.down("w");
    await page.waitForTimeout(460);
    await page.keyboard.up("w");
  });
  const forwardTiming = verifyHold(forward, sample => -sample.z, 0, 0.085);
  assert.ok(forward.frames[0].z - forward.frames.at(-1).z > 0.12);

  const tap = await trace(() => button("down").click());
  const tapTravel = tap.frames.at(-1).z - tap.frames[0].z;
  assert.ok(tapTravel > 0 && tapTravel < 0.065, `a pointer tap moves only briefly: ${tapTravel}`);

  const left = await button("left").boundingBox();
  assert.ok(left);
  await page.mouse.move(left.x + left.width / 2, left.y + left.height / 2);
  const turn = await trace(async () => {
    await page.mouse.down();
    await page.waitForTimeout(650);
    await page.mouse.move(left.x + left.width / 2, left.y - 12);
    await page.mouse.up();
  });
  const turnTiming = verifyHold(turn, sample => sample.yaw, 105, 0.25);
  assert.ok(turn.frames.at(-1).yaw - turn.frames[0].yaw > 0.19);
  assert.ok(turn.frames.every(sample => Math.hypot(sample.x - turn.frames[0].x, sample.z - turn.frames[0].z) < 1e-5));
  t.diagnostic(`Keyboard forward onset ${forwardTiming.response} ms, stopped ${forwardTiming.brake} ms after release. Pointer turn onset ${turnTiming.response} ms, stopped ${turnTiming.brake} ms after release.`);

  // This enters by the same sandbox messages as the native RC003 channel.
  await page.evaluate(() => {
    document.querySelector("iframe").contentWindow.postMessage({ bumiSimulator: "remote", enabled: true }, "*");
  });
  const remoteInput = (...messages) => page.evaluate(messages => {
    const frameWindow = document.querySelector("iframe").contentWindow;
    for (const message of messages) frameWindow.postMessage(message, "*");
  }, messages);
  const rc = (code, pressed) => ({ bumiSimulator: "key", code, pressed });
  const side = await trace(() => remoteInput(rc("ArrowRight", true), rc("ArrowRight", false),
    rc("ArrowRight", true), rc("ArrowRight", false)), 850);
  assert.ok(side.frames.at(-1).x - side.frames[0].x > 0.07);
  assert.ok(side.frames.every(sample => Math.abs(sample.yaw - side.frames[0].yaw) < 1e-5));

  const nativeSide = await trace(async () => {
    await remoteInput({ bumiSimulator: "remote-state", motion: "strafeRight", menuIndex: null });
    await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.x > 0.04);
    await remoteInput({ bumiSimulator: "remote-state", motion: null, menuIndex: null });
  });
  assert.ok(nativeSide.frames.at(-1).x - nativeSide.frames[0].x > 0.04);
  assert.ok(nativeSide.frames.every(sample => Math.abs(sample.yaw - nativeSide.frames[0].yaw) < 1e-5));

  const conflict = await trace(async () => {
    await remoteInput(rc("ArrowLeft", true), rc("ArrowUp", true), rc("ArrowLeft", false));
    await page.waitForTimeout(360);
    await remoteInput(rc("ArrowUp", false));
  });
  assert.ok(conflict.frames.every(sample =>
    Math.abs(sample.z - conflict.frames[0].z) < 1e-5 && Math.abs(sample.yaw - conflict.frames[0].yaw) < 1e-5),
  "overlapping directions cancel the pending turn and require a neutral release");

  const lost = await trace(async () => {
    await remoteInput(rc("ArrowDown", true));
    await frame.waitForFunction(() => window.classroom.scene.getObjectByName("bumi").position.z > 2.2);
    await remoteInput({ bumiSimulator: "remote", enabled: false });
  });
  const disconnect = lost.events.at(-1);
  const afterDisconnect = lost.frames.filter(sample => sample.time >= disconnect.time);
  assert.ok(afterDisconnect.length > 5);
  assert.ok(afterDisconnect.every(sample => Math.abs(sample.z - afterDisconnect.at(-1).z) < 1e-5));

  const blurred = await trace(async () => {
    await page.evaluate(() => document.querySelector("iframe").focus());
    await page.keyboard.press("ArrowLeft");
    await page.evaluate(() => {
      document.body.tabIndex = -1;
      document.body.focus();
    });
  });
  assert.deepEqual(blurred.events.map(event => event.type), ["keydown", "keyup", "blur"]);
  assert.ok(blurred.frames.every(sample => Math.abs(sample.yaw - blurred.frames[0].yaw) < 1e-5),
    "leaving the classroom cancels a pending short turn");
  assert.deepEqual(errors, []);
});

test("Bumi starts each mechanical footstep in its rendered landing frame", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const frame = await openClassroom();
  await page.evaluate(() => document.querySelector("iframe").focus());
  await frame.evaluate(() => {
    const { scene } = window.classroom;
    const bounds = new THREE.Box3();
    const floor = bounds.setFromObject(scene.getObjectByName("classroom-floor")).max.y;
    const robot = scene.getObjectByName("bumi");
    const soles = ["left", "right"].map(side =>
      robot.getObjectByName(`bumi-ankle-${side}`).getObjectByName("bumi-sole"));
    const soleHeights = () => soles.map(sole => bounds.setFromObject(sole).min.y);
    const trace = window.footstepTrace = { steps: [], contacts: [], active: 0, resetInterruptedSample: false };
    let renderFrame = 0;
    let before = soleHeights();
    let rendered;
    window.observeClassroomRender = () => {
      const heights = soleHeights();
      const landed = heights.map((height, index) =>
        height - floor <= 0.003 && before[index] - height >= 0.0025);
      rendered = { renderFrame: ++renderFrame, before, heights, landed };
      if (landed.some(Boolean)) trace.contacts.push(renderFrame);
      before = heights;
    };
    const active = new Set();
    const start = AudioBufferSourceNode.prototype.start;
    const stop = AudioBufferSourceNode.prototype.stop;
    AudioBufferSourceNode.prototype.start = function (...args) {
      const at = this.context.currentTime;
      start.apply(this, args);
      const { buffer } = this;
      const firstImpact = buffer.getChannelData(0).findIndex(sample => Math.abs(sample) >= 0.03);
      trace.steps.push({ ...rendered, delay: Math.max(0, (args[0] ?? 0) - at), attack: firstImpact / buffer.sampleRate });
      active.add(this);
      trace.active = active.size;
      this.addEventListener("ended", () => {
        active.delete(this);
        trace.active = active.size;
      }, { once: true });
      if (trace.resetAtNextStep) {
        trace.resetAtNextStep = false;
        const source = this;
        queueMicrotask(() => {
          trace.resetSource = source;
          document.querySelector('.mi-remote [data-rc-pose="reset"]').click();
        });
      }
    };
    AudioBufferSourceNode.prototype.stop = function (...args) {
      stop.apply(this, args);
      if (this === trace.resetSource && active.has(this)) trace.resetInterruptedSample = true;
    };
  });

  assert.equal(await frame.evaluate(() => window.footstepTrace.steps.length), 0);
  await page.keyboard.down("w");
  try {
    await frame.waitForFunction(() => window.footstepTrace.steps.length >= 3);
  } finally {
    await page.keyboard.up("w");
  }
  const { forwardSteps, contactFrames } = await frame.evaluate(() => {
    const { steps, contacts } = window.footstepTrace;
    const forwardSteps = steps.slice(0, 3);
    return { forwardSteps, contactFrames: contacts.filter(number => number <= forwardSteps.at(-1).renderFrame) };
  });
  assert.deepEqual(forwardSteps.map(step => step.renderFrame), contactFrames, "one sample per rendered floor contact");
  let lastFoot = -1;
  for (const step of forwardSteps) {
    assert.equal(step.landed.filter(Boolean).length, 1, `the audio starts when one sole reaches the floor: ${JSON.stringify(step)}`);
    const foot = step.landed.indexOf(true);
    assert.notEqual(foot, lastFoot, "successive walking steps alternate feet");
    assert.ok(step.delay <= 0.01 && step.attack >= 0 && step.attack <= 0.012,
      `start a decoded impact immediately on the landing frame: ${JSON.stringify(step)}`);
    lastFoot = foot;
  }

  // Measure silence in animation time so that slow software rendering can
  // finish the last step before the idle check.
  const stoppedSteps = await frame.evaluate(() => new Promise(resolve => {
    const trace = window.footstepTrace;
    let previous = performance.now();
    let steps = trace.steps.length;
    let silentTime = 0;
    function observe(now) {
      const count = trace.steps.length;
      silentTime = !trace.active && count === steps ? silentTime + Math.min(now - previous, 100) : 0;
      previous = now;
      steps = count;
      if (silentTime >= 550) resolve(steps);
      else requestAnimationFrame(observe);
    }
    requestAnimationFrame(observe);
  }));
  await frame.evaluate(() => { window.footstepTrace.resetAtNextStep = true; });
  await page.keyboard.down("s");
  try {
    await frame.waitForFunction(() => window.footstepTrace.resetInterruptedSample);
  } finally {
    await page.keyboard.up("s");
  }
  await page.waitForTimeout(550);
  const result = await frame.evaluate(() => {
    const { steps, active } = window.footstepTrace;
    return { steps: steps.length, active, last: steps.at(-1) };
  });
  assert.equal(result.steps, stoppedSteps + 1);
  assert.equal(result.active, 0);
  assert.equal(result.last.landed.filter(Boolean).length, 1, "backward audio also starts on a rendered landing");
  assert.deepEqual(errors, []);
});

test("the lectern can use math reservations in a 12-student classroom", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const shell = "/bumi-classroom.html";
  const frame = await openClassroom(shell);
  await frame.getByRole("button", { name: "布置教室" }).click();
  await frame.locator('[name="columnCount"]').fill("6");
  await frame.locator('[name="studentCount"]').fill("12");
  await frame.getByRole("button", { name: "应用布局" }).click();
  const original = await readClassroomScene(frame);
  assert.equal(original.furniture.length, 12);
  assert.ok(original.furniture.every(item => item.student));

  const status = frame.locator("#classroom-layout-status");
  const dragPodium = destination => dragClassroomFurniture(page, frame, "podium", null, [0.35, 1.095, 0.22], destination);
  const allowed = [
    { name: "former clearance corner", destination: [0.99, -1.93] },
    { name: "cone clearance", destination: [0.95, -1.98] },
    { name: "cone center", destination: [0.22, -2.48] },
    { name: "math goal", destination: [0.67, -2.92] },
    { name: "math start clearance", destination: [-0.25, -1.35] },
  ];
  for (const { name, destination } of allowed) {
    await dragPodium(destination);
    assert.equal(await status.textContent(), "讲台已移动。", name);
    const [x, y, z] = (await readClassroomScene(frame)).room.podium;
    assert.ok(Math.abs(x - destination[0]) < 0.02 && Math.abs(z - destination[1]) < 0.02, name);
    assert.equal(y, 0);
  }

  const moved = await readClassroomScene(frame);
  assert.deepEqual(moved.furniture, original.furniture);

  const rejected = [
    { position: original.robot, message: /移到调整后的教室空地/ },
    { position: original.room.teacher, message: /避开老师/ },
    { position: original.furniture[2].desk, message: /课桌或座位重叠/ },
    { position: [4.8, 0, -3.15], message: /超出教室/ },
  ];
  for (const { position: [x, , z], message } of rejected) {
    await dragPodium([x, z]);
    assert.match(await status.textContent(), message);
    assert.deepEqual((await readClassroomScene(frame)).room.podium, moved.room.podium);
  }

  await frame.locator("summary").filter({ hasText: "单个座位" }).click();
  await frame.locator('[name="x"]').fill("0.22");
  await frame.locator('[name="z"]').fill("-2.48");
  await frame.getByRole("button", { name: "应用座位" }).click();
  assert.match(await status.textContent(), /数学课起点、终点和道具/);
  assert.deepEqual((await readClassroomScene(frame)).furniture, original.furniture);

  await page.waitForFunction(([x, , z]) => {
    const saved = JSON.parse(localStorage.getItem("keepwork.bumi-classroom.layout.v1"));
    return saved?.podium?.x === x && saved.podium.z === z;
  }, moved.room.podium);
  await page.getByRole("button", { name: "关闭教室" }).click();
  await page.waitForURL(origin + "/closed");
  const reopened = await openClassroom(shell);
  assert.deepEqual((await readClassroomScene(reopened)).room.podium, moved.room.podium);
  await reopened.evaluate(() => window.setClassroomMode("math"));
  const math = await readClassroomScene(reopened);
  assert.deepEqual(math.room.podium, moved.room.podium);
  assert.deepEqual(math.robot, original.robot);
  assert.deepEqual(errors, []);
});

test("the desktop classroom restores its saved layout after closing and reopening", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  const shell = "/bumi-classroom.html";
  const storageKey = "keepwork.bumi-classroom.layout.v1";
  const readSaved = () => page.evaluate(key => localStorage.getItem(key), storageKey);
  const closeClassroom = async () => {
    await page.getByRole("button", { name: "关闭教室" }).click();
    await page.waitForURL(origin + "/closed");
  };
  let frame = await openClassroom(shell);
  const readScene = async () => {
    const { room, furniture } = await readClassroomScene(frame);
    return { room, furniture };
  };
  const field = name => frame.locator(`[name="${name}"]`);
  const button = name => frame.getByRole("button", { name });
  const openDetails = name => frame.locator("summary").filter({ hasText: name }).click();
  const status = () => frame.locator("#classroom-layout-status").textContent();
  const initial = await readScene();

  await button("布置教室").click();
  for (const [name, value] of Object.entries({ rowCount: "3", columnCount: "5", studentCount: "12" })) {
    await field(name).fill(value);
  }
  await button("应用布局").click();
  assert.match(await status(), /15 套桌椅/);
  await openDetails("尺寸与桌椅布局");
  for (const [name, value] of Object.entries({ roomWidth: "12.4", roomDepth: "10.2", deskColor: "#18729c" })) {
    await field(name).fill(value);
  }
  await button("应用布局").click();

  const resized = await readScene();
  const configured = resized.furniture;
  const dragPodium = (destination, cancel) =>
    dragClassroomFurniture(page, frame, "podium", null, [0.35, 1.095, 0.22], destination, cancel);
  const [x, , z] = resized.room.podium;
  await dragPodium([x, z]);
  assert.equal(JSON.parse(await readSaved()).podium, undefined);

  await dragPodium([-2.9, -4.2]);
  assert.match(await status(), /讲台已移动/);
  const moved = await readScene();
  const [podiumX, podiumY, podiumZ] = moved.room.podium;
  assert.ok(Math.abs(podiumX + 2.9) < 0.02 && Math.abs(podiumZ + 4.2) < 0.02);
  assert.equal(podiumY, 0);
  assert.deepEqual(moved.furniture, configured);

  await dragPodium([configured[0].desk[0], configured[0].desk[2]]);
  assert.match(await status(), /重叠/);
  await dragPodium([-2.7, -3.55], true);
  assert.match(await status(), /取消拖动/);
  assert.deepEqual(await readScene(), moved);

  await field("roomDepth").fill("9");
  await button("应用布局").click();
  assert.match(await status(), /超出教室/);
  assert.deepEqual(await readScene(), moved);
  await field("roomDepth").fill("10.4");
  await button("应用布局").click();
  assert.deepEqual((await readScene()).room.podium, moved.room.podium);

  const deskSurface = [0.33, 0.645, -0.14];
  const moveDesk = (index, dx, dz, cancel = false) => {
    const [x, , z] = configured[index - 1].desk;
    return dragClassroomFurniture(page, frame, "desk", index, deskSurface, [x + dx, z + dz], cancel);
  };
  await moveDesk(4, 0.2, 0.32);
  assert.match(await status(), /第 1 行桌椅已移动/);
  await field("deskDragMode").selectOption("columns");
  await moveDesk(9, 0.23, -0.18);
  assert.match(await status(), /第 4 列桌椅已移动/);

  await openDetails("单个座位");
  await field("seatIndex").selectOption("5");
  await field("kind").selectOption("stool");
  await field("color").fill("#de773f");
  await field("z").fill("1.92");
  const previous = await readSaved();
  await button("应用座位").click();
  assert.match(await status(), /座位已更新/);
  await page.waitForFunction(({ key, previous }) => {
    const saved = localStorage.getItem(key);
    return saved !== null && saved !== previous;
  }, { key: storageKey, previous });
  const saved = await readSaved();
  const expected = await readScene();
  assert.deepEqual(expected.room.floor, [12.4, 0.12, 10.4]);
  assert.deepEqual(JSON.parse(saved).podium, { x: podiumX, z: podiumZ });
  assert.equal(expected.furniture.length, 15);
  assert.equal(expected.furniture.filter(item => item.student).length, 12);
  assert.ok(expected.furniture.every(item => item.deskColor === "#18729c"));
  assert.equal(expected.furniture[5].backrest, false);
  assert.equal(expected.furniture[5].seatColor, "#de773f");
  assert.equal(expected.furniture[5].seat[2], 1.92);

  await moveDesk(9, 0.4, -0.07, true);
  assert.match(await status(), /取消拖动/);
  await field("rowCount").fill("4");
  await button("完成布置").click();
  assert.equal(await readSaved(), saved);
  await closeClassroom();

  frame = await openClassroom(shell);
  assert.deepEqual(await readScene(), expected);
  await button("布置教室").click();
  assert.equal(await field("rowCount").inputValue(), "3");
  assert.equal(await field("columnCount").inputValue(), "5");
  assert.equal(await field("studentCount").inputValue(), "12");
  await openDetails("尺寸与桌椅布局");
  assert.equal(await field("rowSpacing").inputValue(), "");
  assert.equal(await field("deskDragMode").inputValue(), "columns");

  await button("恢复默认").click();
  await page.waitForFunction(({ key, saved }) => localStorage.getItem(key) !== saved, { key: storageKey, saved });
  await closeClassroom();
  frame = await openClassroom(shell);
  assert.deepEqual(await readScene(), initial);
  await button("布置教室").click();
  await openDetails("尺寸与桌椅布局");
  assert.equal(await field("deskDragMode").inputValue(), "rows");

  const legacy = JSON.parse(saved);
  delete legacy.podium;
  await page.evaluate(({ key, layout }) => localStorage.setItem(key, JSON.stringify(layout)), { key: storageKey, layout: legacy });
  await closeClassroom();
  frame = await openClassroom(shell);
  const restoredLegacy = await readClassroomScene(frame);
  assert.deepEqual(restoredLegacy.furniture, expected.furniture);
  assert.deepEqual(restoredLegacy.room.floor, expected.room.floor);
  assert.ok(Math.abs(restoredLegacy.room.podium[2] + 4.05) < 0.001);

  // An obsolete calibration can put the robot outside a resized room.
  // Recover the ordinary start while keeping the user's desk and seat edits.
  legacy.initialPose = { x: 99, z: -99, yaw: 0 };
  await page.evaluate(({ key, layout }) => localStorage.setItem(key, JSON.stringify(layout)), { key: storageKey, layout: legacy });
  await closeClassroom();
  frame = await openClassroom(shell);
  const invalidStart = await readClassroomScene(frame);
  assert.deepEqual(invalidStart.furniture, expected.furniture);
  assert.deepEqual(invalidStart.robot, restoredLegacy.robot);

  await page.evaluate(key => localStorage.setItem(key, '{"columns":[],"rows":[]}'), storageKey);
  await closeClassroom();
  frame = await openClassroom(shell);
  assert.deepEqual(await readScene(), initial);
  assert.deepEqual(errors, []);
});

test("manual calibration uses the Bumi preview selected in settings without opening a local camera", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t);
  await page.goto(origin + "/");
  const image = await page.evaluate(async () => {
    const setup = document.createElement("div");
    setup.hidden = true;
    setup.innerHTML = '<button id="vision-toggle"></button><select id="vision-device"></select><div id="vision-stage"><video id="vision-video"></video><canvas id="vision-overlay"></canvas></div><p id="vision-status"></p>';
    document.body.appendChild(setup);
    const sample = document.createElement("canvas");
    const ctx = sample.getContext("2d");
    ctx.fillStyle = "#ff0000";
    ctx.fillRect(0, 0, sample.width, sample.height);
    const image = sample.toDataURL("image/jpeg").split(",")[1];
    window.__keepworkRobotCamera = {
      current: () => ({ label: "Bumi 内置摄像头" }),
      async open(push) { push(image); return () => {}; },
    };
    window.settingsCamera = (await import("/src/bumi-vision")).createBumiVision({});
    await window.settingsCamera.openExternalCamera("bumi-robot");
    return image;
  });
  await page.waitForFunction(() => window.settingsCamera.externalCameraReady("bumi-robot"), undefined, { timeout: 4000 });
  const frame = await openClassroom("/bumi-classroom.html");
  await page.evaluate(image => {
    window.localRequests = 0;
    navigator.mediaDevices.getUserMedia = async () => { window.localRequests++; throw Error("wrong camera"); };
    window.cameraCommands = [];
    window.robotCamera = ({ enabled, frames, options }) => {
      window.cameraCommands.push({ enabled, id: options.streamId });
      if (enabled) frames.onmessage({ image, mime: "image/jpeg" });
      return "udp-image";
    };
  }, image);
  await frame.locator("#classroom-calibrate").click();
  await frame.locator("#classroom-calibration-camera").click();
  const dialog = page.locator("#bumi-start-camera");
  await dialog.locator("[data-open]").click();
  assert.equal(await page.evaluate(() => window.localRequests), 0, "calibration requested the PC camera");
  await dialog.locator("[data-snap]").waitFor({ state: "visible", timeout: 4000 });
  const red = canvas => canvas.evaluate(el => el.getContext("2d").getImageData(12, 12, 1, 1).data[0]);
  assert.ok(await red(dialog.locator("canvas:visible")) > 240);
  await dialog.locator("[data-snap]").click();
  assert.ok(await red(dialog.locator("canvas:visible")) > 240);
  const commands = await page.evaluate(() => window.cameraCommands);
  assert.deepEqual(commands.map(c => c.enabled), [true, false]);
  assert.ok(commands[0].id && commands[0].id === commands[1].id);
  assert.deepEqual(errors, []);
});

test("manual calibration handles Bumi disconnect, retry, source change and late frames", browserOptions, async t => {
  const { page, errors, openClassroom } = await prepareClassroom(t, { fakeCamera: true });
  const frame = await openClassroom("/bumi-classroom.html");
  await page.evaluate(() => {
    window.channels = [];
    window.closedStreams = [];
    window.robotCamera = ({ enabled, frames, options }) => {
      if (enabled) window.channels.push({ frames, id: options.streamId });
      else window.closedStreams.push(options.streamId);
      return "udp-image";
    };
  });
  await frame.locator("#classroom-calibrate").click();
  await frame.locator("#classroom-calibration-camera").click();
  const dialog = page.locator("#bumi-start-camera");
  const select = dialog.locator("select");
  await select.selectOption("bumi-robot");
  assert.equal(await page.evaluate(() => window.channels.length), 0);
  await dialog.locator("[data-open]").click();
  assert.equal(await dialog.locator("[data-snap]").isVisible(), false);
  await page.evaluate(() => window.channels[0].frames.onmessage({ ended: "机器人已断开" }));
  assert.match(await dialog.getByRole("status").textContent(), /机器人已断开/);
  assert.equal(await select.inputValue(), "bumi-robot");
  await dialog.locator("[data-open]").click();
  await page.evaluate(() => {
    const sample = document.createElement("canvas");
    window.channels[1].frames.onmessage({ image: sample.toDataURL().split(",")[1], mime: "image/png" });
  });
  await dialog.locator("[data-snap]").waitFor({ state: "visible", timeout: 4000 });
  await select.selectOption({ value: "" });
  await dialog.locator("video:visible").waitFor({ timeout: 5000 });
  await dialog.locator("[data-snap]").waitFor({ state: "visible", timeout: 5000 });
  await page.evaluate(() => window.channels[1].frames.onmessage({ ended: "旧机器人已断开" }));
  assert.equal(await dialog.locator("video").isVisible(), true);
  assert.equal(await dialog.locator("canvas").isVisible(), false);
  await select.selectOption("bumi-robot");
  await dialog.locator("[data-cancel]").click();
  const [started, closed] = await page.evaluate(() => [window.channels.map(c => c.id), window.closedStreams]);
  assert.equal(started.length, 3);
  assert.deepEqual(closed, started);
  assert.deepEqual(errors, []);
});
