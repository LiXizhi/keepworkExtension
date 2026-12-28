const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const { once } = require('node:events');
const { appendFileSync, constants, copyFileSync, mkdtempSync, mkdirSync, readFileSync, rmSync, realpathSync, symlinkSync, writeFileSync } = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const h = require('./harness.cjs');

test('named Codex accounts isolate login, discovery and persisted session execution', async (t) => {
  const directory = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), 'kp-codex-accounts-')));
  const root = path.join(directory, 'workspace');
  const defaultHome = path.join(directory, 'default-codex-home');
  mkdirSync(root);
  mkdirSync(defaultHome);
  const log = path.join(directory, 'rpc.log');
  const appData = path.join(directory, process.platform === 'darwin' ? 'Library/Application Support' : 'app-data');
  const env = {
    APPDATA: appData,
    XDG_DATA_HOME: appData,
    CODEX_HOME: defaultHome,
    OPENAI_API_KEY: 'fixture-inherited-key',
    KEEPWORK_CODEX_ACCOUNT_FIXTURE: '1',
    KEEPWORK_CODEX_PATH: path.join(__dirname, 'fixtures', 'codex-agent-cli.cjs'),
    KEEPWORK_AGENT_FIXTURE_LOG: log,
    KEEPWORK_MCP_ROOT: root,
  };
  let daemon, token;
  const owner = 'fixture-owner-'.padEnd(40, 'a');
  const start = async () => {
    daemon = await h.startRust({ env, home: directory, port: daemon?.port, requireAuth: true });
    token = readFileSync(path.join(directory, '.keepwork-mcp', 'token'), 'utf8').trim();
  };
  t.after(async () => {
    await daemon?.stop();
    rmSync(directory, { recursive: true, force: true });
  });
  const request = async (route, data, extra = {}) => {
    const response = await fetch(daemon.base + '/agents/' + route, {
      method: data === undefined ? 'GET' : 'POST',
      headers: {
        origin: daemon.base, 'x-agent-owner': owner,
        authorization: `Bearer ${token}`, 'content-type': 'application/json', ...extra,
      },
      body: data === undefined ? undefined : JSON.stringify(data),
      signal: AbortSignal.timeout(10_000),
    });
    return { status: response.status, body: await response.json() };
  };
  const ok = async (...args) => {
    const response = await request(...args);
    assert.equal(response.status, 200, JSON.stringify(response.body));
    return response.body;
  };
  const calls = () => readFileSync(log, 'utf8').trim().split('\n').map(JSON.parse);
  const session = (conversationId, accountId) => ({ backend: 'codex', conversationId, roots: [root], accountId });

  await start();
  assert.equal(daemon.health.agentAccountApi, 'codex-profiles-v1');
  assert.equal(daemon.health.agentNativeAccountApi, 'codex-profiles-v1');
  const empty = await ok('codex/accounts');
  assert.deepEqual(empty, { accounts: [{ id: 'default', name: '默认' }] });
  assert.equal((await request('codex/accounts', undefined, { authorization: '' })).status, 401);
  assert.equal((await request('codex/accounts', undefined, { origin: 'https://untrusted.invalid' })).status, 403);
  const business = await ok('codex/accounts', { name: ' Business ' });
  const personal = await ok('codex/accounts', { name: 'Personal' });
  assert.equal(business.name, 'Business');
  assert.notEqual(business.id, personal.id);
  assert.deepEqual(Object.keys(business).sort(), ['id', 'name']);
  assert.deepEqual(await ok('codex/accounts'), { accounts: [...empty.accounts, business, personal] });
  assert.equal((await request('codex/accounts', { name: 'Business' })).status, 400);
  assert.equal((await request('codex/accounts', { name: 'Invalid', path: defaultHome })).status, 400);
  assert.equal((await request('codex/accounts', { name: 'A\u0000B' })).status, 400);
  const foreign = { 'x-agent-owner': 'fixture-owner-'.padEnd(40, 'b') };
  assert.deepEqual(await ok('codex/accounts', undefined, foreign), empty);
  const probe = (id) => 'backends?backend=codex&accountId=' + encodeURIComponent(id);
  assert.equal((await request(probe(business.id), undefined, foreign)).status, 400);
  assert.equal((await request(probe('../default-codex-home'))).status, 400);
  assert.equal((await request('backends?backend=claude&accountId=' + business.id)).status, 422);
  assert.equal((await request('codex/accounts/' + business.id + '/login', {}, foreign)).status, 400);
  assert.equal((await request('account-sessions', session('missing-account'))).status, 400);
  assert.equal((await request('account-sessions', session('foreign-account', business.id), foreign)).status, 400);
  assert.deepEqual(await ok('codex/accounts/' + business.id + '/login', {}), { url: 'https://auth.openai.com/fixture' });
  const businessProbe = (await ok(probe(business.id))).codex;
  const personalProbe = (await ok(probe(personal.id))).codex;
  assert.equal(businessProbe.accountId, business.id);
  assert.equal(personalProbe.accountId, personal.id);
  assert.equal(businessProbe.authenticated, true);
  assert.ok(businessProbe.models.length);
  const businessHome = calls().find(row => row.method === 'account/login/start').codexHome;
  const personalHome = calls().filter(row => row.method === 'account/read').at(-1).codexHome;
  const ownerDirectory = createHash('sha256').update(`${daemon.base}\0${owner}`).digest('hex');
  for (const [id, home] of [[business.id, businessHome], [personal.id, personalHome]]) {
    const relativeHome = path.relative(directory, realpathSync.native(home));
    assert.equal(relativeHome, path.join('.keepwork-mcp', 'codex-accounts-v1', ownerDirectory, id, 'home'));
    const scoped = calls().filter(row => row.codexHome === home);
    assert.ok(scoped.every(row => !row.inheritedKey && row.args.includes('cli_auth_credentials_store="file"')));
  }

  const ordinary = await ok('sessions', session('legacy-default'));
  assert.equal(ordinary.accountId, undefined);
  assert.equal(calls().filter(row => row.method === 'thread/start').at(-1).codexHome, defaultHome);
  assert.equal((await request('account-sessions/' + ordinary.id)).status, 400);
  const work = await ok('account-approval-sessions', { ...session('work-context', business.id), approvalMode: 'on-request' });
  const other = await ok('account-sessions', session('other-context', personal.id));
  assert.equal(work.accountId, business.id);
  assert.equal(other.accountId, personal.id);
  assert.equal((await request('account-sessions', session('other-context', business.id))).status, 400);
  assert.equal((await request(probe(business.id) + '&sessionId=' + other.id)).status, 400);
  assert.equal((await request('native-codex/' + work.threadId)).status, 400);
  assert.equal((await ok('account-sessions/' + other.id)).accountId, personal.id);
  assert.equal((await request('account-sessions/' + work.id + '/turns', { requestId: 'foreign-turn', text: 'foreign' }, foreign)).status, 400);
  assert.deepEqual(calls().filter(row => row.method === 'thread/start').slice(-2).map(row => row.codexHome), [businessHome, personalHome]);

  await daemon.stop();
  await start();
  assert.deepEqual(await ok('codex/accounts'), { accounts: [...empty.accounts, business, personal] });
  const turn = await ok('account-sessions/' + work.id + '/approval-turns', { requestId: 'resume-work', text: 'Continue', approvalMode: 'on-request' });
  assert.equal(turn.session.accountId, business.id);
  assert.equal(calls().findLast(row => row.method === 'thread/resume' && row.params.threadId === work.threadId).codexHome, businessHome);
  assert.equal(calls().findLast(row => row.method === 'turn/start' && row.params.threadId === work.threadId).codexHome, businessHome);
  assert.equal((await ok('account-sessions/' + other.id)).accountId, personal.id);

  // Retargeting the stored profile must never cause default credentials to be used.
  if (process.platform !== 'win32') {
    rmSync(personalHome, { recursive: true });
    symlinkSync(defaultHome, personalHome, 'dir');
    const count = calls().length;
    assert.equal((await request(probe(personal.id))).status, 400);
    assert.equal((await request('codex/accounts/' + personal.id + '/login', {})).status, 400);
    assert.equal((await request('account-sessions', session('retargeted-account', personal.id))).status, 400);
    assert.equal(calls().slice(count).some(row => ['account/read', 'account/login/start', 'thread/start'].includes(row.method)), false);
  }

  // Match the legacy GrokX roster on disk. The Rust tests cover current SQLite/WAL discovery.
  const grokx = path.join(appData, 'com.chenliao.grokx');
  const grokxHome = path.join(grokx, 'cli-accounts', 'codex', 'a123');
  mkdirSync(grokxHome, { recursive: true });
  const roster = path.join(grokx, 'state.json');
  const writeRoster = (accounts) => writeFileSync(roster, JSON.stringify({ settings: { agentAccounts: { codex: accounts } } }));
  writeRoster([{ id: 'a123', label: 'Boss' }]);

  const shared = (await ok('codex/accounts')).accounts.find(row => row.name === 'Boss (GrokX)');
  assert.match(shared.id, /^grokx-[0-9a-f]{32}$/);
  assert.equal((await request(probe('a123'))).status, 400);
  assert.equal((await request(probe(shared.id), undefined, foreign)).status, 400);
  const foreignProfile = (await ok('codex/accounts', undefined, foreign)).accounts[1];
  assert.notEqual(foreignProfile.id, shared.id);
  const status = (await ok(probe(shared.id))).codex;
  assert.equal(status.accountId, shared.id);
  assert.equal(status.account.email, 'fixture@example.invalid');
  assert.deepEqual(await ok('codex/accounts/' + shared.id + '/login', {}), { url: 'https://auth.openai.com/fixture' });
  const sharedSession = await ok('account-sessions', session('grokx-context', shared.id));
  assert.equal(sharedSession.accountId, shared.id);
  const expectedGrokxHome = realpathSync.native(grokxHome);
  const assertGrokxHome = (call) => assert.equal(path.relative(expectedGrokxHome, realpathSync.native(call.codexHome)), '');
  for (const method of ['account/read', 'account/login/start', 'thread/start']) {
    assertGrokxHome(calls().findLast(row => row.method === method));
  }

  const nativeCatalog = 'account-native-codex/' + shared.id;
  const nativeThread = nativeCatalog + '/native-fixture-one';
  const beforeHistory = calls().length;
  assert.equal((await request(nativeCatalog, undefined, { authorization: '' })).status, 401);
  assert.equal((await request(nativeCatalog, undefined, { origin: 'https://untrusted.invalid' })).status, 403);
  assert.equal((await request('account-native-codex/default')).status, 400);
  assert.equal((await request(nativeCatalog, undefined, foreign)).status, 400);
  assert.equal((await request(nativeCatalog + '/' + sharedSession.threadId)).status, 400);
  assert.equal(calls().length, beforeHistory);
  const firstPage = await ok(nativeCatalog);
  assert.equal(firstPage.accountId, shared.id);
  assert.equal(firstPage.sessions[0].threadId, 'native-fixture-one');
  assert.equal(firstPage.sessions[0].backend, 'codex');
  const secondPage = await ok(nativeCatalog + '?cursor=' + encodeURIComponent(firstPage.nextCursor));
  assert.equal(secondPage.accountId, shared.id);
  assert.deepEqual(secondPage.sessions.map(row => row.threadId), ['native-fixture-two']);
  assert.equal(secondPage.sessions[0].title, 'Second page fixture');
  assert.equal(secondPage.nextCursor, null);
  const attached = await ok(nativeThread);
  assert.equal(attached.accountId, shared.id);
  assert.equal(attached.native, true);
  assert.equal(attached.items.find(item => item.type === 'agentMessage').text, 'Original native CLI answer');
  const reads = calls().slice(beforeHistory);
  assert.deepEqual(reads.map(row => row.method), ['thread/list', 'thread/list', 'thread/read']);
  reads.forEach(assertGrokxHome);

  await t.test('detached GrokX reports a live rollout writer until completion, abort or writer exit', {
    skip: process.platform !== 'darwin' && 'Requires the macOS rollout writer probe',
  }, async () => {
    const rolloutDir = path.join(grokxHome, 'sessions', '2026', '12', '25');
    const rollout = path.join(rolloutDir, `rollout-2026-12-25T15-44-00-${attached.threadId}.jsonl`);
    const outsideRollout = path.join(directory, path.basename(rollout));
    const redirectedRollout = path.join(rolloutDir, `rollout-redirected-${attached.threadId}.jsonl`);
    const nativeStateFile = log + '.native-state.json';
    mkdirSync(rolloutDir, { recursive: true });
    const record = (type, payload, file = rollout) => appendFileSync(file, JSON.stringify({ type, payload }) + '\n');
    record('session_meta', { id: attached.threadId });
    record('session_meta', { id: attached.threadId }, outsideRollout);
    record('event_msg', { type: 'task_started', turn_id: 'external-turn' }, outsideRollout);
    symlinkSync(outsideRollout, redirectedRollout, 'file');
    const lifecycle = (type, turnId) => record('event_msg', { type, turn_id: turnId });
    const publish = (status, text, rolloutPath = rollout) => writeFileSync(nativeStateFile, JSON.stringify({
      threads: { [attached.threadId]: {
        id: attached.threadId, cwd: root, path: rolloutPath, status: { type: 'notLoaded' }, turns: [{
          id: 'external-turn', status, items: [{ id: 'external-answer', type: 'agentMessage', text }],
        }],
      } },
    }));
    const codexWriter = path.join(directory, 'codex-fixture-writer');
    copyFileSync(process.execPath, codexWriter, constants.COPYFILE_FICLONE);
    const writer = spawn(codexWriter, ['-e', `
      const { openSync, closeSync } = require('node:fs');
      const files = process.argv.slice(1).map(path => openSync(path, 'a'));
      process.on('disconnect', () => files.forEach(closeSync));
      process.send('ready');
    `, rollout, outsideRollout], { stdio: ['ignore', 'ignore', 'inherit', 'ipc'] });
    const writerExited = new Promise(resolve => {
      writer.once('exit', resolve);
      writer.once('error', () => resolve(null));
    });
    try {
      const [message] = await once(writer, 'message', { signal: AbortSignal.timeout(5000) });
      assert.equal(message, 'ready');
      assert.equal(attached.externalBusy, false);
      const beforeExternalTurn = calls().length;
      lifecycle('task_started', 'external-turn');
      publish('interrupted', 'External reply in progress');
      const running = await ok(nativeThread);
      assert.equal(running.id, attached.id);
      assert.equal(running.externalBusy, true, 'the isolated app-server cannot see the live turn');
      assert.equal(running.items.find(item => item.id === 'external-answer')?.text, 'External reply in progress');
      assert.notEqual((await request('account-sessions/' + attached.id + '/turns', { requestId: 'race-external-turn', text: 'Do not race GrokX' })).status, 200);
      publish('interrupted', 'External reply in progress', redirectedRollout);
      assert.equal((await ok(nativeThread)).externalBusy, false, 'a rollout symlink outside the selected profile cannot mark a session busy');
      lifecycle('task_complete', 'external-turn');
      publish('completed', 'External reply completed');
      const finished = await ok('account-sessions/' + attached.id);
      assert.equal(finished.externalBusy, false);
      assert.equal(finished.items.find(item => item.id === 'external-answer')?.text, 'External reply completed');
      lifecycle('task_started', 'cancelled-turn');
      publish('interrupted', 'External reply being cancelled');
      assert.equal((await ok(nativeThread)).externalBusy, true);
      lifecycle('turn_aborted', 'cancelled-turn');
      assert.equal((await ok(nativeThread)).externalBusy, false);
      lifecycle('task_started', 'abandoned-turn');
      assert.equal((await ok(nativeThread)).externalBusy, true);
      writer.disconnect();
      assert.equal(await writerExited, 0);
      assert.equal((await ok(nativeThread)).externalBusy, false);
      const externalReads = calls().slice(beforeExternalTurn);
      assert.deepEqual(externalReads.map(row => row.method), Array(7).fill('thread/read'));
      externalReads.forEach(assertGrokxHome);
    } finally {
      if (writer.connected) writer.disconnect();
      await writerExited;
      rmSync(nativeStateFile, { force: true });
    }
  });

  // Moving a GrokX thread between profiles can leave two independently accessible copies.
  const businessCopy = await ok('account-native-codex/' + business.id + '/' + attached.threadId);
  assert.equal(businessCopy.accountId, business.id);
  assert.notEqual(businessCopy.id, attached.id);
  assert.equal(calls().findLast(row => row.method === 'thread/read').codexHome, businessHome);
  const defaultCopy = await ok('native-codex/' + attached.threadId);
  assert.equal(defaultCopy.accountId, undefined);
  assert.notEqual(defaultCopy.id, attached.id);
  assert.equal(calls().findLast(row => row.method === 'thread/read').codexHome, defaultHome);
  const foreignCatalog = 'account-native-codex/' + foreignProfile.id;
  assert.equal((await request(foreignCatalog + '/' + attached.threadId, undefined, foreign)).status, 400);
  assert.ok(!(await ok(foreignCatalog, undefined, foreign)).sessions.some(row => row.threadId === attached.threadId));

  await daemon.stop();
  await start();
  const reopened = await ok(nativeThread);
  assert.equal(reopened.id, attached.id);
  assert.equal(reopened.accountId, shared.id);
  assertGrokxHome(calls().findLast(row => row.method === 'thread/read'));
  await ok('account-sessions/' + attached.id + '/turns', { requestId: 'continue-native-grokx', text: 'Continue' });
  for (const method of ['thread/resume', 'turn/start']) {
    assertGrokxHome(calls().findLast(row => row.method === method && row.params.threadId === attached.threadId));
  }
  await ok('account-sessions/' + sharedSession.id + '/turns', { requestId: 'resume-grokx', text: 'Continue' });
  assertGrokxHome(calls().findLast(row => row.method === 'thread/resume' && row.params.threadId === sharedSession.threadId));
  assertGrokxHome(calls().findLast(row => row.method === 'turn/start' && row.params.threadId === sharedSession.threadId));

  writeRoster([]);
  assert.ok(!(await ok('codex/accounts')).accounts.some(row => row.id === shared.id));
  const count = calls().length;
  assert.equal((await request(probe(shared.id))).status, 400);
  assert.equal((await request(nativeCatalog)).status, 400);
  assert.equal((await request(nativeCatalog + '/native-fixture-two')).status, 400);
  assert.equal((await request('codex/accounts/' + shared.id + '/login', {})).status, 400);
  assert.equal((await request('account-sessions', session('deleted-grokx', shared.id))).status, 400);
  assert.equal(calls().length, count);
});

test('legacy Node keeps ordinary agent sessions available without named native Codex history', h.nodeReferenceTestOptions(), async (t) => {
  const node = await h.startNode();
  t.after(() => node.stop());
  assert.equal(node.health.agentNativeAccountApi, undefined);
  const get = route => fetch(node.base + '/agents/' + route, {
    headers: { origin: node.base, 'x-agent-owner': 'legacy-native-contract-'.padEnd(40, 'a') },
    signal: AbortSignal.timeout(5000),
  });
  for (const route of ['account-native-codex/work', 'account-native-codex/work/native-fixture-one']) {
    const response = await get(route);
    assert.equal(response.status, 404);
    assert.equal((await response.json()).sessions, undefined);
  }
  const sessions = await get('sessions');
  assert.equal(sessions.status, 200);
  assert.deepEqual((await sessions.json()).sessions, []);
});
