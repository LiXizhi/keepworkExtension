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

    const permissionChanges = [];
    let supportsMac = true;
    let lastScreenshotPayload = null;
    let paused = false;

    const fakeMcp = http.createServer((req, res) => {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
            const raw = Buffer.concat(chunks).toString('utf8');
            const body = raw ? JSON.parse(raw) : {};
            if (req.url === '/admin/screenshot-permission') {
                permissionChanges.push(body);
                res.writeHead(200, { 'Content-Type': 'application/json' });
                res.end(JSON.stringify({ ok: true, ...body }));
                return;
            }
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

    // A paired mobile can revoke a desktop grant, but cannot create one.
    const permission = body => reqJson(addr.port, '/v1/mac/screenshot-permission', {
        method: 'POST', token: config.pairingToken, body,
    });
    for (const body of [{}, [], null, { allow: 'false' }, { allow: 0 },
        { alwaysAllowScreenshots: null }, { alwaysAllowScreenshots: 'true' },
        { allow: true, alwaysAllowScreenshots: false }, { allow: false, alwaysAllowScreenshots: true }]) {
        assert.equal((await permission(body)).status, 400, JSON.stringify(body));
    }
    for (const body of [{ allow: true }, { alwaysAllowScreenshots: true }]) {
        const result = await permission(body);
        assert.equal(result.status, 403);
        assert.equal(result.json.code, 'SCREENSHOT_PERMISSION_REQUIRES_DESKTOP');
    }
    assert.deepEqual(permissionChanges, []);
    for (const body of [{ alwaysAllowScreenshots: false }, { allow: false },
        { allow: false, alwaysAllowScreenshots: false, source: 'mobile' }]) {
        const revoked = await permission(body);
        assert.equal(revoked.status, 200);
        assert.equal(revoked.json.alwaysAllowScreenshots, false);
    }
    assert.deepEqual(permissionChanges, Array(3).fill({ alwaysAllowScreenshots: false }));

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

test('Mac event snapshots and blocked legacy frames carry metadata only; live summary counts cards', async (t) => {
    const { EventEmitter } = require('node:events');
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-synthetic-mac-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const marker = 'fixture-image';
    const approval = { id: 'A', title: 'Confirm', thumbnailJpegBase64: marker, thumbnailBase64: marker };
    const status = { ok: true, stopped: false, alwaysAllowScreenshots: true, pendingApprovals: [approval] };
    let sink;
    const mcpClient = {
        macStatus: async () => status,
        openMacEventStream(callbacks) { sink = callbacks; return () => {}; },
        health: async () => ({ online: true, data: { macControlApi: 'v1' } }),
        listSessions: async () => ({ sessions: [] }),
    };
    const config = { listenHost: '127.0.0.1', listenPort: 0, pairingToken: 'synthetic', sessionMetaPath: path.join(dir, 'meta.json') };
    const relay = createRelayServer(config, { mcpClient, pairApprover: null, petAssets: null, vaultsRoot: dir });
    t.after(() => relay.close());
    // Feed the request listener in process. No listener, socket or daemon is started.
    async function read(url, blocked = false) {
        const res = new EventEmitter();
        res.writeHead = code => { assert.equal(code, 200); };
        res.frames = [];
        res.write = chunk => { res.frames.push(JSON.parse(chunk)); return !blocked; };
        res.end = res.write;
        relay.server.emit('request', { url, method: 'GET', headers: { authorization: 'Bearer synthetic' } }, res);
        await new Promise(resolve => setImmediate(resolve));
        return res;
    }
    const events = await read('/v1/mac/events', true);
    t.after(() => events.emit('close'));
    assert.equal(events.frames[0].status.pendingApprovals[0].id, 'A');
    sink.onEvent({ type: 'approval_resolved', approvalId: 'A', result: { afterScreenshotBase64: marker } });
    assert.equal(events.frames.length, 1);
    events.emit('drain');
    assert.equal(events.frames[1].approvalId, 'A');
    sink.onEvent({ type: 'approval_requested', approval, extra: { dataBase64: marker, imageBase64: marker } });
    events.emit('drain');
    assert.equal(events.frames[2].approval.id, 'A');
    const summary = (await read('/v1/live-summary')).frames[0];
    assert.equal(summary.pendingMacApprovals, 1);
    assert.equal(JSON.stringify(summary).includes(marker), false);
    const current = (await read('/v1/mac/status')).frames[0];
    assert.equal(current.pendingApprovals[0].thumbnailJpegBase64, marker);
    assert.deepEqual(events.frames.map(row => JSON.stringify(row).includes(marker)), [false, false, false]);
});

test('Mac capture respects explicit upstream denial and retains authorized previews and non-image actions', async (t) => {
    const { Readable } = require('node:stream');
    const { EventEmitter } = require('node:events');
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-synthetic-mac-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const config = { listenHost: '127.0.0.1', listenPort: 0, pairingToken: 'synthetic', sessionMetaPath: path.join(dir, 'meta.json') };
    const approval = { id: 'A', thumbnailBase64: 'fixture' };
    let granted = false;
    let captures = 0;
    let release, started;
    const mcpClient = {
        macStatus: async () => ({ ok: true, alwaysAllowScreenshots: granted, pendingApprovals: [approval] }),
        macAction: async input => input.action === 'screenshot'
            ? (++captures, { imageBase64: 'fixture' }) : { status: 'pending_approval', approval },
        macScreenshot: async () => {
            captures++;
            if (started) await new Promise(resolve => { release = resolve; started(); });
            return { dataBase64: 'fixture' };
        },
        macRespondApproval: async () => ({ executed: true, result: { afterScreenshotBase64: 'fixture' } }),
        macSetScreenshotPermission: async () => ({ ok: true, alwaysAllowScreenshots: granted = false }),
    };
    const relay = createRelayServer(config, { mcpClient, pairApprover: null, petAssets: null, vaultsRoot: dir });
    t.after(() => relay.close());
    const send = (name, body) => new Promise(resolve => {
        const req = Readable.from(body ? [Buffer.from(JSON.stringify(body))] : []);
        req.method = body ? 'POST' : 'GET';
        req.url = '/v1/mac/' + name;
        req.headers = { authorization: 'Bearer synthetic', 'content-type': 'application/json' };
        const res = new EventEmitter();
        res.writeHead = code => { res.status = code; };
        res.end = raw => resolve({ status: res.status, data: JSON.parse(raw) });
        relay.server.emit('request', req, res);
    });
    const action = { tool: 'computer_use', action: 'screenshot' };
    assert.equal((await send('screenshot', {})).status, 403);
    assert.equal((await send('actions', action)).status, 403);
    assert.equal(captures, 0);
    assert.equal((await send('status')).data.pendingApprovals[0].thumbnailBase64, undefined);
    const queued = await send('actions', { tool: 'mac_ui', action: 'press_element' });
    assert.deepEqual(queued, { status: 202, data: { status: 'pending_approval', approval: { id: 'A' } } });
    const reply = await send('approvals/A/respond', { decision: 'accept' });
    assert.equal(reply.data.executed, true);
    assert.equal(reply.data.result.afterScreenshotBase64, undefined);
    granted = true;
    assert.equal((await send('screenshot', {})).data.dataBase64, 'fixture');
    assert.equal((await send('actions', action)).data.imageBase64, 'fixture');
    assert.equal((await send('approvals/A/respond', { decision: 'accept' })).data.result.afterScreenshotBase64, 'fixture');
    granted = undefined;
    assert.equal((await send('screenshot', {})).data.dataBase64, 'fixture');
    granted = true;
    const begun = new Promise(resolve => { started = resolve; });
    const late = send('screenshot', {});
    await begun;
    await send('screenshot-permission', { alwaysAllowScreenshots: false });
    granted = true;
    release();
    assert.equal((await late).status, 403);
});
