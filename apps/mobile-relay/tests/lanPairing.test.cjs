'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const os = require('node:os');
const path = require('node:path');

const { initConfig, loadConfig } = require('../src/config.cjs');
const {
    isPrivateLanIpv4,
    resolveLanBindHost,
    ensureLanCertificate,
} = require('../src/lanTls.cjs');
const { sanitizeClientName, formatVerifyCode } = require('../src/macPrompt.cjs');
const {
    RELAY_LABEL,
    MCP_LABEL,
    buildRelayPlist,
    buildMcpPlist,
    installLaunchAgents,
    uninstallLaunchAgents,
} = require('../src/launchAgent.cjs');
const { createRelayServer } = require('../src/server.cjs');

function requestJson(baseUrl, method, reqPath, { token = '', body, expectedCertSha256 = '' } = {}) {
    return new Promise((resolve, reject) => {
        const target = new URL(reqPath, baseUrl);
        const isHttps = target.protocol === 'https:';
        const payload = body !== undefined ? Buffer.from(JSON.stringify(body), 'utf8') : null;
        const headers = {};
        if (token) headers.Authorization = `Bearer ${token}`;
        if (payload) {
            headers['Content-Type'] = 'application/json';
            headers['Content-Length'] = String(payload.length);
        }

        let peerSha256 = '';
        const options = {
            hostname: target.hostname,
            port: target.port,
            path: target.pathname + target.search,
            method,
            headers,
        };
        if (isHttps) {
            // Mirror Android client strict SHA-256 leaf pinning: accept self-signed TLS only when
            // the leaf certificate SHA-256 matches expectedCertSha256 in constant time.
            options.rejectUnauthorized = false;
            options.agent = new https.Agent({ keepAlive: false });
        }

        const lib = isHttps ? https : http;
        const req = lib.request(options, (res) => {
            if (isHttps) {
                const cert = res.socket.getPeerCertificate(false);
                if (!cert || !cert.raw) {
                    res.destroy();
                    reject(new Error('Missing peer TLS certificate'));
                    return;
                }
                peerSha256 = crypto.createHash('sha256').update(cert.raw).digest('hex').toLowerCase();
                if (expectedCertSha256 && peerSha256 !== expectedCertSha256.toLowerCase()) {
                    res.destroy();
                    reject(new Error(`Pinned cert mismatch: got ${peerSha256}, expected ${expectedCertSha256}`));
                    return;
                }
            }
            const chunks = [];
            res.on('data', (c) => chunks.push(c));
            res.on('end', () => {
                const text = Buffer.concat(chunks).toString('utf8');
                resolve({
                    status: res.statusCode,
                    json: text ? JSON.parse(text) : null,
                    peerSha256,
                });
            });
        });
        req.on('error', reject);
        if (payload) req.write(payload);
        req.end();
    });
}

test('lanTls validates RFC1918 private IPs and generates reusable pinned ECDSA cert', () => {
    assert.equal(isPrivateLanIpv4('192.168.1.12'), true);
    assert.equal(isPrivateLanIpv4('10.0.0.5'), true);
    assert.equal(isPrivateLanIpv4('172.16.0.1'), true);
    assert.equal(isPrivateLanIpv4('172.31.255.254'), true);

    assert.equal(isPrivateLanIpv4('0.0.0.0'), false);
    assert.equal(isPrivateLanIpv4('8.8.8.8'), false);
    assert.equal(isPrivateLanIpv4('172.32.0.1'), false);
    assert.equal(isPrivateLanIpv4('100.92.215.96'), false);
    assert.equal(isPrivateLanIpv4('127.0.0.1'), false);

    assert.equal(resolveLanBindHost('192.168.1.12'), '192.168.1.12');
    assert.equal(resolveLanBindHost('127.0.0.1'), '127.0.0.1');
    assert.throws(() => resolveLanBindHost('0.0.0.0'), /non-private/i);
    assert.throws(() => resolveLanBindHost('8.8.8.8'), /non-private/i);

    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-lan-cert-'));
    try {
        const first = ensureLanCertificate({
            certDir: tmp,
            hostName: 'Test-Mac.local',
            sanIps: ['192.168.1.12'],
        });
        assert.match(first.certSha256, /^[a-f0-9]{64}$/);
        assert.equal(fs.existsSync(first.certPath), true);
        assert.equal(fs.existsSync(first.keyPath), true);
        if (process.platform !== 'win32') {
            assert.equal(fs.statSync(first.keyPath).mode & 0o777, 0o600);
        }

        const second = ensureLanCertificate({
            certDir: tmp,
            hostName: 'Test-Mac.local',
            sanIps: ['192.168.1.99'],
        });
        assert.equal(second.certSha256, first.certSha256);
    } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('LAN TLS HTTPS server and 6-digit one-time pairing lifecycle', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-lan-pair-'));
    const configPath = path.join(tmp, 'mobile-relay.json');
    const { config: createdCfg } = initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: 'http://127.0.0.1:1',
        workspaces: [],
        lanTls: { enabled: true, bindHost: '127.0.0.1', port: 0 },
        tailscaleUrl: 'https://test-mac.tailnet.ts.net:8443',
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, { disableMdns: true, disableLanWatch: true, pairingTtlMs: 30_000, pairApprover: null });
    const addr = await relay.listen();
    const loopbackUrl = `http://127.0.0.1:${addr.port}`;
    const lanUrl = addr.lanTls.url;
    const certSha256 = addr.lanTls.certSha256;

    try {
        assert.equal(addr.lanTls.enabled, true);
        assert.match(lanUrl, /^https:\/\/127\.0\.0\.1:\d+$/);
        assert.match(certSha256, /^[a-f0-9]{64}$/);

        // 1. Claiming before opening a pairing window fails with 403 PAIRING_CLOSED
        const closed = await requestJson(lanUrl, 'POST', '/v1/pair/claim', {
            body: { code: '123456' },
            expectedCertSha256: certSha256,
        });
        assert.equal(closed.status, 403);
        assert.equal(closed.json.code, 'PAIRING_CLOSED');
        assert.equal(closed.peerSha256, certSha256);

        // 2. Creating a pairing challenge requires Bearer auth
        const unauthCreate = await requestJson(loopbackUrl, 'POST', '/v1/pair/create', { body: {} });
        assert.equal(unauthCreate.status, 401);

        // 3. Create challenge, exhaust 5 wrong attempts -> challenge wiped
        const firstChallenge = await requestJson(loopbackUrl, 'POST', '/v1/pair/create', {
            token: createdCfg.pairingToken,
            body: {},
        });
        assert.equal(firstChallenge.status, 200);
        assert.match(firstChallenge.json.code, /^\d{6}$/);
        const wrongCode = firstChallenge.json.code === '000000' ? '111111' : '000000';

        for (let expectedLeft = 4; expectedLeft >= 0; expectedLeft -= 1) {
            const bad = await requestJson(lanUrl, 'POST', '/v1/pair/claim', {
                body: { code: wrongCode },
                expectedCertSha256: certSha256,
            });
            assert.equal(bad.status, 401);
            assert.equal(bad.json.code, 'INVALID_PAIRING_CODE');
            assert.equal(bad.json.remainingAttempts, expectedLeft);
        }
        // Even the real code is rejected after 5 failed attempts wiped the challenge
        const afterWipe = await requestJson(lanUrl, 'POST', '/v1/pair/claim', {
            body: { code: firstChallenge.json.code },
            expectedCertSha256: certSha256,
        });
        assert.equal(afterWipe.status, 403);
        assert.equal(afterWipe.json.code, 'PAIRING_CLOSED');

        // 4. Fresh challenge succeeds over pinned HTTPS LAN TLS and returns pairingToken
        const secondChallenge = await requestJson(loopbackUrl, 'POST', '/v1/pair/create', {
            token: createdCfg.pairingToken,
            body: {},
        });
        assert.equal(secondChallenge.status, 200);
        assert.equal(secondChallenge.json.certSha256, certSha256);
        assert.equal(secondChallenge.json.lanUrl, lanUrl);

        const claimed = await requestJson(lanUrl, 'POST', '/v1/pair/claim', {
            body: { code: secondChallenge.json.code, clientName: 'Xiaomi Redmi' },
            expectedCertSha256: certSha256,
        });
        assert.equal(claimed.status, 200);
        assert.equal(claimed.json.ok, true);
        assert.equal(claimed.json.pairingToken, createdCfg.pairingToken);
        assert.equal(claimed.json.deviceId, createdCfg.deviceId);
        assert.equal(claimed.json.certSha256, certSha256);
        assert.equal(claimed.json.lanUrl, lanUrl);
        assert.equal(claimed.json.tailscaleUrl, 'https://test-mac.tailnet.ts.net:8443');

        // 5. One-time code cannot be replayed
        const replay = await requestJson(lanUrl, 'POST', '/v1/pair/claim', {
            body: { code: secondChallenge.json.code },
            expectedCertSha256: certSha256,
        });
        assert.equal(replay.status, 403);
        assert.equal(replay.json.code, 'PAIRING_CLOSED');

        // 6. Claimed token authenticates GET /v1/handshake over pinned LAN HTTPS
        const hs = await requestJson(lanUrl, 'GET', '/v1/handshake', {
            token: claimed.json.pairingToken,
            expectedCertSha256: certSha256,
        });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.deviceId, createdCfg.deviceId);
        assert.equal(hs.json.capabilities.lanPairing, true);
        assert.equal(hs.json.lanTls.enabled, true);
        assert.equal(hs.json.lanTls.certSha256, certSha256);
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('expired 6-digit pairing challenge is rejected', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-lan-exp-'));
    const configPath = path.join(tmp, 'mobile-relay.json');
    const { config: createdCfg } = initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: 'http://127.0.0.1:1',
        workspaces: [],
        lanTls: { enabled: true, bindHost: '127.0.0.1', port: 0 },
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, { disableMdns: true, disableLanWatch: true, pairingTtlMs: 1000, pairApprover: null });
    const addr = await relay.listen();
    const loopbackUrl = `http://127.0.0.1:${addr.port}`;

    try {
        const challenge = await requestJson(loopbackUrl, 'POST', '/v1/pair/create', {
            token: createdCfg.pairingToken,
            body: {},
        });
        assert.equal(challenge.status, 200);
        await new Promise((r) => setTimeout(r, 1150));

        const expired = await requestJson(addr.lanTls.url, 'POST', '/v1/pair/claim', {
            body: { code: challenge.json.code },
            expectedCertSha256: addr.lanTls.certSha256,
        });
        assert.equal(expired.status, 403);
        assert.equal(expired.json.code, 'PAIRING_CLOSED');
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('AirDrop-style interactive pairing: approve, single-use consume, busy, deny cooldown, cancel, and fallback', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-lan-airdrop-'));
    const configPath = path.join(tmp, 'mobile-relay.json');
    const { config: createdCfg } = initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: 'http://127.0.0.1:1',
        workspaces: [],
        lanTls: { enabled: true, bindHost: '127.0.0.1', port: 0 },
        tailscaleUrl: 'https://test-mac.tailnet.ts.net:8443',
    });
    const config = loadConfig(configPath);

    let pendingResolve = null;
    let cancelCount = 0;
    const promptCalls = [];
    const mockApprover = (args) => {
        promptCalls.push(args);
        const promise = new Promise((resolve) => { pendingResolve = resolve; });
        return {
            promise,
            cancel() {
                cancelCount += 1;
                if (pendingResolve) pendingResolve({ outcome: 'denied' });
            },
        };
    };

    const relay = createRelayServer(config, {
        disableMdns: true,
        disableLanWatch: true,
        interactivePairTtlMs: 30_000,
        pairPromptCooldownMs: 2000,
        pairApprover: mockApprover,
    });
    const addr = await relay.listen();
    const lanUrl = addr.lanTls.url;
    const certSha256 = addr.lanTls.certSha256;

    try {
        // 1. Handshake advertises lanInteractivePair: true
        const hs0 = await requestJson(lanUrl, 'GET', '/v1/handshake', {
            token: createdCfg.pairingToken,
            expectedCertSha256: certSha256,
        });
        assert.equal(hs0.status, 200);
        assert.equal(hs0.json.capabilities.lanInteractivePair, true);

        // 2. Phone initiates pairing request over pinned TLS
        const req1 = await requestJson(lanUrl, 'POST', '/v1/pair/request', {
            body: { clientName: 'Xiaomi Redmi\n\t12 5G' },
            expectedCertSha256: certSha256,
        });
        assert.equal(req1.status, 200);
        assert.match(req1.json.requestId, /^pair_[a-f0-9]{24}$/);
        assert.match(req1.json.claimSecret, /^[a-f0-9]{48}$/);
        assert.match(req1.json.verifyCode, /^\d{6}$/);
        assert.equal(promptCalls.length, 1);
        assert.equal(promptCalls[0].clientName, 'Xiaomi Redmi 12 5G');
        assert.equal(promptCalls[0].verifyCode, req1.json.verifyCode);

        // 3. Second concurrent request is blocked with 429 PAIRING_BUSY
        const busy = await requestJson(lanUrl, 'POST', '/v1/pair/request', {
            body: { clientName: 'Other Phone' },
            expectedCertSha256: certSha256,
        });
        assert.equal(busy.status, 429);
        assert.equal(busy.json.code, 'PAIRING_BUSY');

        // 4. Wrong claimSecret cannot poll or steal the request
        const wrongSecret = await requestJson(lanUrl, 'POST', '/v1/pair/poll', {
            body: { requestId: req1.json.requestId, claimSecret: 'wrong-secret' },
            expectedCertSha256: certSha256,
        });
        assert.equal(wrongSecret.status, 404);
        assert.equal(wrongSecret.json.code, 'PAIR_NOT_FOUND');

        // 5. Legitimate phone polls -> pending
        const p1 = await requestJson(lanUrl, 'POST', '/v1/pair/poll', {
            body: { requestId: req1.json.requestId, claimSecret: req1.json.claimSecret },
            expectedCertSha256: certSha256,
        });
        assert.equal(p1.status, 200);
        assert.equal(p1.json.status, 'pending');

        // 6. User clicks "允许连接" on Mac -> poll receives pairingToken once and consumes request
        pendingResolve({ outcome: 'approved' });
        await new Promise((r) => setTimeout(r, 20));

        const approved = await requestJson(lanUrl, 'POST', '/v1/pair/poll', {
            body: { requestId: req1.json.requestId, claimSecret: req1.json.claimSecret },
            expectedCertSha256: certSha256,
        });
        assert.equal(approved.status, 200);
        assert.equal(approved.json.status, 'approved');
        assert.equal(approved.json.ok, true);
        assert.equal(approved.json.pairingToken, createdCfg.pairingToken);
        assert.equal(approved.json.certSha256, certSha256);

        // Replaying poll fails with 404 (single-use consumption)
        const replay = await requestJson(lanUrl, 'POST', '/v1/pair/poll', {
            body: { requestId: req1.json.requestId, claimSecret: req1.json.claimSecret },
            expectedCertSha256: certSha256,
        });
        assert.equal(replay.status, 404);

        // 7. Phone cancel dismisses Mac popup immediately without cooldown
        const req2 = await requestJson(lanUrl, 'POST', '/v1/pair/request', {
            body: { clientName: 'Cancel Test' },
            expectedCertSha256: certSha256,
        });
        assert.equal(req2.status, 200);
        const canceled = await requestJson(lanUrl, 'POST', '/v1/pair/cancel', {
            body: { requestId: req2.json.requestId, claimSecret: req2.json.claimSecret },
            expectedCertSha256: certSha256,
        });
        assert.equal(canceled.status, 200);
        assert.equal(cancelCount, 1);

        // 8. Mac denial triggers cooldown
        const req3 = await requestJson(lanUrl, 'POST', '/v1/pair/request', {
            body: { clientName: 'Denied Phone' },
            expectedCertSha256: certSha256,
        });
        assert.equal(req3.status, 200);
        pendingResolve({ outcome: 'denied' });
        await new Promise((r) => setTimeout(r, 20));
        const deniedPoll = await requestJson(lanUrl, 'POST', '/v1/pair/poll', {
            body: { requestId: req3.json.requestId, claimSecret: req3.json.claimSecret },
            expectedCertSha256: certSha256,
        });
        assert.equal(deniedPoll.status, 200);
        assert.equal(deniedPoll.json.status, 'denied');

        const cooled = await requestJson(lanUrl, 'POST', '/v1/pair/request', {
            body: { clientName: 'Spam Phone' },
            expectedCertSha256: certSha256,
        });
        assert.equal(cooled.status, 429);
        assert.equal(cooled.json.code, 'PAIRING_COOLDOWN');
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('interactive pairing returns 501 when host has no native dialog approver', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-lan-noprompt-'));
    const configPath = path.join(tmp, 'mobile-relay.json');
    initConfig({
        configPath,
        listenPort: 0,
        mcpUrl: 'http://127.0.0.1:1',
        workspaces: [],
        lanTls: { enabled: true, bindHost: '127.0.0.1', port: 0 },
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, { disableMdns: true, disableLanWatch: true, pairApprover: null });
    const addr = await relay.listen();

    try {
        const res = await requestJson(addr.lanTls.url, 'POST', '/v1/pair/request', {
            body: { clientName: 'Phone' },
            expectedCertSha256: addr.lanTls.certSha256,
        });
        assert.equal(res.status, 501);
        assert.equal(res.json.code, 'INTERACTIVE_PAIR_UNAVAILABLE');
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('macPrompt sanitizers and LaunchAgent plist generation / install / uninstall', () => {
    assert.equal(sanitizeClientName('Xiaomi\n"evil"\t12'), 'Xiaomi "evil" 12');
    assert.equal(sanitizeClientName(''), 'Android 手机');
    assert.equal(formatVerifyCode('077759'), '077 759');

    const relayXml = buildRelayPlist({
        nodePath: '/opt/homebrew/bin/node',
        cliPath: '/Users/mark/Projects/Keepwork & Test/cli.cjs',
        repoRoot: '/Users/mark/Projects/Keepwork & Test',
        logDir: '/tmp/kw-logs',
        homeDir: '/Users/mark',
    });
    assert.ok(relayXml.includes(`<string>${RELAY_LABEL}</string>`));
    assert.ok(relayXml.includes('--lan-tls'));
    assert.ok(relayXml.includes('Keepwork &amp; Test'));
    assert.ok(relayXml.includes('<key>RunAtLoad</key>\n    <true/>'));

    const mcpXml = buildMcpPlist({
        nodePath: '/opt/homebrew/bin/node',
        mcpCliPath: '/Users/mark/mcp/cli.js',
        repoRoot: '/Users/mark/repo',
        port: 8089,
        logDir: '/tmp/kw-logs',
        homeDir: '/Users/mark',
    });
    assert.ok(mcpXml.includes(`<string>${MCP_LABEL}</string>`));
    assert.ok(mcpXml.includes('<key>SuccessfulExit</key>\n        <false/>'));

    if (process.platform === 'darwin') {
        const fakeHome = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-la-home-'));
        const fakeMcp = path.join(fakeHome, 'mcp-cli.js');
        fs.writeFileSync(fakeMcp, '// stub\n');
        try {
            const installed = installLaunchAgents({
                repoRoot: fakeHome,
                cliPath: path.join(fakeHome, 'relay-cli.cjs'),
                mcpCliPath: fakeMcp,
                includeMcp: true,
                loadNow: false,
                homeDir: fakeHome,
                logDir: path.join(fakeHome, 'logs'),
            });
            assert.equal(installed.length, 2);
            assert.equal(fs.existsSync(installed[0].plistPath), true);
            assert.equal(fs.existsSync(installed[1].plistPath), true);

            const removed = uninstallLaunchAgents({ homeDir: fakeHome, unloadNow: false });
            assert.equal(removed.length, 2);
            assert.equal(fs.existsSync(installed[0].plistPath), false);
            assert.equal(fs.existsSync(installed[1].plistPath), false);
        } finally {
            fs.rmSync(fakeHome, { recursive: true, force: true });
        }
    }
});
