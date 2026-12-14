'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { initConfig, loadConfig } = require('../src/config.cjs');
const { createRelayServer } = require('../src/server.cjs');
const { compactPendingItem } = require('../src/compact.cjs');
const { buildMcpPlist } = require('../src/launchAgent.cjs');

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

test('mobile-relay proxies /v1/mac/* and negotiates capabilities with old vs new upstream MCP', async (t) => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-mac-'));
    t.after(() => fs.rmSync(tmpDir, { recursive: true, force: true }));

    let supportsMac = true;
    let lastScreenshotPayload = null;
    let paused = false;

    const fakeMcp = http.createServer((req, res) => {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
            const raw = Buffer.concat(chunks).toString('utf8');
            const body = raw ? JSON.parse(raw) : {};
            if (req.url === '/health') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({
                    ok: true,
                    runtimeEngine: supportsMac ? 'rust' : 'node',
                    runtimeVersion: supportsMac ? '0.2.87' : '0.1.2',
                    agentSessionApi: 'v1',
                    ...(supportsMac ? { macControlApi: 'v1', screenshotApi: 'v1', computerUseApi: 'v1' } : {}),
                }));
                return;
            }
            if (req.url.startsWith('/agents/backends')) {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({}));
                return;
            }
            if (req.url === '/mac/status') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, supported: true, paused, pendingApprovals: [] }));
                return;
            }
            if (req.url === '/mac/apps') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, apps: [{ name: 'Safari', bundleId: 'com.apple.Safari' }] }));
                return;
            }
            if (req.url === '/mac/screenshot') {
                lastScreenshotPayload = body;
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, mimeType: 'image/jpeg', width: 640, height: 400, bytes: 120, dataBase64: 'AAAA' }));
                return;
            }
            if (req.url === '/mac/actions') {
                if (body.tool === 'computer_use' && body.action === 'click') {
                    res.writeHead(202, { 'Content-Type': 'application/json' });
                    res.end(JSON.stringify({ ok: true, status: 'approval_required', tier: 2, approvalId: 'mac-act-1' }));
                    return;
                }
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, status: 'completed', tier: 1 }));
                return;
            }
            if (req.url === '/mac/approvals/mac-act-1/respond') {
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, status: body.decision === 'decline' ? 'declined' : 'completed' }));
                return;
            }
            if (req.url === '/mac/stop') {
                paused = true;
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, paused: true }));
                return;
            }
            if (req.url === '/mac/resume') {
                paused = false;
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, paused: false }));
                return;
            }
            res.writeHead(404, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ error: 'not found' }));
        });
    });

    await new Promise((resolve) => fakeMcp.listen(0, '127.0.0.1', resolve));
    t.after(() => fakeMcp.close());
    const mcpPort = fakeMcp.address().port;

    const configPath = path.join(tmpDir, 'mobile-relay.json');
    initConfig({
        configPath,
        listenHost: '127.0.0.1',
        listenPort: 0,
        mcpUrl: `http://127.0.0.1:${mcpPort}`,
        workspaces: [{ id: 'ws', name: 'Workspace', path: tmpDir }],
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, { disableMdns: true, disableLanWatch: true, petAssets: null });
    const addr = await relay.listen();
    t.after(() => relay.close());

    // 1. New upstream advertises macControl + screenshots + questionApprovals
    const hsNew = await reqJson(addr.port, '/v1/handshake', { token: config.pairingToken });
    assert.equal(hsNew.status, 200);
    assert.equal(hsNew.json.capabilities.macControl, true);
    assert.equal(hsNew.json.capabilities.screenshots, true);
    assert.equal(hsNew.json.capabilities.questionApprovals, true);

    // 2. Old upstream omits macControlApi -> gracefully advertises false
    supportsMac = false;
    const hsOld = await reqJson(addr.port, '/v1/handshake', { token: config.pairingToken });
    assert.equal(hsOld.status, 200);
    assert.equal(hsOld.json.capabilities.macControl, false);
    assert.equal(hsOld.json.capabilities.screenshots, false);
    supportsMac = true;

    // 3. Screenshot clamps maxBytes <= 300 KiB and sets Cache-Control: no-store
    const shot = await reqJson(addr.port, '/v1/mac/screenshot', {
        method: 'POST',
        token: config.pairingToken,
        body: { maxWidth: 4000, maxBytes: 9999999 },
    });
    assert.equal(shot.status, 200);
    assert.equal(shot.headers['cache-control'], 'no-store');
    assert.equal(lastScreenshotPayload.maxWidth, 1920);
    assert.equal(lastScreenshotPayload.maxBytes, 300 * 1024);

    // 4. Tier 2 action returns 202 approval_required; respond declines cleanly
    const act = await reqJson(addr.port, '/v1/mac/actions', {
        method: 'POST',
        token: config.pairingToken,
        body: { tool: 'computer_use', action: 'click', x: 50, y: 60 },
    });
    assert.equal(act.status, 202);
    assert.equal(act.json.approvalId, 'mac-act-1');

    const dec = await reqJson(addr.port, '/v1/mac/approvals/mac-act-1/respond', {
        method: 'POST',
        token: config.pairingToken,
        body: { decision: 'decline' },
    });
    assert.equal(dec.status, 200);
    assert.equal(dec.json.status, 'declined');

    // 5. Emergency stop & resume
    const stop = await reqJson(addr.port, '/v1/mac/stop', {
        method: 'POST',
        token: config.pairingToken,
        body: { reason: 'user_panic' },
    });
    assert.equal(stop.status, 200);
    assert.equal(stop.json.paused, true);

    const resume = await reqJson(addr.port, '/v1/mac/resume', {
        method: 'POST',
        token: config.pairingToken,
        body: {},
    });
    assert.equal(resume.status, 200);
    assert.equal(resume.json.paused, false);

    // 6. APNs Live Activity token registration
    const reg = await reqJson(addr.port, '/v1/push/apns/register', {
        method: 'POST',
        token: config.pairingToken,
        body: { activityId: 'act-1', pushToken: 'a'.repeat(64) },
    });
    assert.equal(reg.status, 200);
    assert.equal(reg.json.registered, true);
    assert.equal(relay.getApnsTokens().length, 1);
});

test('compactPendingItem preserves structured questions and LaunchAgent prefers native mcp-rust binary', () => {
    const compacted = compactPendingItem({
        id: 'req-q1',
        method: 'item/tool/requestUserInput',
        params: {
            questions: [
                {
                    id: 'env',
                    header: '部署环境',
                    question: '要发布到哪个环境？',
                    options: [{ label: 'Staging' }, { label: 'Production' }],
                },
            ],
        },
    });
    assert.equal(compacted.questions.length, 1);
    assert.equal(compacted.questions[0].id, 'env');
    assert.equal(compacted.questions[0].header, '部署环境');
    assert.equal(compacted.questions[0].prompt, '要发布到哪个环境？');
    assert.deepEqual(compacted.questions[0].options, ['Staging', 'Production']);

    const rustPlist = buildMcpPlist({
        mcpBinaryPath: '/opt/keepwork-mcp',
        mcpCliPath: '/opt/cli.js',
        repoRoot: '/tmp/repo',
    });
    assert.match(rustPlist, /<string>\/opt\/keepwork-mcp<\/string>/);
    assert.doesNotMatch(rustPlist, /cli\.js/);

    const nodePlist = buildMcpPlist({
        nodePath: '/usr/local/bin/node',
        mcpCliPath: '/opt/cli.js',
        repoRoot: '/tmp/repo',
    });
    assert.match(nodePlist, /<string>\/usr\/local\/bin\/node<\/string>/);
    assert.match(nodePlist, /<string>\/opt\/cli\.js<\/string>/);
});
