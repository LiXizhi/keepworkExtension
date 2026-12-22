const { test } = require('node:test');
const assert = require('node:assert/strict');
const { mkdtempSync, readFileSync, rmSync, realpathSync } = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { startRust } = require('./harness.cjs');

test('Codex saves a local proxy, resumes an existing thread, and preserves an active turn', async (t) => {
  const home = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), 'kp-codex-proxy-')));
  const owner = 'fixture-owner-'.padEnd(40, 'a');
  const log = path.join(home, 'rpc.log');
  const inherited = 'http://127.0.0.1:19191';
  const custom = 'socks5://127.0.0.1:19192';
  const env = {
    KEEPWORK_MCP_ROOT: home,
    KEEPWORK_CODEX_PATH: path.join(__dirname, 'fixtures', 'codex-agent-cli.cjs'),
    KEEPWORK_AGENT_FIXTURE_LOG: log,
    KEEPWORK_CODEX_PROXY_FIXTURE: '1',
    KEEPWORK_CODEX_ACCOUNT_FIXTURE: '1',
    HTTPS_PROXY: inherited,
    https_proxy: inherited,
    NO_PROXY: 'fixture.example',
    no_proxy: 'fixture.example',
  };
  let daemon, token;
  const start = async () => {
    daemon = await startRust({ env, home, port: daemon?.port, requireAuth: true });
    token = readFileSync(path.join(home, '.keepwork-mcp', 'token'), 'utf8').trim();
  };
  t.after(async () => {
    await daemon?.stop();
    rmSync(home, { recursive: true, force: true });
  });
  async function request(route, method = 'GET', data, headers) {
    const response = await fetch(daemon.base + '/agents/' + route, {
      method,
      headers: {
        origin: daemon.base, 'x-agent-owner': owner, authorization: `Bearer ${token}`,
        'content-type': 'application/json', ...headers,
      },
      body: data === undefined ? undefined : JSON.stringify(data),
      signal: AbortSignal.timeout(10_000),
    });
    return { status: response.status, body: await response.json() };
  }
  async function ok(...args) {
    const { status, body } = await request(...args);
    assert.equal(status, 200, JSON.stringify(body));
    return body;
  }
  const calls = () => readFileSync(log, 'utf8').trim().split('\n').map(JSON.parse);
  const snapshot = url => ({ version: 1, url });
  const route = 'codex/proxy';
  await start();
  assert.equal(daemon.health.codexProxyApi, 'proxy-v1');
  assert.deepEqual(await ok(route), snapshot(''));
  assert.equal((await request(route, 'PATCH', { url: custom }, { authorization: '' })).status, 401);
  assert.equal((await request(route, 'PATCH', { url: custom }, { origin: 'https://untrusted.invalid' })).status, 403);
  for (const url of ['http:///127.0.0.1:7890', 'http://localhost:7890/path/..', 'ftp://localhost', 'http://user:secret@localhost', 'http://localhost?token=x']) {
    const rejected = await request(route, 'PATCH', { url });
    assert.equal(rejected.status, 400);
    assert.equal(JSON.stringify(rejected.body).includes(url), false);
  }

  const session = await ok('sessions', 'POST', { conversationId: 'legacy-chat', roots: [home] });
  const sessionRoute = 'sessions/' + session.id;
  await ok(sessionRoute + '/turns', 'POST', { requestId: 'first-turn', text: 'FIXTURE_SLOW' });
  const original = calls().findLast(call => call.method === 'turn/start');
  assert.equal(original.proxy.HTTPS_PROXY, inherited);
  assert.deepEqual(await ok(route, 'PATCH', { url: custom }), snapshot(custom));
  await ok('backends?backend=codex');
  const preview = calls().findLast(call => call.method === 'model/list');
  assert.notEqual(preview.pid, original.pid);
  for (const key of ['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy']) {
    assert.equal(preview.proxy[key], custom);
  }
  assert.equal(preview.proxy.NO_PROXY, 'fixture.example,localhost,127.0.0.1,::1');
  assert.equal(preview.proxy.no_proxy, preview.proxy.NO_PROXY);
  assert.equal((await ok(sessionRoute)).status, 'running');
  await ok(sessionRoute + '/interrupt', 'POST', {});
  const interrupt = calls().findLast(call => call.method === 'turn/interrupt');
  assert.equal(interrupt.pid, original.pid);
  const resume = await ok(sessionRoute + '/turns', 'POST', { requestId: 'next-turn', text: 'Next turn' });
  assert.equal(resume.session.threadId, session.threadId);
  assert.equal(calls().findLast(call => call.method === 'thread/resume').params.threadId, session.threadId);
  assert.equal(calls().findLast(call => call.method === 'turn/start').proxy.HTTPS_PROXY, custom);
  assert.equal(calls().filter(call => call.method === 'turn/start').length, 2);

  const account = await ok('codex/accounts', 'POST', { name: 'Fixture account' });
  await ok(`codex/accounts/${account.id}/login`, 'POST', {});
  assert.equal(calls().findLast(call => call.method === 'account/login/start').proxy.HTTPS_PROXY, custom);

  await daemon.stop();
  await start();
  assert.deepEqual(await ok(route), snapshot(custom));
  assert.deepEqual(await ok(route, 'PATCH', { url: '' }), snapshot(''));
  await ok('backends?backend=codex');
  assert.equal(calls().findLast(call => call.method === 'model/list').proxy.HTTPS_PROXY, inherited);
});
