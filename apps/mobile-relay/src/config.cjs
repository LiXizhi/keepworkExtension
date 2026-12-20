'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { loadBrandConfig } = require('../../../scripts/lib/brand-config.cjs');
const { sanitizeSegment } = require('./vaultBridge.cjs');

const BRAND = loadBrandConfig();
const PROTOCOL_VERSION = 1;
const DEFAULT_LISTEN_HOST = '127.0.0.1';
const DEFAULT_LISTEN_PORT = 8091;
const DEFAULT_LAN_PORT = 8444;
const DEFAULT_MCP_URL = `http://127.0.0.1:${BRAND.local.mcpPort}`;
const WORKSPACE_ID_RE = /^[a-zA-Z0-9_-]{1,64}$/;
const OWNER_KEY_RE = /^[a-zA-Z0-9-]{32,128}$/;
const DEVICE_ID_RE = /^[a-zA-Z0-9_-]{8,64}$/;

const DEFAULT_ROLE_ROUTES = Object.freeze({
    gpt: { roleId: 'gpt', name: '小龙女', backend: 'codex' },
    gemini: { roleId: 'gemini', name: '哈基米', backend: 'gemini' },
    claude: { roleId: 'claude', name: '圣女果', backend: 'claude' },
    deepseek: { roleId: 'deepseek', name: '大肥鱼', backend: 'deepseek' },
    qwen: { roleId: 'qwen', name: '千金金', backend: 'qwen' },
    kimi: { roleId: 'kimi', name: '小狐狸', backend: 'kimi' },
    glm: { roleId: 'glm', name: '嘎拉吗', backend: null },
    minimax: { roleId: 'minimax', name: '小田螺', backend: null },
    grok: { roleId: 'grok', name: '大小姐', backend: null },
});

function defaultMcpHome() {
    const raw = process.env.BAIFAN_MCP_HOME || process.env.KEEPWORK_MCP_HOME;
    return raw
        ? path.resolve(raw)
        : path.join(os.homedir(), BRAND.local.mcpHomeDirName);
}

function defaultConfigPath() {
    const raw = process.env.BAIFAN_MOBILE_RELAY_CONFIG || process.env.KEEPWORK_MOBILE_RELAY_CONFIG;
    if (raw) {
        return path.resolve(raw);
    }
    return path.join(defaultMcpHome(), 'mobile-relay.json');
}

function defaultSessionMetaPath(configPath) {
    const dir = path.dirname(configPath || defaultConfigPath());
    return path.join(dir, 'mobile-relay-sessions.json');
}

function isLoopbackHost(host) {
    const normalized = String(host || '').trim().toLowerCase();
    return normalized === '127.0.0.1' || normalized === 'localhost' || normalized === '::1';
}

function assertLoopbackHttpUrl(raw, label) {
    let parsed;
    try {
        parsed = new URL(String(raw || ''));
    } catch {
        throw new Error(`${label} must be a valid http loopback URL`);
    }
    if (parsed.protocol !== 'http:' || !isLoopbackHost(parsed.hostname)) {
        throw new Error(`${label} must use loopback http (127.0.0.1 or localhost)`);
    }
    return parsed.origin;
}

function atomicWriteJson(filePath, value, mode = 0o600) {
    const dir = path.dirname(filePath);
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    const tmp = `${filePath}.${process.pid}.${crypto.randomBytes(6).toString('hex')}.tmp`;
    const content = JSON.stringify(value, null, 2) + '\n';
    const fd = fs.openSync(tmp, 'w', mode);
    try {
        fs.writeFileSync(fd, content, 'utf8');
        fs.fsyncSync(fd);
    } finally {
        fs.closeSync(fd);
    }
    fs.renameSync(tmp, filePath);
    try {
        fs.chmodSync(filePath, mode);
    } catch {
        // Best-effort on platforms without POSIX chmod.
    }
}

function normalizeWorkspaces(list) {
    if (!Array.isArray(list)) return [];
    const seen = new Set();
    const out = [];
    for (const entry of list) {
        if (!entry || typeof entry !== 'object') continue;
        const id = String(entry.id || '').trim();
        const rawPath = String(entry.path || '').trim();
        if (!WORKSPACE_ID_RE.test(id) || seen.has(id)) {
            throw new Error(`Invalid or duplicate workspace id: ${id}`);
        }
        if (!rawPath || !path.isAbsolute(rawPath)) {
            throw new Error(`Workspace "${id}" requires an absolute path`);
        }
        seen.add(id);
        const name = String(entry.name || path.basename(rawPath) || id).trim().slice(0, 80);
        out.push({ id, name, path: path.resolve(rawPath) });
    }
    return out;
}

function normalizeRoleRoutes(customRoutes) {
    const merged = {};
    for (const [roleId, defaults] of Object.entries(DEFAULT_ROLE_ROUTES)) {
        const override = customRoutes && typeof customRoutes === 'object' ? customRoutes[roleId] : null;
        const backend = override && Object.prototype.hasOwnProperty.call(override, 'backend')
            ? (override.backend ? String(override.backend).trim() : null)
            : defaults.backend;
        const model = override && override.model ? String(override.model).trim() : undefined;
        merged[roleId] = {
            roleId,
            name: (override && override.name ? String(override.name).trim() : defaults.name),
            backend,
            ...(model ? { model } : {}),
        };
    }
    return merged;
}

// Only the relay owner can opt a role into reading a specific local vault.
// Ignore unknown keys instead of ever forwarding raw config to a paired phone.
function normalizeVoiceVaults(value) {
    const bindings = {};
    for (const roleId of Object.keys(DEFAULT_ROLE_ROUTES)) {
        const entry = value?.[roleId];
        if (typeof entry?.userId !== 'string' || typeof entry.characterId !== 'string') continue;
        const userId = sanitizeSegment(entry.userId);
        const characterId = sanitizeSegment(entry.characterId);
        if (userId && characterId) bindings[roleId] = { userId, characterId };
    }
    return bindings;
}

function initConfig(options = {}) {
    const configPath = path.resolve(options.configPath || defaultConfigPath());
    let existing = {};
    if (fs.existsSync(configPath)) {
        existing = JSON.parse(fs.readFileSync(configPath, 'utf8'));
    }

    const pairingToken = (!options.forceToken && typeof existing.pairingToken === 'string' && existing.pairingToken.length >= 32)
        ? existing.pairingToken
        : crypto.randomBytes(32).toString('hex');

    const agentOwnerKey = (typeof existing.agentOwnerKey === 'string' && OWNER_KEY_RE.test(existing.agentOwnerKey))
        ? existing.agentOwnerKey
        : `kw-mobile-relay-${crypto.randomBytes(16).toString('hex')}`;

    const listenHost = options.listenHost || existing.listenHost || DEFAULT_LISTEN_HOST;
    if (!isLoopbackHost(listenHost)) {
        throw new Error('Relay listenHost must be loopback (127.0.0.1, ::1, or localhost)');
    }
    const rawPort = options.listenPort !== undefined
        ? options.listenPort
        : (existing.listenPort !== undefined ? existing.listenPort : DEFAULT_LISTEN_PORT);
    const listenPort = Number(rawPort);
    if (!Number.isInteger(listenPort) || listenPort < 0 || listenPort > 65535) {
        throw new Error(`Invalid listenPort: ${listenPort}`);
    }
    const mcpUrl = assertLoopbackHttpUrl(options.mcpUrl || existing.mcpUrl || DEFAULT_MCP_URL, 'mcpUrl');
    const mcpTokenPath = options.mcpTokenPath || existing.mcpTokenPath || path.join(defaultMcpHome(), 'token');

    const incomingWorkspaces = options.workspaces !== undefined ? options.workspaces : (existing.workspaces || []);
    const workspaces = normalizeWorkspaces(incomingWorkspaces);
    const roleRoutes = normalizeRoleRoutes(options.roleRoutes || existing.roleRoutes);

    const deviceId = (typeof existing.deviceId === 'string' && DEVICE_ID_RE.test(existing.deviceId))
        ? existing.deviceId
        : `dev-${crypto.randomBytes(8).toString('hex')}`;

    const existingLan = existing.lanTls && typeof existing.lanTls === 'object' ? existing.lanTls : {};
    const optLan = options.lanTls && typeof options.lanTls === 'object' ? options.lanTls : {};
    const lanEnabled = optLan.enabled !== undefined ? Boolean(optLan.enabled) : Boolean(existingLan.enabled);
    const lanBindHost = String(optLan.bindHost || existingLan.bindHost || 'auto').trim();
    const rawLanPort = optLan.port !== undefined
        ? optLan.port
        : (existingLan.port !== undefined ? existingLan.port : DEFAULT_LAN_PORT);
    const lanPort = Number(rawLanPort);
    if (!Number.isInteger(lanPort) || lanPort < 0 || lanPort > 65535) {
        throw new Error(`Invalid lanTls.port: ${lanPort}`);
    }
    const tailscaleUrl = options.tailscaleUrl !== undefined
        ? String(options.tailscaleUrl || '').trim()
        : String(existing.tailscaleUrl || '').trim();
    const cloudTunnelUrl = options.cloudTunnelUrl !== undefined
        ? String(options.cloudTunnelUrl || '').trim()
        : String(existing.cloudTunnelUrl || '').trim();

    const config = {
        version: 1,
        deviceId,
        hostName: String(options.hostName || existing.hostName || os.hostname()).trim(),
        listenHost,
        listenPort,
        lanTls: {
            enabled: lanEnabled,
            bindHost: lanBindHost,
            port: lanPort,
        },
        ...(tailscaleUrl ? { tailscaleUrl } : {}),
        ...(cloudTunnelUrl ? { cloudTunnelUrl } : {}),
        mcpUrl,
        mcpTokenPath,
        pairingToken,
        agentOwnerKey,
        workspaces,
        roleRoutes,
        voiceVaults: normalizeVoiceVaults(options.voiceVaults ?? existing.voiceVaults),
    };

    atomicWriteJson(configPath, config, 0o600);
    return { configPath, config };
}

function loadConfig(configPath) {
    const resolved = path.resolve(configPath || defaultConfigPath());
    if (!fs.existsSync(resolved)) {
        throw new Error(`Relay config not found at ${resolved}. Run "node apps/mobile-relay/src/cli.cjs init" first.`);
    }
    const raw = JSON.parse(fs.readFileSync(resolved, 'utf8'));
    if (!raw || typeof raw !== 'object') {
        throw new Error('Invalid mobile-relay config JSON');
    }
    const listenHost = String(raw.listenHost || DEFAULT_LISTEN_HOST);
    if (!isLoopbackHost(listenHost)) {
        throw new Error(`Refusing non-loopback listenHost: ${listenHost}`);
    }
    const listenPort = Number(raw.listenPort !== undefined ? raw.listenPort : DEFAULT_LISTEN_PORT);
    if (!Number.isInteger(listenPort) || listenPort < 0 || listenPort > 65535) {
        throw new Error(`Invalid listenPort: ${listenPort}`);
    }
    const mcpUrl = assertLoopbackHttpUrl(raw.mcpUrl || DEFAULT_MCP_URL, 'mcpUrl');
    const pairingToken = String(raw.pairingToken || '');
    if (pairingToken.length < 24) {
        throw new Error('pairingToken must be at least 24 characters');
    }
    const agentOwnerKey = String(raw.agentOwnerKey || '');
    if (!OWNER_KEY_RE.test(agentOwnerKey)) {
        throw new Error('agentOwnerKey must be 32-128 ASCII letters, digits, or hyphens');
    }
    let deviceId = typeof raw.deviceId === 'string' && DEVICE_ID_RE.test(raw.deviceId) ? raw.deviceId : '';
    if (!deviceId) {
        deviceId = `dev-${crypto.createHash('sha256').update(agentOwnerKey).digest('hex').slice(0, 16)}`;
    }
    const rawLan = raw.lanTls && typeof raw.lanTls === 'object' ? raw.lanTls : {};
    const lanPort = Number(rawLan.port !== undefined ? rawLan.port : DEFAULT_LAN_PORT);
    if (!Number.isInteger(lanPort) || lanPort < 0 || lanPort > 65535) {
        throw new Error(`Invalid lanTls.port: ${lanPort}`);
    }
    return {
        configPath: resolved,
        sessionMetaPath: defaultSessionMetaPath(resolved),
        version: Number(raw.version || 1),
        deviceId,
        hostName: String(raw.hostName || os.hostname()),
        listenHost,
        listenPort,
        lanTls: {
            enabled: Boolean(rawLan.enabled),
            bindHost: String(rawLan.bindHost || 'auto').trim() || 'auto',
            port: lanPort,
        },
        tailscaleUrl: typeof raw.tailscaleUrl === 'string' ? raw.tailscaleUrl.trim() : '',
        cloudTunnelUrl: typeof raw.cloudTunnelUrl === 'string' ? raw.cloudTunnelUrl.trim() : '',
        mcpUrl,
        mcpTokenPath: raw.mcpTokenPath ? path.resolve(raw.mcpTokenPath) : path.join(defaultMcpHome(), 'token'),
        pairingToken,
        agentOwnerKey,
        workspaces: normalizeWorkspaces(raw.workspaces || []),
        roleRoutes: normalizeRoleRoutes(raw.roleRoutes),
        voiceVaults: normalizeVoiceVaults(raw.voiceVaults),
    };
}

function readMcpToken(config) {
    if (!config.mcpTokenPath) return null;
    try {
        const text = fs.readFileSync(config.mcpTokenPath, 'utf8').trim();
        return text || null;
    } catch {
        return null;
    }
}

function canonicalExistingDir(dirPath) {
    try {
        const stat = fs.statSync(dirPath);
        if (!stat.isDirectory()) return null;
        return fs.realpathSync(dirPath);
    } catch {
        return null;
    }
}

function resolveWorkspaceById(config, workspaceId) {
    const id = String(workspaceId || '').trim();
    if (!WORKSPACE_ID_RE.test(id)) return null;
    const entry = config.workspaces.find((item) => item.id === id);
    if (!entry) return null;
    const canonical = canonicalExistingDir(entry.path);
    return { ...entry, exists: Boolean(canonical), canonicalPath: canonical };
}

function findWorkspaceByRoot(config, rootPath) {
    if (!rootPath) return null;
    const target = canonicalExistingDir(rootPath) || path.resolve(String(rootPath));
    for (const entry of config.workspaces) {
        const candidate = canonicalExistingDir(entry.path) || path.resolve(entry.path);
        if (candidate === target) {
            return { id: entry.id, name: entry.name };
        }
    }
    return null;
}

function verifyBearerToken(authHeader, expectedToken) {
    if (typeof authHeader !== 'string' || !authHeader.startsWith('Bearer ')) {
        return false;
    }
    const provided = authHeader.slice('Bearer '.length).trim();
    if (!provided || !expectedToken) return false;
    const a = crypto.createHash('sha256').update(provided).digest();
    const b = crypto.createHash('sha256').update(expectedToken).digest();
    return crypto.timingSafeEqual(a, b);
}

function loadSessionMeta(metaPath) {
    try {
        const parsed = JSON.parse(fs.readFileSync(metaPath, 'utf8'));
        return parsed && typeof parsed === 'object' ? parsed : {};
    } catch {
        return {};
    }
}

function saveSessionMeta(metaPath, meta) {
    try {
        atomicWriteJson(metaPath, meta, 0o600);
    } catch {
        // Non-fatal metadata sidecar.
    }
}

module.exports = {
    PROTOCOL_VERSION,
    DEFAULT_LISTEN_HOST,
    DEFAULT_LISTEN_PORT,
    DEFAULT_LAN_PORT,
    DEFAULT_MCP_URL,
    DEFAULT_ROLE_ROUTES,
    WORKSPACE_ID_RE,
    OWNER_KEY_RE,
    defaultMcpHome,
    defaultConfigPath,
    defaultSessionMetaPath,
    isLoopbackHost,
    assertLoopbackHttpUrl,
    atomicWriteJson,
    initConfig,
    loadConfig,
    readMcpToken,
    resolveWorkspaceById,
    findWorkspaceByRoot,
    verifyBearerToken,
    loadSessionMeta,
    saveSessionMeta,
};
