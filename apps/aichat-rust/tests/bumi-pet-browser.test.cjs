const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const { renderer, rustInitScript } = require("./helpers/desktop-renderer.cjs");

test("the native pet appearance event updates the current chat without launch intents", () => {
  const chat = renderer("rust", "darwin", false, false, {
    entryUrl: "http://localhost:57175/", launchCapability: "",
  });
  const buddy = chat.document.createElement("div");
  buddy.id = "petBuddy";
  buddy.title = "小绿";
  chat.document.body.appendChild(buddy);
  const root = chat.document.documentElement;
  root.style.setProperty("--pet-size-scale", "2");
  const select = payload => chat.fire(chat.window, "__aichat_desktop_event__", {
    detail: { event: "pet-appearance", payload },
  });
  select("follow");
  assert.equal(root.style.getPropertyValue("--pet-size-scale"), "2");
  select("bumi");
  assert.equal(buddy.title, "Bumi 机器人");
  select("follow");
  assert.equal(buddy.title, "小绿");
  assert.equal(root.style.getPropertyValue("--pet-size-scale"), "2");
  assert.ok(chat.document.getElementById("keepwork-client-pet-visibility"));
});

// Build the desktop frontend before running the opt-in browser suite. Serve
// those exact files to exercise Vite's asset URLs and the packaged pet CSP.
test("Bumi artwork in the desktop pet and hidden Client pet components", {
  skip: process.env.KEEPWORK_CEF_BROWSER_TESTS !== "1",
  timeout: 60000,
}, async t => {
  const { chromium } = require("playwright-core");
  const browser = await chromium.launch({ channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || "chrome" });
  t.after(() => browser.close());
  const dist = path.resolve(__dirname, "../dist");

  await t.test("one caption above the pet follows speech horizontally and resets for a new send", async t => {
    const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
    t.after(() => page.close());
    await page.route("https://pet.test/**", async route => {
      const file = path.join(dist, new URL(route.request().url()).pathname);
      const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript" };
      return route.fulfill({ contentType: types[path.extname(file)], body: await fs.readFile(file) });
    });
    await page.addInitScript(() => {
      let publish;
      let turn = 0;
      let state = {
        version: 1, context: "session:scroll", ready: true, expanded: true, draft: "Question",
        petLeft: 880, petTop: 400, petPixels: 112, petReplyPresentationVersion: 1, petStreamingSpeechVersion: 1,
      };
      window.publishPet = patch => { state = { ...state, ...patch }; publish(state); };
      window.utterances = [];
      Object.defineProperty(window, "speechSynthesis", { value: {
        getVoices: () => [], speak: utterance => window.utterances.push(utterance), cancel() {},
      } });
      window.desktopPet = {
        subscribe(callback) { publish = callback; },
        async action(name) {
          if (name === "state") return state;
          if (name === "send") {
            state = { ...state, expanded: false, draft: "", busy: true, reply: null, petSpeech: null,
              sentRequestId: "turn-" + ++turn };
            return state;
          }
        },
      };
    });
    await page.goto("https://pet.test/pet.html");
    const send = page.locator("#send");
    const reply = page.locator("#reply");
    const bubble = page.locator("#bubble");
    await send.click();
    const lines = Array.from({ length: 24 }, (_, index) => "第 " + (index + 1) + " 行课堂内容。");
    const markdown = lines.map(line => "**" + line + "**").join("\n\n");
    const spoken = lines.join("\n\n");
    const progress = index => ({ offset: spoken.indexOf(lines[index]), text: lines[index] });
    const publish = patch => page.evaluate(value => window.publishPet(value), patch);
    const scrollLeft = () => reply.evaluate(node => node.scrollLeft);
    const visibleText = line => reply.evaluate((node, line) => {
      const start = node.textContent.indexOf(line);
      const range = document.createRange();
      range.setStart(node.firstChild, start);
      range.setEnd(node.firstChild, start + line.length);
      const target = range.getBoundingClientRect();
      const box = node.getBoundingClientRect();
      return target.left >= box.left && target.right <= box.right;
    }, line);
    await publish({ busy: true, reply: { thinking: true, text: "正在工具调用，请稍后" } });
    assert.equal((await bubble.innerText()).trim(), "正在工具调用，请稍后");
    assert.equal(await bubble.locator(":scope > :visible").count(), 1);
    await publish({ busy: false, reply: { text: markdown, requestId: "turn-1" },
      petSpeech: { requestId: "turn-1", state: "speaking", text: spoken, progress: progress(0) } });
    await reply.waitFor({ state: "visible" });
    assert.equal(await bubble.locator(":scope > :visible").count(), 1);
    assert.equal(await scrollLeft(), 0, "generated text must not move the caption ahead of speech");
    assert.ok(await reply.evaluate(node => node.scrollWidth > node.clientWidth &&
      node.scrollHeight <= node.clientHeight && node.clientHeight <= Math.ceil(parseFloat(getComputedStyle(node).lineHeight))));
    const box = await bubble.boundingBox();
    const pet = await page.locator("#pet").boundingBox();
    assert.ok(box.y + box.height <= pet.y && box.x + box.width >= pet.x, "caption sits above the pet");
    assert.ok(await visibleText(lines[0]));
    await publish({ petSpeech: { requestId: "turn-1", state: "speaking", progress: progress(15) } });
    assert.ok(await scrollLeft() > 0);
    assert.ok(await visibleText(lines[15]));
    await publish({ petSpeech: { requestId: "turn-1", state: "paused", progress: progress(20) } });
    assert.equal((await bubble.innerText()).trim(), "暂停中");
    await publish({ petSpeech: { requestId: "turn-1", state: "speaking", progress: progress(15) } });
    assert.ok(await visibleText(lines[15]));
    await publish({ petSpeech: { requestId: "turn-1", state: "ended" } });
    assert.equal(await bubble.isVisible(), false);
    await publish({ expanded: true, draft: "Next question" });
    await send.click();
    await publish({ busy: false, reply: { text: markdown, requestId: "turn-2" },
      petSpeech: { requestId: "turn-1", state: "speaking", progress: progress(20) } });
    await reply.waitFor({ state: "visible" });
    assert.equal(await scrollLeft(), 0, "a new send ignores progress from the old request");
    await publish({ context: "session:new", reply: null, petSpeech: null });
    assert.equal(await bubble.isVisible(), false);

    await publish({ expanded: true, draft: "Local voice", petStreamingSpeechVersion: undefined });
    await send.click();
    await publish({ busy: false, reply: { text: markdown, speechText: spoken, requestId: "turn-3" } });
    await reply.waitFor({ state: "visible" });
    assert.equal(await scrollLeft(), 0);
    await page.evaluate(offset => {
      let utterance = window.utterances.at(-1);
      while (offset >= utterance.text.length) {
        offset -= utterance.text.length;
        utterance.onend();
        utterance = window.utterances.at(-1);
      }
      utterance.onboundary({ charIndex: offset });
    }, progress(15).offset);
    assert.ok(await scrollLeft() > 0, "local speech boundaries follow the rendered reply");
    assert.ok(await visibleText(lines[15]));
  });

  await t.test("the desktop pet starts with Bumi video hidden and opens, resizes and releases it on request", async t => {
    const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
    t.after(() => page.close());
    const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript" };
    await page.route("https://pet.test/**", async route => {
      const file = path.join(dist, new URL(route.request().url()).pathname);
      return route.fulfill({ contentType: types[path.extname(file)], body: await fs.readFile(file) });
    });
    await page.addInitScript(() => {
      window.isTauri = true;
      window.cameraCalls = [];
      window.petHitRegions = [];
      window.petRoutes = [];
      window.chatSends = 0;
      let nextChannel = 0;
      window.__TAURI_INTERNALS__ = {
        transformCallback: () => ++nextChannel,
        async invoke(command, args) {
          if (command !== "bumi_robot_camera") throw new Error(command);
          window.cameraCalls.push({ enabled: args.enabled, id: args.options.streamId });
          if (!args.enabled) return "stopped";
          window.cameraFrames = args.frames;
          return "udp-image";
        },
      };
      let state = { version: 1, context: "persona:test", ready: true, expanded: true, petLeft: 880, petTop: 400, petPixels: 112 };
      window.desktopPet = {
        subscribe(publish) { window.movePet = left => { state = { ...state, petLeft: left }; publish(state); }; },
        async action(name, args) {
          if (name === "hit-regions") window.petHitRegions = args.regions;
          if (name === "input") state = { ...state, draft: args.text };
          if (name === "bumi-route") {
            window.petRoutes.push(args);
            if (args.forwardStep) {
              if (window.rejectStep) throw new Error("请确认 Bumi 已进入行走步态。");
              return { ok: true, stepMessage: "已发送向前点动和停止指令，请查看视频或现场确认实际动作。" };
            }
          }
          if (name === "send") window.chatSends++;
          return name === "state" || name === "input" ? state : {};
        },
      };
    });
    await page.goto("https://pet.test/pet.html");
    const preview = page.locator("#bumi-camera-preview");
    const picture = page.locator("#bumi-camera-image");
    const toggle = page.getByRole("button", { name: "Bumi 视频" });
    await toggle.waitFor({ state: "visible" });
    assert.equal(await toggle.getAttribute("aria-pressed"), "false");
    assert.equal(await preview.isVisible(), false);
    await page.evaluate(() => window.dispatchEvent(new Event("aichat:pet-shown")));
    assert.deepEqual(await page.evaluate(() => window.cameraCalls), []);
    const draft = page.locator("#draft");
    const send = page.locator("#send");
    await draft.fill("保留这段草稿");
    const shown = await page.evaluate(() => !window.dispatchEvent(new CustomEvent("aichat:bumi-step-result", {
      cancelable: true, detail: "请确认 Bumi 已进入行走步态。",
    })));
    assert.equal(shown, true);
    assert.equal(await page.locator("#bumi-step-status").innerText(), "请确认 Bumi 已进入行走步态。");
    assert.equal(await draft.inputValue(), "保留这段草稿");
    assert.deepEqual(await page.evaluate(() => window.petRoutes), []);
    assert.equal(await page.evaluate(() => window.chatSends), 0);
    await page.evaluate(() => window.dispatchEvent(new Event("aichat:pet-hidden")));
    assert.equal(await page.locator("#bumi-step-status").isVisible(), false);
    await page.evaluate(() => window.dispatchEvent(new Event("aichat:pet-shown")));
    async function sendRobotCommand(text, payload) {
      const count = await page.evaluate(() => window.petRoutes.length);
      await draft.fill(text);
      await send.click();
      await page.waitForFunction(count =>
        window.petRoutes.length === count + 1 && document.getElementById("draft").value === "", count);
      assert.deepEqual(await page.evaluate(() => window.petRoutes.at(-1)), { context: "persona:test", ...payload });
      assert.equal(await page.evaluate(() => window.chatSends), 0);
    }
    await sendRobotCommand("小布米，走到红色灭火器处", { target: "红色灭火器" });
    await sendRobotCommand("小布米，向前走一步。", { forwardStep: true });
    await sendRobotCommand("小布米，向前走三步。", { forwardSteps: 3 });
    await sendRobotCommand("小布米，停下来", { stop: true });
    assert.equal(await toggle.getAttribute("aria-pressed"), "false");
    assert.equal(await preview.isVisible(), false);
    assert.deepEqual(await page.evaluate(() => window.cameraCalls), []);
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-pressed"), "true");
    await preview.waitFor({ state: "visible" });
    assert.equal(await picture.isVisible(), false);
    const frame = await page.evaluate(() => {
      const canvas = document.createElement("canvas");
      canvas.width = 64;
      canvas.height = 36;
      const paint = canvas.getContext("2d");
      paint.fillStyle = "#4a90d9";
      paint.fillRect(0, 0, 64, 36);
      return canvas.toDataURL("image/png").split(",")[1];
    });
    await page.evaluate(frame => window.cameraFrames.onmessage({ image: frame, mime: "image/png" }), frame);
    await picture.waitFor({ state: "visible" });
    assert.equal(await picture.evaluate(async img => { await img.decode(); return img.naturalWidth; }), 64);
    const box = await preview.boundingBox();
    assert.ok(box.x >= 0 && box.x + box.width < 880, "preview fits on the left of the pet at the right edge");
    assert.equal(await preview.evaluate(el => getComputedStyle(el).pointerEvents), "none");
    const handle = page.locator("#bumi-camera-resize");
    async function resize(dx) {
      const bounds = await handle.boundingBox();
      const x = bounds.x + bounds.width / 2, y = bounds.y + bounds.height / 2;
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.mouse.move(x + dx, y, { steps: 4 });
      await page.mouse.up();
      await page.waitForFunction(x => window.petHitRegions.some(region =>
        region.id === "bumi-camera-resize" && Math.abs(region.left - x) < 2
      ), (await handle.boundingBox()).x);
      return preview.boundingBox();
    }
    const grown = await resize(-100);
    assert.equal(grown.width, box.width + 100);
    assert.equal(grown.height, grown.width * 9 / 16);
    const smaller = await resize(250);
    assert.equal(smaller.width, 144);
    await page.evaluate(() => window.movePet(10));
    const mirrored = await resize(700);
    assert.equal(mirrored.width, 480);
    assert.ok(mirrored.x >= 122 && mirrored.x + mirrored.width <= 1000);
    assert.equal(await picture.evaluate(img => img.naturalWidth), 64);
    assert.equal(await page.evaluate(() => window.cameraCalls.length), 1);
    await sendRobotCommand("小布米，走到灭火器的旁边", { target: "灭火器" });
    await sendRobotCommand("小布米向前走三步。", { forwardSteps: 3 });
    const routeStop = page.getByRole("button", { name: "停止导航" });
    const routeStatus = (petRouteId, message, done) => page.evaluate(detail =>
      window.dispatchEvent(new CustomEvent("aichat:bumi-route-status", { detail, cancelable: true })),
    { petRouteId, message, done });
    await routeStatus("route-1", "正在规划灭火器的路线。", false);
    assert.equal(await routeStop.isVisible(), true);
    assert.equal(await page.locator("#bumi-step-status").innerText(), "正在规划灭火器的路线。");
    await routeStatus("old-route", "旧任务已结束。", true);
    assert.equal(await routeStop.isVisible(), true);
    await routeStop.click();
    await page.waitForFunction(() => window.petRoutes.at(-1)?.stop === true);
    await routeStatus("route-1", "已停止导航。", true);
    assert.equal(await routeStop.isVisible(), false);
    assert.equal(await page.locator("#bumi-step-status").innerText(), "已停止导航。");
    await sendRobotCommand("小布米，向前走一步。", { forwardStep: true });
    assert.equal(await page.locator("#bumi-step-status").innerText(), "已发送向前点动和停止指令，请查看视频或现场确认实际动作。");
    await sendRobotCommand("小布米，停下来", { stop: true });
    await page.evaluate(() => { window.rejectStep = true; });
    await draft.fill("小布米，向前走一步。");
    await send.click();
    await page.waitForFunction(() => document.getElementById("error").textContent === "请确认 Bumi 已进入行走步态。");
    assert.equal(await draft.inputValue(), "小布米，向前走一步。");
    assert.equal(await page.locator("#bumi-step-status").isVisible(), false);
    assert.equal(await page.evaluate(() => window.chatSends), 0);
    assert.equal(await toggle.getAttribute("aria-pressed"), "true");
    assert.equal(await picture.isVisible(), true);
    assert.equal(await page.evaluate(() => window.cameraCalls.length), 1);

    await page.evaluate(() => window.dispatchEvent(new Event("aichat:pet-hidden")));
    assert.equal(await preview.isVisible(), false);
    assert.equal(await picture.getAttribute("src"), null);
    await page.evaluate(() => window.dispatchEvent(new Event("aichat:pet-shown")));
    await preview.waitFor({ state: "visible" });
    const [open, stop, reopened] = await page.evaluate(() => window.cameraCalls);
    assert.equal(open.enabled, true);
    assert.deepEqual(stop, { enabled: false, id: open.id });
    assert.equal(reopened.enabled, true);
    assert.notEqual(reopened.id, open.id);
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-pressed"), "false");
    assert.equal(await preview.isVisible(), false);
    assert.equal(await picture.getAttribute("src"), null);
    await page.evaluate(frame => {
      window.cameraFrames.onmessage({ image: frame, mime: "image/png" });
      window.dispatchEvent(new Event("aichat:pet-shown"));
    }, frame);
    assert.equal(await picture.getAttribute("src"), null);
    assert.deepEqual(await page.evaluate(() => window.cameraCalls.slice(3)), [{ enabled: false, id: reopened.id }]);
    await sendRobotCommand("小布米，停下来", { stop: true });
    const routeCount = await page.evaluate(() => window.petRoutes.length);
    await draft.fill("小布米，你觉得灭火器放在哪里比较好？");
    await send.click();
    await page.waitForFunction(() => window.chatSends === 1);
    assert.equal(await page.evaluate(() => window.petRoutes.length), routeCount);
    await page.reload();
    await toggle.waitFor({ state: "visible" });
    assert.equal(await toggle.getAttribute("aria-pressed"), "false");
    assert.equal(await preview.isVisible(), false);
  });

  await t.test("Client keeps composer and empty-state pets hidden across redraws", async t => {
    const page = await browser.newPage({ viewport: { width: 1200, height: 800 } });
    t.after(() => page.close());
    const html = `<style>
      .pet-buddy { display: block; width: 72px; height: 72px; }
      #chatEmptyPet { display: flex; width: 168px; height: 168px; }
    </style>
    <div id="petBuddy"><div class="pet-buddy-art"></div></div>
    <button id="chatEmptyPet"><span id="chatEmptyPetSprite"></span></button>
    <select id="gsPetBuddySize"><option>1</option><option>1.5</option></select>`;
    await page.route("https://chat.test/**", route => route.fulfill({ contentType: "text/html", body: html }));
    await page.addInitScript({ content: rustInitScript({
      platform: "win32", entryUrl: "https://chat.test/", menus: [], petScales: [0.5, 1, 1.5, 2, 3, 4],
    }, "") });
    await page.goto("https://chat.test/");
    const pets = page.locator("#petBuddy, #chatEmptyPet");
    const displays = () => pets.evaluateAll(elements => elements.map(el => getComputedStyle(el).display));
    assert.deepEqual(await displays(), ["none", "none"]);

    await page.evaluate(() => window.dispatchEvent(new CustomEvent("__aichat_desktop_event__", {
      detail: { event: "pet-appearance", payload: "bumi" },
    })));
    await page.evaluate(() => {
      const buddy = document.getElementById("petBuddy");
      buddy.hidden = false;
      buddy.classList.remove("hidden");
      buddy.style.setProperty("display", "block");
      buddy.replaceChildren(document.createElement("div"));
      document.dispatchEvent(new Event("aichat:pet-updated"));
    });
    assert.deepEqual(await displays(), ["none", "none"]);
    const actionPresented = await page.evaluate(() => !window.dispatchEvent(new CustomEvent("__aichat_desktop_event__", {
      cancelable: true, detail: { event: "bumi-action-menu", payload: "dance", source: "simulator" },
    })));
    assert.equal(actionPresented, false);
    assert.equal(await page.locator("#keepwork-chat-bumi-actions, #keepwork-chat-pet-size-menu").count(), 0);
    assert.equal(await page.locator("#keepwork-client-pet-visibility").count(), 1);

    await page.reload();
    assert.deepEqual(await displays(), ["none", "none"]);
    await page.goto("https://chat.test/other-window");
    assert.deepEqual(await displays(), ["block", "flex"]);
    assert.equal(await page.locator("#keepwork-client-pet-visibility").count(), 0);
  });

  await t.test("the appearance helper updates pets repainted after selection", async t => {
    const page = await browser.newPage();
    t.after(() => page.close());
    const source = path.resolve(__dirname, "../src");
    const helper = await fs.readFile(path.join(source, "chatPetAppearance.js"), "utf8");
    const svg = await fs.readFile(path.join(source, "assets/bumi-pet.svg"));
    const sheet = "data:image/svg+xml;base64," + svg.toString("base64");
    await page.setContent('<div id="petBuddy" title="原宠物"></div><div id="chatEmptyPetSprite"></div><span id="chatEmptyPetName">原宠物</span>');
    await page.addScriptTag({ content: helper.replace("export function", "function") });
    const still = "data:image/webp;base64," + (await fs.readFile(path.join(source, "assets/bumi-pet-still.webp"))).toString("base64");
    await page.evaluate(([url, stillUrl]) => setChatPetAppearance("bumi", url, stillUrl), [sheet, still]);
    const previousImage = "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))";
    await page.evaluate(background => {
      const buddy = document.getElementById("petBuddy");
      const host = document.getElementById("chatEmptyPetSprite");
      const art = document.createElement("div");
      art.className = "pet-buddy-art";
      buddy.replaceChildren(art);
      for (const el of [art, host]) {
        el.style.backgroundImage = background;
        el.style.backgroundPosition = "100% 66.667%";
      }
      buddy.title = "新宠物";
      document.dispatchEvent(new Event("aichat:pet-updated"));
    }, previousImage);
    const sprites = page.locator("#petBuddy .pet-buddy-art, #chatEmptyPetSprite");
    const images = () => sprites.evaluateAll(elements => elements.map(el => getComputedStyle(el).backgroundImage));
    assert.deepEqual(await images(), Array(2).fill(`url("${sheet}")`));
    assert.deepEqual(await sprites.evaluateAll(elements => elements.map(el => getComputedStyle(el).backgroundPosition)),
      ["100% 66.667%", "100% 66.667%"]);
    assert.equal(await page.locator("#petBuddy").getAttribute("title"), "Bumi 机器人");
    await page.emulateMedia({ reducedMotion: "reduce" });
    assert.deepEqual(await images(), Array(2).fill(`url("${still}")`));
    await page.evaluate(() => setChatPetAppearance("follow"));
    assert.deepEqual(await images(), Array(2).fill(previousImage));
    assert.equal(await page.locator("#petBuddy").getAttribute("title"), "新宠物");
  });

  for (const reducedMotion of ["no-preference", "reduce"]) {
    await t.test("packaged desktop sprite cropping and animation with " + reducedMotion, async t => {
      const page = await browser.newPage({ reducedMotion });
      t.after(() => page.close());
      const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".svg": "image/svg+xml", ".webp": "image/webp" };
      await page.route("**/*", async route => {
        const url = new URL(route.request().url());
        if (url.origin !== "https://pet.test") return route.abort();
        const file = path.join(dist, url.pathname);
        return route.fulfill({ contentType: types[path.extname(file)], body: await fs.readFile(file) });
      });
      await page.addInitScript(() => {
        let state = { version: 1, expanded: false, petLeft: 20, petTop: 20, petPixels: 112,
          pet: { name: "抱抱龙", bgPos: "0% 0%" } };
        let publish;
        window.desktopPet = {
          subscribe(callback) { publish = callback; },
          async action(name) { return name === "state" ? state : {}; },
        };
        window.selectPet = appearance => {
          state = { ...state, preferences: { appearance } };
          publish(state);
        };
      });
      await page.goto("https://pet.test/pet.html");
      const art = page.locator("#art");
      assert.equal(await art.isVisible(), true);
      const sheet = () => art.evaluate(el => getComputedStyle(el).backgroundImage);
      const dragon = await sheet();
      await page.evaluate(() => window.selectPet("bumi"));
      assert.notEqual(await sheet(), dragon);
      assert.equal(await art.evaluate(el => getComputedStyle(el).backgroundSize), "400% 400%");

      // Decode the image actually selected by CSS. Missing cells, repeated
      // placeholders and opaque backdrops otherwise pass position-only tests.
      const cells = await art.evaluate(async el => {
        const image = new Image();
        image.src = getComputedStyle(el).backgroundImage.slice(5, -2);
        await image.decode();
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 112;
        const ctx = canvas.getContext("2d", { willReadFrequently: true });
        const w = image.naturalWidth / 4, h = image.naturalHeight / 4;
        const shapes = new Set();
        const coverage = [];
        for (let row = 0; row < 4; row++) {
          for (let col = 0; col < 4; col++) {
            ctx.clearRect(0, 0, 112, 112);
            ctx.drawImage(image, col * w, row * h, w, h, 0, 0, 112, 112);
            const { data } = ctx.getImageData(0, 0, 112, 112);
            let pixels = 0;
            for (let i = 3; i < data.length; i += 4) if (data[i] > 32) pixels++;
            coverage.push(pixels);
            shapes.add(canvas.toDataURL());
          }
        }
        return { coverage, unique: shapes.size };
      });
      assert.ok(cells.coverage.every(count => count > 0 && count < 112 * 112), "each cell contains transparent artwork");
      assert.equal(cells.unique, 16);

      const first = await art.screenshot();
      let moved = false;
      for (let sample = 0; sample < 8 && !moved; sample++) {
        await new Promise(resolve => setTimeout(resolve, 250));
        moved = !(await art.screenshot()).equals(first);
      }
      assert.equal(moved, reducedMotion === "no-preference", "sampled pixels follow the system motion setting");
      await page.evaluate(() => window.selectPet("follow"));
      assert.equal(await sheet(), dragon);
      assert.equal(await art.isVisible(), true);
    });
  }
});
