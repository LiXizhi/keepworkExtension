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
});

// Build the desktop frontend before running the opt-in browser suite. Serve
// those exact files to exercise Vite's asset URLs and the packaged pet CSP.
test("Bumi artwork in the desktop pet and chat composer", {
  skip: process.env.KEEPWORK_CEF_BROWSER_TESTS !== "1",
  timeout: 60000,
}, async t => {
  const { chromium } = require("playwright-core");
  const browser = await chromium.launch({ channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || "chrome" });
  t.after(() => browser.close());
  const dist = path.resolve(__dirname, "../dist");
  for (const legacy of [false, true]) {
    await t.test(`the ${legacy ? "legacy" : "current"} chat size control scales Bumi from its own default`, async t => {
      const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
      t.after(() => page.close());
      // AIChat is shipped separately. Model its two composer sizing contracts
      // and its saved size selector, then measure the real desktop override.
      const buddyRules = legacy ? `
        .pet-buddy { top: calc(-72px * var(--pet-size-scale, 1));
          width: calc(72px * var(--pet-size-scale, 1)); height: calc(72px * var(--pet-size-scale, 1)); }
        .aichat-layout-compact .pet-buddy { top: calc(-58px * var(--pet-size-scale, 1));
          width: calc(56px * var(--pet-size-scale, 1)); height: calc(56px * var(--pet-size-scale, 1)); }
      ` : `
        .pet-buddy { --pet-buddy-scaled-size: calc(72px * var(--pet-size-scale, 1));
          --pet-buddy-size: min(var(--pet-buddy-scaled-size), var(--pet-buddy-max-size, 100vw));
          width: var(--pet-buddy-size); height: var(--pet-buddy-size); top: calc(-1 * var(--pet-buddy-size)); }
        .aichat-layout-compact .pet-buddy { --pet-buddy-scaled-size: calc(56px * var(--pet-size-scale, 1)); }
      `;
      const scales = [0.5, 1, 1.5, 2, 3, 4];
      const html = `<style>
        .composer { position: relative; margin-top: 600px; }
        .pet-buddy { position: absolute; }
        ${buddyRules}
        .pet-buddy-art, .chat-empty-pet-sprite { width: 100%; height: 100%; }
        .chat-empty-pet { display: flex; flex-direction: column; align-items: center; padding: 0;
          border: 0; width: min(200px, 46vw); }
        .chat-empty-pet-stage { display: grid; place-items: center; width: min(168px, 40vw); height: min(168px, 40vw); }
        .chat-empty--classic .chat-empty-pet { width: 88px; }
        .chat-empty--classic .chat-empty-pet-stage { width: 88px; height: 88px; }
      </style>
      <div class="composer"><div class="pet-buddy" id="petBuddy"><div class="pet-buddy-art"></div></div></div>
      <div class="chat-empty"><button class="chat-empty-pet" id="chatEmptyPet"><div class="chat-empty-pet-stage">
        <div class="chat-empty-pet-sprite" id="chatEmptyPetSprite"></div></div></button></div>
      <select id="gsPetBuddySize">${scales.map(n => `<option>${n}</option>`).join("")}</select>
      <script>
        const key = "aichat_pet_buddy_size", select = document.getElementById("gsPetBuddySize");
        const url = new URL(location.href);
        const fixedScale = url.searchParams.get("petSize") ?? new URLSearchParams(url.hash.slice(1)).get("petSize");
        select.value = localStorage.getItem(key) || "1";
        document.documentElement.style.setProperty("--pet-size-scale", fixedScale || select.value);
        select.onchange = () => {
          if (select.value === "1") localStorage.removeItem(key);
          else localStorage.setItem(key, select.value);
          document.documentElement.style.setProperty("--pet-size-scale", select.value);
        };
      </script>`;
      await page.route("https://chat.test/**", route => route.fulfill({ contentType: "text/html", body: html }));
      await page.addInitScript({ content: rustInitScript({
        platform: "darwin", entryUrl: "https://chat.test/", menus: [], petScales: scales,
      }, "") });
      await page.goto("https://chat.test/");
      const choose = name => page.evaluate(payload => window.dispatchEvent(new CustomEvent("__aichat_desktop_event__", {
        detail: { event: "pet-appearance", payload },
      })), name);
      const sizes = page.locator("#gsPetBuddySize");
      async function expectSize(buddy, hero) {
        const boxes = await page.locator("#petBuddy, .pet-buddy-art, #chatEmptyPetSprite")
          .evaluateAll(nodes => nodes.map(el => {
            const { width, height } = el.getBoundingClientRect();
            return [width, height];
          }));
        assert.deepEqual(boxes, [[buddy, buddy], [buddy, buddy], [hero, hero]]);
      }
      await expectSize(72, 168);
      await choose("bumi");
      await expectSize(144, 336);
      const present = (payload, source) => page.evaluate(detail => !window.dispatchEvent(new CustomEvent("__aichat_desktop_event__", {
        cancelable: true, detail,
      })), { event: "bumi-action-menu", payload, source });
      const actionMenu = page.getByRole("listbox", { name: "小布米动作" });
      const focusBefore = await page.evaluate(() => document.activeElement.tagName);
      assert.equal(await present("dance"), true);
      assert.equal(await actionMenu.getByRole("option", { name: "跳舞", selected: true }).count(), 1);
      const options = await actionMenu.getByRole("option").evaluateAll(items => items.map(item => {
        const { left, top, bottom } = item.getBoundingClientRect();
        return { label: item.textContent, left, top, bottom };
      }));
      assert.deepEqual(options.map(option => option.label), ["跳舞", "挥手", "握手", "欢呼"]);
      for (let i = 1; i < options.length; i++) {
        assert.equal(options[i].left, options[0].left);
        assert.ok(options[i].top > options[i - 1].bottom);
      }
      const anchor = await page.locator("#petBuddy").boundingBox();
      const popup = await actionMenu.boundingBox();
      assert.equal(popup.y + popup.height + 8, anchor.y);
      assert.ok(Math.abs(popup.x + popup.width / 2 - anchor.x - anchor.width / 2) < 1);
      assert.equal(await page.evaluate(() => document.activeElement.tagName), focusBefore);
      assert.equal(await present("handshake"), true);
      assert.equal(await actionMenu.getByRole("option", { name: "握手", selected: true }).count(), 1);
      await page.locator("#petBuddy").evaluate(el => { el.hidden = true; });
      assert.equal(await present("dance"), false);
      assert.equal(await actionMenu.count(), 0);
      await page.locator("#petBuddy").evaluate(el => { el.hidden = false; });
      assert.equal(await present("wave"), true);
      await present(null);
      assert.equal(await actionMenu.count(), 0);

      assert.equal(await present("dance", "robot"), true);
      assert.equal(await actionMenu.getByRole("option", { name: "跳舞", selected: true }).count(), 1);
      assert.equal(await present("wave", "robot"), true);
      assert.equal(await actionMenu.getByRole("option", { name: "挥手", selected: true }).count(), 1);
      assert.equal(await present("cheer", "robot"), true);
      await present(null, "simulator");
      assert.equal(await actionMenu.getByRole("option", { name: "欢呼", selected: true }).count(), 1);
      assert.equal(await present("stop", "robot"), false);
      await present(null, "robot");
      assert.equal(await actionMenu.count(), 0);

      const teachActions = ["测试一", "测试二"];
      assert.equal(await present({ selection: 0, teachActions }, "robot"), true);
      assert.deepEqual(await actionMenu.getByRole("option").allTextContents(),
        ["跳舞", "挥手", "握手", "欢呼", ...teachActions]);
      assert.equal(await present({ selection: 5, teachActions }, "robot"), true);
      assert.equal(await actionMenu.getByRole("option", { name: "测试二", selected: true }).count(), 1);

      const longLibrary = Array.from({ length: 24 }, (_, index) => `自定义动作 ${index + 1}`);
      assert.equal(await present({ selection: longLibrary.length + 3, teachActions: longLibrary }, "robot"), true);
      await present(null, "simulator");
      const selected = actionMenu.getByRole("option", { name: "自定义动作 24", selected: true });
      const selectedBox = await selected.boundingBox();
      const menuBox = await actionMenu.boundingBox();
      assert.ok(await actionMenu.evaluate(element => element.scrollTop > 0));
      assert.ok(selectedBox.y >= menuBox.y && selectedBox.y + selectedBox.height <= menuBox.y + menuBox.height);
      assert.equal(await page.evaluate(() => document.activeElement.tagName), focusBefore);
      await present(null, "robot");
      assert.equal(await actionMenu.count(), 0);

      assert.equal(await present("cheer", "simulator"), true);
      await present(null, "robot");
      assert.equal(await actionMenu.getByRole("option", { name: "欢呼", selected: true }).count(), 1);
      assert.equal(await actionMenu.getByRole("option").count(), 4);
      await present(null, "simulator");
      assert.equal(await actionMenu.count(), 0);

      const art = page.locator("#petBuddy .pet-buddy-art");
      const menu = page.getByRole("menu", { name: "宠物大小" });
      const enlarge = menu.getByRole("menuitem", { name: /放大/ });
      const shrink = menu.getByRole("menuitem", { name: /缩小/ });
      const rightClick = () => art.click({ button: "right" });
      await rightClick();
      await enlarge.click();
      await expectSize(216, 504);
      assert.equal(await sizes.inputValue(), "1.5");
      await rightClick();
      await shrink.click();
      await expectSize(144, 336);
      assert.equal(await page.evaluate(() => localStorage.getItem("aichat_pet_buddy_size")), null);
      await sizes.selectOption("0.5");
      await expectSize(72, 168);
      await rightClick();
      assert.equal(await shrink.isDisabled(), true);
      await page.keyboard.press("Escape");
      assert.equal(await menu.count(), 0);
      await sizes.selectOption("4");
      await expectSize(576, 1344);
      await rightClick();
      assert.equal(await enlarge.isDisabled(), true);
      await shrink.click();
      await rightClick();
      await shrink.click();
      await expectSize(288, 672);
      await page.reload();
      await expectSize(144, 168);
      await choose("bumi");
      await expectSize(288, 672);
      await page.evaluate(() => {
        document.body.classList.add("aichat-layout-compact");
        document.querySelector(".chat-empty").classList.add("chat-empty--classic");
      });
      await expectSize(224, 352);
      if (!legacy) {
        await page.locator("#petBuddy").evaluate(el => el.style.setProperty("--pet-buddy-max-size", "200px"));
        await expectSize(200, 352);
      }
      await page.locator(".chat-empty").evaluate(el => { el.style.width = "240px"; });
      await expectSize(legacy ? 224 : 200, 240);
      await choose("follow");
      await expectSize(84, 88);
      assert.equal(await sizes.inputValue(), "1.5");
      const savedSize = () => page.evaluate(() => localStorage.getItem("aichat_pet_buddy_size"));
      assert.equal(await savedSize(), "1.5");
      await page.reload();
      await expectSize(108, 168);
      await sizes.selectOption("1");
      await choose("follow");
      await expectSize(72, 168);
      assert.equal(await savedSize(), null);

      await page.goto(legacy ? "https://chat.test/?embed=1#petSize=2" : "https://chat.test/?petSize=2");
      await choose("bumi");
      await expectSize(288, 672);
      await choose("follow");
      await expectSize(144, 168);
      assert.equal(await savedSize(), null);
    });
  }
  await t.test("chat pets created or repainted after selection use Bumi and retain their chosen mood", async t => {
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
    });
  }
});
