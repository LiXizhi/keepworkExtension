'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { initConfig } = require('../src/config.cjs');
const { compactSession } = require('../src/compact.cjs');
const { createRelayServer } = require('../src/server.cjs');

function httpRaw(baseUrl, method, pathname, { token, headers = {} } = {}) {
    return new Promise((resolve, reject) => {
        const target = new URL(pathname, baseUrl);
        const req = http.request(
            target,
            {
                method,
                headers: {
                    ...(token ? { Authorization: `Bearer ${token}` } : {}),
                    ...headers,
                },
            },
            (res) => {
                const chunks = [];
                res.on('data', (c) => chunks.push(c));
                res.on('end', () => {
                    const body = Buffer.concat(chunks);
                    let json = null;
                    try {
                        json = JSON.parse(body.toString('utf8'));
                    } catch {
                        // binary
                    }
                    resolve({ status: res.statusCode, headers: res.headers, body, json });
                });
            },
        );
        req.on('error', reject);
        req.end();
    });
}

function makeStubMcpClient() {
    return {
        health: async () => ({
            online: true,
            data: { runtimeEngine: 'rust', runtimeVersion: '0.2.83', agentSessionApi: 'v1', agentImageTurnApi: 'v1' },
        }),
        backends: async () => ({ codex: { available: true, protocolSupported: true } }),
        listSessions: async () => ({ sessions: [], nextCursor: null }),
    };
}

test('compactSession infers expanded 25+ work actions and additive pose field', () => {
    const cases = [
        { item: { type: 'commandExecution', command: 'git status && git commit -m ok', status: 'inProgress' }, wantAction: 'version-control' },
        { item: { type: 'commandExecution', command: 'psql -c "SELECT 1"', status: 'inProgress' }, wantAction: 'database-query' },
        { item: { type: 'commandExecution', command: 'hyperfine ./bench', status: 'inProgress' }, wantAction: 'profiling' },
        { item: { type: 'commandExecution', command: 'lldb ./target/app', status: 'inProgress' }, wantAction: 'debugging' },
        { item: { type: 'commandExecution', command: 'ffmpeg -i in.mp4 out.webp', status: 'inProgress' }, wantAction: 'video' },
        { item: { type: 'commandExecution', command: 'cwebp a.png -o a.webp', status: 'inProgress' }, wantAction: 'retouching' },
        { item: { type: 'fileChange', changes: [{ path: 'src/theme.css' }], status: 'inProgress' }, wantAction: 'design' },
        { item: { type: 'fileChange', changes: [{ path: 'web/App.tsx' }], status: 'inProgress' }, wantAction: 'interface-prototype' },
        { item: { type: 'fileChange', changes: [{ path: 'docs/openapi.md' }], status: 'inProgress' }, wantAction: 'api-documentation' },
        { item: { type: 'fileChange', changes: [{ path: 'res/values-zh-rCN/strings.xml' }], status: 'inProgress' }, wantAction: 'localization' },
        { item: { type: 'fileChange', changes: [{ path: 'data/report.xlsx' }], status: 'inProgress' }, wantAction: 'spreadsheet' },
        { item: { type: 'fileChange', changes: [{ path: 'deck/demo.pptx' }], status: 'inProgress' }, wantAction: 'slides' },
        { item: { type: 'mcpToolCall', tool: 'calendar_schedule_meeting', status: 'inProgress' }, wantAction: 'scheduling' },
        { item: { type: 'mcpToolCall', tool: 'mail_send_draft', status: 'inProgress' }, wantAction: 'email' },
        { item: { type: 'mcpToolCall', tool: 'summarize_notes', status: 'inProgress' }, wantAction: 'summarizing' },
    ];
    for (const c of cases) {
        const snap = compactSession({ id: 's1', status: 'running', items: [c.item], pending: [] });
        assert.equal(snap.workHint.action, c.wantAction, `Failed for ${JSON.stringify(c.item)}`);
        assert.equal(snap.workHint.pose, 'working');
    }

    assert.equal(compactSession({ id: 's2', status: 'running', items: [], pending: [] }).workHint.pose, 'thinking');
    assert.equal(compactSession({ id: 's3', status: 'waiting', items: [], pending: [] }).workHint.pose, 'waiting_approval');
    assert.equal(compactSession({ id: 's4', status: 'completed', items: [], pending: [] }).workHint.pose, 'happy');
    assert.equal(compactSession({ id: 's5', status: 'failed', items: [], pending: [], error: 'boom' }).workHint.pose, 'error');
    assert.equal(compactSession({ id: 's6', status: 'idle', items: [], pending: [] }).workHint.pose, 'idle');
});

test('mobile-relay serves Animated WebP manifest (ETag/304), core poses, scenes, and sha256 with strict auth & bounds', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-assets-'));
    const wsDir = path.join(tmp, 'ws');
    fs.mkdirSync(wsDir);
    const cacheDir = path.join(tmp, 'pet-cache');

    const { config } = initConfig({
        configPath: path.join(tmp, 'relay.json'),
        listenPort: 0,
        lanTlsEnabled: false,
        workspaces: [{ id: 'ws', name: 'WS', path: wsDir }],
    });
    const pairingToken = config.pairingToken;

    const relay = createRelayServer(config, {
        mcpClient: makeStubMcpClient(),
        disableMdns: true,
        petAssetsOptions: { cacheDir, sceneFps: 8 },
    });

    try {
        const bound = await relay.listen();
        const baseUrl = `http://${bound.host}:${bound.port}`;

        // 1. Handshake advertises petAssets capability
        const hs = await httpRaw(baseUrl, 'GET', '/v1/handshake', { token: pairingToken });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.capabilities.petAssets, true);

        // 2. Unauthenticated asset requests must be rejected
        const unauth = await httpRaw(baseUrl, 'GET', '/v1/pet-assets/manifest');
        assert.equal(unauth.status, 401);

        // 3. Manifest with ?role=gpt warms all 7 core poses and returns valid ETag
        const m1 = await httpRaw(baseUrl, 'GET', '/v1/pet-assets/manifest?role=gpt', { token: pairingToken });
        assert.equal(m1.status, 200);
        assert.ok(m1.headers.etag);
        assert.equal(m1.json.schemaVersion, 2);
        assert.equal(Object.keys(m1.json.roles.gpt.poses).length, 7);
        const idleEntry = m1.json.roles.gpt.poses.idle;
        assert.match(idleEntry.sha256, /^[a-f0-9]{64}$/);
        assert.equal(idleEntry.format, 'webp_anim');

        // 4. Conditional GET with matching ETag returns 304 Not Modified
        const m304 = await httpRaw(baseUrl, 'GET', '/v1/pet-assets/manifest?role=gpt', {
            token: pairingToken,
            headers: { 'If-None-Match': m1.headers.etag },
        });
        assert.equal(m304.status, 304);

        // 5. Fetch core pose by sha256 and verify exact digest + Animated WebP VP8X ANIM bit
        const poseRes = await httpRaw(baseUrl, 'GET', `/v1/pet-assets/sha256/${idleEntry.sha256}`, { token: pairingToken });
        assert.equal(poseRes.status, 200);
        assert.equal(poseRes.headers['content-type'], 'image/webp');
        assert.equal(poseRes.headers['x-asset-sha256'], idleEntry.sha256);
        assert.equal(poseRes.headers['x-asset-format'], 'webp_anim');
        const actualHash = crypto.createHash('sha256').update(poseRes.body).digest('hex');
        assert.equal(actualHash, idleEntry.sha256);
        assert.equal(poseRes.body.toString('ascii', 12, 16), 'VP8X');
        assert.notEqual(poseRes.body[20] & 0x02, 0);

        // 6. On-demand work scene transcode via /v1/pet-assets/scene/gpt/coding
        const sceneRes = await httpRaw(baseUrl, 'GET', '/v1/pet-assets/scene/gpt/coding', { token: pairingToken });
        assert.equal(sceneRes.status, 200);
        const sceneHash = sceneRes.headers['x-asset-sha256'];
        assert.match(sceneHash, /^[a-f0-9]{64}$/);
        assert.equal(crypto.createHash('sha256').update(sceneRes.body).digest('hex'), sceneHash);
        assert.notEqual(sceneRes.body[20] & 0x02, 0);

        // Subsequent sha256 fetch serves cached Animated WebP instantly
        const sceneByHash = await httpRaw(baseUrl, 'GET', `/v1/pet-assets/sha256/${sceneHash}`, { token: pairingToken });
        assert.equal(sceneByHash.status, 200);
        assert.equal(sceneByHash.body.length, sceneRes.body.length);

        // 7. Reject path traversal / invalid slugs / unknown hashes
        assert.equal((await httpRaw(baseUrl, 'GET', '/v1/pet-assets/sha256/not-a-hash', { token: pairingToken })).status, 400);
        assert.equal((await httpRaw(baseUrl, 'GET', '/v1/pet-assets/sha256/' + '0'.repeat(64), { token: pairingToken })).status, 404);
        assert.equal((await httpRaw(baseUrl, 'GET', '/v1/pet-assets/pose/gpt/evil', { token: pairingToken })).status, 404);
        assert.equal((await httpRaw(baseUrl, 'GET', '/v1/pet-assets/scene/gpt/archive-accession', { token: pairingToken })).status, 404);
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('mobile-relay degrades gracefully when local pet assets directory is absent', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-noassets-'));
    const wsDir = path.join(tmp, 'ws');
    fs.mkdirSync(wsDir);

    const { config } = initConfig({
        configPath: path.join(tmp, 'relay.json'),
        listenPort: 0,
        lanTlsEnabled: false,
        workspaces: [{ id: 'ws', name: 'WS', path: wsDir }],
    });
    const pairingToken = config.pairingToken;

    const relay = createRelayServer(config, {
        mcpClient: makeStubMcpClient(),
        disableMdns: true,
        petAssetsOptions: { assetsRoot: path.join(tmp, 'missing'), cacheDir: path.join(tmp, 'cache') },
    });

    try {
        const bound = await relay.listen();
        const baseUrl = `http://${bound.host}:${bound.port}`;
        const hs = await httpRaw(baseUrl, 'GET', '/v1/handshake', { token: pairingToken });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.capabilities.petAssets, false);

        const m = await httpRaw(baseUrl, 'GET', '/v1/pet-assets/manifest', { token: pairingToken });
        assert.equal(m.status, 503);
        assert.equal(m.json.code, 'PET_ASSETS_UNAVAILABLE');
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});
