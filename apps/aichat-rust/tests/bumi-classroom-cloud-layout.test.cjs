const test = require("node:test");
const assert = require("node:assert/strict");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const { randomUUID } = require("node:crypto");

const origin = "http://127.0.0.1:1430";
const app = path.join(__dirname, "..");
const aichat = process.env.KEEPWORK_AICHAT_SOURCE ||
  path.resolve(__dirname, "../../../../apps/official/apps/tools/AIChat");
const storageKey = "keepwork.bumi-classroom.layout.v1";
const indexPath = "bumi/classroom-layouts/index.json";
const browserOptions = { skip: process.env.KEEPWORK_CLASSROOM_BROWSER_TESTS !== "1", timeout: 120_000 };

async function prepare(t, { legacyHost = false, failCourseStyleOnce = false } = {}) {
  const { chromium } = require("playwright-core");
  const ts = require("typescript");
  const browser = await chromium.launch({
    channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || "chrome",
    args: ["--enable-webgl", "--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1100, height: 760 } });
  const errors = [];
  const remoteRequests = [];
  let missingCourseStyle = failCourseStyleOnce;
  page.on("pageerror", error => errors.push(error.stack || error.message));
  page.on("console", message => { if (message.type() === "error") console.error("Cloud classroom console:", message.text()); });
  page.on("requestfailed", request => console.error("Cloud classroom request failed:", request.url(), request.failure()));
  const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html", ".mp3": "audio/mpeg" };
  await page.route(origin + "/**", async route => {
    const name = new URL(route.request().url()).pathname.slice(1);
    if (name === "bumi-course.css" && missingCourseStyle) {
      missingCourseStyle = false;
      return route.fulfill({ status: 404, body: "Missing course stylesheet" });
    }
    if (name === "tauri-core.js" && legacyHost) return route.fulfill({ contentType: "text/javascript", body: `
      export class Channel {}
      window.aichatDesktop = { version: 1, capabilities: {} };
      window.legacyHostCalls = [];
      export async function invoke(command) {
        legacyHostCalls.push(command);
        if (command === "bumi_simulator_layout") throw new Error('command bumi_simulator_layout not found');
        if (command === "bumi_simulator_twin") return { connected: false, deviceName: null, battery: null, status: null };
        if (command === "bumi_simulator_close") return;
        throw new Error("Unexpected native call: " + command);
      }
    ` });
    if (name === "tauri-core.js") return route.fulfill({ contentType: "text/javascript", body: `
      import { installClassroomLayoutBridge } from "/aichat/js/integrations/classroom_layout_bridge.js";
      import { createClassroomLayoutService, createClassroomLayoutTransport } from "/aichat/js/teaching/classroom_layout_cloud.js";
      import { CLASSROOM_LAYOUT_INDEX } from "/aichat/js/teaching/classroom_layout_model.js";
      export class Channel {}
      const files = new Map(JSON.parse(sessionStorage.getItem("cloud-fixture-files") || "[]"));
      const setFile = files.set.bind(files);
      files.set = (file, text) => {
        setFile(file, text);
        sessionStorage.setItem("cloud-fixture-files", JSON.stringify([...files]));
        return files;
      };
      window.cloudFixture = { files, calls: [], offline: false, user: "browser-account" };
      const sdk = {
        token: "isolated-browser-fixture",
        baseURL: "https://cloud.fixture.invalid",
        get user() { return { username: cloudFixture.user }; },
        async getSiteTree(owner, recursive, directory) {
          if (cloudFixture.offline) throw new Error("fixture offline");
          if (owner !== cloudFixture.user + "/edunotes" || directory !== "store/AIChatWorkspace/bumi/classroom-layouts") {
            throw new Error("unexpected cloud directory: " + owner + "/" + directory);
          }
          return [];
        },
        personalPageStore: { withWorkspace(workspace, folder) {
          if (workspace !== "AIChatWorkspace" || folder !== null) throw new Error("unexpected workspace");
          return {
            workspace, mountedFolder: folder, remoteStorePath: "edunotes/store", supportsDirectCacheWrite: true,
            getUsername: () => cloudFixture.user, isUseLocal: () => false,
            async readFileBlob(file) {
              cloudFixture.calls.push({ operation: "read", file, user: cloudFixture.user });
              if (cloudFixture.offline) throw new Error("fixture offline");
              if (cloudFixture.holdRead === file) {
                cloudFixture.holdRead = null;
                await new Promise(resolve => { cloudFixture.releaseRead = resolve; });
              }
              const text = cloudFixture.files.get(file);
              return text === undefined ? null : new Blob([text], { type: "application/json" });
            },
            async createBinaryFile(file, blob) {
              const text = await blob.text();
              cloudFixture.calls.push({ operation: "write", file, text, user: cloudFixture.user });
              if (cloudFixture.offline) throw new Error("fixture offline");
              if (cloudFixture.failIndexWrite && file === CLASSROOM_LAYOUT_INDEX) {
                cloudFixture.failIndexWrite = false;
                throw new Error("fixture index acknowledgement failed");
              }
              cloudFixture.files.set(file, text);
            },
          };
        } },
      };
      const requests = new Map();
      window.aichatDesktop = {
        version: 1,
        capabilities: { classroomLayoutVersion: 1 },
        async classroomLayoutResult(result) {
          cloudFixture.results ??= [];
          cloudFixture.results.push(result);
          const request = requests.get(result.requestId);
          if (!request) return false;
          requests.delete(result.requestId);
          if (result.ok) request.resolve(result.result);
          else request.reject(new Error(result.error));
          return true;
        },
      };
      installClassroomLayoutBridge({ sdk, loadService: async () => ({ createClassroomLayoutService, createClassroomLayoutTransport }) });
      export async function invoke(command, args) {
        if (command === "bumi_simulator_twin") return { connected: false, deviceName: null, battery: null, status: null };
        if (command === "bumi_simulator_close") return;
        if (command === "bumi_simulator_layout") {
          const request = args.request;
          if (request.operation === "load" && cloudFixture.holdNextLoad) {
            cloudFixture.holdNextLoad = false;
            cloudFixture.holdRead = "bumi/classroom-layouts/index.json";
          }
          const requestId = crypto.randomUUID();
          const result = new Promise((resolve, reject) => requests.set(requestId, { resolve, reject }));
          window.dispatchEvent(new CustomEvent("aichat:classroom-layout-request", { detail: { ...request, requestId } }));
          return result;
        }
        throw new Error("Unexpected native call: " + command);
      }
    ` });
    if (name.startsWith("aichat/")) {
      try { return route.fulfill({ contentType: types[path.extname(name)], body: await readFile(path.join(aichat, name.slice(7))) }); }
      catch { return route.fulfill({ status: 404, body: "Missing AIChat fixture" }); }
    }
    if (["src/bumi-simulator.ts", "src/bumi-classroom-blocks", "src/bumi-workspace", "src/bumi-start-camera", "src/bumi-robot-camera", "src/bumi-vision", "src/bumi-embodied"].includes(name)) {
      const source = (await readFile(path.join(app, name.endsWith(".ts") ? name : name + ".ts"), "utf8"))
        .replace('"@tauri-apps/api/core"', '"/tauri-core.js"');
      const { outputText } = ts.transpileModule(source, {
        compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
      });
      return route.fulfill({ contentType: "text/javascript", body: outputText });
    }
    if (["bumi-classroom.html", "src/typography.css", "src/bumi-classroom.css", "src/bumi-start-camera.css"].includes(name)) {
      return route.fulfill({ contentType: types[path.extname(name)], body: await readFile(path.join(app, name)) });
    }
    if (!name.startsWith("bumi-")) return route.abort();
    try { return route.fulfill({ contentType: types[path.extname(name)], body: await readFile(path.join(app, "public", name)) }); }
    catch { return route.fulfill({ status: 404, body: "Missing classroom fixture" }); }
  });
  await page.route("https://**/*", route => {
    remoteRequests.push(route.request().url());
    return route.abort();
  });
  await page.addInitScript(() => {
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key === "keepwork.bumi-classroom.layout.v1" && window.failLocalSave) throw new Error("fixture local save failure");
      return original.call(this, key, value);
    };
    Object.defineProperty(window, "THREE", { configurable: true, set(three) {
      Object.defineProperty(window, "THREE", { value: three, writable: true });
      Object.defineProperty(three, "WebGLRenderer", { configurable: true, set(ctor) {
        Object.defineProperty(three, "WebGLRenderer", { value: new Proxy(ctor, { construct(target, args) {
          const renderer = Reflect.construct(target, args);
          const render = renderer.render.bind(renderer);
          const pixelRatio = renderer.setPixelRatio.bind(renderer);
          renderer.setPixelRatio = ratio => pixelRatio(Math.min(ratio, 0.5));
          renderer.render = (scene, camera) => {
            renderer.shadowMap.enabled = false;
            render(scene, camera);
            window.classroom = { scene, camera };
          };
          return renderer;
        } }) });
      } });
    } });
  });
  const openCloudPanel = async () => {
    if (!await page.locator("#cloud-layouts").evaluate(panel => panel.open)) {
      await page.getByText("云布局", { exact: true }).click();
    }
  };
  await page.goto(origin + "/bumi-classroom.html");
  if (failCourseStyleOnce) {
    const retry = page.getByRole("button", { name: "重试加载" });
    await retry.waitFor();
    await openCloudPanel();
    assert.equal(await page.locator("#simulator-status").textContent(), "无法加载本地课堂资源，请重试加载。");
    assert.equal(await page.locator("#cloud-layout-status").textContent(), "教室未加载，暂时无法使用云布局。");
    assert.equal(await page.locator("#cloud-layout-refresh").isDisabled(), true);
    assert.deepEqual(await page.evaluate(() => cloudFixture.calls), []);
    await retry.click();
  }
  // A new iframe's src is populated before navigation commits on retry.
  const frame = await (await page.waitForSelector("#simulator-stage iframe")).contentFrame();
  assert.ok(frame);
  await frame.waitForURL("**/bumi-simulator.html");
  await frame.waitForFunction(() => Boolean(window.classroom));
  assert.deepEqual(remoteRequests, []);
  if (legacyHost) {
    await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("当前桌面版本未提供云布局"));
    await openCloudPanel();
    for (const id of ["cloud-layout-select", "cloud-layout-name", "cloud-layout-save", "cloud-layout-refresh"]) {
      assert.equal(await page.locator(`#${id}`).isDisabled(), true, id);
    }
    await frame.getByRole("button", { name: "布置教室" }).click();
    for (const [name, value] of Object.entries({ rowCount: 3, columnCount: 5, studentCount: 10 })) {
      await frame.locator(`[name="${name}"]`).fill(String(value));
    }
    await frame.getByRole("button", { name: "应用布局" }).click();
    await frame.getByRole("button", { name: "完成布置" }).click();
    await page.waitForFunction(key => JSON.parse(localStorage.getItem(key))?.rows?.length === 3, storageKey);
    const saved = await page.evaluate(key => localStorage.getItem(key), storageKey);
    await page.reload();
    const active = page.frames().find(item => item.url().endsWith("/bumi-simulator.html"));
    assert.ok(active);
    await active.waitForFunction(() => Boolean(window.classroom));
    await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("当前桌面版本未提供云布局"));
    await openCloudPanel();
    assert.equal(await page.locator("#cloud-layout-save").isDisabled(), true);
    assert.equal(await page.evaluate(key => localStorage.getItem(key), storageKey), saved);
    assert.equal(await active.evaluate(async () => {
      await new Promise(requestAnimationFrame);
      return window.classroom.scene.children.filter(node => /^desk-\d+$/.test(node.name)).length;
    }), 15);
    assert.deepEqual(await page.evaluate(() => legacyHostCalls.filter(command => command === "bumi_simulator_layout")), ["bumi_simulator_layout"]);
    assert.deepEqual(errors, []);
    return { page, frame: active, errors };
  }
  try {
    await page.waitForFunction(() => !document.querySelector("#cloud-layout-save").disabled);
  } catch (error) {
    console.error("Cloud classroom initialization", { errors,
      state: await page.evaluate(() => ({
        status: document.querySelector("#cloud-layout-status")?.textContent,
        controls: ["cloud-layout-select", "cloud-layout-name", "cloud-layout-save", "cloud-layout-refresh"].map(id => ({
          id, disabled: document.getElementById(id)?.disabled,
        })),
        fixture: typeof cloudFixture === "undefined" ? null : { calls: cloudFixture.calls, results: cloudFixture.results },
      })),
    });
    throw error;
  }
  await openCloudPanel();
  const currentFrame = () => {
    const active = page.frames().find(item => item.url().endsWith("/bumi-simulator.html"));
    assert.ok(active);
    return active;
  };
  const readLocal = () => page.evaluate(key => localStorage.getItem(key), storageKey);
  const readScene = () => currentFrame().evaluate(async () => {
    await new Promise(requestAnimationFrame);
    return {
      room: window.classroom.scene.getObjectByName("classroom-floor").scale.toArray(),
      seats: window.classroom.scene.children.filter(node => /^desk-\d+$/.test(node.name)).length,
    };
  });
  async function applyGrid(rows, columns, students) {
    const frame = currentFrame();
    await frame.getByRole("button", { name: "布置教室" }).click();
    assert.equal(await page.locator("#cloud-layout-save").isDisabled(), true);
    for (const [name, value] of Object.entries({ rowCount: rows, columnCount: columns, studentCount: students })) {
      await frame.locator(`[name="${name}"]`).fill(String(value));
    }
    await frame.getByRole("button", { name: "应用布局" }).click();
    await frame.getByRole("button", { name: "完成布置" }).click();
    try {
      await page.waitForFunction(() => !document.querySelector("#cloud-layout-save").disabled);
    } catch (error) {
      console.error("Cloud classroom edit completion", { errors,
        state: await page.evaluate(() => ({
          status: document.querySelector("#cloud-layout-status")?.textContent,
          calls: cloudFixture.calls, results: cloudFixture.results,
          controls: ["cloud-layout-select", "cloud-layout-name", "cloud-layout-save", "cloud-layout-refresh"].map(id => ({
            id, disabled: document.getElementById(id)?.disabled,
          })),
        })),
        frame: await frame.evaluate(() => ({ body: document.body.innerText.slice(-1200), classroom: Boolean(window.classroom) })),
      });
      throw error;
    }
  }
  async function save(name) {
    await page.locator("#cloud-layout-name").fill(name);
    await page.locator("#cloud-layout-save").click();
    await page.waitForFunction(name => document.querySelector("#cloud-layout-status").textContent.includes(`已保存“${name}”`), name);
  }
  async function select(name) {
    const id = await page.locator("#cloud-layout-select option").filter({ hasText: name }).getAttribute("value");
    assert.ok(id);
    await page.locator("#cloud-layout-select").selectOption(id);
    return id;
  }
  async function waitForStatus(text) {
    try {
      await page.waitForFunction(text => document.querySelector("#cloud-layout-status").textContent.includes(text), text);
    } catch (error) {
      console.error("Cloud classroom operation", { expected: text, errors,
        state: await page.evaluate(() => ({
          status: document.querySelector("#cloud-layout-status")?.textContent,
          calls: cloudFixture.calls, results: cloudFixture.results,
          local: localStorage.getItem("keepwork.bumi-classroom.layout.v1"),
        })),
      });
      throw error;
    }
  }
  async function waitForOptions(count) {
    try {
      await page.waitForFunction(count => window.cloudFixture && document.querySelector("#cloud-layout-select")?.options.length === count, count);
    } catch (error) {
      console.error("Cloud classroom reload", { errors,
        state: await page.evaluate(() => ({
          status: document.querySelector("#cloud-layout-status")?.textContent,
          options: Array.from(document.querySelector("#cloud-layout-select")?.options || []).map(option => option.textContent),
          calls: cloudFixture.calls, results: cloudFixture.results,
        })),
      });
      throw error;
    }
    await openCloudPanel();
  }
  return { page, frame, errors, readLocal, readScene, applyGrid, save, select, waitForStatus, waitForOptions };
}

test("missing bundled classroom assets pause cloud layouts until a successful retry without CDN access", browserOptions, async t => {
  const { page, errors } = await prepare(t, { failCourseStyleOnce: true });
  assert.equal(await page.locator("#retry-simulator").isHidden(), true);
  assert.equal(await page.locator("#cloud-layout-refresh").isEnabled(), true);
  assert.equal(await page.evaluate(() => cloudFixture.calls.filter(call => call.file === "bumi/classroom-layouts/index.json").length), 1);
  assert.deepEqual(errors, []);
});

test("a legacy desktop host keeps local editing and reload recovery without cloud controls", browserOptions, async t => {
  await prepare(t, { legacyHost: true });
});

test("real WebGL classroom and AIChat cloud service save, switch, reload and contain failures", browserOptions, async t => {
  const { page, frame, errors, readLocal, readScene, applyGrid, save, select, waitForStatus, waitForOptions } = await prepare(t);
  const status = page.locator("#cloud-layout-status");
  await applyGrid(2, 4, 6);
  await save("一班讲授");
  const firstId = await page.locator("#cloud-layout-select").inputValue();
  const first = JSON.parse(await readLocal());
  assert.equal(first.studentCount, 6);
  assert.equal(await page.evaluate(() => cloudFixture.files.has("bumi/classroom-layouts/index.json")), true);
  const firstPath = `bumi/classroom-layouts/layouts/${firstId}.json`;
  const firstDocument = await page.evaluate(path => cloudFixture.files.get(path), firstPath);
  assert.equal(JSON.parse(firstDocument).layout, JSON.stringify(first));

  await applyGrid(3, 5, 10);
  await save("二班分组");
  const second = JSON.parse(await readLocal());
  assert.equal(second.rows.length, 3);
  assert.equal(second.columns.length, 5);
  assert.equal((await readScene()).seats, 15);
  assert.equal(await page.evaluate(() => cloudFixture.files.size), 3);

  await select("一班讲授");
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("本机也已自动保存"));
  assert.equal(await readLocal(), JSON.stringify(first));
  assert.equal((await readScene()).seats, 8);
  await page.reload();
  await waitForOptions(3);
  assert.equal(await readLocal(), JSON.stringify(first));
  assert.equal((await readScene()).seats, 8);

  await applyGrid(3, 5, 12);
  await save("一班讲授");
  assert.equal(await page.locator("#cloud-layout-select").inputValue(), firstId);
  assert.equal(await page.evaluate(() => cloudFixture.files.size), 3);
  assert.equal(await page.evaluate(() => JSON.parse(cloudFixture.files.get("bumi/classroom-layouts/index.json")).revision), 3);
  assert.equal(await page.evaluate(() => JSON.parse(cloudFixture.files.get("bumi/classroom-layouts/index.json")).layouts.length), 2);
  const overwritten = JSON.parse(await readLocal());
  await page.evaluate(() => { window.failLocalSave = true; });
  await select("二班分组");
  await waitForStatus("本机自动保存未确认");
  assert.equal(await readLocal(), JSON.stringify(overwritten));
  assert.equal((await readScene()).seats, 15);
  await page.evaluate(() => { window.failLocalSave = false; });
  await page.reload();
  await waitForOptions(3);
  assert.equal((await readScene()).seats, 15);

  await select("一班讲授");
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("本机也已自动保存"));
  const beforeInvalid = await readLocal();
  await page.evaluate(({ id, overwritten }) => {
    const file = `bumi/classroom-layouts/layouts/${id}.json`;
    const document = JSON.parse(cloudFixture.files.get(file));
    document.layout = JSON.stringify({ ...JSON.parse(overwritten), roomDepth: 6 });
    cloudFixture.files.set(file, JSON.stringify(document));
  }, { id: firstId, overwritten: JSON.stringify(overwritten) });
  await select("一班讲授");
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("当前教室保持不变"));
  assert.equal(await readLocal(), beforeInvalid);
  assert.equal((await readScene()).seats, 15);
  assert.equal(await page.locator("#cloud-layout-select").inputValue(), firstId);

  await page.evaluate(() => { cloudFixture.offline = true; });
  const beforeOffline = await readLocal();
  await page.locator("#cloud-layout-name").fill("离线布局");
  await page.locator("#cloud-layout-save").click();
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("fixture offline"));
  assert.equal(await readLocal(), beforeOffline);
  assert.equal(await page.evaluate(() => cloudFixture.files.size), 3);
  assert.equal(await page.evaluate(() => JSON.parse(cloudFixture.files.get("bumi/classroom-layouts/index.json")).layouts.length), 2);
  await page.evaluate(() => { cloudFixture.offline = false; });

  await page.evaluate(() => { cloudFixture.failIndexWrite = true; });
  await page.locator("#cloud-layout-name").fill("索引失败布局");
  await page.locator("#cloud-layout-save").click();
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("索引尚未确认"));
  assert.equal(await readLocal(), beforeOffline);
  assert.equal(await page.evaluate(() => JSON.parse(cloudFixture.files.get("bumi/classroom-layouts/index.json")).layouts.length), 2);

  await page.evaluate(() => { cloudFixture.holdNextLoad = true; });
  await select("二班分组");
  await page.waitForFunction(() => typeof cloudFixture.releaseRead === "function");
  await page.evaluate(() => { cloudFixture.user = "other-account"; cloudFixture.releaseRead(); });
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("登录账号"));
  assert.equal(await readLocal(), beforeOffline);
  assert.equal((await readScene()).seats, 15);
  await page.evaluate(() => { cloudFixture.user = "browser-account"; });
  await page.locator("#cloud-layout-refresh").click();
  await page.waitForFunction(() => document.querySelector("#cloud-layout-status").textContent.includes("已读取 2 套布局"));

  await page.locator("#cloud-layout-refresh").click();
  await page.setViewportSize({ width: 390, height: 760 });
  await page.locator("#cloud-layout-name").fill("窄屏布局名称");
  const bounds = await page.locator("#cloud-layout-name").boundingBox();
  assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 390);
  await page.screenshot({ path: process.env.KEEPWORK_CLASSROOM_SCREENSHOT || undefined });
  assert.deepEqual(errors, []);
});
