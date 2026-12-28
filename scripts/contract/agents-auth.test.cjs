const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const h = require('./harness.cjs');

// HTTP/stdio compatibility regression only. All account state and provider
// behavior are test-owned fixtures; no browser authorization or real model runs.
const cli = path.join(__dirname, 'fixtures', 'cursor-auth.cjs');
const owner = 'c'.repeat(32);

async function fixture(t, initialState = '', { engine = 'rust', enableQwen = false } = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'kp-cursor-auth-'));
  let daemon;
  t.after(async () => {
    // node:test runs after hooks in registration order and skips later hooks
    // when one throws. Stop the owner before Windows tries to remove its cwd.
    try {
      await daemon?.stop();
    } finally {
      await fs.promises.rm(directory, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    }
  });
  const workspace = path.join(directory, 'workspace');
  const state = path.join(directory, 'login-state');
  const failure = path.join(directory, 'failure');
  const log = path.join(directory, 'native.log');
  fs.mkdirSync(workspace);
  fs.writeFileSync(state, initialState);
  const absent = path.join(directory, 'absent-cli');
  const qoderCnCli = path.join(directory, 'qoderclicn.cjs');
  fs.copyFileSync(cli, qoderCnCli);
  const env = { KEEPWORK_CURSOR_PATH: cli, KEEPWORK_QODERCN_PATH: qoderCnCli, KEEPWORK_QODER_PATH: absent, KEEPWORK_NODE_PATH: process.execPath,
    KEEPWORK_CURSOR_AUTH_FIXTURE_STATE: state, KEEPWORK_CURSOR_AUTH_FIXTURE_FAILURE: failure,
    KEEPWORK_CURSOR_AUTH_FIXTURE_LOG: log, KEEPWORK_MCP_ROOT: workspace, KEEPWORK_MCP_REQUIRE_AUTH: '0' };
  for (const backend of ['CODEX', 'WORKBUDDY', 'COPILOT', 'CLAUDE', 'TRAE', 'QWEN', 'GEMINI', 'ANTIGRAVITY', 'KIMI', 'CODEBUDDY', 'OPENCODE', 'DEEPSEEK']) {
    env['KEEPWORK_' + backend + '_PATH'] = absent;
  }
  if (enableQwen) {
    env.KEEPWORK_QWEN_PATH = path.join(directory, 'qwen-code.cjs');
    fs.copyFileSync(cli, env.KEEPWORK_QWEN_PATH);
  }
  daemon = await (engine === 'node' ? h.startNode : h.startRust)({ env });
  const headers = { origin: daemon.base, 'x-agent-owner': owner, 'content-type': 'application/json' };
  const request = async (route, body, { rejected = false } = {}) => {
    const response = await fetch(daemon.base + '/agents' + route, {
      headers, method: body === undefined ? 'GET' : 'POST',
      body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(10000),
    });
    const result = await response.json();
    if (rejected) assert.ok(response.status >= 400 && response.status < 500, JSON.stringify(result));
    else assert.equal(response.status, 200, JSON.stringify(result));
    return result;
  };
  const status = async (extra = {}) => (await request('/backends?' + new URLSearchParams({
    backend: 'cursor', cwd: workspace, ...extra,
  }))).cursor;
  const rows = () => { try { return fs.readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map(JSON.parse); } catch { return []; } };
  return { workspace, state, failure, request, status, rows, qoderCnCli, qwenCli: env.KEEPWORK_QWEN_PATH };
}

function assertNoAuthorization(rows) {
  assert.equal(rows.some(row => row.method === 'authenticate'), false,
    'read-only discovery must never open native browser authorization');
  assert.equal(rows.some(row => row.event === 'start' && row.args.some(arg => /^(?:login|logout)$/.test(arg))), false);
  assert.equal(rows.some(row => row.method === 'session/prompt'), false,
    'metadata discovery must not submit a model prompt');
}

async function waitSession(f, id, expected) {
  const deadline = Date.now() + 5000;
  let session;
  do {
    session = await f.request('/sessions/' + id);
    if (session.status === expected) return session;
    await new Promise(resolve => setTimeout(resolve, 20));
  } while (Date.now() < deadline);
  assert.fail(`Expected ${expected}, received ${JSON.stringify(session)}`);
}

async function waitOwnedPrompt(f, session) {
  const deadline = Date.now() + 5000;
  do {
    const prompts = f.rows().filter(row => row.method === 'session/prompt'
      && row.params?.sessionId === session.threadId);
    if (prompts.length) {
      assert.equal(prompts.length, 1, 'the owned prompt must be dispatched exactly once');
      const prompt = prompts[0];
      assert.ok(prompt.params.prompt.some(part => part.type === 'text' && part.text?.includes('HOLD')));
      assert.ok(Number.isInteger(prompt.pid) && prompt.pid > 1 && prompt.pid !== process.pid,
        'the observed prompt must belong to a native fixture process');
      return prompt;
    }
    await new Promise(resolve => setTimeout(resolve, 20));
  } while (Date.now() < deadline);
  assert.fail(`Native fixture did not receive the owned prompt: ${JSON.stringify({ threadId: session.threadId, rows: f.rows() })}`);
}

for (const engine of ['rust', 'node']) test(`${engine}: Qoder CN detects login and refreshes independently of international Qoder, Qwen Code and Qwen Work`,
  engine === 'node' ? h.nodeReferenceTestOptions() : {}, async t => {
    const f = await fixture(t, '', { engine, enableQwen: true });
    const inventory = await f.request('/backends?probe=executable');
    assert.equal(inventory.qwen.available, true);
    assert.equal(inventory.qwen.cli.path, f.qwenCli);
    assert.equal(inventory.qwenwork, undefined);
    assert.equal(inventory.qoder, undefined);
    assert.equal(inventory.qodercn.available, true);
    assert.equal(inventory.qodercn.cli.path, f.qoderCnCli);
    const accounts = await f.request('/accounts');
    assert.equal(accounts.qwenwork, undefined);
    assert.equal(accounts.qoder, undefined);
    assert.equal(accounts.qodercn.name, 'Qoder CN');
    assert.ok(accounts.qodercn.actions.login.command.includes(f.qoderCnCli));
    assert.ok(accounts.qodercn.actions.login.command.endsWith(" 'login'"));
    assert.equal(accounts.qodercn.actions.logout.input, '/logout');
    assert.equal(accounts.qwen.actions.login.input, '/auth');
    for (const backend of ['qoder', 'qwenwork']) {
      await f.request('/login', { backend }, { rejected: true });
      await f.request('/sessions', { backend, conversationId: 'retired-session', roots: [f.workspace] }, { rejected: true });
    }
    assert.deepEqual(f.rows(), [], 'inventory and legacy requests do not start a provider');

    const probe = async backend => (await f.request('/backends?' + new URLSearchParams({
      backend, cwd: f.workspace, refresh: '1', ...(backend === 'qwen' ? { conversationId: 'legacy' } : {}),
    })))[backend];
    const signedOut = await probe('qodercn');
    assert.equal(signedOut.available, true);
    assert.equal(signedOut.authenticated, false);
    assert.equal(signedOut.authState, 'required');
    assert.deepEqual(signedOut.models, []);
    fs.writeFileSync(f.state, 'signed-in');
    const ready = await probe('qodercn');
    assert.equal(ready.modelsError, undefined);
    assert.equal(ready.authenticated, null);
    assert.equal(ready.models[0].id, 'fixture-qodercn');
    const qwen = await probe('qwen');
    assert.equal(qwen.available, true);
    assert.equal(qwen.cli.path, f.qwenCli);
    assert.equal(qwen.models[0].id, 'fixture-qwen');
    assert.deepEqual(f.rows().find(row => row.event === 'start').args, ['--acp']);
    assertNoAuthorization(f.rows());

    const session = await f.request('/sessions', {
      backend: 'qodercn', conversationId: 'fresh-qodercn', roots: [f.workspace], model: 'fixture-qodercn',
    });
    assert.equal(session.backend, 'qodercn');
    for (const requestId of ['first', 'second']) {
      const turn = { requestId, text: 'Qoder ' + requestId };
      await f.request(`/sessions/${session.id}/turns`, turn);
      await waitSession(f, session.id, 'completed');
      await f.request(`/sessions/${session.id}/turns`, turn);
    }
    const prompts = f.rows().filter(row => row.method === 'session/prompt');
    assert.deepEqual(prompts.map(row => row.params.sessionId), [session.threadId, session.threadId]);
    assert.equal(f.rows().some(row => row.method === 'authenticate'), false);
  });

test('Cursor auth rejection preserves installed availability without starting authorization', async t => {
  const f = await fixture(t);
  const info = await f.status();
  assert.equal(info.available, true);
  assert.equal(info.authenticated, false);
  assert.equal(info.authState, 'required');
  assert.equal(info.probe, 'protocol');
  assert.equal(info.cli.path, cli);
  assert.deepEqual(info.models, []);
  assert.match(info.modelsError, /Authentication required/);
  assertNoAuthorization(f.rows());
});

test('Cursor refresh re-reads native login after an authentication-only metadata failure', async t => {
  const f = await fixture(t);
  const initial = await f.status();
  assert.equal(initial.authState, 'required');
  const oldPid = f.rows().find(row => row.event === 'start').pid;
  // Simulate user-completed native terminal login, never invoking a real CLI.
  fs.writeFileSync(f.state, 'signed-in');
  const recovered = await f.status({ refresh: '1' });
  assert.equal(recovered.available, true);
  assert.equal(recovered.modelsError, undefined, JSON.stringify(recovered));
  assert.ok(recovered.models.some(model => model.id === 'fixture-cursor'));
  assert.equal(recovered.authenticated, null, 'model discovery does not prove account identity');
  assert.equal(recovered.authState, 'unknown');
  assert.ok(f.rows().some(row => row.event === 'start' && row.pid !== oldPid && row.signedIn),
    'a stale signed-out native process must not trap later successful login');
  assertNoAuthorization(f.rows());
});

test('concurrent signed-out Cursor probes report authentication without stale-process disconnects', async t => {
  const f = await fixture(t);
  const results = await Promise.all(Array.from({ length: 4 }, (_, index) =>
    f.status({ conversationId: 'signed-out-probe-' + index, refresh: '1' })));
  for (const info of results) {
    assert.equal(info.available, true, JSON.stringify(info));
    assert.equal(info.authenticated, false, JSON.stringify(info));
    assert.equal(info.authState, 'required', JSON.stringify(info));
    assert.match(info.modelsError, /Authentication required/);
    assert.doesNotMatch(JSON.stringify(info), /disconnected|closed|timed out/i);
  }
  assertNoAuthorization(f.rows());
});

test('Cursor metadata network failures remain unknown authentication and do not launch login', async t => {
  const f = await fixture(t, 'signed-in');
  fs.writeFileSync(f.failure, 'network');
  const info = await f.status();
  assert.equal(info.available, true);
  assert.equal(info.authenticated, null);
  assert.equal(info.authState, 'unknown');
  assert.match(info.modelsError, /Connection temporarily unavailable/);
  assertNoAuthorization(f.rows());
});

test('Cursor authentication metadata refresh leaves an owned active session and its prompt alive', async t => {
  const f = await fixture(t, 'signed-in');
  const session = await f.request('/sessions', {
    backend: 'cursor', conversationId: 'cursor-owned-active', roots: [f.workspace],
  });
  const accepted = await f.request(`/sessions/${session.id}/turns`, { requestId: 'held-prompt', text: 'HOLD' });
  assert.equal(accepted.session.lastSubmission.requestId, 'held-prompt');
  await waitSession(f, session.id, 'running');
  // Local running means accepted by the daemon, before the native peer must
  // have received stdin. Observe that peer's journal before checking its PID.
  const activePid = (await waitOwnedPrompt(f, session)).pid;
  fs.writeFileSync(f.failure, 'auth');
  assert.equal((await f.status({ conversationId: 'metadata-while-active' })).authState, 'required');
  fs.rmSync(f.failure);
  await f.status({ refresh: '1', conversationId: 'metadata-while-active' });
  const active = await f.request(`/sessions/${session.id}`);
  assert.equal(active.status, 'running', JSON.stringify(active));
  assert.equal(f.rows().filter(row => row.method === 'session/prompt').length, 1,
    'refresh must not replay the owned prompt');
  await f.request(`/sessions/${session.id}/interrupt`, {});
  await waitSession(f, session.id, 'interrupted');
  assert.ok(f.rows().some(row => row.method === 'session/cancel' && row.pid === activePid),
    'the original active native process remains reachable');
  assert.equal(f.rows().some(row => row.method === 'authenticate'), false);
});
