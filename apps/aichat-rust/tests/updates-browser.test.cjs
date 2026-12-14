const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const ts = require('typescript');

test('update window shows download, installation, completion and errors in Chrome', {
  skip: process.env.KEEPWORK_CEF_BROWSER_TESTS !== '1', timeout: 60000,
}, async t => {
  const { chromium } = require('playwright-core');
  const browser = await chromium.launch({ channel: process.env.KEEPWORK_CEF_BROWSER_CHANNEL || 'chrome' });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 680, height: 700 } });
  const app = path.resolve(__dirname, '..');
  const js = ts.transpileModule(fs.readFileSync(path.join(app, 'src/updates.ts'), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(() => {
    const item = (id, title) => ({ id, title, installedVersion: '0.2.613', latestVersion: '0.2.614',
      publishedAt: '2026-12-14', state: 'ready', progress: 100, canApply: true, error: '' });
    window.testSnapshot = { checking: false, mcp: item('mcp', 'Keepwork MCP Server'), desktop: item('desktop', 'AIChat Desktop') };
    window.testCalls = [];
    window.updates = {
      status: async () => window.testSnapshot,
      subscribe: cb => { window.testPublish = cb; return () => {}; },
      mcp: () => { window.testCalls.push('mcp'); return new Promise((resolve, reject) => { window.testResolve = resolve; window.testReject = reject; }); },
      desktop: () => new Promise(resolve => { window.testResolve = resolve; }),
      check: () => new Promise(resolve => { window.testResolve = resolve; }),
    };
    window.exports = {};
    window.require = () => ({});
  });
  await page.route('https://updates.test/**', route => {
    const url = new URL(route.request().url());
    if (url.pathname === '/updates.html') {
      const html = fs.readFileSync(path.join(app, 'updates.html'), 'utf8')
        .replace(/<meta http-equiv="Content-Security-Policy"[^>]*>/, '')
        .replace(/<script type="module"[^>]+><\/script>/, `<script src="/updates.js"></script>`);
      return route.fulfill({ contentType: 'text/html', body: html });
    }
    if (url.pathname === '/updates.js') return route.fulfill({ contentType: 'text/javascript', body: js });
    return route.fulfill({ contentType: 'text/css', body: fs.readFileSync(path.join(app, url.pathname), 'utf8') });
  });
  await page.goto('https://updates.test/updates.html');
  const card = page.locator('section').first();
  await card.getByRole('button', { name: '更新 MCP' }).click();
  await card.getByRole('progressbar').waitFor();
  assert.equal(await card.getByRole('button').isDisabled(), true);
  assert.match(await card.innerText(), /正在安装/);
  for (const progress of [12, 58, 93]) {
    await page.evaluate(value => {
      testSnapshot.mcp = { ...testSnapshot.mcp, state: 'downloading', progress: value, canApply: false };
      testPublish(testSnapshot);
    }, progress);
    assert.equal(await card.getByRole('progressbar').getAttribute('value'), String(progress));
    assert.match(await card.innerText(), new RegExp(progress + '%'));
  }
  for (const state of ['verifying', 'unpacking', 'installing', 'restarting']) {
    await page.evaluate(state => { testSnapshot.mcp.state = state; testPublish(testSnapshot); }, state);
    assert.equal(await card.getByRole('progressbar').getAttribute('value'), null);
    assert.doesNotMatch(await card.innerText(), /93%|100%/);
  }
  for (const width of [680, 390]) {
    await page.setViewportSize({ width, height: 700 });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  }
  await page.setViewportSize({ width: 680, height: 700 });
  if (process.env.KEEPWORK_UPDATE_SCREENSHOT) await page.screenshot({ path: process.env.KEEPWORK_UPDATE_SCREENSHOT, fullPage: true });
  await page.evaluate(() => {
    testSnapshot.mcp = { ...testSnapshot.mcp, installedVersion: '0.2.614', state: 'up-to-date', progress: null, canApply: false };
    testResolve(testSnapshot);
  });
  await card.getByRole('progressbar').waitFor({ state: 'detached' });
  assert.match(await card.innerText(), /当前无需更新/);
  await page.evaluate(() => {
    testSnapshot.mcp = { ...testSnapshot.mcp, state: 'ready', canApply: true };
    testPublish(testSnapshot);
  });
  await card.getByRole('button', { name: '更新 MCP' }).click();
  await page.evaluate(() => testReject(Error('网络中断，请重试')));
  await card.getByText(/网络中断，请重试/).waitFor();
  assert.equal(await card.getByRole('button').isDisabled(), false);
  assert.deepEqual(errors, []);
  assert.deepEqual(await page.evaluate(() => testCalls), ['mcp', 'mcp']);
});
