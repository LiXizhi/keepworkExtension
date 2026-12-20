'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { initConfig, loadConfig } = require('../src/config.cjs');
const { createRelayServer } = require('../src/server.cjs');
const { compactSession, compactLiveSummary, MAX_LIVE_SUMMARY_BYTES } = require('../src/compact.cjs');
const { MAX_VOICE_CONTEXT_BYTES, loadVoiceContextSummary, appendVoiceReceipt } = require('../src/vaultBridge.cjs');

function reqJson(port, reqPath, { method = 'GET', token = '', body = undefined } = {}) {
    return new Promise((resolve, reject) => {
        const payload = body !== undefined ? Buffer.from(JSON.stringify(body), 'utf8') : null;
        const headers = {};
        if (token) headers.Authorization = `Bearer ${token}`;
        if (payload) {
            headers['Content-Type'] = 'application/json';
            headers['Content-Length'] = String(payload.length);
        }
        const req = http.request({
            hostname: '127.0.0.1',
            port,
            path: reqPath,
            method,
            headers,
        }, (res) => {
            const chunks = [];
            res.on('data', (c) => chunks.push(c));
            res.on('end', () => {
                const raw = Buffer.concat(chunks).toString('utf8');
                let json = null;
                try { json = raw ? JSON.parse(raw) : null; } catch { json = null; }
                resolve({ status: res.statusCode, headers: res.headers, json, raw });
            });
        });
        req.on('error', reject);
        if (payload) req.write(payload);
        req.end();
    });
}

test('Phase 4: relay routes named Codex accounts and explicit approvalMode without silent downgrade', async (t) => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-p4-'));
    t.after(() => fs.rmSync(tmpDir, { recursive: true, force: true }));
    const workspaceDir = path.join(tmpDir, 'proj');
    fs.mkdirSync(workspaceDir, { recursive: true });

    const accountId = 'grokx-1234567890abcdef1234567890abcdef';
    const codexUUID = '12345678-1234-1234-1234-123456789012';
    const vault = { userId: 'usr_mark', characterId: 'chr_deepseek_feiyu' };
    const identity = { ...vault, roleId: 'deepseek' };
    let modernMcp = true;
    const seenRequests = [];
    let pendingMacApprovals = [];

    const fakeMcp = http.createServer((req, res) => {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
            const raw = Buffer.concat(chunks).toString('utf8');
            const body = raw ? JSON.parse(raw) : {};
            seenRequests.push({ method: req.method, url: req.url, body });

            if (req.url === '/health') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    ok: true,
                    runtimeEngine: 'rust',
                    runtimeVersion: modernMcp ? '0.2.91' : '0.2.50',
                    agentSessionApi: 'v1',
                    macControlApi: 'v1',
                    ...(modernMcp ? { agentAccountApi: 'codex-profiles-v1', agentApprovalApi: 'codex-v1', agentProgressSyncApi: 'v1' } : {}),
                }));
                return;
            }
            if (req.url.startsWith('/agents/backends')) {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    codex: {
                        available: true,
                        protocolSupported: true,
                        ...(modernMcp ? { approvalModes: ['default', 'on-request', 'untrusted', 'never', 'read-only'] } : {}),
                    },
                    claude: {
                        available: true,
                        protocolSupported: true,
                        ...(modernMcp ? { approvalModes: ['default', 'ask', 'edit', 'auto', 'readonly'] } : {}),
                    },
                }));
                return;
            }
            if (req.url === '/agents/codex/accounts') {
                if (!modernMcp) {
                    res.writeHead(404, { 'Content-Type': 'application/json' });
                    res.end(JSON.stringify({ error: 'not found' }));
                    return;
                }
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    version: 1,
                    accounts: [
                        { id: 'default', name: '默认' },
                        { id: codexUUID, name: 'Personal' },
                        { id: 'acct_work', name: 'Invalid legacy mock' },
                        { id: accountId, name: 'Work (GrokX)', source: 'grokx', homeDir: '/Users/secret/.codex-work', token: 'sk-never-leak' },
                    ],
                }));
                return;
            }
            if (req.url === '/agents/account-approval-sessions' || req.url === '/agents/account-sessions' || req.url === '/agents/approval-sessions') {
                if (!modernMcp) {
                    res.writeHead(404, { 'Content-Type': 'application/json' });
                    res.end(JSON.stringify({ error: 'unsupported' }));
                    return;
                }
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    id: 'sess-acct-1',
                    conversationId: body.conversationId,
                    backend: body.backend,
                    accountId: body.accountId || null,
                    approvalMode: body.approvalMode || null,
                    roots: body.roots,
                    rootNames: body.rootNames,
                    status: 'idle',
                    cursor: 1,
                    updatedAt: Date.now(),
                    items: [],
                    pending: [],
                }));
                return;
            }
            if (req.url === '/agents/account-sessions/sess-acct-1') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    id: 'sess-acct-1', conversationId: 'conv-1', backend: 'codex', accountId,
                    approvalMode: 'on-request', roots: [workspaceDir], status: 'idle', cursor: 1,
                }));
                return;
            }
            if (req.url === '/agents/account-sessions/sess-acct-1/sync') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ id: 'sess-acct-1', backend: 'codex', status: 'running', cursor: 9 }));
                return;
            }
            if (req.url === '/agents/account-sessions/sess-acct-1/approval-turns') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    submission: body.requestId === 'missing' ? undefined : { state: 'accepted', turnId: 'turn-1' },
                    session: {
                        id: 'sess-acct-1',
                        conversationId: 'conv-1',
                        backend: 'codex',
                        accountId,
                        approvalMode: body.approvalMode,
                        status: 'running',
                        cursor: 2,
                        updatedAt: Date.now(),
                        items: [],
                        pending: [],
                    },
                }));
                return;
            }
            if (req.url.startsWith('/agents/sessions?cursor=')) {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    sessions: [{
                        id: 'sess-agent-1',
                        conversationId: 'mobile-gpt-1',
                        backend: 'claude',
                        status: 'waiting',
                        cursor: 3,
                        updatedAt: Date.now(),
                        items: [],
                        pending: [{ id: 'p-agent-1', method: 'item/commandExecution/requestApproval', params: { command: 'rm -rf x' } }],
                    }],
                }));
                return;
            }
            if (req.url === '/agents/sessions/sess-agent-1') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    id: 'sess-agent-1',
                    conversationId: 'mobile-gpt-1',
                    backend: 'claude',
                    status: 'waiting',
                    cursor: 3,
                    updatedAt: Date.now(),
                    items: [],
                    pending: [{ id: 'p-agent-1', method: 'item/commandExecution/requestApproval', params: { command: 'rm -rf x' } }],
                }));
                return;
            }
            if (req.url === '/mac/status') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, supported: true, pendingApprovals: pendingMacApprovals }));
                return;
            }
            res.writeHead(404, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ error: 'not found' }));
        });
    });

    await new Promise((resolve) => fakeMcp.listen(0, '127.0.0.1', resolve));
    t.after(() => new Promise((resolve) => fakeMcp.close(resolve)));
    const mcpPort = fakeMcp.address().port;

    const configPath = path.join(tmpDir, 'relay.json');
    const vaultsRoot = path.join(tmpDir, 'vaults');
    initConfig({
        configPath,
        mcpUrl: `http://127.0.0.1:${mcpPort}`,
        listenPort: 0,
        workspaces: [{ id: 'proj', name: 'Project', path: workspaceDir }],
        voiceVaults: { deepseek: { ...vault, secret: 'not-for-handshake' }, invalid: vault },
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, {
        vaultsRoot,
        petAssets: null,
        disableMdns: true,
        disableLanWatch: true,
        disableCloudTunnel: true,
    });
    const bound = await relay.listen();
    t.after(() => relay.close());

    // 1. Handshake advertises additive Phase 4 capabilities on modern MCP
    const hs1 = await reqJson(bound.port, '/v1/handshake', { token: config.pairingToken });
    assert.equal(hs1.status, 200);
    assert.equal(hs1.json.capabilities.agentAccounts, true);
    assert.equal(hs1.json.capabilities.approvalPolicies, true);
    assert.equal(hs1.json.capabilities.unifiedApprovals, true);
    assert.equal(hs1.json.capabilities.characterVault, true);
    assert.equal(hs1.json.capabilities.scopedCharacterVault, true);
    assert.deepEqual(hs1.json.voiceVaults, { deepseek: vault });

    // 2. GET /v1/agents/codex/accounts returns strictly sanitized {id, name, source}
    const accts = await reqJson(bound.port, '/v1/agents/codex/accounts', { token: config.pairingToken });
    assert.equal(accts.status, 200);
    assert.deepEqual(accts.json.accounts, [
        { id: 'default', name: '默认' },
        { id: codexUUID, name: 'Personal' },
        { id: accountId, name: 'Work (GrokX)', source: 'grokx' },
    ]);
    assert.equal(accts.raw.includes('sk-never-leak'), false);
    assert.equal(accts.raw.includes('/Users/secret'), false);

    const create = { conversationId: 'conv-1', backend: 'codex', workspaceId: 'proj', accountId };
    for (const policy of ['ask', 'readonly']) {
        const rejected = await reqJson(bound.port, '/v1/sessions', {
            method: 'POST', token: config.pairingToken, body: { ...create, approvalMode: policy },
        });
        assert.equal(rejected.status, 501);
        assert.equal(rejected.json.code, 'UNSUPPORTED_FEATURE');
    }
    assert.ok(!seenRequests.some((r) => r.url === '/agents/account-approval-sessions'));
    // 3. Named accountId + approvalMode routes to /agents/account-approval-sessions and /approval-turns
    const created = await reqJson(bound.port, '/v1/sessions', {
        method: 'POST',
        token: config.pairingToken,
        body: {
            conversationId: 'conv-1',
            backend: 'codex',
            workspaceId: 'proj',
            accountId,
            roleId: 'deepseek',
            approvalMode: 'on-request',
        },
    });
    assert.equal(created.status, 200);
    assert.equal(created.json.accountId, accountId);
    assert.equal(created.json.approvalMode, 'on-request');
    assert.ok(seenRequests.some((r) => r.url === '/agents/account-approval-sessions' && r.body.accountId === accountId));

    for (const wrong of [{ accountId: codexUUID }, { accountId: 'default' }, { workspaceId: 'other' },
        { roleId: 'gpt' }, { backend: 'claude' }]) {
        const mismatch = await reqJson(bound.port, '/v1/sessions/sess-acct-1/turns', {
            method: 'POST', token: config.pairingToken,
            body: { requestId: 'bad', text: 'do not submit', approvalMode: 'on-request', ...wrong },
        });
        assert.equal(mismatch.status, 409);
        assert.equal(mismatch.json.code, 'TARGET_MISMATCH');
    }
    assert.ok(!seenRequests.some((r) => r.url.endsWith('turns')));
    const turn = await reqJson(bound.port, '/v1/sessions/sess-acct-1/turns', {
        method: 'POST',
        token: config.pairingToken,
        body: { requestId: 'req-1', text: 'check repo', approvalMode: 'on-request', accountId, workspaceId: 'proj', roleId: 'deepseek', backend: 'codex' },
    });
    assert.equal(turn.status, 200);
    assert.deepEqual(turn.json.submission, { requestId: 'req-1', id: 'req-1', state: 'accepted', turnId: 'turn-1' });
    const missing = await reqJson(bound.port, '/v1/sessions/sess-acct-1/turns', {
        method: 'POST', token: config.pairingToken,
        body: { requestId: 'missing', text: 'no receipt', approvalMode: 'on-request', accountId },
    });
    assert.equal(missing.status, 502);
    assert.equal(missing.json.acceptanceUnknown, true);
    assert.ok(seenRequests.some((r) => r.url === '/agents/account-sessions/sess-acct-1/approval-turns'));

    assert.equal(hs1.json.capabilities.progressSync, true);
    const sync = await reqJson(bound.port, '/v1/sessions/sess-acct-1/sync', {
        method: 'POST', token: config.pairingToken, body: {},
    });
    assert.equal(sync.status, 200);
    assert.equal(sync.json.cursor, 9);
    assert.equal(sync.json.accountId, accountId);
    assert.ok(seenRequests.some(r => r.url === '/agents/account-sessions/sess-acct-1/sync'));
    assert.ok(!seenRequests.some(r => r.url === '/agents/sessions/sess-acct-1/sync'));

    // 4. Unified live-summary combines Agent + Mac Tier2 pending approvals within <= 1 KiB
    pendingMacApprovals = [{ id: 'mac-1', title: '点击确认按钮' }, { id: 'mac-2', title: '输入密码框' }];
    const live = await reqJson(bound.port, '/v1/live-summary', { token: config.pairingToken });
    assert.equal(live.status, 200);
    assert.equal(live.json.pendingAgentApprovals, 1);
    assert.equal(live.json.pendingMacApprovals, 2);
    assert.equal(live.json.pendingApprovalTotal, 3);
    assert.equal(live.json.focus.pendingCount, 3);
    assert.ok(Buffer.byteLength(live.raw, 'utf8') <= MAX_LIVE_SUMMARY_BYTES);

    // 5. Downgrade safety: older MCP without agentAccountApi returns explicit 501 (never silent fallback)
    modernMcp = false;
    const hsOld = await reqJson(bound.port, '/v1/handshake', { token: config.pairingToken });
    assert.equal(hsOld.json.capabilities.agentAccounts, false);
    assert.equal(hsOld.json.capabilities.progressSync, false);
    assert.equal(hsOld.json.capabilities.approvalPolicies, false);

    const acctsOld = await reqJson(bound.port, '/v1/agents/codex/accounts', { token: config.pairingToken });
    assert.equal(acctsOld.status, 501);
    assert.equal(acctsOld.json.code, 'UNSUPPORTED_FEATURE');

    const failCreate = await reqJson(bound.port, '/v1/sessions', {
        method: 'POST',
        token: config.pairingToken,
        body: {
            conversationId: 'conv-old',
            backend: 'codex',
            workspaceId: 'proj',
            accountId,
        },
    });
    assert.equal(failCreate.status, 501);
    assert.equal(failCreate.json.code, 'UNSUPPORTED_FEATURE');

    // 6. Character Vault voice context (<= 2 KiB + secret scrubbing) & receipt append
    const charDir = path.join(vaultsRoot, 'usr_mark', 'chr_deepseek_feiyu');
    fs.mkdirSync(path.join(charDir, 'handoffs'), { recursive: true });
    fs.writeFileSync(path.join(charDir, 'vault.json'), JSON.stringify({
        userId: 'usr_mark',
        characterId: 'chr_deepseek_feiyu',
        displayName: '大肥鱼',
    }));
    fs.writeFileSync(
        path.join(charDir, 'persona.md'),
        '你是大肥鱼，用户的长期编程搭档。禁止泄漏 Bearer secret_token_1234567890 和 sk-ant-abcdef1234567890。'
    );
    fs.writeFileSync(path.join(charDir, 'handoffs', 'h1.json'), JSON.stringify({
        handoffId: 'h1',
        goal: '完成 Phase 4 跨端记忆闭环',
        nextSteps: ['跑完 mobile-relay 单测', '确认 Android 编译'],
    }));

    const authorized = { token: config.pairingToken };
    const loadVault = (input) => reqJson(bound.port, '/v1/vault/context?' + new URLSearchParams(input), authorized);
    const unscoped = await loadVault({});
    assert.equal(unscoped.json.found, false);
    const target = { workspaceId: 'proj', sessionId: 'sess-acct-1', accountId };
    fs.writeFileSync(path.join(charDir, 'handoffs', 'h2.json'), JSON.stringify({
        ...target, handoffId: 'h2', goal: 'scoped work only',
    }));
    fs.writeFileSync(path.join(charDir, 'handoffs', 'h3.json'), JSON.stringify({
        ...target, accountId: 'default', handoffId: 'h3', goal: 'other account',
    }));
    const ctxRes = await loadVault(identity);
    assert.equal(ctxRes.status, 200);
    assert.equal(ctxRes.json.found, true);
    assert.equal(ctxRes.json.displayName, '大肥鱼');
    assert.ok(ctxRes.json.byteLength <= MAX_VOICE_CONTEXT_BYTES);
    assert.equal(ctxRes.json.instructionsSummary.includes('secret_token_1234567890'), false);
    assert.equal(ctxRes.json.instructionsSummary.includes('sk-ant-abcdef1234567890'), false);
    assert.doesNotMatch(ctxRes.raw, /Phase 4|scoped work only|other account/);
    assert.deepEqual(ctxRes.json.activeHandoffs, []);
    for (const wrong of [{ userId: 'somebodyElse' }, { roleId: 'gpt' }, { characterId: 'anotherRole' }]) {
        const invalid = { ...identity, ...wrong };
        assert.equal((await loadVault(invalid)).status, 403);
        assert.equal((await reqJson(bound.port, '/v1/vault/receipts', {
            ...authorized, method: 'POST', body: { ...invalid, summary: 'blocked' },
        })).status, 403);
    }
    assert.equal((await loadVault({ ...identity, ...target, workspaceId: 'other' })).status, 409);
    const work = await loadVault({ ...identity, ...target });
    assert.equal(work.status, 200);
    assert.deepEqual(work.json.activeHandoffs.map(h => h.goal), ['scoped work only']);
    assert.doesNotMatch(work.json.instructionsSummary, /scoped work only/);

    const receiptRes = await reqJson(bound.port, '/v1/vault/receipts', {
        method: 'POST',
        token: config.pairingToken,
        body: {
            ...identity,
            ...target,
            title: '语音派活完成',
            summary: '已通过语音派发 Codex 完成 Phase 4 验证，Bearer leak_token_999999999999',
            poseHint: 'happy',
        },
    });
    assert.equal(receiptRes.status, 201);
    assert.equal(receiptRes.json.ok, true);
    const receiptsDir = path.join(charDir, 'receipts');
    const files = fs.readdirSync(receiptsDir);
    assert.equal(files.length, 1);
    const line = JSON.parse(fs.readFileSync(path.join(receiptsDir, files[0]), 'utf8').trim());
    assert.equal(line.domain, 'realtime_voice');
    assert.equal(line.summary.includes('leak_token_999999999999'), false);
});

test('compactLiveSummary synthesizes Mac-only waitingApproval focus under 1 KiB when no Agent session is active', () => {
    const summary = compactLiveSummary([], {
        hostName: 'Marks-MacBook-Air',
        daemonOnline: true,
        macPendingApprovals: [{ id: 'mac-99', title: '点击微信发送按钮' }],
    });
    assert.equal(summary.pendingAgentApprovals, 0);
    assert.equal(summary.pendingMacApprovals, 1);
    assert.equal(summary.pendingApprovalTotal, 1);
    assert.equal(summary.focus.phase, 'waitingApproval');
    assert.equal(summary.focus.backend, 'mac_control');
    assert.equal(summary.focus.pendingCount, 1);
    assert.ok(Buffer.byteLength(JSON.stringify(summary), 'utf8') <= MAX_LIVE_SUMMARY_BYTES);
});

test('vaultBridge handles missing vaults gracefully without throwing', () => {
    const missing = loadVoiceContextSummary({ vaultsRoot: path.join(os.tmpdir(), 'non-existent-baifan-vaults-xyz') });
    assert.equal(missing.ok, true);
    assert.equal(missing.found, false);
    assert.equal(missing.byteLength, 0);
    assert.throws(() => appendVoiceReceipt({ summary: '   ' }), /Non-empty summary/);
});

test('scoped vault refuses ambiguous and mismatched metadata or linked paths', (t) => {
    const vaultsRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-scoped-vault-'));
    t.after(() => fs.rmSync(vaultsRoot, { recursive: true, force: true }));
    const identity = { vaultsRoot, userId: 'user', characterId: 'fish' };
    const folder = path.join(vaultsRoot, 'user', 'fish');
    fs.mkdirSync(folder, { recursive: true });
    const metaFile = path.join(folder, 'vault.json');
    fs.writeFileSync(metaFile, '{"userId":"other","characterId":"fish"}');
    assert.equal(loadVoiceContextSummary(identity).found, false);
    assert.equal(appendVoiceReceipt({ ...identity, summary: 'wrong owner' }).ok, false);
    assert.equal(fs.existsSync(path.join(folder, 'receipts')), false);
    fs.writeFileSync(metaFile, '{"userId":"user","characterId":"fish"}');
    assert.equal(loadVoiceContextSummary(identity).found, true);
    assert.equal(loadVoiceContextSummary({ vaultsRoot }).found, false);
    assert.equal(loadVoiceContextSummary({ vaultsRoot, userId: 'user' }).found, false);
    assert.equal(loadVoiceContextSummary({ ...identity, characterId: '..' }).found, false);
    if (process.platform !== 'win32') {
        const other = path.join(vaultsRoot, 'other');
        fs.mkdirSync(other);
        fs.writeFileSync(path.join(other, 'p.md'), 'another persona');
        fs.symlinkSync(path.join(other, 'p.md'), path.join(folder, 'persona.md'));
        fs.symlinkSync(other, path.join(folder, 'receipts'));
        assert.equal(loadVoiceContextSummary(identity).instructionsSummary, '');
        assert.equal(appendVoiceReceipt({ ...identity, summary: 'blocked' }).ok, false);
        assert.deepEqual(fs.readdirSync(other), ['p.md']);
    }
});

test('receipt compatibility: compact snapshots keep only unambiguous request IDs', () => {
    const compact = lastSubmission => compactSession({ id: 's', lastSubmission }).lastSubmission;
    const current = { requestId: 'r', state: 'accepted', turnId: 't' };
    assert.deepEqual(compact(current), current); // Existing relays send only requestId.
    assert.deepEqual(compact({ ...current, id: 'r', futureKey: 'ignored' }), current);
    assert.deepEqual(compact({ requestId: 'r' }), { requestId: 'r', state: 'unknown' });
    assert.deepEqual(compact({ ...current, state: 'future' }), { ...current, state: 'future' });
    for (const receipt of [undefined, {}, { id: 'r', state: 'accepted' }, { ...current, id: 'other' }]) {
        assert.equal(compact(receipt), undefined, JSON.stringify(receipt));
    }
});

test('receipt compatibility: direct and fallback receipts reject conflicting IDs without resubmission', async (t) => {
    const { Readable } = require('node:stream');
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'relay-receipt-'));
    t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
    let response;
    let calls = 0;
    const relay = createRelayServer({
        listenHost: '127.0.0.1', listenPort: 0, pairingToken: 'fixture',
        sessionMetaPath: path.join(tmp, 'sessions.json'),
    }, {
        petAssets: null, pairApprover: null, vaultsRoot: tmp,
        mcpClient: { sendTurn() { calls++; return response; } },
    });
    // Exercise the actual dispatcher without binding a socket.
    function submit(reply) {
        response = reply;
        const req = Readable.from([Buffer.from(JSON.stringify({ requestId: 'r', text: 'test' }))]);
        req.method = 'POST';
        req.url = '/v1/sessions/s/turns';
        req.headers = { authorization: 'Bearer fixture', 'content-type': 'application/json' };
        return new Promise(resolve => relay.server.emit('request', req, {
            writeHead(status) { this.status = status; },
            end(data) { resolve({ status: this.status, body: JSON.parse(data) }); },
        }));
    }
    const accepted = { state: 'accepted' };
    const session = { id: 's' };
    // A native direct result can omit both IDs. A snapshot needs its own requestId.
    for (const reply of [
        { session, submission: accepted },
        { session, submission: { ...accepted, id: 'r' } },
        { session, submission: { ...accepted, requestId: 'r', futureKey: true } },
        { session, submission: { ...accepted, requestId: 'r', id: 'r' } },
        { session: { ...session, lastSubmission: { ...accepted, requestId: 'r' } } },
        { session: { ...session, lastSubmission: { ...accepted, requestId: 'r', id: 'r' } } },
    ]) {
        const before = calls;
        const { status, body } = await submit(reply);
        assert.equal(status, 200);
        assert.equal(body.submission.requestId, 'r');
        assert.equal(body.submission.id, 'r');
        assert.equal(body.submission.state, 'accepted');
        assert.equal(calls, before + 1);
    }
    const conflicting = { ...accepted, requestId: 'r', id: 'other' };
    for (const reply of [
        { session }, { session, submission: { requestId: 'r' } },
        { session: { id: 'other' }, submission: accepted },
        { session, submission: conflicting },
        { session, submission: { ...accepted, requestId: 'other', id: 'r' } },
        { session: { ...session, lastSubmission: conflicting } },
        { session: { ...session, lastSubmission: { ...accepted, id: 'r' } } },
        { session: { ...session, lastSubmission: { ...accepted, requestId: 'r' } }, submission: conflicting },
    ]) {
        const before = calls;
        const { status, body } = await submit(reply);
        assert.equal(status, 502, JSON.stringify(reply));
        assert.equal(body.code, 'SUBMISSION_UNKNOWN');
        assert.equal(body.acceptanceUnknown, true);
        assert.equal(calls, before + 1);
    }
});

test('compact voice history only marks final replies, exposes existing account and receipt identifiers', () => {
    const items = [
        { id: 'u1', type: 'userMessage', text: 'first question' },
        { id: 'a1', type: 'agentMessage', text: 'first reply' },
        { id: 'u2', type: 'userMessage', text: 'second question' },
        { id: 'note', type: 'agentMessage', text: 'working', phase: 'commentary' },
        { id: 'a2', type: 'agentMessage', text: 'second reply', phase: 'final_answer' },
    ];
    const reply = { id: 'session', backend: 'codex', title: 'Project', status: 'completed', items,
        lastSubmission: { requestId: 'req', state: 'accepted', turnId: 'turn', extra: 'private' } };
    const complete = compactSession(reply);
    assert.equal(complete.title, 'Project');
    assert.equal(complete.accountId, 'default');
    assert.deepEqual(complete.lastSubmission, { requestId: 'req', state: 'accepted', turnId: 'turn' });
    assert.deepEqual(complete.messages.map(m => m.final), [true, true, true, false, true]);
    for (const status of ['starting', 'running', 'waiting', 'uncertain', 'interrupted', 'failed', 'error']) {
        const compacted = compactSession({ ...reply, status });
        assert.equal(compacted.messages[1].final, true);
        assert.equal(compacted.messages.at(-1).final, false);
    }
    const partial = compactSession({ ...reply, progressSync: { state: 'partial' } });
    assert.ok(partial.messages.filter(m => m.role === 'assistant').every(m => !m.final));
    items.at(-1).truncated = true;
    assert.equal(compactSession(reply).messages.at(-1).truncated, true);
    items.at(-1).interrupted = true;
    assert.equal(compactSession(reply).messages.at(-1).final, false);
});
