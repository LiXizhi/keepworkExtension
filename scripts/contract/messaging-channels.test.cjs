const { test, before, after } = require('node:test');
const { execFileSync } = require('node:child_process');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const h = require('./harness.cjs');

// Channel-hosting contract: the Rust daemon drives fake `dws` / `lark-cli`
// executables (a custom npm package prefix / KEEPWORK_LARK_PATH) so needs-login,
// connect, stop, restart, conflict, switch and inbox flows run end to end
// without network access. Binding ids and payloads must match the Node daemon.
let rust;
let rootDir;
let cliDir;
let dws;
const roots = [];
const ownerA = 'a'.repeat(32);
const ownerB = 'b'.repeat(32);

before(async () => {
  // Match the daemon's canonical roots, including macOS /var symlinks and
  // Windows 8.3 temp aliases (RUNNER~1). Keep strict path assertions below.
  rootDir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'kp-channel-root-')));
  roots.push(rootDir);
  cliDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kp-channel-cli-'));
  const suffix = process.platform === 'win32' ? '.exe' : '';
  const prefix = path.join(cliDir, 'custom-npm');
  const bin = process.platform === 'win32' ? prefix : path.join(prefix, 'bin');
  const modules = process.platform === 'win32' ? prefix : path.join(prefix, 'lib');
  dws = path.join(modules, 'node_modules', 'dingtalk-workspace-cli', 'vendor', `dws${suffix}`);
  fs.mkdirSync(path.dirname(dws), { recursive: true });
  fs.mkdirSync(bin, { recursive: true });
  const lark = path.join(cliDir, `lark-cli${suffix}`);
  // CI already installs Rust. Build a native fixture so the same process
  // contract runs on every platform without requiring a Unix shell on Windows.
  execFileSync('rustc', [
    path.join(__dirname, 'fixtures', 'messaging-cli.rs'),
    '--crate-name', 'messaging_cli_fixture', '--edition=2021', '-o', dws,
  ], { cwd: cliDir, timeout: 60_000 });
  fs.copyFileSync(dws, lark);
  // Pin the fake CLI for channel operations even on machines with DWS installed.
  rust = await h.startRust({ env: {
    KEEPWORK_DWS_PATH: dws, KEEPWORK_LARK_PATH: lark, KEEPWORK_CLI_BIN: '',
    APPDATA: path.join(cliDir, 'appdata'),
    PATH: bin, Path: bin, npm_config_prefix: '', NPM_CONFIG_PREFIX: '',
    KEEPWORK_FIXTURE_REQUIRE_NO_CONSOLE: '1',
  } });
});

after(async () => {
  await rust?.stop();
  // Allow native listeners to notice the closed pipe and release their cwd/exe
  // handles on Windows before removing any fixture directory.
  for (const dir of [...roots, cliDir].filter(Boolean)) {
    // Async rm also retries an initial rmdir EBUSY; rmSync can throw it immediately.
    await fs.promises.rm(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  }
});

function headers(ownerKey, extra = {}) {
  return {
    origin: `http://127.0.0.1:${rust.port}`,
    'x-agent-owner': ownerKey,
    ...extra,
  };
}

test('DingTalk connect reports structured DWS errors without scheduling a reconnect', async t => {
  const brain = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'kp-dws-errors-')));
  roots.push(brain);
  const daemon = await h.startRust({ env: { KEEPWORK_DWS_PATH: dws } });
  t.after(() => daemon.stop());
  async function request(route, body) {
    const response = await fetch(daemon.base + route, {
      method: body ? 'POST' : 'GET',
      headers: { origin: daemon.base, 'content-type': 'application/json', 'x-agent-owner': ownerA },
      body: body ? JSON.stringify(body) : undefined,
    });
    return { status: response.status, json: await response.json() };
  }
  const created = await request('/agents/personas', { id: 'dws-errors', name: 'DWS', prompt: 'p', root: brain });
  assert.ok(created.status < 300, JSON.stringify(created.json));
  for (const subcommand of ['status', 'consume']) {
    for (const [category, reason, expected] of [
      ['auth', 'auth_refresh_failed', 'DingTalk login required'],
      ['permission', 'permission_denied', 'DingTalk permission denied'],
    ]) {
      const marker = path.join(brain, `.dws-${subcommand}-error`);
      fs.writeFileSync(marker, JSON.stringify({ ok: false, error: {
        category, reason, retryable: false, message: 'private-fixture-detail',
      } }, null, 2));
      try {
        const response = await request('/agents/personas/dws-errors/channel-connect', { root: brain });
        if (category === 'auth') {
          assert.equal(response.status, 200);
          assert.equal(response.json.status, 'needs-login');
          assert.equal(response.json.needsLogin, true);
          assert.equal(response.json.listening, false);
        } else {
          assert.equal(response.status, 400, JSON.stringify(response.json));
          assert.ok(response.json.error.includes(expected), response.json.error);
        }
        const { json } = await request('/messaging/status');
        const binding = json.bindings.find(row => row.root === brain);
        assert.equal(binding.status, 'error', JSON.stringify(binding));
        assert.equal(binding.listening, false);
        assert.equal(binding.needsRepair, true);
        assert.equal(binding.nextRetryAt, null);
        assert.ok(binding.error.includes(expected), binding.error);
        assert.doesNotMatch(JSON.stringify([response.json, binding]), /private-fixture-detail|Feishu/);
      } finally {
        fs.unlinkSync(marker);
      }
    }
  }
});

for (const variable of ['npm_config_prefix', 'NPM_CONFIG_PREFIX']) {
  test(`DWS profiles discover ${variable} without an inherited bin PATH`, async () => {
    const prefix = path.join(cliDir, variable);
    const modules = process.platform === 'win32' ? prefix : path.join(prefix, 'lib');
    const target = path.join(modules, 'node_modules', 'dingtalk-workspace-cli', 'vendor', path.basename(dws));
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(dws, target);
    const daemon = await h.startRust({ env: {
      KEEPWORK_DWS_PATH: '', KEEPWORK_CLI_BIN: '', PATH: '', Path: '',
      APPDATA: path.join(cliDir, 'appdata'),
      // Windows environment names are case-insensitive; avoid supplying
      // conflicting duplicate keys when Node builds its child environment.
      npm_config_prefix: process.platform === 'win32' ? prefix : '',
      NPM_CONFIG_PREFIX: process.platform === 'win32' ? prefix : '', [variable]: prefix,
      KEEPWORK_FIXTURE_REQUIRE_NO_CONSOLE: '1',
    } });
    try {
      const response = await fetch(`${daemon.base}/messaging/profiles`, {
        method: 'POST',
        headers: { origin: daemon.base, 'content-type': 'application/json', 'x-agent-owner': ownerA },
        body: JSON.stringify({ root: rootDir }),
      });
      const result = await response.json();
      assert.equal(response.status, 200, JSON.stringify(result));
      assert.equal(result.profiles[0].id, 'corp1:user1');
    } finally {
      await daemon.stop();
    }
  });
}

async function persona(ownerKey, method, route, body) {
  const response = await fetch(`${rust.base}/agents/personas${route}`, {
    method,
    headers: headers(ownerKey, body ? { 'content-type': 'application/json' } : {}),
    body: body ? JSON.stringify(body) : undefined,
  });
  const json = await response.json().catch(() => ({}));
  return { status: response.status, json };
}

test('feishu connect surfaces needs-login when the CLI rejects with a login error', async () => {
  await persona(ownerA, 'POST', '', { id: 'agent-a', name: 'A', prompt: 'p', root: rootDir });
  const result = await persona(ownerA, 'POST', '/agent-a/channel-connect', { channel: 'feishu', root: rootDir });
  assert.equal(result.status, 200, JSON.stringify(result.json));
  assert.deepEqual(result.json, { status: 'needs-login', listening: false, needsLogin: true });
});

test('feishu connect surfaces needs-login when auth status succeeds without a ready user identity', async () => {
  const marker = path.join(rootDir, '.feishu-auth-not-ready');
  fs.writeFileSync(marker, 'fixture');
  try {
    const result = await persona(ownerA, 'POST', '/agent-a/channel-connect', { channel: 'feishu', root: rootDir });
    assert.equal(result.status, 200, JSON.stringify(result.json));
    assert.deepEqual(result.json, { status: 'needs-login', listening: false, needsLogin: true });
  } finally {
    fs.rmSync(marker, { force: true });
  }
});

test('dingtalk connect starts a listener and the persona view carries the binding', async () => {
  const result = await persona(ownerA, 'POST', '/agent-a/channel-connect', { root: rootDir });
  assert.equal(result.status, 200, JSON.stringify(result.json));
  assert.equal(result.json.channel, 'dingtalk');
  assert.equal(result.json.profile, 'corp1:user1');
  assert.equal(result.json.listening, true);
  assert.match(result.json.id, /^[0-9a-f]{32}$/);

  const view = await persona(ownerA, 'GET', '/agent-a');
  assert.equal(view.status, 200, JSON.stringify(view.json));
  assert.equal(view.json.channels.length, 1);
  assert.equal(view.json.channels[0].id, result.json.id);
  assert.equal(view.json.channels[0].listening, true);
  assert.equal(view.json.groupWorkActive, false);
});

test('dingtalk login reuses the discovered native package binary and reconnects', async () => {
  const result = await persona(ownerA, 'POST', '/agent-a/channel-login', { root: rootDir });
  assert.equal(result.status, 200, JSON.stringify(result.json));
  assert.equal(result.json.channel, 'dingtalk');
  assert.equal(result.json.profile, 'corp1:user1');
  assert.equal(result.json.listening, true);
});

test('channel-stop halts the listener and channel-start brings it back', async () => {
  const created = await persona(ownerA, 'POST', '/agent-a/channel-connect', { root: rootDir });
  const bindingId = created.json.id;

  const stopped = await persona(ownerA, 'POST', '/agent-a/channel-stop', { binding: bindingId });
  assert.equal(stopped.status, 200, JSON.stringify(stopped.json));
  assert.deepEqual(stopped.json, { ok: true });
  const viewAfterStop = await persona(ownerA, 'GET', '/agent-a');
  assert.equal(viewAfterStop.json.channels[0].listening, false);

  const restarted = await persona(ownerA, 'POST', '/agent-a/channel-start', { binding: bindingId });
  assert.equal(restarted.status, 200, JSON.stringify(restarted.json));
  assert.deepEqual(restarted.json, { ok: true });
  const viewAfterStart = await persona(ownerA, 'GET', '/agent-a');
  assert.equal(viewAfterStart.json.channels[0].listening, true);
});

// The `/messaging/*` management surface rides on the same binding store, so
// these tests run while agent-a's dingtalk binding occupies rootDir.
async function messaging(ownerKey, method, route, body, extra = {}) {
  const response = await fetch(`${rust.base}/messaging${route}`, {
    method,
    headers: headers(ownerKey, { ...(body ? { 'content-type': 'application/json' } : {}), ...extra }),
    body: body ? JSON.stringify(body) : undefined,
  });
  const json = await response.json().catch(() => ({}));
  return { status: response.status, json, response };
}

test('messaging config writes rules files (0600 on Unix) and reports the stored shape', async () => {
  const saved = await messaging(ownerA, 'POST', '/config', {
    root: rootDir,
    profile: 'corp1:user1',
    config: { version: 1, keywords: ['发布', '周报'], groups: [], knowledge: [], executor: 'auto', model: '' },
    prompt: '只回答公开知识问题。',
  });
  assert.equal(saved.status, 200, JSON.stringify(saved.json));
  // configure() stops an existing run first, exactly like Node.
  assert.equal(saved.json.enabled, false);
  assert.equal(saved.json.profile, 'corp1:user1');

  // Persona connects bind an agent, so the rules live in the agent-scoped
  // directory reported by the binding (Node's configure does the same).
  const rulesDir = path.join(rootDir, ...saved.json.rulesDir.split('/'));
  const config = JSON.parse(fs.readFileSync(path.join(rulesDir, 'config.json'), 'utf8'));
  assert.deepEqual(config.keywords, ['发布', '周报']);
  assert.equal(config.version, 1);
  assert.equal(config.executor, 'auto');
  assert.equal(fs.readFileSync(path.join(rulesDir, 'SKILL.md'), 'utf8'), '只回答公开知识问题。');
  // The daemon sets Unix permissions only on Unix; mode bits do not model Windows ACLs.
  if (process.platform !== 'win32') {
    for (const file of ['config.json', 'SKILL.md']) {
      assert.equal(fs.statSync(path.join(rulesDir, file)).mode & 0o777, 0o600, file);
    }
  }

  const listed = await messaging(ownerA, 'GET', `/config?root=${encodeURIComponent(rootDir)}`);
  assert.equal(listed.status, 200, JSON.stringify(listed.json));
  assert.equal(listed.json.bindings.length, 1);
  assert.deepEqual(listed.json.bindings[0].config.keywords, ['发布', '周报']);
  assert.equal(listed.json.bindings[0].prompt, '只回答公开知识问题。');
  assert.equal(listed.json.defaults.config.version, 1);
  assert.equal(typeof listed.json.defaults.prompt, 'string');

  const missing = await messaging(ownerA, 'GET', '/config?root=/definitely/not/here');
  assert.equal(missing.status, 400, JSON.stringify(missing.json));
  assert.equal(missing.json.error, 'Existing local second-brain directory required');
});

test('messaging profiles and groups project CLI output into identifier-only rows', async () => {
  const profiles = await messaging(ownerA, 'POST', '/profiles', { root: rootDir });
  assert.equal(profiles.status, 200, JSON.stringify(profiles.json));
  assert.equal(profiles.json.profiles.length, 1);
  assert.equal(profiles.json.profiles[0].id, 'corp1:user1');
  assert.equal(profiles.json.profiles[0].name, 'Acme / Tester');
  assert.equal(profiles.json.profiles[0].current, true);
  assert.equal(profiles.json.profiles[0].corpId, undefined);

  const groups = await messaging(ownerA, 'POST', '/groups', { root: rootDir, profile: 'corp1:user1' });
  assert.equal(groups.status, 200, JSON.stringify(groups.json));
  assert.equal(groups.json.groups.length, 51);
  assert.deepEqual(groups.json.groups.at(-1), { id: 'cidNew', name: '"A-朋友圈"' });
  const search = await messaging(ownerA, 'POST', '/groups', { root: rootDir, profile: 'corp1:user1', query: '群' });
  assert.equal(search.status, 200);
  assert.deepEqual(search.json.groups, [
    { id: 'cidG1', name: '研发群' },
    { id: 'cidG2', name: '客服群' },
  ]);
});

test('messaging start and stop drive the listener with conflict and switch guards', async () => {
  const config = await messaging(ownerA, 'GET', `/config?root=${encodeURIComponent(rootDir)}`);
  const bindingId = config.json.bindings[0].id;

  const started = await messaging(ownerA, 'POST', '/start', { id: bindingId });
  assert.equal(started.status, 200, JSON.stringify(started.json));
  assert.equal(started.json.listening, true);

  const stopped = await messaging(ownerA, 'POST', '/stop', { id: bindingId });
  assert.equal(stopped.status, 200, JSON.stringify(stopped.json));
  assert.equal(stopped.json.listening, false);

  const badSwitch = await messaging(ownerA, 'POST', '/start', { id: bindingId, switchFromRoot: '/elsewhere' });
  assert.equal(badSwitch.status, 409, JSON.stringify(badSwitch.json));
  assert.equal(badSwitch.json.code, 'CHANNEL_OCCUPIED');

  const badProfile = await messaging(ownerA, 'POST', '/config', {
    root: rootDir,
    profile: 'not-a-profile',
    config: { version: 1, keywords: [], groups: [], knowledge: [] },
    prompt: 'p',
  });
  assert.equal(badProfile.status, 400, JSON.stringify(badProfile.json));
  assert.equal(badProfile.json.error, 'Select a stable corpId:userId profile');
});

test('messaging routes enforce origin, worker gaps and the 404 contract', async () => {
  const status = await messaging(ownerA, 'GET', '/status');
  assert.equal(status.status, 200, JSON.stringify(status.json));
  assert.ok(Array.isArray(status.json.bindings));
  assert.equal(status.response.headers.get('cache-control'), 'no-store');
  assert.equal(status.response.headers.get('referrer-policy'), 'no-referrer');

  const evil = await fetch(`${rust.base}/messaging/status`, {
    headers: { origin: 'https://evil.example', 'x-agent-owner': ownerA },
  });
  assert.equal(evil.status, 403);
  assert.equal((await evil.json()).error, 'Messaging Origin rejected');

  const worker = await fetch(`${rust.base}/messaging/worker`, {
    headers: headers(ownerA),
  });
  assert.equal(worker.status, 422);
  assert.equal((await worker.json()).code, 'UNSUPPORTED_FEATURE');

  const unknown = await messaging(ownerA, 'POST', '/nonsense', {});
  assert.equal(unknown.status, 404, JSON.stringify(unknown.json));
  assert.equal(unknown.json.error, 'Messaging route not found');
});

test('messaging events streams the initial status frame and reacts to persistence writes', async () => {
  const controller = new AbortController();
  const events = await fetch(`${rust.base}/messaging/events`, {
    headers: headers(ownerA),
    signal: controller.signal,
  });
  assert.equal(events.status, 200);
  assert.match(events.headers.get('content-type'), /^text\/event-stream/);

  const reader = events.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  const readFrame = async () => {
    for (;;) {
      const index = buffer.indexOf('\n\n');
      if (index >= 0) {
        const frame = buffer.slice(0, index);
        buffer = buffer.slice(index + 2);
        return frame;
      }
      const { value, done } = await reader.read();
      if (done) throw new Error('SSE stream closed early');
      buffer += decoder.decode(value, { stream: true });
    }
  };

  const first = await readFrame();
  assert.match(first, /^event: status\ndata: /);
  const payload = (frame) => JSON.parse(frame.slice(frame.indexOf('data: ') + 6));
  assert.ok(Array.isArray(payload(first).bindings));

  // A stop persists the binding, so the stream must push a fresh frame.
  const config = await messaging(ownerA, 'GET', `/config?root=${encodeURIComponent(rootDir)}`);
  const stopped = await messaging(ownerA, 'POST', '/stop', { id: config.json.bindings[0].id });
  assert.equal(stopped.status, 200, JSON.stringify(stopped.json));
  const second = await readFrame();
  assert.match(second, /^event: status\ndata: /);
  assert.equal(payload(second).bindings[0].listening, false);

  controller.abort();
});

test('connecting another root on the occupied channel returns the conflict payload, then the switch lands', async () => {
  const root2 = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'kp-channel-root2-')));
  roots.push(root2);
  await persona(ownerB, 'POST', '', { id: 'agent-b', name: 'B', prompt: 'p', root: root2 });
  const conflict = await persona(ownerB, 'POST', '/agent-b/channel-connect', { root: root2 });
  assert.equal(conflict.status, 409, JSON.stringify(conflict.json));
  assert.equal(conflict.json.code, 'CHANNEL_OCCUPIED');
  assert.equal(conflict.json.occupiedRoot, rootDir);
  assert.equal(conflict.json.requestedRoot, root2);
  assert.equal(conflict.json.confirmationRequired, true);

  const switched = await persona(ownerB, 'POST', '/agent-b/channel-connect', { root: root2, switchFromRoot: rootDir });
  assert.equal(switched.status, 200, JSON.stringify(switched.json));
  assert.equal(switched.json.listening, true);
  const viewB = await persona(ownerB, 'GET', '/agent-b');
  assert.equal(viewB.json.channels.length, 1);
  assert.equal(viewB.json.channels[0].listening, true);
});

test('inbox actions and manual replies validate ownership and inputs', async () => {
  const view = await persona(ownerA, 'GET', '/agent-a');
  const bindingId = view.json.channels[0].id;

  const unknownAction = await persona(ownerA, 'POST', '/agent-a/inbox', { binding: bindingId, conversation: '', action: '' });
  assert.equal(unknownAction.status, 400, JSON.stringify(unknownAction.json));

  const read = await persona(ownerA, 'POST', '/agent-a/inbox', { binding: bindingId, conversation: '', action: 'read' });
  assert.equal(read.status, 200, JSON.stringify(read.json));
  assert.deepEqual(read.json, { ok: true });

  const invalidReply = await persona(ownerA, 'POST', '/agent-a/reply', { binding: bindingId, conversation: 'c1', requestId: 'r1', text: '  ' });
  assert.equal(invalidReply.status, 400, JSON.stringify(invalidReply.json));
  assert.equal(invalidReply.json.error, 'Invalid reply');

  // Another owner cannot act on a binding it does not own.
  const foreign = await persona(ownerB, 'POST', '/agent-b/inbox', { binding: bindingId, conversation: '', action: 'read' });
  assert.equal(foreign.status, 400, JSON.stringify(foreign.json));
});

test('feishu connects, polls, reuses a binding, restarts and switches only after explicit confirmation', async () => {
  const [brainA, brainB] = ['a', 'b'].map(suffix => {
    const root = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), `kp-feishu-${suffix}-`)));
    roots.push(root);
    fs.writeFileSync(path.join(root, '.feishu-ready'), 'fixture');
    return root;
  });
  for (const [owner, id, root] of [[ownerA, 'feishu-a', brainA], [ownerA, 'feishu-peer', brainA], [ownerB, 'feishu-b', brainB]]) {
    const saved = await persona(owner, 'POST', '', { id, name: id, prompt: 'fixture', root });
    assert.equal(saved.status, 200, JSON.stringify(saved.json));
  }
  const connect = (owner, id, root, extra = {}) => persona(owner, 'POST', `/${id}/channel-connect`, { channel: 'feishu', root, ...extra });
  const assertConflict = (result, occupiedRoot, requestedRoot) => {
    assert.equal(result.status, 409, JSON.stringify(result.json));
    assert.deepEqual(result.json, {
      error: `Feishu CLI is already occupied by ${occupiedRoot}. Switch to ${requestedRoot}?`,
      code: 'CHANNEL_OCCUPIED', channel: 'feishu', occupiedRoot, requestedRoot, confirmationRequired: true,
    });
  };
  const readBinding = async (owner, id, bindingId) => {
    const view = await persona(owner, 'GET', `/${id}`);
    assert.equal(view.status, 200, JSON.stringify(view.json));
    const binding = view.json.channels.find(row => row.id === bindingId);
    assert.ok(binding, JSON.stringify(view.json));
    return binding;
  };
  const waitForPoll = async (owner, bindingId, after = 0) => {
    const deadline = Date.now() + 5_000;
    for (;;) {
      const status = await messaging(owner, 'GET', '/status');
      assert.equal(status.status, 200, JSON.stringify(status.json));
      const binding = status.json.bindings.find(row => row.id === bindingId);
      assert.ok(binding, JSON.stringify(status.json));
      if (binding.lastPollAt > after && binding.status === 'listening') return binding;
      assert.ok(Date.now() < deadline, JSON.stringify(binding));
      await new Promise(resolve => setTimeout(resolve, 25));
    }
  };

  // The initial failed login reserved rootDir. A retry from another brain must
  // preserve the structured conflict so older clients can compare and switch.
  assertConflict(await connect(ownerA, 'feishu-a', brainA), rootDir, brainA);
  assertConflict(await connect(ownerA, 'feishu-a', brainA, { switchFromRoot: '/stale-root' }), rootDir, brainA);
  const connected = await connect(ownerA, 'feishu-a', brainA, { switchFromRoot: rootDir });
  assert.equal(connected.status, 200, JSON.stringify(connected.json));
  assert.equal(connected.json.channel, 'feishu');
  assert.equal(connected.json.root, brainA);
  assert.equal(connected.json.profile, 'cli_fixture:ou_fixture');
  assert.equal(connected.json.accountConnected, true);
  assert.equal(connected.json.listening, true);
  assert.equal(connected.json.transport, 'polling');
  assert.equal(connected.json.pollIntervalMs, 600_000);
  assert.match(connected.json.id, /^[0-9a-f]{32}$/);
  const bindingId = connected.json.id;
  const firstPoll = await waitForPoll(ownerA, bindingId);

  const repeated = await connect(ownerA, 'feishu-a', brainA);
  assert.equal(repeated.status, 200, JSON.stringify(repeated.json));
  assert.equal(repeated.json.id, bindingId);
  const shared = await connect(ownerA, 'feishu-peer', brainA);
  assert.equal(shared.status, 200, JSON.stringify(shared.json));
  assert.equal(shared.json.id, bindingId);
  const bindings = await messaging(ownerA, 'GET', '/status');
  assert.equal(bindings.json.bindings.filter(row => row.channel === 'feishu' && row.root === brainA).length, 1);

  const stopped = await persona(ownerA, 'POST', '/feishu-a/channel-stop', { binding: bindingId });
  assert.equal(stopped.status, 200, JSON.stringify(stopped.json));
  assert.equal((await readBinding(ownerA, 'feishu-a', bindingId)).listening, false);
  const started = await persona(ownerA, 'POST', '/feishu-a/channel-start', { binding: bindingId });
  assert.equal(started.status, 200, JSON.stringify(started.json));
  assert.equal((await readBinding(ownerA, 'feishu-a', bindingId)).listening, true);
  await waitForPoll(ownerA, bindingId, firstPoll.lastPollAt);

  assertConflict(await connect(ownerB, 'feishu-b', brainB), brainA, brainB);
  assertConflict(await connect(ownerB, 'feishu-b', brainB, { switchFromRoot: rootDir }), brainA, brainB);
  assert.equal((await readBinding(ownerA, 'feishu-a', bindingId)).listening, true);
  const switched = await connect(ownerB, 'feishu-b', brainB, { switchFromRoot: brainA });
  assert.equal(switched.status, 200, JSON.stringify(switched.json));
  assert.equal(switched.json.root, brainB);
  assert.equal(switched.json.listening, true);
  await waitForPoll(ownerB, switched.json.id);
  const oldBinding = await readBinding(ownerA, 'feishu-a', bindingId);
  assert.equal(oldBinding.listening, false);
  assert.equal(oldBinding.enabled, false);
  assert.equal(oldBinding.status, 'stopped');
  assertConflict(await connect(ownerA, 'feishu-a', brainA, { switchFromRoot: rootDir }), brainB, brainA);
  assert.equal((await readBinding(ownerB, 'feishu-b', switched.json.id)).listening, true);
});
