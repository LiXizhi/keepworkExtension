'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { initConfig, loadConfig } = require('../src/config.cjs');
const { createRelayServer } = require('../src/server.cjs');
const { compactLiveSummary, MAX_LIVE_SUMMARY_BYTES } = require('../src/compact.cjs');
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
                    ...(modernMcp ? { agentAccountApi: 'codex-v1', agentApprovalApi: 'codex-v1', agentProgressSyncApi: 'v1' } : {}),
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
            if (req.url === '/agents/accounts') {
                if (!modernMcp) {
                    res.writeHead(404, { 'Content-Type': 'application/json' });
                    res.end(JSON.stringify({ error: 'not found' }));
                    return;
                }
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    version: 1,
                    codex: [
                        { id: 'acct_work', name: 'Work (GrokX)', source: 'grokx', homeDir: '/Users/secret/.codex-work', token: 'sk-never-leak' },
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
            if (req.url === '/agents/account-sessions/sess-acct-1/sync') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ id: 'sess-acct-1', backend: 'codex', status: 'running', cursor: 9 }));
                return;
            }
            if (req.url === '/agents/account-sessions/sess-acct-1/approval-turns') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    submission: { id: body.requestId, state: 'accepted' },
                    session: {
                        id: 'sess-acct-1',
                        conversationId: 'conv-1',
                        backend: 'codex',
                        accountId: 'acct_work',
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

    // 2. GET /v1/agents/codex/accounts returns strictly sanitized {id, name, source}
    const accts = await reqJson(bound.port, '/v1/agents/codex/accounts', { token: config.pairingToken });
    assert.equal(accts.status, 200);
    assert.deepEqual(accts.json.accounts, [{ id: 'acct_work', name: 'Work (GrokX)', source: 'grokx' }]);
    assert.equal(accts.raw.includes('sk-never-leak'), false);
    assert.equal(accts.raw.includes('/Users/secret'), false);

    // 3. Named accountId + approvalMode routes to /agents/account-approval-sessions and /approval-turns
    const created = await reqJson(bound.port, '/v1/sessions', {
        method: 'POST',
        token: config.pairingToken,
        body: {
            conversationId: 'conv-1',
            backend: 'codex',
            workspaceId: 'proj',
            accountId: 'acct_work',
            approvalMode: 'readonly',
        },
    });
    assert.equal(created.status, 200);
    assert.equal(created.json.accountId, 'acct_work');
    assert.equal(created.json.approvalMode, 'readonly');
    assert.ok(seenRequests.some((r) => r.url === '/agents/account-approval-sessions' && r.body.accountId === 'acct_work'));

    const turn = await reqJson(bound.port, '/v1/sessions/sess-acct-1/turns', {
        method: 'POST',
        token: config.pairingToken,
        body: { requestId: 'req-1', text: 'check repo', approvalMode: 'readonly' },
    });
    assert.equal(turn.status, 200);
    assert.ok(seenRequests.some((r) => r.url === '/agents/account-sessions/sess-acct-1/approval-turns'));

    assert.equal(hs1.json.capabilities.progressSync, true);
    const sync = await reqJson(bound.port, '/v1/sessions/sess-acct-1/sync', {
        method: 'POST', token: config.pairingToken, body: {},
    });
    assert.equal(sync.status, 200);
    assert.equal(sync.json.cursor, 9);
    assert.equal(sync.json.accountId, 'acct_work');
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
            accountId: 'acct_work',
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

    const ctxRes = await reqJson(bound.port, '/v1/vault/context', { token: config.pairingToken });
    assert.equal(ctxRes.status, 200);
    assert.equal(ctxRes.json.found, true);
    assert.equal(ctxRes.json.displayName, '大肥鱼');
    assert.ok(ctxRes.json.byteLength <= MAX_VOICE_CONTEXT_BYTES);
    assert.equal(ctxRes.json.instructionsSummary.includes('secret_token_1234567890'), false);
    assert.equal(ctxRes.json.instructionsSummary.includes('sk-ant-abcdef1234567890'), false);
    assert.match(ctxRes.json.instructionsSummary, /Phase 4/);

    const receiptRes = await reqJson(bound.port, '/v1/vault/receipts', {
        method: 'POST',
        token: config.pairingToken,
        body: {
            userId: 'usr_mark',
            characterId: 'chr_deepseek_feiyu',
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
