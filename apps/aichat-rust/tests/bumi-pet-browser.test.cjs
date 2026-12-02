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
  assert.equal(root.style.getPropertyValue("--pet-size-scale"), "1.5");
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
