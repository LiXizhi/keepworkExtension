const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");

test("only the local Bumi console can request NOETIX unbinding", async () => {
  const acl = await fs.readFile(path.resolve(__dirname, "../src-tauri/permissions/desktop-commands.toml"), "utf8");
  const scopes = acl.split("[[permission]]").filter(scope => scope.includes('"bumi_unbind"'));
  assert.equal(scopes.length, 1);
  assert.match(scopes[0], /identifier = "allow-bumi-control"/);
});

test("built Bumi console verifies an account, confirms one specific robot and never replays uncertain writes", {
  skip: process.env.KEEPWORK_CEF_BROWSER_TESTS !== "1", timeout: 45000,
}, async t => {
  const { chromium } = require("playwright-core");
  const browser = await chromium.launch({ channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || "chrome" });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 920, height: 650 } });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.setDefaultTimeout(5000);
  await page.route("**/*", async route => {
    const url = new URL(route.request().url());
    if (url.origin !== "https://bumi.test") return route.abort();
    return route.fulfill({ path: path.join(__dirname, "../dist", url.pathname) });
  });
  await page.addInitScript(() => {
    window.writes = [];
    window.__TAURI_INTERNALS__ = {
      transformCallback: () => 1,
      invoke: async (name, args) => {
        if (name === "bumi_control") return {
          available: true, connected: null, devices: [], moving: false, wifiControlVersion: 1,
          robotUnbindVersion: location.search ? undefined : 1,
        };
        if (name === "bumi_box_link") return {};
        if (name !== "bumi_unbind") return 1;
        const request = args.request;
        if (request.operation === "login") return { ticket: "verified", robots: [
          { model: "Bumi", robotId: "NTXB-DEMO-01", shareCount: 0 },
          { model: "Bumi Pro", robotId: "NTXB-DEMO-02", shareCount: 2 },
        ] };
        if (request.operation === "confirm") {
          window.writes.push(request);
          if (window.writes.length === 1) throw "未能确认解绑结果";
        }
        return {};
      },
    };
  });
  const get = name => page.locator("#unbind-" + name);
  await page.goto("https://bumi.test/bumi-control.html?legacy");
  assert.ok(await get("panel").isHidden());
  await page.goto("https://bumi.test/bumi-control.html");
  await get("panel").locator("summary").click();
  await get("account").fill("demo@example.org");
  await get("send").click();
  assert.match(await get("status").innerText(), /已发送/);
  assert.ok(await get("send").isDisabled());
  async function login() {
    await get("account").fill("demo@example.org");
    await get("code").fill("123456");
    await get("check").click();
    assert.equal(await get("account").inputValue(), "");
    assert.equal(await get("code").inputValue(), "");
    assert.ok(await get("open").isDisabled());
    await get("robot").selectOption("NTXB-DEMO-02");
    await get("open").click();
    assert.match(await get("target").innerText(), /NTXB-DEMO-02/);
    assert.match(await get("shares").innerText(), /2 人/);
    assert.ok(await get("cancel").evaluate(node => node === document.activeElement));
  }
  await login();
  if (process.env.BUMI_UNBIND_SCREENSHOT) await page.screenshot({ path: process.env.BUMI_UNBIND_SCREENSHOT });
  await get("cancel").click();
  assert.deepEqual(await page.evaluate(() => window.writes), []);
  await get("open").click();
  await get("submit").evaluate(node => { node.click(); node.click(); });
  assert.match(await get("status").innerText(), /未能确认/);
  assert.deepEqual(await page.evaluate(() => window.writes), [
    {operation: "confirm", ticket: "verified", robotId: "NTXB-DEMO-02"},
  ]);
  await page.setViewportSize({ width: 450, height: 440 });
  await login();
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await get("submit").click();
  assert.match(await get("status").innerText(), /已成功解绑 NTXB-DEMO-02/);
  assert.ok(await get("list").isHidden());
  await login();
  await page.keyboard.press("Escape");
  await get("panel").locator("summary").click();
  await get("panel").locator("summary").click();
  assert.ok(await get("list").isHidden());
  assert.equal(await page.evaluate(() => window.writes.length), 2);
  assert.deepEqual(errors, []);
});

test("SMS challenge runs in an opaque sandbox and only returns the first result", {
  skip: process.env.KEEPWORK_CEF_BROWSER_TESTS !== "1", timeout: 20000,
}, async t => {
  const { chromium } = require("playwright-core");
  const browser = await chromium.launch({ channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || "chrome" });
  t.after(() => browser.close());
  const page = await browser.newPage();
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.href === "https://bumi.test/bumi-verify.html") {
      return route.fulfill({ path: path.join(__dirname, "../dist/bumi-verify.html") });
    }
    if (url.hostname === "o.alicdn.com") return route.fulfill({
      contentType: "application/javascript",
      body: `window.initAliyunCaptcha = options => {
        let isolated = false;
        try { void parent.document; } catch { isolated = true; }
        if (isolated) {
          options.success("a+/=b");
          options.onClose();
        }
      };`,
    });
    if (url.hostname === "bumi-verify.invalid") return route.fulfill({ body: "intercepted" });
    return route.abort();
  });
  await page.goto("https://bumi.test/bumi-verify.html", {waitUntil: "commit"});
  await page.waitForURL("https://bumi-verify.invalid/**", { timeout: 5000 });
  assert.equal(new URLSearchParams(new URL(page.url()).hash.slice(1)).get("result"), "a+/=b");
});
