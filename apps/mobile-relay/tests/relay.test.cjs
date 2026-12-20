'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { initConfig, loadConfig } = require('../src/config.cjs');
const {
    compactSession,
    compactLiveSummary,
    MAX_COMPACT_BYTES,
    MAX_LIVE_SUMMARY_BYTES,
} = require('../src/compact.cjs');
const { createRelayServer } = require('../src/server.cjs');

function startStubMcp({ requireToken = '' } = {}) {
    const state = {
        requests: [],
        sessions: new Map(),
        streamClients: new Map(),
        failTurnUncertain: false,
        backends: {
            codex: { name: 'Codex', available: true, protocol: 'codex', protocolSupported: true, authState: 'verified', models: [{ id: 'gpt-5-codex' }] },
            gemini: { name: 'Antigravity CLI', available: false, protocol: 'antigravity', protocolSupported: true, authState: 'unknown', error: 'agy not found' },
            claude: { name: 'Claude Code', available: true, protocol: 'claude', protocolSupported: true, authState: 'verified', models: [] },
        },
    };

    const server = http.createServer(async (req, res) => {
        const url = new URL(req.url, 'http://127.0.0.1');
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const bodyText = Buffer.concat(chunks).toString('utf8');
        const body = bodyText ? JSON.parse(bodyText) : {};
        state.requests.push({ method: req.method, path: url.pathname, headers: req.headers, body });

        if (requireToken && req.headers.authorization !== `Bearer ${requireToken}`) {
            res.writeHead(401, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ error: 'Unauthorized' }));
            return;
        }
        if (url.pathname.startsWith('/agents/')) {
            const { TRUSTED_ORIGIN } = require('../src/mcpClient.cjs');
            if (req.headers.origin !== TRUSTED_ORIGIN || !req.headers['x-agent-owner']) {
                res.writeHead(403, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ error: 'Origin and X-Agent-Owner required' }));
                return;
            }
        }

        const json = (code, data) => {
            res.writeHead(code, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(data));
        };

        if (req.method === 'GET' && url.pathname === '/health') {
            return json(200, {
                ok: true,
                version: '0.2.83',
                runtimeEngine: 'rust',
                agentSessionApi: 'v1',
                agentImageTurnApi: 'v1',
                agentProgressSyncApi: state.progressApi,
            });
        }
        if (req.method === 'GET' && url.pathname === '/agents/backends') {
            const one = url.searchParams.get('backend');
            if (one) return json(200, { [one]: state.backends[one] || { available: false } });
            return json(200, state.backends);
        }
        if (req.method === 'GET' && url.pathname === '/agents/sessions') {
            return json(200, { sessions: Array.from(state.sessions.values()), nextCursor: null });
        }
        if (req.method === 'POST' && url.pathname === '/agents/sessions') {
            const id = `sess_${body.backend}_${body.conversationId}`;
            const existing = state.sessions.get(id);
            if (existing) return json(200, existing);
            const created = {
                id,
                conversationId: body.conversationId,
                accountId: body.accountId || 'default',
                backend: body.backend,
                roots: body.roots,
                rootNames: body.rootNames,
                mode: body.mode || 'craft',
                status: 'idle',
                cursor: 1,
                updatedAt: Date.now(),
                items: [],
                pending: [],
                submissions: {},
            };
            state.sessions.set(id, created);
            return json(200, created);
        }

        const parts = url.pathname.split('/').filter(Boolean);
        if (parts[0] === 'agents' && parts[1] === 'sessions' && parts[2]) {
            const sess = state.sessions.get(parts[2]);
            if (!sess) return json(400, { error: 'Agent session not found' });
            const action = parts[3] || '';
            if (req.method === 'GET' && !action) return json(200, sess);
            if (req.method === 'POST' && action === 'sync') {
                if (state.syncFailure) return json(state.syncFailure, { error: 'Sync unavailable' });
                return json(200, { ...sess, cursor: 9, progressSync: { state: 'recovering', reason: 'EVENT_BACKLOG', recoverable: true } });
            }
            if (req.method === 'POST' && action === 'turns') {
                if (state.dropReceipt) {
                    if (state.dropReceipt === 'partial') {
                        res.writeHead(200, { 'Content-Type': 'application/json' });
                        res.write('{"submission":');
                        setImmediate(() => res.destroy());
                    } else res.destroy();
                    return;
                }
                if (state.failTurnUncertain) {
                    return json(400, { error: 'Native delivery uncertain', acceptanceUnknown: true });
                }
                if (sess.submissions[body.requestId]) {
                    return json(200, { submission: sess.submissions[body.requestId], session: sess });
                }
                sess.submissions[body.requestId] = { id: body.requestId, state: 'accepted' };
                sess.status = 'running';
                sess.cursor += 1;
                sess.items.push(
                    { id: `u_${body.requestId}`, type: 'userMessage', text: body.text },
                    { id: `t_${body.requestId}`, type: 'commandExecution', command: 'cargo test', status: 'inProgress', aggregatedOutput: 'running 12 tests' }
                );
                sess.pending = [{
                    id: 'appr_1',
                    method: 'item/commandExecution/requestApproval',
                    params: { command: 'cargo test', reason: 'Run Rust unit tests', availableDecisions: ['accept', 'decline', 'cancel'] },
                }];
                sess.status = 'waiting';
                pushStream(sess);
                return json(200, { submission: sess.submissions[body.requestId], session: sess });
            }
            if (req.method === 'POST' && action === 'respond') {
                sess.pending = sess.pending.filter((p) => p.id !== body.id);
                sess.status = body.decision === 'accept' ? 'completed' : 'interrupted';
                sess.cursor += 1;
                if (body.decision === 'accept') {
                    sess.items.push({ id: `a_${sess.cursor}`, type: 'agentMessage', text: '全部 12 项单测通过。' });
                }
                pushStream(sess);
                return json(200, sess);
            }
            if (req.method === 'POST' && action === 'interrupt') {
                sess.status = 'interrupted';
                sess.pending = [];
                sess.cursor += 1;
                pushStream(sess);
                return json(200, sess);
            }
            if (req.method === 'GET' && action === 'events') {
                res.writeHead(200, { 'Content-Type': 'application/x-ndjson' });
                res.write(JSON.stringify({ cursor: sess.cursor, session: sess }) + '\n');
                const set = state.streamClients.get(sess.id) || new Set();
                set.add(res);
                state.streamClients.set(sess.id, set);
                req.on('close', () => set.delete(res));
                return;
            }
        }
        json(404, { error: 'Not found' });
    });

    function pushStream(sess) {
        const set = state.streamClients.get(sess.id);
        if (!set) return;
        const line = JSON.stringify({ cursor: sess.cursor, session: sess }) + '\n';
        for (const client of set) {
            if (!client.destroyed) client.write(line);
        }
    }

    return new Promise((resolve) => {
        server.listen(0, '127.0.0.1', () => {
            const addr = server.address();
            resolve({
                url: `http://127.0.0.1:${addr.port}`,
                state,
                pushStream,
                close: () => new Promise((done) => {
                    for (const set of state.streamClients.values()) {
                        for (const res of set) res.end();
                    }
                    server.close(() => done());
                }),
            });
        });
    });
}

function httpJson(baseUrl, method, reqPath, { token = '', body } = {}) {
    return new Promise((resolve, reject) => {
        const target = new URL(reqPath, baseUrl);
        const payload = body !== undefined ? Buffer.from(JSON.stringify(body), 'utf8') : null;
        const headers = {};
        if (token) headers.Authorization = `Bearer ${token}`;
        if (payload) {
            headers['Content-Type'] = 'application/json';
            headers['Content-Length'] = String(payload.length);
        }
        const req = http.request({
            hostname: target.hostname,
            port: target.port,
            path: target.pathname + target.search,
            method,
            headers,
        }, (res) => {
            const chunks = [];
            res.on('data', (c) => chunks.push(c));
            res.on('end', () => {
                const text = Buffer.concat(chunks).toString('utf8');
                resolve({ status: res.statusCode, json: text ? JSON.parse(text) : null });
            });
        });
        req.on('error', reject);
        if (payload) req.write(payload);
        req.end();
    });
}

test('config refuses non-loopback listenHost and mcpUrl', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-sec-'));
    try {
        assert.throws(() => initConfig({
            configPath: path.join(dir, 'relay.json'),
            listenHost: '0.0.0.0',
        }), /loopback/i);
        assert.throws(() => initConfig({
            configPath: path.join(dir, 'relay.json'),
            mcpUrl: 'http://192.168.1.5:8089',
        }), /loopback/i);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('compactSession enforces 60 KiB ceiling and derives workHint', () => {
    const hugeItems = [];
    for (let i = 0; i < 40; i += 1) {
        hugeItems.push({
            id: `cmd_${i}`,
            type: 'commandExecution',
            command: 'cargo test --workspace',
            status: i === 39 ? 'inProgress' : 'completed',
            aggregatedOutput: 'X'.repeat(50_000),
        });
    }
    const compacted = compactSession({
        id: 'sess_huge',
        conversationId: 'mobile-gpt-kw-1',
        backend: 'codex',
        status: 'running',
        cursor: 5,
        items: hugeItems,
        pending: [],
    }, { roleId: 'gpt', workspaceId: 'kw', workspaceName: 'keepworkExtension' });

    assert.equal(compacted.workHint.action, 'testing');
    assert.ok(Buffer.byteLength(JSON.stringify(compacted), 'utf8') <= MAX_COMPACT_BYTES);
    assert.ok(compacted.messages.length <= 24);
    assert.equal(compacted.messages[compacted.messages.length - 1].truncated, true);
});

test('end-to-end relay auth, allowlist, session, turn, approval, and NDJSON stream', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-e2e-'));
    const wsDir = path.join(tmp, 'keepworkExtension');
    fs.mkdirSync(wsDir);
    const mcpTokenPath = path.join(tmp, 'token');
    fs.writeFileSync(mcpTokenPath, 'secret-mcp-token-1234', { mode: 0o600 });

    const stub = await startStubMcp({ requireToken: 'secret-mcp-token-1234' });
    const configPath = path.join(tmp, 'mobile-relay.json');
    const { config: createdCfg } = initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: stub.url,
        mcpTokenPath,
        workspaces: [{ id: 'keepwork', name: 'keepworkExtension', path: wsDir }],
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config);
    const { port } = await relay.listen();
    const relayUrl = `http://127.0.0.1:${port}`;
    const token = createdCfg.pairingToken;

    try {
        // 1. Auth required
        const unauth = await httpJson(relayUrl, 'GET', '/v1/handshake');
        assert.equal(unauth.status, 401);
        const badAuth = await httpJson(relayUrl, 'GET', '/v1/handshake', { token: 'wrong-token' });
        assert.equal(badAuth.status, 401);

        // 2. Handshake reports daemon online, backends (codex ok, gemini missing), workspaces
        const hs = await httpJson(relayUrl, 'GET', '/v1/handshake', { token });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.protocolVersion, 1);
        assert.equal(hs.json.daemonOnline, true);
        assert.equal(hs.json.daemonEngine, 'rust');
        assert.equal(hs.json.backends.codex.available, true);
        assert.equal(hs.json.backends.gemini.available, false);
        assert.equal(hs.json.workspaces.length, 1);
        assert.equal(hs.json.workspaces[0].id, 'keepwork');
        assert.equal(hs.json.workspaces[0].exists, true);

        // 3. Allowlist rejects unauthorized workspaceId and ignores raw roots
        const forbidden = await httpJson(relayUrl, 'POST', '/v1/sessions', {
            token,
            body: {
                conversationId: 'mobile-gpt-bad',
                roleId: 'gpt',
                backend: 'codex',
                workspaceId: 'etc',
                roots: ['/etc'],
            },
        });
        assert.equal(forbidden.status, 403);
        assert.equal(forbidden.json.code, 'WORKSPACE_FORBIDDEN');

        // 4. Create session resolves canonical allowlisted workspace
        const created = await httpJson(relayUrl, 'POST', '/v1/sessions', {
            token,
            body: {
                conversationId: 'mobile-gpt-01',
                roleId: 'gpt',
                backend: 'codex',
                workspaceId: 'keepwork',
                roots: ['/should/be/ignored'],
            },
        });
        assert.equal(created.status, 200);
        assert.equal(created.json.roleId, 'gpt');
        assert.equal(created.json.accountId, 'default');
        assert.equal(created.json.workspaceId, 'keepwork');
        const sessionId = created.json.id;
        const upstreamCreate = stub.state.requests.find((r) => r.method === 'POST' && r.path === '/agents/sessions');
        assert.deepEqual(upstreamCreate.body.roots, [fs.realpathSync(wsDir)]);

        // 5. Subscribe NDJSON stream & submit turn -> receive waiting + pending approval -> accept
        const received = [];
        const streamDone = new Promise((resolve, reject) => {
            const req = http.request({
                hostname: '127.0.0.1',
                port,
                path: `/v1/sessions/${sessionId}/events`,
                method: 'GET',
                headers: { Authorization: `Bearer ${token}` },
            }, (res) => {
                assert.equal(res.statusCode, 200);
                let buf = '';
                res.setEncoding('utf8');
                res.on('data', (chunk) => {
                    buf += chunk;
                    let nl;
                    while ((nl = buf.indexOf('\n')) !== -1) {
                        const line = buf.slice(0, nl).trim();
                        buf = buf.slice(nl + 1);
                        if (!line) continue;
                        const frame = JSON.parse(line);
                        received.push(frame);
                        if (frame.session && frame.session.status === 'completed') {
                            req.destroy();
                            resolve();
                        }
                    }
                });
            });
            req.on('error', (err) => {
                if (err.code !== 'ECONNRESET') reject(err);
            });
            req.end();
        });

        // Wait for the upstream subscription, then exercise a batched cursor
        // jump followed by a stale snapshot from an earlier read.
        for (let i = 0; i < 100 && !stub.state.streamClients.get(sessionId)?.size; i++) {
            await new Promise((r) => setTimeout(r, 10));
        }
        assert.ok(stub.state.streamClients.get(sessionId)?.size);
        const liveSession = stub.state.sessions.get(sessionId);
        liveSession.cursor = 1024;
        stub.pushStream(liveSession);
        stub.pushStream({ ...liveSession, cursor: 512, status: 'interrupted' });

        const turn = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/turns`, {
            token,
            body: { requestId: 'req-001', text: '跑一下单测' },
        });
        assert.equal(turn.status, 200);
        assert.equal(turn.json.session.status, 'waiting');
        assert.equal(turn.json.session.workHint.action, 'testing');
        assert.equal(turn.json.session.pending.length, 1);
        assert.equal(turn.json.session.pending[0].id, 'appr_1');

        // Idempotent duplicate requestId returns same submission without duplicating items
        const dup = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/turns`, {
            token,
            body: { requestId: 'req-001', text: '跑一下单测' },
        });
        assert.equal(dup.status, 200);
        assert.equal(dup.json.session.messages.length, turn.json.session.messages.length);

        // Approve pending command
        const approved = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/respond`, {
            token,
            body: { id: 'appr_1', decision: 'accept' },
        });
        assert.equal(approved.status, 200);
        assert.equal(approved.json.status, 'completed');
        assert.equal(approved.json.pending.length, 0);

        await streamDone;
        assert.ok(received.some((f) => f.session && f.session.status === 'waiting'));
        assert.ok(received.some((f) => f.cursor === 1024 && f.session.cursor === 1024));
        assert.ok(!received.some((f) => f.cursor === 512));
        assert.ok(received.some((f) => f.session && f.session.status === 'completed'));

        // 6. Uncertain delivery error preserves acceptanceUnknown: true
        stub.state.failTurnUncertain = true;
        const uncertain = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/turns`, {
            token,
            body: { requestId: 'req-002', text: '再试一次' },
        });
        assert.equal(uncertain.status, 400);
        assert.equal(uncertain.json.acceptanceUnknown, true);
        for (const drop of ['before_headers', 'partial']) {
            stub.state.dropReceipt = drop;
            const requestId = 'lost-' + drop;
            const lost = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/turns`, {
                token, body: { requestId, text: 'check receipt only' },
            });
            assert.ok(lost.status >= 500);
            assert.equal(lost.json.acceptanceUnknown, true);
            assert.equal(stub.state.requests.filter(r => r.body.requestId === requestId).length, 1);
        }
    } finally {
        await relay.close();
        await stub.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('handshake degrades cleanly when upstream keepwork-mcp is offline', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-off-'));
    const configPath = path.join(tmp, 'mobile-relay.json');
    const { config: createdCfg } = initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: 'http://127.0.0.1:1',
        workspaces: [],
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config);
    const { port } = await relay.listen();

    try {
        const hs = await httpJson(`http://127.0.0.1:${port}`, 'GET', '/v1/handshake', {
            token: createdCfg.pairingToken,
        });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.daemonOnline, false);
        assert.equal(hs.json.capabilities.approvals, false);
        assert.equal(hs.json.capabilities.liveSummary, false);
        assert.equal(hs.json.capabilities.voiceTurns, true);

        const summary = await httpJson(`http://127.0.0.1:${port}`, 'GET', '/v1/live-summary', {
            token: createdCfg.pairingToken,
        });
        assert.equal(summary.status, 200);
        assert.equal(summary.json.daemonOnline, false);
        assert.equal(summary.json.focus, null);
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('compactLiveSummary enforces <= 1 KiB privacy-safe payload and approval priority', () => {
    const summary = compactLiveSummary([
        {
            session: {
                id: 'sess_done',
                conversationId: 'mobile-claude-1',
                backend: 'claude',
                status: 'completed',
                updatedAt: 2000,
                items: [{ id: 'u1', type: 'userMessage', text: 'SECRET_TOKEN_XYZ /Users/mark/private.key' }],
                pending: [],
            },
            meta: { roleId: 'claude', workspaceId: 'kw', workspaceName: 'keepworkExtension' },
        },
        {
            session: {
                id: 'sess_wait',
                conversationId: 'mobile-gpt-2',
                backend: 'codex',
                status: 'waiting',
                updatedAt: 1500,
                items: [{ id: 'c1', type: 'commandExecution', command: 'cat /Users/mark/.keepwork-mcp/token', status: 'inProgress' }],
                pending: [{ id: 'p1', method: 'item/commandExecution/requestApproval', params: { command: 'rm -rf /secret' } }],
            },
            meta: { roleId: 'gpt', workspaceId: 'kw', workspaceName: 'keepworkExtension', lastInputMode: 'voice', turnStartedAt: 1200 },
        },
    ], { hostName: 'marks-macbook-air-1', daemonOnline: true, now: 3000 });

    const serialized = JSON.stringify(summary);
    assert.ok(Buffer.byteLength(serialized, 'utf8') <= MAX_LIVE_SUMMARY_BYTES);
    assert.equal(summary.activeSessionCount, 1);
    assert.equal(summary.pendingApprovalTotal, 1);
    assert.equal(summary.focus.sessionId, 'sess_wait');
    assert.equal(summary.focus.roleName, '小龙女');
    assert.equal(summary.focus.backendLabel, 'Codex');
    assert.equal(summary.focus.phase, 'waitingApproval');
    assert.equal(summary.focus.inputMode, 'voice');
    assert.equal(summary.focus.pendingCount, 1);
    // Privacy: never leak raw commands, tokens, or filesystem paths into Lock Screen / Dynamic Island summary.
    assert.equal(serialized.includes('SECRET_TOKEN_XYZ'), false);
    assert.equal(serialized.includes('/Users/mark'), false);
    assert.equal(serialized.includes('rm -rf'), false);
});

test('live-summary NDJSON stream and voice inputMode synchronize across devices', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-live-'));
    const wsDir = path.join(tmp, 'keepworkExtension');
    fs.mkdirSync(wsDir);

    const stub = await startStubMcp();
    const configPath = path.join(tmp, 'mobile-relay.json');
    const { config: createdCfg } = initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: stub.url,
        workspaces: [{ id: 'keepwork', name: 'keepworkExtension', path: wsDir }],
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, { liveSummaryPollMs: 500 });
    const { port } = await relay.listen();
    const relayUrl = `http://127.0.0.1:${port}`;
    const token = createdCfg.pairingToken;

    try {
        const hs = await httpJson(relayUrl, 'GET', '/v1/handshake', { token });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.capabilities.liveSummary, true);
        assert.equal(hs.json.capabilities.voiceTurns, true);

        const created = await httpJson(relayUrl, 'POST', '/v1/sessions', {
            token,
            body: {
                conversationId: 'mobile-gemini-live',
                roleId: 'gemini',
                backend: 'codex',
                workspaceId: 'keepwork',
            },
        });
        assert.equal(created.status, 200);
        const sessionId = created.json.id;

        // Invalid inputMode is rejected
        const badMode = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/turns`, {
            token,
            body: { requestId: 'req-bad-mode', text: 'hello', inputMode: 'telepathy' },
        });
        assert.equal(badMode.status, 400);

        // Open /v1/live-summary/events stream (as iOS Dynamic Island subscriber)
        const frames = [];
        let onWaitingApproval = null;
        const waitingSeen = new Promise((resolve) => { onWaitingApproval = resolve; });
        const liveDone = new Promise((resolve, reject) => {
            const req = http.request({
                hostname: '127.0.0.1',
                port,
                path: '/v1/live-summary/events',
                method: 'GET',
                headers: { Authorization: `Bearer ${token}` },
            }, (res) => {
                assert.equal(res.statusCode, 200);
                let buf = '';
                res.setEncoding('utf8');
                res.on('data', (chunk) => {
                    buf += chunk;
                    let nl;
                    while ((nl = buf.indexOf('\n')) !== -1) {
                        const line = buf.slice(0, nl).trim();
                        buf = buf.slice(nl + 1);
                        if (!line) continue;
                        const parsed = JSON.parse(line);
                        frames.push(parsed.summary);
                        if (parsed.summary && parsed.summary.focus && parsed.summary.focus.phase === 'waitingApproval') {
                            if (onWaitingApproval) onWaitingApproval();
                        }
                        if (parsed.summary && parsed.summary.focus && parsed.summary.focus.phase === 'completed') {
                            req.destroy();
                            resolve();
                        }
                    }
                });
            });
            req.on('error', (err) => {
                if (err.code !== 'ECONNRESET') reject(err);
            });
            req.end();
        });

        await new Promise((r) => setTimeout(r, 80));

        // Submit voice turn (e.g. from Android continuous voice input)
        const voiceTurn = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/turns`, {
            token,
            body: { requestId: 'req-voice-1', text: '跑一下单测', inputMode: 'voice' },
        });
        assert.equal(voiceTurn.status, 200);
        await waitingSeen;

        // Fetch one-shot GET /v1/live-summary and verify voice inputMode + waitingApproval
        const snap = await httpJson(relayUrl, 'GET', '/v1/live-summary', { token });
        assert.equal(snap.status, 200);
        assert.equal(snap.json.focus.phase, 'waitingApproval');
        assert.equal(snap.json.focus.roleName, '哈基米');
        assert.equal(snap.json.focus.inputMode, 'voice');
        assert.equal(snap.json.focus.action, 'testing');
        assert.equal(snap.json.focus.pendingCount, 1);

        // Approve pending request -> live-summary stream should emit completed
        const approved = await httpJson(relayUrl, 'POST', `/v1/sessions/${sessionId}/respond`, {
            token,
            body: { id: 'appr_1', decision: 'accept' },
        });
        assert.equal(approved.status, 200);

        await liveDone;
        assert.ok(frames.some((s) => s.focus && s.focus.phase === 'waitingApproval'));
        assert.ok(frames.some((s) => s.focus && s.focus.phase === 'completed'));
    } finally {
        await relay.close();
        await stub.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('McpClient.health retries once on transient timeout before reporting daemon offline', async () => {
    const { McpClient } = require('../src/mcpClient.cjs');
    let attempts = 0;
    const srv = http.createServer((req, res) => {
        if (req.url === '/health') {
            attempts += 1;
            if (attempts === 1) {
                // Simulate a momentary CPU-starved timeout on the first probe.
                setTimeout(() => {
                    if (!res.writableEnded) {
                        res.writeHead(200, { 'Content-Type': 'application/json' });
                        res.end(JSON.stringify({ ok: true, runtimeEngine: 'node' }));
                    }
                }, 400);
                return;
            }
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ ok: true, runtimeEngine: 'node', runtimeVersion: '0.1.72' }));
            return;
        }
        res.writeHead(404);
        res.end();
    });
    await new Promise((resolve) => srv.listen(0, '127.0.0.1', resolve));
    const { port } = srv.address();
    try {
        const client = new McpClient({
            mcpUrl: `http://127.0.0.1:${port}`,
            mcpTokenPath: '',
            agentOwnerKey: 'test-owner',
        });
        const result = await client.health({ timeoutMs: 120, retries: 1 });
        assert.equal(result.online, true);
        assert.equal(result.data.runtimeVersion, '0.1.72');
        assert.equal(attempts, 2);
    } finally {
        await new Promise((resolve) => srv.close(resolve));
    }
});

test('terminal status and approvals outrank stale tools or progress; interrupted output is not proof of failure', () => {
    const base = {
        id: 'codex_1', status: 'interrupted',
        error: 'Native CLI event limit exceeded; inspect state before retrying',
        pending: [{ id: 'old', method: 'item/commandExecution/requestApproval' }],
        items: [
            { type: 'commandExecution', id: 'live', command: 'npm test', status: 'inProgress' },
            { type: 'commandExecution', id: 'missing', command: 'npm run build' },
            { type: 'commandExecution', id: 'cancelled', status: 'failed', exitCode: -1 },
            { type: 'commandExecution', id: 'error', status: 'failed', exitCode: 1 },
        ],
    };
    const aborted = compactSession(base);
    assert.match(aborted.workHint.summary, /过载/);
    assert.equal(aborted.workHint.action, '');
    assert.equal(aborted.pending.length, 0);
    assert.deepEqual(aborted.messages.map(m => m.status), ['unknown', 'unknown', 'unknown', 'failed']);
    assert.equal(compactSession({ ...base, status: 'completed' }).workHint.summary, '任务已完成');
    assert.equal(compactSession({ ...base, status: 'uncertain' }).workHint.pose, 'error');
    const progressSync = { state: 'delayed', reason: 'EVENT_BACKLOG', recoverable: true };
    const running = { ...base, status: 'running', error: '', progressSync: { ...progressSync, private: 'secret' } };
    assert.equal(compactSession(running).workHint.pose, 'waiting_approval');
    const delayed = compactSession({ ...running, pending: [] });
    assert.deepEqual(delayed.progressSync, progressSync);
    assert.match(delayed.workHint.summary, /同步稍慢/);
    assert.ok(!compactSession({ ...base, progressSync: { state: 'future' } }).progressSync);
    const live = compactLiveSummary([{ ...base, error: 'secret', items: base.items }], { daemonOnline: true });
    assert.equal(live.focus.pendingCount, 0);
    assert.equal(live.focus.headline, '任务已中断');
    assert.doesNotMatch(JSON.stringify(live), /npm|secret/);
});

test('manual progress sync respects owner and capability and never submits a turn', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-sync-'));
    const stub = await startStubMcp();
    const { config } = initConfig({ configPath: path.join(tmp, 'relay.json'), listenPort: 0, mcpUrl: stub.url,
        workspaces: [{ id: 'test', name: 'test', path: tmp }] });
    const relay = createRelayServer(config);
    const { port } = await relay.listen();
    const root = 'http://127.0.0.1:' + port;
    const id = 'codex_sync';
    stub.state.sessions.set(id, { id, backend: 'codex', cursor: 5, status: 'running' });
    const sync = (token, body = {}) => httpJson(root, 'POST', '/v1/sessions/' + id + '/sync', { token, body });
    try {
        const token = config.pairingToken;
        assert.equal((await sync('wrong')).status, 401);
        assert.equal((await sync(token, { text: 'not allowed' })).status, 400);
        for (const capability of [undefined, 'v2']) {
            stub.state.progressApi = capability;
            assert.equal((await sync(token)).json.cursor, 5);
        }
        assert.equal(stub.state.requests.filter(r => r.method === 'POST').length, 0);
        stub.state.progressApi = 'v1';
        const updated = await sync(token);
        assert.equal(updated.json.cursor, 9);
        assert.equal(updated.json.progressSync.state, 'recovering');
        stub.state.syncFailure = 403;
        assert.equal((await sync(token)).status, 403);
        stub.state.syncFailure = 501;
        assert.equal((await sync(token)).json.cursor, 5);
        const posts = stub.state.requests.filter(r => r.method === 'POST');
        assert.equal(posts.length, 3);
        for (const req of posts) {
            assert.equal(req.path, '/agents/sessions/' + id + '/sync');
            assert.deepEqual(req.body, {});
            assert.ok(req.headers['x-agent-owner']);
        }
    } finally {
        await relay.close();
        await stub.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});
