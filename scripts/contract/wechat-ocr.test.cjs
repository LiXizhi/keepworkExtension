// No window picker or real account: exercise the unbound HTTP boundary on
// the packaged daemon in a temporary home and on a private ephemeral port.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { randomUUID } = require('node:crypto');
const h = require('./harness.cjs');

test('WeChat OCR capability alone grants neither history nor sending', async t => {
  const daemon = await h.startRust();
  t.after(() => daemon.stop());
  const url = daemon.base + '/agents/personas';
  const headers = {
    origin: daemon.base,
    'x-agent-owner': '9'.repeat(32),
    'content-type': 'application/json',
  };
  const post = (path, body) => fetch(url + path, {
    method: 'POST', headers, body: JSON.stringify(body),
  });
  const created = await post('', { id: 'ocr-fixture', name: 'OCR fixture', executor: 'auto' });
  assert.equal(created.status, 200);
  const path = '/ocr-fixture/wechat';
  const view = async () => (await fetch(url + path, { headers })).json();
  const before = await view();
  assert.equal(before.status, '未绑定');
  assert.equal(before.windowsOcrInboxGranted, undefined);
  assert.equal(before.directoryRows, undefined);
  if (before.windowsOcrInboxVersion !== undefined) {
    assert.equal(process.platform, 'win32');
    assert.equal(before.windowsOcrInboxVersion, 1);
    assert.equal(before.windowsDirectoryVersion, 1);
    assert.equal(before.windowsHistoryVersion, 2);
  }
  t.diagnostic('windowsOcrInboxVersion=' + (before.windowsOcrInboxVersion ?? 'unavailable'));
  for (const action of ['directory-search', 'directory-read', 'directory-send', 'directory-mark-read', 'restore']) {
    const response = await post(path, {
      action, windowsOcrInboxVersion: 1, windowsOcrInboxGranted: true,
      window: { hwnd: '1', pid: 1, started: '1', ocrAccount: 'fixture' },
      directoryId: 'untrusted', recipient: 'Fixture', query: 'Fixture',
      rowKey: 'untrusted', requestId: randomUUID(), text: 'fixture', cachedOnly: true,
    });
    assert.ok(response.status >= 400 && response.status < 500, action);
  }
  assert.deepEqual(await view(), before);
});
