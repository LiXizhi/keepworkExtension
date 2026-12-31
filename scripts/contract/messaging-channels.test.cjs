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

test('DingTalk enterprises authorize separately, listen in parallel and survive restarts', async t => {
  const home = h.isolatedHome();
  roots.push(home);
  const root = path.join(fs.realpathSync.native(home), 'brain');
  fs.mkdirSync(root);
  const marker = key => path.join(root, '.dws-' + key);
  fs.writeFileSync(marker('multi'), '1');
  const env = {
    KEEPWORK_DWS_PATH: dws, KEEPWORK_CLI_BIN: '', KEEPWORK_FIXTURE_REQUIRE_NO_CONSOLE: '1',
    PATH: path.dirname(dws), Path: path.dirname(dws), APPDATA: path.join(home, 'appdata'),
    npm_config_prefix: '', NPM_CONFIG_PREFIX: '',
  };
  let daemon = await h.startRust({ home, env });
  t.after(() => daemon.stop());
  const restart = async () => {
    await daemon.stop();
    // Keep the same Origin, which is part of the persona owner identity.
    daemon = await h.startRust({ home, env, port: daemon.port });
  };
  const agent = '/agents/personas/multi';
  async function request(route, body, status = 200) {
    const response = await fetch(daemon.base + route, {
      method: body ? 'POST' : 'GET',
      headers: { origin: daemon.base, 'x-agent-owner': ownerA, 'content-type': 'application/json' },
      body: body ? JSON.stringify(body) : undefined,
      // A second start must never wait for the first enterprise to stop.
      signal: AbortSignal.timeout(10_000),
    });
    const value = await response.json();
    assert.equal(response.status, status, route + ' ' + JSON.stringify(value));
    assert.doesNotMatch(JSON.stringify(value), /private-fixture-detail/);
    return value;
  }
  async function eventually(check) {
    const deadline = Date.now() + 10_000;
    for (;;) {
      try { await check(); return; }
      catch (error) {
        if (error.code !== 'ERR_ASSERTION' || Date.now() >= deadline) throw error;
        await new Promise(resolve => setTimeout(resolve, 50));
      }
    }
  }
  const profiles = ['corp1:user1', 'corp2:user2'];
  const authorize = (body = {}, status) => request(agent + '/dingtalk-authorize', body, status);
  const status = async () => (await request('/messaging/status')).bindings;
  const pid = n => fs.readFileSync(marker('pid-' + n), 'utf8');
  const states = async (...enabled) => {
    const rows = await status();
    assert.deepEqual(rows.map(b => [b.profile, b.autoReply, b.listening]),
      enabled.map((value, i) => [profiles[i], value, value]));
  };

  // Preserve the old single-account connection contract, including preexisting
  // root rules. The second enterprise must be offered clean defaults instead.
  await request('/agents/personas', { id: 'multi', name: 'Tester', root, prompt: 'fixture' });
  fs.mkdirSync(path.join(root, 'a-only'));
  const first = {
    root, channel: 'dingtalk', profile: profiles[0], prompt: 'A only',
    config: { version: 1, groups: ['cid1'], keywords: ['A'], knowledge: ['a-only'], executor: 'auto', model: '' },
  };
  const initial = await request('/messaging/config', first);
  await request(agent + '/bind', { binding: initial.id });
  const a = await request(agent + '/channel-connect', { root });
  assert.equal(a.profile, profiles[0]);
  assert.equal((await request(agent + '/channel-connect', { root })).id, a.id);
  const firstPid = pid(1);
  const options = await request(agent + '/messaging-options');
  assert.equal(options.dingtalkMultiAccountVersion, 1);
  const defaults = options.dingtalkNewAccountDefaults;
  assert.deepEqual(defaults.config, { version: 1, groups: [], keywords: [], knowledge: [], executor: 'auto', model: '' });
  assert.ok(defaults.prompt && defaults.prompt !== first.prompt);

  await authorize({ profile: profiles[1] }, 400);
  assert.equal(fs.existsSync(marker('last-login')), false);
  fs.writeFileSync(marker('cancel'), '1');
  await authorize({}, 400);
  fs.unlinkSync(marker('cancel'));
  await states(true);
  const result = await authorize();
  assert.deepEqual(result.added, [profiles[1]]);
  assert.deepEqual(result.profiles.map(p => [p.id, p.name, p.current]), [
    [profiles[0], 'Acme / Tester', true], [profiles[1], 'Beta / Tester', false],
  ]);
  assert.equal(fs.readFileSync(marker('last-login'), 'utf8'), 'new');
  assert.deepEqual((await authorize()).added, []);
  await states(true);
  assert.equal(fs.existsSync(marker('pid-2')), false);
  assert.equal(pid(1), firstPid);
  for (const [i, profile] of profiles.entries()) {
    const groups = await request('/messaging/groups', { root, profile, query: 'Group' });
    assert.deepEqual(groups.groups, [{ id: 'cid' + (i + 1), name: 'Group ' + (i + 1) }]);
  }

  const second = { root, channel: 'dingtalk', profile: profiles[1], ...defaults };
  const b = await request('/messaging/config', second);
  assert.notEqual(b.id, a.id);
  await request(agent + '/bind', { binding: b.id });
  await states(true, false);
  assert.deepEqual((await status()).map(row => [row.agentId, row.root, row.profile]),
    profiles.map(profile => ['multi', root, profile]));
  assert.equal((await request(agent)).channels.length, 2);
  // A legacy client without a selector must not silently start either account.
  await request(agent + '/channel-connect', { root }, 400);
  await request(agent + '/channel-login', { root }, 400);
  await states(true, false);
  // The current settings drawer uses the persona-specific responder route.
  const { session } = await h.mcpInitialize(daemon.base);
  const presence = await fetch(daemon.base + '/aichat/presence', {
    method: 'POST',
    headers: { origin: daemon.base, 'mcp-session-id': session, 'content-type': 'application/json' },
    body: JSON.stringify({ owner: ownerA, url: daemon.base + '/AIChat.html', token: 'test-only', baseURL: daemon.base }),
  });
  assert.equal(presence.status, 200);
  await request(agent + '/dingtalk-start', { binding: b.id, profile: profiles[0] }, 400);
  await states(true, false);
  const started = await request(agent + '/dingtalk-start', { binding: b.id, profile: profiles[1] });
  assert.equal(started.listening, true);
  assert.equal(started.id, b.id);
  await states(true, true);
  assert.deepEqual((await authorize({ profile: profiles[1] })).added, []);
  assert.equal(fs.readFileSync(marker('last-login'), 'utf8'), profiles[1]);
  await states(true, true);
  assert.equal(pid(1), firstPid);
  assert.notEqual(pid(1), pid(2));

  await request('/messaging/config', { ...second, prompt: 'B only' });
  await states(true, false);
  const { bindings } = await request('/messaging/config?root=' + encodeURIComponent(root));
  assert.notEqual(bindings[0].rulesDir, bindings[1].rulesDir);
  assert.deepEqual(bindings[0].config, first.config);
  assert.equal(bindings[0].prompt, first.prompt);
  assert.equal(bindings[1].prompt, 'B only');
  await request('/messaging/start', { id: b.id });
  await states(true, true);
  assert.equal(pid(1), firstPid);

  // Only B has a stale IM subscription. Passive recovery must neither
  // delete it nor leave B enabled with a retry timer across restarts.
  fs.writeFileSync(marker('stale'), '1');
  await restart();
  await eventually(() => states(true, false));
  const paused = (await status()).find(row => row.id === b.id);
  assert.equal(paused.status, 'stopped');
  assert.equal(paused.nextRetryAt, null);
  assert.equal(fs.existsSync(marker('stale')), true);
  await restart();
  await eventually(() => states(true, false));
  const healthyPid = pid(1);
  await request(agent + '/channel-start', { binding: b.id });
  await states(true, true);
  assert.equal(pid(1), healthyPid);
  assert.equal(fs.existsSync(marker('stale')), false);

  await restart();
  await eventually(() => states(true, true));
  const secondPid = pid(2);

  // Deliver one ordinary event to each consumer and deliberately misroute an
  // event through the other enterprise. Duplicate IDs in unrelated groups
  // must stay local to each account. A shared group @ delivered to both is
  // ambiguous and needs human attention, without generating a reply.
  const inbox = async (id, conversation) =>
    (await request(agent + '/inbox?binding=' + id + '&conversation=' + conversation)).messages;
  const event = {
    type: 'user_im_message_receive_group', sender_open_dingtalk_id: 'peer',
    create_time: Date.now(), message_id: 'same-id', content: 'ordinary',
  };
  for (const n of [1, 2]) {
    const local = { ...event, corp_id: 'corp' + n, conversation_id: 'cid' + n };
    const events = [
      { ...local, corp_id: 'corp' + (3 - n), message_id: 'wrong-enterprise' },
      local, local,
      { ...local, type: 'user_im_message_receive_at', conversation_id: 'shared', message_id: 'shared-id' },
    ];
    const file = marker('events-' + n);
    fs.writeFileSync(file + '.tmp', events.map(e => JSON.stringify(e) + '\n').join(''));
    fs.renameSync(file + '.tmp', file);
  }
  await eventually(async () => {
    const [left, right] = await Promise.all([inbox(a.id, 'shared'), inbox(b.id, 'shared')]);
    assert.ok([...left, ...right].some(row => row.needsAttention));
    assert.ok((await status()).some(row => row.recent.some(r => r.reason === 'ambiguous-enterprise')));
  });
  for (const [i, row] of [a, b].entries()) {
    assert.deepEqual((await inbox(row.id, 'cid' + (i + 1))).map(m => m.id), ['same-id']);
    assert.deepEqual(await inbox(row.id, 'cid' + (2 - i)), []);
  }

  await request(agent + '/channel-stop', { binding: a.id });
  await states(false, true);
  assert.equal(pid(2), secondPid);
  await restart();
  await eventually(() => states(false, true));
  const sameCompany = await request('/messaging/config', { ...second, profile: 'corp2:another' });
  const conflict = await request('/messaging/start', { id: sameCompany.id }, 409);
  assert.equal(conflict.code, 'CHANNEL_OCCUPIED');
  assert.equal(conflict.confirmationRequired, false);
  assert.deepEqual((await status()).filter(row => row.listening).map(row => row.id), [b.id]);
  assert.equal(fs.existsSync(marker('unexpected-write')), false);
});

test('DingTalk brain move keeps multiple companies and inboxes; fresh switch archives without listening', async t => {
  const home = h.isolatedHome();
  roots.push(home);
  const dir = name => {
    const root = path.join(fs.realpathSync.native(home), name);
    fs.mkdirSync(root);
    for (const key of ['multi', 'second']) fs.writeFileSync(path.join(root, '.dws-' + key), '1');
    return root;
  };
  const from = dir('original'), to = dir('moved'), fresh = dir('unrelated');
  const env = {
    KEEPWORK_DWS_PATH: dws, KEEPWORK_CLI_BIN: '', KEEPWORK_FIXTURE_REQUIRE_NO_CONSOLE: '1',
    PATH: path.dirname(dws), Path: path.dirname(dws), APPDATA: path.join(home, 'appdata'),
    npm_config_prefix: '', NPM_CONFIG_PREFIX: '',
  };
  let daemon = await h.startRust({ home, env });
  t.after(() => daemon.stop());
  const agent = '/agents/personas/default-persona';
  async function request(route, body, status = 200, extra = {}) {
    const response = await fetch(daemon.base + route, {
      method: body ? 'POST' : 'GET',
      headers: { origin: daemon.base, 'x-agent-owner': ownerA, 'content-type': 'application/json', ...extra },
      body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(20_000),
    });
    const value = await response.json();
    assert.equal(response.status, status, route + ' ' + JSON.stringify(value));
    return value;
  }
  const login = async () => {
    const { session } = await h.mcpInitialize(daemon.base);
    await request('/aichat/presence', { owner:ownerA, url:daemon.base + '/AIChat.html',
      token:'test-only', baseURL:daemon.base }, 200, { 'mcp-session-id': session });
  };
  const persona = root => request('/agents/personas', { id:'default-persona', name:'Mover', root });
  const plan = async () => (await request(agent + '/messaging-options')).dingtalkBrainConflict;
  const change = (review, mode, status) => request(agent + '/dingtalk-brain', {
    fromRoot:review.fromRoot, toRoot:review.toRoot, revision:review.revision, mode,
  }, status);
  await login();
  await persona(from);
  const ids = [];
  for (const n of [1, 2]) {
    const row = await request('/messaging/config', {
      root:from, channel:'dingtalk', profile:'corp'+n+':user'+n, prompt:'enterprise-'+n,
      config:{ version:1, groups:['cid'+n], keywords:[], knowledge:[] },
    });
    ids.push(row.id);
    await request(agent + '/bind', { binding:row.id });
  }
  await request('/messaging/start', {id:ids[0]});
  assert.equal(await plan(), null);
  const eventFile = path.join(from, '.dws-events-1');
  const incoming = {type:'user_im_message_receive_group',sender_open_dingtalk_id:'peer',corp_id:'corp1',
    create_time:Date.now(), message_id:'before-move',conversation_id:'cid1',content:'ordinary'};
  fs.writeFileSync(eventFile + '.tmp', JSON.stringify(incoming)+'\n');
  fs.renameSync(eventFile + '.tmp',eventFile);
  const inbox = async () => (await request(agent+'/inbox?binding='+ids[0]+'&conversation=cid1')).messages.map(m=>m.id);
  const receivedBy = Date.now()+10000;
  while (!(await inbox()).length && Date.now()<receivedBy) await new Promise(resolve=>setTimeout(resolve,50));
  assert.deepEqual(await inbox(),['before-move']);
  const snapshot = await persona(to);
  const review = await plan();
  assert.deepEqual(snapshot.dingtalkBrainConflict, review);
  assert.deepEqual((await request('/agents/personas')).agents[0].dingtalkBrainConflict, review);
  assert.deepEqual([review.fromRoot,review.toRoot,review.count,review.enabledCount,review.canMigrate],
    [from,to,2,1,true]);
  await change({...review, toRoot:fresh}, 'migrate', 400);
  await change({...review, revision:'stale'}, 'fresh', 400);
  await change(review, 'unknown', 400);
  assert.equal((await request('/messaging/status')).bindings.filter(b=>b.listening).length, 1);
  const moved = await change(review, 'migrate');
  assert.deepEqual(moved,{mode:'migrate',count:2,enabledCount:1,listeningCount:1,warning:''});
  assert.equal(await plan(), null);
  await change(review, 'migrate', 400);
  assert.deepEqual(await inbox(),['before-move']);
  const settings = async () => (await request('/messaging/config?root='+encodeURIComponent(to))).bindings;
  const rows = await settings();
  assert.deepEqual(rows.map(b=>[b.id,b.root,b.prompt,b.listening]),
    [[ids[0],to,'enterprise-1',true],[ids[1],to,'enterprise-2',false]]);
  assert.equal((await request('/messaging/config', {...rows[1], prompt:'updated'})).id, ids[1]);
  assert.equal((await settings()).length, 2);
  await daemon.stop();
  daemon = await h.startRust({ home, env, port:daemon.port });
  await login();
  const deadline = Date.now()+10000;
  while (!(await settings()).some(b=>b.listening) && Date.now()<deadline)
    await new Promise(resolve=>setTimeout(resolve,50));
  assert.deepEqual((await settings()).map(b=>[b.id,b.root,b.listening]), [[ids[0],to,true],[ids[1],to,false]]);
  assert.deepEqual(await inbox(),['before-move']);
  await persona(fresh);
  await change(await plan(), 'fresh');
  await request(agent+'/inbox?binding='+ids[0]+'&conversation=cid1', undefined, 400);
  assert.equal(await plan(), null);
  assert.deepEqual((await request(agent)).channels, []);
  assert.ok((await settings()).every(b=>b.root===to && !b.autoReply && !b.listening));
  assert.equal(fs.existsSync(path.join(fresh,'.github')), false);
  assert.equal((await request('/messaging/profiles',{root:fresh})).profiles.length, 2);
  for (const root of [from,to,fresh]) assert.equal(fs.existsSync(path.join(root,'.dws-unexpected-write')),false);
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
      // A machine-wide dws.exe in an npm/nvm prefix must not read a real
      // user's profiles ahead of this fixture's vendored binary.
      LOCALAPPDATA: cliDir, ProgramFiles: cliDir, NVM_HOME: cliDir, NVM_SYMLINK: cliDir,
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
  assert.equal(connected.json.feishuEventReady, false);
  assert.match(connected.json.id, /^[0-9a-f]{32}$/);
  const bindingId = connected.json.id;
  const firstPoll = await waitForPoll(ownerA, bindingId);
  const options = await persona(ownerA, 'GET', '/feishu-a/messaging-options');
  assert.equal(options.json.feishuPublicBrainVersion, 1);
  const inventory = await messaging(ownerA, 'GET', '/config?root=' + encodeURIComponent(brainA));
  const saved = inventory.json.bindings.find(row => row.id === bindingId).config;
  assert.deepEqual(saved.feishuExcludedDirectories, []);
  assert.deepEqual(saved.knowledge, []);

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
