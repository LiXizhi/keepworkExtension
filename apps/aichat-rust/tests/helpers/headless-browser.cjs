// macOS can show a Dock icon for each system Chrome process, even in headless mode.
// Leave channel unset there so Playwright uses its windowless Chromium Headless Shell.
module.exports = function launchBrowser({ channel = process.env.KEEPWORK_CEF_BROWSER_CHANNEL, ...options } = {}) {
  const { chromium } = require('playwright-core');
  return chromium.launch({
    channel: channel || (process.platform === 'darwin' ? undefined : 'chrome'),
    ...options,
    headless: true,
  });
};

// One browser per test file. Playwright's browser.newPage creates an isolated
// context and closes it with its page, including cookies, routes and storage.
module.exports.pageFixture = function pageFixture(options) {
  let pending;
  require('node:test').after(async () => {
    const browser = await pending;
    await browser?.close();
  });
  return async (t, pageOptions) => {
    pending ??= module.exports(options);
    const page = await (await pending).newPage(pageOptions);
    t.after(() => page.close());
    return page;
  };
};
