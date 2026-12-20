'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { initConfig, loadConfig } = require('../src/config.cjs');
const { createRelayServer } = require('../src/server.cjs');
const {
    discoverWorkspaces,
    parseCodexTrustedProjects,
    isSafeWorkspacePath,
} = require('../src/workspaceDiscovery.cjs');
const { buildDshConfigForRole } = require('../src/petAssets.cjs');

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

test('workspaceDiscovery aggregates allowlist, MCP root, desktop grants, Codex trusted projects, and blocks unsafe paths', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-ws-disc-'));
    const home = path.join(tmp, 'home');
    const allowDir = path.join(home, 'Projects', 'AllowOne');
    const mcpDir = path.join(home, 'Projects', 'McpRoot');
    const grantDir = path.join(home, 'Projects', 'DesktopGrant');
    const codexDir = path.join(home, 'Projects', 'CodexTrusted');
    const untrustedDir = path.join(home, 'Projects', 'Untrusted');
    const sshDir = path.join(home, '.ssh');
    for (const d of [allowDir, mcpDir, grantDir, codexDir, untrustedDir, sshDir]) {
        fs.mkdirSync(d, { recursive: true });
    }

    const codexToml = path.join(home, '.codex', 'config.toml');
    fs.mkdirSync(path.dirname(codexToml), { recursive: true });
    fs.writeFileSync(codexToml, [
        'model = "gpt-6.1-terra"',
        `[projects."${codexDir}"]`,
        'trust_level = "trusted"',
        `[projects."${untrustedDir}"]`,
        'trust_level = "untrusted"',
        `[projects."${sshDir}"]`,
        'trust_level = "trusted"',
    ].join('\n'));

    const grantsFile = path.join(tmp, 'folder-grants.json');
    fs.writeFileSync(grantsFile, JSON.stringify([{ path: grantDir, name: 'MyDesktopGrant' }]));

    try {
        const parsed = parseCodexTrustedProjects(fs.readFileSync(codexToml, 'utf8'));
        assert.ok(parsed.includes(codexDir));
        assert.ok(!parsed.includes(untrustedDir));
        assert.equal(isSafeWorkspacePath('/etc', home), false);
        assert.equal(isSafeWorkspacePath(sshDir, home), false);
        assert.equal(isSafeWorkspacePath(codexDir, home), true);

        const workspaces = discoverWorkspaces({
            config: {
                configPath: path.join(tmp, 'mobile-relay.json'),
                workspaces: [{ id: 'allow1', name: 'AllowOne', path: allowDir }],
            },
            health: { online: true, data: { workspaceRoot: mcpDir } },
            mcpSessions: [],
            nativeSessions: [],
            options: {
                homeDir: home,
                mcpHome: tmp,
                autoDiscoverWorkspaces: true,
                codexConfigPath: codexToml,
                folderGrantFiles: [grantsFile],
                claudeProjectsDir: path.join(tmp, 'no-claude'),
                dshSessionsDir: path.join(tmp, 'no-dsh'),
            },
        });

        const paths = workspaces.map((w) => w.canonicalPath);
        assert.ok(paths.includes(fs.realpathSync(allowDir)));
        assert.ok(paths.includes(fs.realpathSync(mcpDir)));
        assert.ok(paths.includes(fs.realpathSync(grantDir)));
        assert.ok(paths.includes(fs.realpathSync(codexDir)));
        assert.ok(!paths.includes(fs.realpathSync(untrustedDir)));
        assert.ok(!paths.includes(fs.realpathSync(sshDir)));
        assert.equal(workspaces[0].id, 'allow1');
    } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('relay lists merged MCP + native Codex sessions and attaches native sessions via POST /v1/sessions/attach', async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-native-'));
    const ws1 = path.join(tmp, 'Alpha');
    const ws2 = path.join(tmp, 'Beta');
    fs.mkdirSync(ws1);
    fs.mkdirSync(ws2);

    const { config: createdCfg } = initConfig({
        configPath: path.join(tmp, 'mobile-relay.json'),
        listenPort: 0,
        lanTlsEnabled: false,
        workspaces: [{ id: 'alpha', name: 'Alpha', path: ws1 }],
    });
    const config = loadConfig(path.join(tmp, 'mobile-relay.json'));

    const stubMcp = {
        health: async () => ({
            online: true,
            data: { runtimeEngine: 'rust', runtimeVersion: '0.2.87', agentSessionApi: 'v1', workspaceRoot: ws2 },
        }),
        backends: async () => ({
            codex: { name: 'Codex', available: true, protocolSupported: true },
            deepseek: { name: 'DeepSeek Harness', available: true, protocolSupported: true },
        }),
        listSessions: async () => ({
            sessions: [{
                id: 'mcp-s1',
                conversationId: 'c1',
                backend: 'codex',
                title: 'MCP Session One',
                roots: [ws1],
                status: 'idle',
                cursor: 2,
                updatedAt: 2000,
                items: [],
                pending: [],
            }],
            nextCursor: null,
        }),
        listNativeSessions: async () => ({
            sessions: [{
                threadId: 'thread-native-99',
                backend: 'codex',
                title: 'Codex Desktop Refactor',
                cwd: ws2,
                updatedAt: 3000,
                status: 'idle',
            }, {
                threadId: 'thread-active',
                workspace: 'Alpha',
                busy: true,
                updatedAt: 1,
            }, {
                threadId: 'thread-archived',
                workspace: 'Alpha',
                archived: true,
                updatedAt: 1,
            }],
        }),
        openNativeSession: async (backend, tid) => ({
            id: `imported-${tid}`,
            conversationId: `native-${tid}`,
            backend,
            threadId: tid,
            externalBusy: tid === 'thread-active',
            archived: tid === 'thread-archived',
            roots: [ws2],
            status: 'idle',
            cursor: 5,
            updatedAt: 3000,
            items: [{ id: 'u1', type: 'userMessage', text: 'hello from desktop' }],
            pending: [],
        }),
        getSession: async (id) => ({
            id,
            conversationId: 'c1',
            backend: 'codex',
            roots: [ws1],
            status: 'idle',
            cursor: 2,
            updatedAt: 2000,
            items: [],
            pending: [],
        }),
        createSession: async (payload) => ({
            id: 'new-sess-beta',
            conversationId: payload.conversationId,
            backend: payload.backend,
            roots: payload.roots,
            status: 'idle',
            cursor: 1,
            updatedAt: Date.now(),
            items: [],
            pending: [],
        }),
    };

    const relay = createRelayServer(config, {
        mcpClient: stubMcp,
        disableMdns: true,
        petAssets: { isAvailable: () => false },
        workspaceDiscoveryOptions: { autoDiscoverWorkspaces: false },
    });
    const { port } = await relay.listen();
    const baseUrl = `http://127.0.0.1:${port}`;
    const token = createdCfg.pairingToken;

    try {
        const hs = await httpJson(baseUrl, 'GET', '/v1/handshake', { token });
        assert.equal(hs.status, 200);
        assert.equal(hs.json.capabilities.autoWorkspaces, true);
        assert.equal(hs.json.capabilities.sessionCatalog, true);
        assert.equal(hs.json.workspaces.length, 2);
        const betaWs = hs.json.workspaces.find((w) => w.name === 'Beta');
        assert.ok(betaWs);

        // Creating a session in dynamically discovered Beta workspace succeeds!
        const created = await httpJson(baseUrl, 'POST', '/v1/sessions', {
            token,
            body: { conversationId: 'conv-beta', roleId: 'gpt', backend: 'codex', workspaceId: betaWs.id },
        });
        assert.equal(created.status, 200);
        assert.equal(created.json.workspaceId, betaWs.id);

        // GET /v1/sessions merges managed + native threads sorted by recency.
        const list = await httpJson(baseUrl, 'GET', '/v1/sessions', { token });
        assert.equal(list.status, 200);
        assert.equal(list.json.sessions.length, 4);
        assert.equal(list.json.sessions[0].source, 'native');
        assert.equal(list.json.sessions[0].nativeThreadId, 'thread-native-99');
        assert.ok(list.json.sessions.some(s => s.source === 'mcp' && s.accountId === 'default'));
        const busy = list.json.sessions.find(s => s.nativeThreadId === 'thread-active');
        assert.equal(busy.busy, true);
        assert.equal(busy.workspaceName, 'Alpha');
        // A basename alone must never implicitly authorize another same-named directory.
        assert.equal(busy.workspaceId, '');
        for (const candidate of [
            { nativeThreadId: 'thread-active' },
            { nativeThreadId: 'thread-archived' },
            { nativeThreadId: 'thread-native-99', workspaceId: 'alpha' },
            { nativeThreadId: 'thread-native-99', accountId: '12345678-1234-1234-1234-123456789012' },
            { sessionId: 'mcp-s1', workspaceId: betaWs.id },
        ]) {
            const invalid = await httpJson(baseUrl, 'POST', '/v1/sessions/attach', {
                token, body: { ...candidate, backend: 'codex', roleId: 'gpt' },
            });
            assert.equal(invalid.status, 409);
            assert.equal(invalid.json.code, 'TARGET_MISMATCH');
        }

        // Attaching native thread returns compacted session transcript.
        const attached = await httpJson(baseUrl, 'POST', '/v1/sessions/attach', {
            token,
            body: { nativeThreadId: 'thread-native-99', backend: 'codex', roleId: 'gpt' },
        });
        assert.equal(attached.status, 200);
        assert.equal(attached.json.id, 'imported-thread-native-99');
        assert.equal(attached.json.messages.length, 1);
        assert.equal(attached.json.messages[0].text, 'hello from desktop');
    } finally {
        await relay.close();
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});

test('buildDshConfigForRole distributes actions into dsh-pet rotation pools and workStatus slots', () => {
    const sample = [
        'idle', 'nod_agree', 'finger_heart', 'blow_kiss', 'sidestep', 'backstep',
        'inspect', 'abacus', 'coding', 'debugging', 'present_palms', 'beckon',
        'celebrate', 'apologize', 'talk_cheerful', 'bite_cookie', 'ballet_plie',
    ];
    const cfg = buildDshConfigForRole(sample, new Map([
        ['nod_agree', 'gesture'],
        ['bite_cookie', 'food'],
        ['celebrate', 'emotion'],
        ['ballet_plie', 'dance'],
    ]));
    assert.ok(cfg.idle.length > 0);
    assert.ok(cfg.clicks.includes('finger_heart'));
    assert.ok(cfg.drag.includes('sidestep'));
    assert.ok(cfg.categories.length >= 3);
    assert.ok(cfg.events.workStatus.thinking.includes('inspect'));
    assert.ok(cfg.events.workStatus.working.includes('coding'));
    assert.ok(cfg.events.workStatus.success.includes('celebrate'));
    assert.ok(cfg.events.workStatus.error.includes('apologize'));
    assert.ok(cfg.events.whisper.includes('talk_cheerful'));
    assert.ok(cfg.keywordPools.thanks.includes('finger_heart'));
});
