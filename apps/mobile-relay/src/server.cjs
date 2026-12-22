'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const path = require('node:path');
const pkg = require('../package.json');
const {
    PROTOCOL_VERSION,
    isLoopbackHost,
    resolveWorkspaceById,
    findWorkspaceByRoot,
    verifyBearerToken,
    loadSessionMeta,
    saveSessionMeta,
} = require('./config.cjs');
const {
    compactSession,
    compactSessionSummary,
    compactLiveSummary,
    liveSummaryDigest,
} = require('./compact.cjs');
const { McpClient, McpUpstreamError } = require('./mcpClient.cjs');
const { createVoiceArchive } = require('./voiceArchive.cjs');
const {
    isPrivateLanIpv4,
    listPrivateLanIps,
    resolveLanBindHost,
    ensureLanCertificate,
} = require('./lanTls.cjs');
const { startMdnsAdvertisement } = require('./mdns.cjs');
const { createPetAssetStore } = require('./petAssets.cjs');
const {
    discoverWorkspaces,
    findWorkspaceByCanonicalPath,
} = require('./workspaceDiscovery.cjs');
const {
    isInteractivePromptSupported,
    sanitizeClientName,
    promptPairingApproval,
} = require('./macPrompt.cjs');
const { CloudTunnelClient } = require('./tunnelClient.cjs');
const {
    defaultVaultsRoot,
    loadVoiceContextSummary,
    appendVoiceReceipt,
} = require('./vaultBridge.cjs');

const MAX_BODY_BYTES = 512 * 1024;
const VALID_ID_RE = /^[a-zA-Z0-9_-]{1,160}$/;
const VALID_ACCOUNT_ID_RE = /^(?:default|[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}|grokx-[0-9a-f]{32})$/;
const VALID_DECISIONS = new Set(['accept', 'decline', 'cancel']);
const VALID_MODES = new Set(['craft', 'ask', 'plan']);
const VALID_APPROVAL_MODES = new Set([
    'default', 'ask', 'edit', 'auto', 'readonly',
    'app', 'never', 'on-request', 'untrusted', 'read-only',
]);
const VALID_INPUT_MODES = new Set(['text', 'voice']);

// Stream frames can wait for drain across a permission change. Never queue
// image fields, including legacy aliases. Direct authorized previews are separate.
const MAC_PREVIEW = /^(?:thumbnail(?:jpeg)?|afterScreenshot|image|data|screenshot)Base64$/i;
function macMetadata(key, value) {
    return MAC_PREVIEW.test(key) ? undefined : value;
}

function targetMismatch() {
    throw new McpUpstreamError('The selected session target changed. Refresh and select it again.', {
        status: 409, code: 'TARGET_MISMATCH',
    });
}

function verifyTarget(session, requested, { allowInitialRole = false } = {}) {
    if (!session || !VALID_ID_RE.test(session.id) || session.archived || session.busy) targetMismatch();
    for (const key of ['sessionId', 'workspaceId', 'backend', 'accountId', 'roleId']) {
        if (requested[key] === undefined || requested[key] === '') continue;
        if (allowInitialRole && key === 'roleId' && !session.roleId && VALID_ID_RE.test(requested.roleId)) continue;
        if (requested[key] !== session[key === 'sessionId' ? 'id' : key]) targetMismatch();
    }
}

// Native MCP replies often have {state, turnId} without an ID. Bind that
// direct receipt to its POST, but never manufacture acceptance from HTTP 200.
function submissionFor(reply, sessionId, requestId) {
    const session = reply?.session || reply;
    const direct = reply?.submission;
    const receipt = direct || (session?.lastSubmission?.requestId === requestId ? session.lastSubmission : null);
    if (session?.id !== sessionId || !receipt || typeof receipt.state !== 'string' || !receipt.state
            || (receipt.id && receipt.id !== requestId) || (receipt.requestId && receipt.requestId !== requestId)) {
        throw new McpUpstreamError('Missing or mismatched task receipt. Synchronize the original session.', {
            status: 502, code: 'SUBMISSION_UNKNOWN', acceptanceUnknown: true,
        });
    }
    return { ...receipt, id: requestId, requestId };
}

function sendJson(res, status, data) {
    if (res.headersSent) return;
    res.writeHead(status, {
        'Content-Type': 'application/json; charset=utf-8',
        'Cache-Control': 'no-store',
        'X-Relay-Protocol': String(PROTOCOL_VERSION),
    });
    res.end(JSON.stringify(data));
}

function readJsonBody(req, { strictUtf8 = false } = {}) {
    return new Promise((resolve, reject) => {
        const contentType = String(req.headers['content-type'] || '');
        if (!contentType.toLowerCase().startsWith('application/json')) {
            reject(new McpUpstreamError('Content-Type: application/json required', { status: 415, code: 'INVALID_CONTENT_TYPE' }));
            return;
        }
        const chunks = [];
        let size = 0;
        req.on('data', (chunk) => {
            size += chunk.length;
            if (size > MAX_BODY_BYTES) {
                reject(new McpUpstreamError('Request body exceeds 512 KiB limit', { status: 413, code: 'BODY_TOO_LARGE' }));
                req.destroy();
                return;
            }
            chunks.push(chunk);
        });
        req.on('end', () => {
            try {
                const bytes = Buffer.concat(chunks);
                const raw = (strictUtf8 ? new TextDecoder('utf-8', { fatal: true }).decode(bytes) : bytes.toString('utf8')).trim();
                const parsed = raw ? JSON.parse(raw) : {};
                if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
                    reject(new McpUpstreamError('JSON object body required', { status: 400, code: 'INVALID_JSON' }));
                    return;
                }
                resolve(parsed);
            } catch {
                reject(new McpUpstreamError('Malformed JSON body', { status: 400, code: 'INVALID_JSON' }));
            }
        });
        req.on('error', (err) => reject(err));
    });
}

function createRelayServer(config, options = {}) {
    if (!isLoopbackHost(config.listenHost)) {
        throw new Error(`Refusing to bind non-loopback host: ${config.listenHost}`);
    }
    const mcp = options.mcpClient || new McpClient(config);
    const archiveVoice = createVoiceArchive(config);

    // Some earlier Mac daemons report permission without checking it at capture.
    // No version checks: retain peers with no such field and their own consent UI.
    let macPreviewRevision = 0;
    let macRevoking = 0;
    function canShowMacPreview(revision, status) {
        return revision === macPreviewRevision && !macRevoking && status && typeof status === 'object'
            && !Array.isArray(status) && status.ok !== false
            && !status.error && status.stopped !== true && status.paused !== true
            && (status.alwaysAllowScreenshots === undefined || status.alwaysAllowScreenshots === true);
    }
    async function checkMacCapture(revision) {
        if (!canShowMacPreview(revision, await mcp.macStatus())) {
            throw new McpUpstreamError('请先在 Mac 上明确允许截图后重试', {
                status: 403, code: 'SCREENSHOT_FORBIDDEN',
            });
        }
    }
    // Never report a completed action as failed just because its preview is unavailable.
    async function macActionReceipt(revision, data) {
        if (!data?.approval?.thumbnailJpegBase64 && !data?.approval?.thumbnailBase64
                && !data?.result?.afterScreenshotBase64) return data;
        const status = await mcp.macStatus().catch(() => null);
        return canShowMacPreview(revision, status) ? data : JSON.parse(JSON.stringify(data, macMetadata));
    }
    const petAssets = options.petAssets !== undefined
        ? options.petAssets
        : createPetAssetStore(options.petAssetsOptions || {});
    const sessionMeta = loadSessionMeta(config.sessionMetaPath);
    const liveSummarySubscribers = new Set();
    let liveSummaryTimer = null;
    let liveSummaryInFlight = null;
    let liveSummaryDirty = false;
    const liveSummaryPollMs = Number(options.liveSummaryPollMs || 4000);
    const pairingTtlMs = Math.max(1000, Number(options.pairingTtlMs || 120_000));
    const interactivePairTtlMs = Math.max(2000, Number(options.interactivePairTtlMs || 60_000));
    const pairPromptCooldownMs = Math.max(0, Number(options.pairPromptCooldownMs ?? 15_000));
    const lanWatchIntervalMs = Math.max(1000, Number(options.lanWatchIntervalMs || 10_000));
    const pairApprover = options.pairApprover !== undefined
        ? options.pairApprover
        : (isInteractivePromptSupported() ? promptPairingApproval : null);
    let activePairing = null;
    let interactivePair = null;
    let interactiveCooldownUntil = 0;
    let lanServer = null;
    let lanWatchTimer = null;
    let lanRebinding = false;
    let lanInfo = { enabled: false, host: '', port: 0, url: '', certSha256: '', mdnsActive: false };
    let mdnsHandle = null;
    let cachedWorkspaces = [];
    let cachedNativeSessions = [];
    let cachedNativeUpdatedAt = 0;
    let nativeRefreshInFlight = null;
    const NATIVE_CACHE_TTL_MS = 120 * 1000;
    const workspaceDiscoveryOptions = options.workspaceDiscoveryOptions || {};
    const vaultsRoot = options.vaultsRoot || defaultVaultsRoot();
    const voiceVaults = config.voiceVaults || {};
    let tunnelClient = options.tunnelClient || null;
    const apnsTokens = new Map(); // activityId -> { token, updatedAt }

    function refreshNativeSessionsBackground() {
        if (typeof mcp.listNativeSessions !== 'function') return Promise.resolve(cachedNativeSessions);
        if (nativeRefreshInFlight) return nativeRefreshInFlight;
        nativeRefreshInFlight = (async () => {
            try {
                const nativeRes = await mcp.listNativeSessions('codex', { limit: 30 });
                const list = Array.isArray(nativeRes && nativeRes.sessions)
                    ? nativeRes.sessions
                    : (Array.isArray(nativeRes && nativeRes.threads) ? nativeRes.threads : []);
                cachedNativeSessions = list;
                cachedNativeUpdatedAt = Date.now();
                return list;
            } catch {
                return cachedNativeSessions;
            } finally {
                nativeRefreshInFlight = null;
            }
        })();
        return nativeRefreshInFlight;
    }

    async function fetchNativeSessionsBounded(maxWaitMs = 4500) {
        if (typeof mcp.listNativeSessions !== 'function') return [];
        if (cachedNativeSessions.length > 0 && (Date.now() - cachedNativeUpdatedAt) < NATIVE_CACHE_TTL_MS) {
            return cachedNativeSessions;
        }
        const pending = refreshNativeSessionsBackground();
        let timer = null;
        try {
            return await Promise.race([
                pending,
                new Promise((resolve) => {
                    timer = setTimeout(() => resolve(cachedNativeSessions), maxWaitMs);
                    timer.unref();
                }),
            ]);
        } finally {
            if (timer) clearTimeout(timer);
        }
    }

    async function refreshWorkspaces({ health = null, mcpSessions = null, nativeSessions = null, includeNative = false } = {}) {
        const resolvedHealth = health || await mcp.health().catch(() => ({ online: false }));
        let managed = Array.isArray(mcpSessions) ? mcpSessions : [];
        let nativeList = Array.isArray(nativeSessions) ? nativeSessions : cachedNativeSessions;
        if (resolvedHealth.online) {
            if (!Array.isArray(mcpSessions)) {
                try {
                    const listed = await mcp.listSessions(0);
                    managed = Array.isArray(listed.sessions) ? listed.sessions : [];
                } catch {
                    managed = [];
                }
            }
            if (!Array.isArray(nativeSessions) && typeof mcp.listNativeSessions === 'function') {
                if (includeNative) {
                    nativeList = await fetchNativeSessionsBounded(4500);
                } else if ((Date.now() - cachedNativeUpdatedAt) > NATIVE_CACHE_TTL_MS) {
                    // Never block /v1/handshake on slow codex app-server thread/list; warm cache asynchronously.
                    refreshNativeSessionsBackground().then((list) => {
                        if (Array.isArray(list) && list.length > 0) {
                            cachedWorkspaces = discoverWorkspaces({
                                config,
                                health: resolvedHealth,
                                mcpSessions: managed,
                                nativeSessions: list,
                                options: workspaceDiscoveryOptions,
                            });
                        }
                    }).catch(() => {});
                }
            }
        }
        cachedWorkspaces = discoverWorkspaces({
            config,
            health: resolvedHealth,
            mcpSessions: managed,
            nativeSessions: nativeList,
            options: workspaceDiscoveryOptions,
        });
        return { workspaces: cachedWorkspaces, mcpSessions: managed, nativeSessions: nativeList };
    }

    function resolveWorkspaceDynamic(workspaceId) {
        const direct = resolveWorkspaceById(config, workspaceId);
        if (direct) return direct;
        const id = String(workspaceId || '').trim();
        if (!id) return null;
        return cachedWorkspaces.find((w) => w.id === id) || null;
    }

    function normalizedRemoteIp(req) {
        const raw = String(req.socket && req.socket.remoteAddress || '').trim();
        if (raw.startsWith('::ffff:')) return raw.slice('::ffff:'.length);
        return raw;
    }

    function isLoopbackRemote(req) {
        const ip = normalizedRemoteIp(req);
        return ip === '127.0.0.1' || ip === '::1';
    }

    function isPrivateOrLoopbackRemote(req) {
        const ip = normalizedRemoteIp(req);
        return ip === '127.0.0.1' || ip === '::1' || isPrivateLanIpv4(ip);
    }

    function timingSafeStrEqual(a, b) {
        if (typeof a !== 'string' || typeof b !== 'string' || !a || !b) return false;
        const da = crypto.createHash('sha256').update(a).digest();
        const db = crypto.createHash('sha256').update(b).digest();
        return crypto.timingSafeEqual(da, db);
    }

    function clearInteractivePair(cancelDialog = false) {
        if (!interactivePair) return;
        const prev = interactivePair;
        interactivePair = null;
        if (prev.retentionTimer) {
            clearTimeout(prev.retentionTimer);
            prev.retentionTimer = null;
        }
        if (cancelDialog && typeof prev.cancelPrompt === 'function') {
            try { prev.cancelPrompt(); } catch { /* ignore */ }
        }
    }

    function startInteractivePairing(clientName, clientIp) {
        const requestId = `pair_${crypto.randomBytes(12).toString('hex')}`;
        const claimSecret = crypto.randomBytes(24).toString('hex');
        const verifyCode = crypto.randomInt(0, 1_000_000).toString().padStart(6, '0');
        const now = Date.now();
        const timeoutSeconds = Math.max(2, Math.round(interactivePairTtlMs / 1000));
        const safeClient = sanitizeClientName(clientName);

        const state = {
            requestId,
            claimSecret,
            verifyCode,
            clientName: safeClient,
            clientIp,
            status: 'pending',
            error: '',
            createdAt: now,
            expiresAt: now + interactivePairTtlMs,
            cancelPrompt: null,
            retentionTimer: null,
        };
        interactivePair = state;

        const scheduleCleanup = (ms) => {
            if (state.retentionTimer) clearTimeout(state.retentionTimer);
            state.retentionTimer = setTimeout(() => {
                if (interactivePair === state) interactivePair = null;
            }, ms);
            state.retentionTimer.unref();
        };

        const promptHandle = pairApprover({
            clientName: safeClient,
            clientIp,
            verifyCode,
            hostName: config.hostName,
            timeoutSeconds,
        });
        state.cancelPrompt = promptHandle && typeof promptHandle.cancel === 'function'
            ? promptHandle.cancel
            : null;

        Promise.resolve(promptHandle && promptHandle.promise)
            .then((result) => {
                if (interactivePair !== state || state.status !== 'pending') return;
                const outcome = result && result.outcome ? result.outcome : 'denied';
                if (outcome === 'approved') {
                    state.status = 'approved';
                    scheduleCleanup(60_000);
                } else if (outcome === 'expired') {
                    state.status = 'expired';
                    state.error = 'Mac 授权弹窗已超时，请在手机上重试';
                    interactiveCooldownUntil = Date.now() + pairPromptCooldownMs;
                    scheduleCleanup(20_000);
                } else if (outcome === 'error') {
                    state.status = 'denied';
                    state.error = (result && result.error) || '无法在 Mac 桌面弹出授权窗，请改用 6 位码手动配对';
                    scheduleCleanup(20_000);
                } else {
                    state.status = 'denied';
                    state.error = 'Mac 端已拒绝本次配对请求';
                    interactiveCooldownUntil = Date.now() + pairPromptCooldownMs;
                    scheduleCleanup(20_000);
                }
            })
            .catch((err) => {
                if (interactivePair !== state || state.status !== 'pending') return;
                state.status = 'denied';
                state.error = (err && err.message) || 'Mac 弹窗授权失败';
                scheduleCleanup(20_000);
            });

        return {
            requestId,
            claimSecret,
            verifyCode,
            expiresInSeconds: timeoutSeconds,
            deviceId: config.deviceId,
            hostName: config.hostName,
            certSha256: lanInfo.certSha256 || '',
        };
    }

    function createPairingChallenge() {
        const code = crypto.randomInt(0, 1_000_000).toString().padStart(6, '0');
        const expiresAt = Date.now() + pairingTtlMs;
        activePairing = {
            code,
            expiresAt,
            remainingAttempts: 5,
        };
        return {
            code,
            expiresAt,
            expiresInSeconds: Math.round(pairingTtlMs / 1000),
            deviceId: config.deviceId,
            hostName: config.hostName,
            lanUrl: lanInfo.url || '',
            certSha256: lanInfo.certSha256 || '',
            tailscaleUrl: config.tailscaleUrl || '',
            cloudTunnelUrl: config.cloudTunnelUrl || '',
        };
    }

    function verifyPairingCode(provided) {
        if (!activePairing) return { ok: false, reason: 'CLOSED' };
        if (Date.now() > activePairing.expiresAt) {
            activePairing = null;
            return { ok: false, reason: 'EXPIRED' };
        }
        const clean = String(provided || '').replace(/\s+/g, '');
        if (!/^\d{6}$/.test(clean)) {
            activePairing.remainingAttempts -= 1;
            const left = activePairing.remainingAttempts;
            if (left <= 0) activePairing = null;
            return { ok: false, reason: 'MISMATCH', remainingAttempts: Math.max(0, left) };
        }
        const matched = crypto.timingSafeEqual(
            Buffer.from(clean, 'utf8'),
            Buffer.from(activePairing.code, 'utf8')
        );
        if (!matched) {
            activePairing.remainingAttempts -= 1;
            const left = activePairing.remainingAttempts;
            if (left <= 0) activePairing = null;
            return { ok: false, reason: 'MISMATCH', remainingAttempts: Math.max(0, left) };
        }
        activePairing = null;
        return { ok: true };
    }

    function metaForSession(rawSession) {
        const id = rawSession && rawSession.id ? String(rawSession.id) : '';
        const stored = id && sessionMeta[id] ? sessionMeta[id] : {};
        const root = Array.isArray(rawSession && rawSession.roots) ? rawSession.roots[0] : (rawSession && rawSession.cwd ? rawSession.cwd : null);
        const matchedWs = root
            ? (findWorkspaceByCanonicalPath(cachedWorkspaces, root) || findWorkspaceByRoot(config, root))
            : null;
        return {
            roleId: stored.roleId || '',
            workspaceId: root ? (matchedWs?.id || '') : (stored.workspaceId || ''),
            workspaceName: root ? (matchedWs?.name || '') : (stored.workspaceName || ''),
            accountId: rawSession && Object.hasOwn(rawSession, 'accountId') ? (rawSession.accountId || 'default') : stored.accountId,
            lastInputMode: stored.lastInputMode || 'text',
            turnStartedAt: Number(stored.turnStartedAt || 0),
            updatedAt: Number(stored.updatedAt || 0),
        };
    }

    function sessionUsesAccountRoute(sessionId) {
        const stored = sessionId && sessionMeta[sessionId];
        return Boolean(stored && stored.accountId && stored.accountId !== 'default');
    }

    async function checkedTarget(sessionId, requested, allowInitialRole = false) {
        if (typeof sessionId !== 'string' || !VALID_ID_RE.test(sessionId)) targetMismatch();
        const raw = await mcp.getSession(sessionId, { useAccountRoute: sessionUsesAccountRoute(sessionId) });
        const snapshot = compactSession(raw, metaForSession(raw));
        verifyTarget(snapshot, { ...requested, sessionId }, { allowInitialRole });
        return snapshot;
    }

    async function validatePolicy(backend, policy) {
        if (policy === undefined || policy === '' || policy === 'default') return;
        if (!VALID_APPROVAL_MODES.has(policy)) {
            throw new McpUpstreamError('Invalid approvalMode', { status: 400, code: 'INVALID_REQUEST' });
        }
        // Query executable-only metadata. A full login probe on the critical
        // send path can stall a voice turn for tens of seconds.
        const backends = await mcp.backends({ probe: 'executable' });
        const modes = backends?.[backend]?.approvalModes;
        if (!Array.isArray(modes) || !modes.includes(policy)) {
            throw new McpUpstreamError('This backend does not support the selected approval policy.', {
                status: 501, code: 'UNSUPPORTED_FEATURE',
            });
        }
    }

    function vaultIdentity(input) {
        const entry = typeof input.roleId === 'string' && Object.hasOwn(voiceVaults, input.roleId)
            ? voiceVaults[input.roleId] : null;
        if (!entry || !entry.userId || !entry.characterId || entry.userId !== input.userId
                || entry.characterId !== input.characterId) {
            throw new McpUpstreamError('No matching authorized character vault.', { status: 403, code: 'VAULT_FORBIDDEN' });
        }
        return { vaultsRoot, userId: entry.userId, characterId: entry.characterId };
    }

    async function vaultTarget(input) {
        const { sessionId, workspaceId, accountId, roleId } = input;
        if ([sessionId, workspaceId, accountId].every((value) => value === undefined)) return null;
        if (!sessionId || !workspaceId || !accountId || !resolveWorkspaceDynamic(workspaceId)?.exists) targetMismatch();
        await checkedTarget(sessionId, { workspaceId, accountId, roleId });
        return { sessionId, workspaceId, accountId };
    }

    function recordSessionMeta(sessionId, meta) {
        if (!sessionId) return;
        sessionMeta[sessionId] = {
            ...(sessionMeta[sessionId] || {}),
            ...meta,
            updatedAt: Date.now(),
        };
        const keys = Object.keys(sessionMeta);
        if (keys.length > 500) {
            keys.sort((a, b) => (sessionMeta[a].updatedAt || 0) - (sessionMeta[b].updatedAt || 0));
            for (const old of keys.slice(0, keys.length - 500)) delete sessionMeta[old];
        }
        saveSessionMeta(config.sessionMetaPath, sessionMeta);
    }

    async function buildLiveSummary() {
        const health = await mcp.health();
        if (!health.online) {
            return compactLiveSummary([], {
                hostName: config.hostName,
                daemonOnline: false,
                roleRoutes: config.roleRoutes,
            });
        }
        let rawList = [];
        try {
            const listed = await mcp.listSessions(0);
            rawList = Array.isArray(listed.sessions) ? listed.sessions.slice(0, 12) : [];
        } catch {
            return compactLiveSummary([], {
                hostName: config.hostName,
                daemonOnline: false,
                roleRoutes: config.roleRoutes,
            });
        }
        // Enrich active/top sessions when list entries omit pending/items.
        const sorted = [...rawList].sort((a, b) => Number(b && b.updatedAt || 0) - Number(a && a.updatedAt || 0));
        const toInspect = sorted.slice(0, 6);
        const macPendingPromise = health.data && health.data.macControlApi && typeof mcp.macStatus === 'function'
            ? mcp.macStatus()
                // compactLiveSummary needs only the count. Avoid retaining images
                // while other sessions finish loading.
                .then((st) => new Array(Array.isArray(st?.pendingApprovals) ? Math.min(99, st.pendingApprovals.length) : 0))
                .catch(() => [])
            : Promise.resolve([]);

        const [enriched, macPendingApprovals] = await Promise.all([
            Promise.all(toInspect.map(async (item) => {
                if (!item || !item.id) return null;
                let full = item;
                const status = String(item.status || 'idle');
                const needsDetail = !Array.isArray(item.pending) || !Array.isArray(item.items)
                    || status === 'running' || status === 'starting' || status === 'waiting';
                if (needsDetail) {
                    try {
                        full = await mcp.getSession(String(item.id), { useAccountRoute: sessionUsesAccountRoute(String(item.id)) });
                    } catch {
                        full = item;
                    }
                }
                return { session: full, meta: metaForSession(full) };
            })),
            macPendingPromise,
        ]);

        return compactLiveSummary(enriched.filter(Boolean), {
            hostName: config.hostName,
            daemonOnline: true,
            roleRoutes: config.roleRoutes,
            macPendingApprovals,
        });
    }

    let lastPushedLiveDigest = '';
    async function broadcastLiveSummary() {
        const hasApns = apnsTokens.size > 0 && tunnelClient && typeof tunnelClient.pushLiveActivitySummary === 'function';
        if (liveSummarySubscribers.size === 0 && !hasApns) return;
        if (liveSummaryInFlight) {
            liveSummaryDirty = true;
            return liveSummaryInFlight;
        }
        liveSummaryInFlight = (async () => {
            do {
                liveSummaryDirty = false;
                try {
                    const summary = await buildLiveSummary();
                    const digest = liveSummaryDigest(summary);
                    for (const sub of liveSummarySubscribers) {
                        sub.emit(summary, digest);
                    }
                    if (apnsTokens.size > 0
                        && digest !== lastPushedLiveDigest
                        && tunnelClient
                        && typeof tunnelClient.pushLiveActivitySummary === 'function') {
                        lastPushedLiveDigest = digest;
                        void Promise.resolve(
                            tunnelClient.pushLiveActivitySummary(summary, Array.from(apnsTokens.values()))
                        ).catch(() => {});
                    }
                } catch {
                    // Subscribers stay connected and retry on next trigger/heartbeat.
                }
            } while (liveSummaryDirty && (liveSummarySubscribers.size > 0 || apnsTokens.size > 0));
            liveSummaryInFlight = null;
        })();
        return liveSummaryInFlight;
    }

    function notifyLiveSummary() {
        if (liveSummarySubscribers.size === 0 && apnsTokens.size === 0) return;
        void broadcastLiveSummary();
    }

    function ensureLiveSummaryPoller() {
        if (liveSummaryTimer || liveSummarySubscribers.size === 0) return;
        liveSummaryTimer = setInterval(() => {
            if (liveSummarySubscribers.size === 0) {
                clearInterval(liveSummaryTimer);
                liveSummaryTimer = null;
                return;
            }
            void broadcastLiveSummary();
        }, liveSummaryPollMs);
        liveSummaryTimer.unref();
    }

    function stopLiveSummaryPollerIfIdle() {
        if (liveSummarySubscribers.size === 0 && liveSummaryTimer) {
            clearInterval(liveSummaryTimer);
            liveSummaryTimer = null;
        }
    }

    async function handleRequest(req, res) {
        const url = new URL(req.url || '/', `http://${config.listenHost}:${config.listenPort}`);
        const method = req.method || 'GET';

        if (!url.pathname.startsWith('/v1/')) {
            sendJson(res, 404, { error: 'Not found', code: 'NOT_FOUND' });
            return;
        }

        const parts = url.pathname.split('/').filter(Boolean); // ['v1', ...]

        // POST /v1/pair/request (AirDrop-style phone-initiated pairing -> native Mac approval popup)
        if (method === 'POST' && parts.length === 3 && parts[1] === 'pair' && parts[2] === 'request') {
            try {
                if (!pairApprover) {
                    sendJson(res, 501, {
                        error: '当前主机不支持桌面弹窗授权，请改用 6 位配对码连接',
                        code: 'INTERACTIVE_PAIR_UNAVAILABLE',
                    });
                    return;
                }
                if (!isPrivateOrLoopbackRemote(req)) {
                    sendJson(res, 403, {
                        error: '一键弹窗配对仅限同一私网 Wi-Fi 设备发起',
                        code: 'LAN_ONLY',
                    });
                    return;
                }
                const now = Date.now();
                if (interactivePair && interactivePair.status === 'pending') {
                    if (now > interactivePair.expiresAt) {
                        clearInteractivePair(true);
                    } else {
                        const waitSec = Math.max(1, Math.ceil((interactivePair.expiresAt - now) / 1000));
                        sendJson(res, 429, {
                            error: `Mac 正在等待另一台设备确认，请 ${waitSec} 秒后重试`,
                            code: 'PAIRING_BUSY',
                            retryAfterSeconds: waitSec,
                        });
                        return;
                    }
                }
                if (now < interactiveCooldownUntil) {
                    const waitSec = Math.max(1, Math.ceil((interactiveCooldownUntil - now) / 1000));
                    sendJson(res, 429, {
                        error: `配对请求过于频繁，请 ${waitSec} 秒后再试`,
                        code: 'PAIRING_COOLDOWN',
                        retryAfterSeconds: waitSec,
                    });
                    return;
                }
                const body = await readJsonBody(req);
                const started = startInteractivePairing(body.clientName, normalizedRemoteIp(req));
                sendJson(res, 200, started);
            } catch (err) {
                const status = err instanceof McpUpstreamError ? err.status : 400;
                const code = err instanceof McpUpstreamError ? err.code : 'INVALID_REQUEST';
                sendJson(res, status, { error: err.message || 'Interactive pairing request failed', code });
            }
            return;
        }

        // POST /v1/pair/poll (phone polls approval status with secret claimSecret; consumes approved token once)
        if (method === 'POST' && parts.length === 3 && parts[1] === 'pair' && parts[2] === 'poll') {
            try {
                const body = await readJsonBody(req);
                const requestId = String(body.requestId || '').trim();
                const claimSecret = String(body.claimSecret || '').trim();
                if (!interactivePair
                    || !timingSafeStrEqual(requestId, interactivePair.requestId)
                    || !timingSafeStrEqual(claimSecret, interactivePair.claimSecret)) {
                    sendJson(res, 404, { error: '配对请求已失效或不存在，请重新发起', code: 'PAIR_NOT_FOUND' });
                    return;
                }
                const state = interactivePair;
                if (state.status === 'pending') {
                    const remainingMs = state.expiresAt - Date.now();
                    if (remainingMs <= 0) {
                        clearInteractivePair(true);
                        sendJson(res, 200, { status: 'expired', error: 'Mac 授权弹窗已超时，请重试' });
                        return;
                    }
                    sendJson(res, 200, {
                        status: 'pending',
                        remainingSeconds: Math.max(1, Math.ceil(remainingMs / 1000)),
                    });
                    return;
                }
                if (state.status === 'approved') {
                    clearInteractivePair(false);
                    sendJson(res, 200, {
                        status: 'approved',
                        ok: true,
                        protocolVersion: PROTOCOL_VERSION,
                        deviceId: config.deviceId,
                        hostName: config.hostName,
                        pairingToken: config.pairingToken,
                        certSha256: lanInfo.certSha256 || '',
                        lanUrl: lanInfo.url || '',
                        tailscaleUrl: config.tailscaleUrl || '',
                        cloudTunnelUrl: config.cloudTunnelUrl || '',
                    });
                    return;
                }
                const outcomeStatus = state.status;
                const outcomeError = state.error || '配对未通过';
                clearInteractivePair(false);
                sendJson(res, 200, { status: outcomeStatus, error: outcomeError });
            } catch (err) {
                const status = err instanceof McpUpstreamError ? err.status : 400;
                const code = err instanceof McpUpstreamError ? err.code : 'INVALID_REQUEST';
                sendJson(res, status, { error: err.message || 'Poll failed', code });
            }
            return;
        }

        // POST /v1/pair/cancel (dismisses open Mac approval dialog when user cancels on phone)
        if (method === 'POST' && parts.length === 3 && parts[1] === 'pair' && parts[2] === 'cancel') {
            try {
                const body = await readJsonBody(req);
                const requestId = String(body.requestId || '').trim();
                const claimSecret = String(body.claimSecret || '').trim();
                if (interactivePair
                    && timingSafeStrEqual(requestId, interactivePair.requestId)
                    && timingSafeStrEqual(claimSecret, interactivePair.claimSecret)) {
                    clearInteractivePair(true);
                }
                sendJson(res, 200, { ok: true });
            } catch (err) {
                const status = err instanceof McpUpstreamError ? err.status : 400;
                const code = err instanceof McpUpstreamError ? err.code : 'INVALID_REQUEST';
                sendJson(res, status, { error: err.message || 'Cancel failed', code });
            }
            return;
        }

        // POST /v1/pair/claim (one-time 6-digit pairing claim; only allowed during an active 2-min challenge window)
        if (method === 'POST' && parts.length === 3 && parts[1] === 'pair' && parts[2] === 'claim') {
            try {
                const body = await readJsonBody(req);
                const result = verifyPairingCode(body.code);
                if (!result.ok) {
                    const closed = result.reason === 'CLOSED' || result.reason === 'EXPIRED';
                    sendJson(res, closed ? 403 : 401, {
                        error: closed
                            ? '配对窗口未开启或已过期，请在 Mac 端运行 mobile-relay pair 重新生成 6 位码'
                            : `6 位配对码错误${result.remainingAttempts > 0 ? `（剩余 ${result.remainingAttempts} 次机会）` : '，配对码已自动失效'}`,
                        code: closed ? 'PAIRING_CLOSED' : 'INVALID_PAIRING_CODE',
                        remainingAttempts: result.remainingAttempts ?? 0,
                    });
                    return;
                }
                sendJson(res, 200, {
                    ok: true,
                    protocolVersion: PROTOCOL_VERSION,
                    deviceId: config.deviceId,
                    hostName: config.hostName,
                    pairingToken: config.pairingToken,
                    certSha256: lanInfo.certSha256 || '',
                    lanUrl: lanInfo.url || '',
                    tailscaleUrl: config.tailscaleUrl || '',
                    cloudTunnelUrl: config.cloudTunnelUrl || '',
                });
            } catch (err) {
                const status = err instanceof McpUpstreamError ? err.status : 400;
                const code = err instanceof McpUpstreamError ? err.code : 'INVALID_REQUEST';
                sendJson(res, status, { error: err.message || 'Pairing failed', code });
            }
            return;
        }

        if (!verifyBearerToken(req.headers.authorization, config.pairingToken)) {
            sendJson(res, 401, { error: 'Valid Bearer pairing token required', code: 'UNAUTHORIZED' });
            return;
        }

        try {
            // POST /v1/pair/create (loopback-only local CLI control to open a 2-minute 6-digit pairing window)
            if (method === 'POST' && parts.length === 3 && parts[1] === 'pair' && parts[2] === 'create') {
                if (!isLoopbackRemote(req)) {
                    sendJson(res, 403, { error: 'Pairing code generation is restricted to local loopback', code: 'LOOPBACK_ONLY' });
                    return;
                }
                const challenge = createPairingChallenge();
                sendJson(res, 200, challenge);
                return;
            }

            // Probe the paired host before sending content. Never expose stored messages.
            if (url.pathname === '/v1/voice-archive') {
                if (method === 'GET') {
                    sendJson(res, 200, { deviceId: config.deviceId, voiceArchive: true });
                    return;
                }
                if (method === 'POST') {
                    if (Number(req.headers['content-length']) > MAX_BODY_BYTES) {
                        sendJson(res, 413, { error: 'Request body exceeds 512 KiB limit', code: 'BODY_TOO_LARGE' });
                        return;
                    }
                    const batch = await readJsonBody(req, { strictUtf8: true });
                    sendJson(res, 200, await archiveVoice(batch));
                    return;
                }
            }

            // GET /v1/handshake
            if (method === 'GET' && parts.length === 2 && parts[1] === 'handshake') {
                const health = await mcp.health();
                const backendParam = url.searchParams.get('backend') || '';
                const probeParam = url.searchParams.get('probe') || 'executable';
                const refresh = url.searchParams.get('refresh') === '1';

                let backends = {};
                let backendsError = '';
                if (health.online) {
                    try {
                        backends = await mcp.backends({ probe: probeParam, backend: backendParam, refresh });
                    } catch (err) {
                        backendsError = err.message;
                    }
                }

                const discovered = await refreshWorkspaces({ health });
                const workspaces = discovered.workspaces.map((ws) => ({
                    id: ws.id,
                    name: ws.name,
                    exists: Boolean(ws.exists),
                    source: ws.source || 'allowlist',
                }));

                sendJson(res, 200, {
                    protocolVersion: PROTOCOL_VERSION,
                    relayVersion: pkg.version,
                    deviceId: config.deviceId,
                    hostName: config.hostName,
                    daemonOnline: health.online,
                    daemonEngine: health.online ? String(health.data.runtimeEngine || 'node') : null,
                    daemonVersion: health.online ? String(health.data.runtimeVersion || health.data.version || '') : null,
                    daemonError: health.online ? '' : (health.error || 'mcp daemon offline'),
                    lanTls: {
                        enabled: lanInfo.enabled,
                        lanUrl: lanInfo.url || '',
                        certSha256: lanInfo.certSha256 || '',
                        mdnsActive: lanInfo.mdnsActive,
                    },
                    ...(config.tailscaleUrl ? { tailscaleUrl: config.tailscaleUrl } : {}),
                    ...(config.cloudTunnelUrl ? { cloudTunnelUrl: config.cloudTunnelUrl } : {}),
                    capabilities: {
                        approvals: Boolean(health.online && health.data.agentSessionApi),
                        interrupt: Boolean(health.online && health.data.agentSessionApi),
                        streaming: Boolean(health.online && health.data.agentSessionApi),
                        progressSync: Boolean(health.online && health.data.agentProgressSyncApi === 'v1'
                            && typeof mcp.syncSession === 'function'),
                        imageTurns: Boolean(health.online && health.data.agentImageTurnApi),
                        liveSummary: Boolean(health.online && health.data.agentSessionApi),
                        voiceTurns: true,
                        voiceArchive: true,
                        lanPairing: true,
                        lanInteractivePair: Boolean(pairApprover),
                        petAssets: Boolean(petAssets && petAssets.isAvailable()),
                        autoWorkspaces: true,
                        sessionCatalog: Boolean(health.online && health.data.agentSessionApi),
                        ainiang200: Boolean(petAssets && petAssets.isAvailable()),
                        macControl: Boolean(health.online && health.data.macControlApi),
                        screenshots: Boolean(health.online && health.data.screenshotApi),
                        questionApprovals: Boolean(health.online && health.data.agentSessionApi),
                        agentAccounts: Boolean(health.online && health.data.agentAccountApi),
                        approvalPolicies: Boolean(
                            health.online && (
                                health.data.agentApprovalApi
                                || Object.values(backends || {}).some((b) => Array.isArray(b && b.approvalModes) && b.approvalModes.length > 0)
                            )
                        ),
                        unifiedApprovals: true,
                        characterVault: true,
                        scopedCharacterVault: Object.keys(voiceVaults).length > 0,
                        sessionTargetChecks: true,
                        cloudTunnel: Boolean(tunnelClient && tunnelClient.connected),
                        apnsPush: Boolean(config.cloudTunnelUrl),
                    },
                    workspaces,
                    roleRoutes: config.roleRoutes,
                    voiceVaults,
                    backends,
                    ...(backendsError ? { backendsError } : {}),
                });
                return;
            }

            // GET /v1/pet-assets/* (local Animated WebP manifest + content-addressed streaming)
            if (method === 'GET' && parts[1] === 'pet-assets') {
                if (!petAssets || !petAssets.isAvailable()) {
                    sendJson(res, 503, { error: 'Local pet assets are not available on this host', code: 'PET_ASSETS_UNAVAILABLE' });
                    return;
                }
                const sendWebpAsset = (asset) => {
                    if (!asset || !asset.filePath || !fs.existsSync(asset.filePath)) {
                        sendJson(res, 404, { error: 'Pet asset not found', code: 'NOT_FOUND' });
                        return;
                    }
                    const stat = fs.statSync(asset.filePath);
                    res.writeHead(200, {
                        'Content-Type': 'image/webp',
                        'Content-Length': String(stat.size),
                        'Cache-Control': 'public, max-age=31536000, immutable',
                        'X-Asset-Sha256': asset.sha256,
                        'X-Asset-Format': asset.format || 'webp_anim',
                        'X-Relay-Protocol': String(PROTOCOL_VERSION),
                    });
                    fs.createReadStream(asset.filePath).pipe(res);
                };

                // GET /v1/pet-assets/manifest[?role=<id>]
                if (parts.length === 3 && parts[2] === 'manifest') {
                    const roleParam = url.searchParams.get('role') || '';
                    const result = await petAssets.getManifest({ role: roleParam });
                    if (!result) {
                        sendJson(res, 503, { error: 'Pet manifest unavailable', code: 'PET_ASSETS_UNAVAILABLE' });
                        return;
                    }
                    const ifNoneMatch = String(req.headers['if-none-match'] || '').trim();
                    if (ifNoneMatch && ifNoneMatch === result.etag) {
                        res.writeHead(304, {
                            ETag: result.etag,
                            'Cache-Control': 'no-cache',
                            'X-Relay-Protocol': String(PROTOCOL_VERSION),
                        });
                        res.end();
                        return;
                    }
                    res.writeHead(200, {
                        'Content-Type': 'application/json; charset=utf-8',
                        ETag: result.etag,
                        'Cache-Control': 'no-cache',
                        'X-Relay-Protocol': String(PROTOCOL_VERSION),
                    });
                    res.end(result.raw);
                    return;
                }

                // GET /v1/pet-assets/sha256/:hash
                if (parts.length === 4 && parts[2] === 'sha256') {
                    const hash = parts[3].toLowerCase();
                    if (!/^[a-f0-9]{64}$/.test(hash)) {
                        sendJson(res, 400, { error: 'Invalid asset digest', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const asset = await petAssets.ensureAssetByHash(hash);
                    sendWebpAsset(asset);
                    return;
                }

                // GET /v1/pet-assets/pose/:role/:pose
                if (parts.length === 5 && parts[2] === 'pose') {
                    const roleId = parts[3];
                    const poseName = parts[4];
                    if (!petAssets.isValidRole(roleId) || !petAssets.isValidPose(poseName)) {
                        sendJson(res, 404, { error: 'Unknown role or pose', code: 'NOT_FOUND' });
                        return;
                    }
                    const asset = await petAssets.ensureCorePose(roleId, poseName);
                    sendWebpAsset(asset);
                    return;
                }

                // GET /v1/pet-assets/scene/:role/:action
                if (parts.length === 5 && parts[2] === 'scene') {
                    const roleId = parts[3];
                    const actionId = parts[4];
                    const valid = typeof petAssets.isValidActionAsync === 'function'
                        ? await petAssets.isValidActionAsync(roleId, actionId)
                        : petAssets.isValidAction(roleId, actionId);
                    if (!valid) {
                        sendJson(res, 404, { error: 'Unknown role or work action', code: 'NOT_FOUND' });
                        return;
                    }
                    const asset = await petAssets.ensureWorkScene(roleId, actionId);
                    sendWebpAsset(asset);
                    return;
                }
            }

            // GET /v1/agents/codex/accounts (sanitized named Codex accounts list; 501 on older MCP)
            if (method === 'GET' && parts.length === 4 && parts[1] === 'agents' && parts[2] === 'codex' && parts[3] === 'accounts') {
                const health = await mcp.health();
                if (!health.online) {
                    sendJson(res, 503, { error: health.error || 'mcp daemon offline', code: 'DAEMON_OFFLINE' });
                    return;
                }
                if (!health.data || !health.data.agentAccountApi || typeof mcp.listAgentAccounts !== 'function') {
                    sendJson(res, 501, {
                        error: 'Current MCP daemon does not advertise named Codex accounts (agentAccountApi)',
                        code: 'UNSUPPORTED_FEATURE',
                    });
                    return;
                }
                const raw = await mcp.listAgentAccounts();
                const list = Array.isArray(raw && raw.codex) ? raw.codex : (Array.isArray(raw && raw.accounts) ? raw.accounts : []);
                const accounts = list
                    .filter((item) => item && typeof item === 'object' && typeof item.id === 'string' && VALID_ACCOUNT_ID_RE.test(item.id))
                    .map((item) => ({
                        id: item.id,
                        name: String(item.name || item.id).slice(0, 80),
                        ...(typeof item.source === 'string' && item.source ? { source: item.source.slice(0, 32) } : {}),
                    }));
                sendJson(res, 200, { version: 1, accounts });
                return;
            }

            // GET /v1/vault/context (<= 2 KiB scrubbed Character Vault summary for realtime voice)
            if (method === 'GET' && parts.length === 3 && parts[1] === 'vault' && parts[2] === 'context') {
                const query = Object.fromEntries(url.searchParams);
                // Older clients did not include an explicit role. Never
                // resolve them to the first vault found on this machine.
                if (!query.roleId) {
                    sendJson(res, 200, loadVoiceContextSummary({ vaultsRoot }));
                    return;
                }
                const identity = vaultIdentity(query);
                const target = await vaultTarget(query);
                const summary = loadVoiceContextSummary({ ...identity, target });
                sendJson(res, 200, summary);
                return;
            }

            // POST /v1/vault/receipts (record realtime voice session / Mac task completion into Character Vault)
            if (method === 'POST' && parts.length === 3 && parts[1] === 'vault' && parts[2] === 'receipts') {
                const body = await readJsonBody(req);
                const summary = typeof body.summary === 'string' ? body.summary.trim() : '';
                if (!summary) {
                    sendJson(res, 400, { error: 'Non-empty summary is required', code: 'INVALID_REQUEST' });
                    return;
                }
                const identity = vaultIdentity(body);
                const target = await vaultTarget(body);
                const saved = appendVoiceReceipt({
                    ...identity,
                    sourceApp: typeof body.sourceApp === 'string' ? body.sourceApp : 'mobile-realtime-voice',
                    title: typeof body.title === 'string' ? body.title : '移动端实时语音动态',
                    summary,
                    poseHint: typeof body.poseHint === 'string' ? body.poseHint : 'happy',
                    metadata: { roleId: body.roleId, ...target },
                });
                if (!saved.ok) {
                    sendJson(res, 404, { code: 'VAULT_NOT_FOUND', error: 'Configured vault is unavailable.' });
                    return;
                }
                sendJson(res, 201, saved);
                return;
            }

            // GET /v1/live-summary (compact privacy-safe snapshot for iOS Dynamic Island & cross-device sync)
            if (method === 'GET' && parts.length === 2 && parts[1] === 'live-summary') {
                const summary = await buildLiveSummary();
                sendJson(res, 200, summary);
                return;
            }

            // GET /v1/live-summary/events (NDJSON stream of live-summary updates)
            if (method === 'GET' && parts.length === 3 && parts[1] === 'live-summary' && parts[2] === 'events') {
                const initial = await buildLiveSummary();
                if (res.destroyed) return;

                res.writeHead(200, {
                    'Content-Type': 'application/x-ndjson; charset=utf-8',
                    'Cache-Control': 'no-store',
                    'X-Relay-Protocol': String(PROTOCOL_VERSION),
                });

                let blocked = false;
                let pendingFrame = null;
                let drainTimer = null;
                let lastDigest = '';

                const writeText = (chunk) => {
                    if (res.destroyed) return;
                    blocked = !res.write(chunk);
                    if (blocked) {
                        drainTimer = setTimeout(() => res.destroy(), 30000);
                        drainTimer.unref();
                    }
                };
                const flush = () => {
                    if (res.destroyed || blocked) return;
                    if (pendingFrame) {
                        const line = pendingFrame;
                        pendingFrame = null;
                        writeText(line);
                    }
                };
                const subscriber = {
                    emit(summary, digest) {
                        if (res.destroyed) return;
                        if (digest && digest === lastDigest) return;
                        lastDigest = digest;
                        pendingFrame = JSON.stringify({ summary }) + '\n';
                        flush();
                    },
                };

                liveSummarySubscribers.add(subscriber);
                ensureLiveSummaryPoller();

                const heartbeat = setInterval(() => {
                    if (!res.destroyed && !blocked) writeText('\n');
                }, 20000);
                heartbeat.unref();

                res.on('drain', () => {
                    if (drainTimer) clearTimeout(drainTimer);
                    drainTimer = null;
                    blocked = false;
                    flush();
                });

                subscriber.emit(initial, liveSummaryDigest(initial));

                res.on('close', () => {
                    clearInterval(heartbeat);
                    if (drainTimer) clearTimeout(drainTimer);
                    liveSummarySubscribers.delete(subscriber);
                    stopLiveSummaryPollerIfIdle();
                });
                return;
            }

            // GET /v1/sessions (managed MCP sessions + optional native Codex/Agent threads)
            if (method === 'GET' && parts.length === 2 && parts[1] === 'sessions') {
                const cursor = Number(url.searchParams.get('cursor') || 0);
                if (!Number.isSafeInteger(cursor) || cursor < 0 || cursor > 10000) {
                    sendJson(res, 400, { error: 'Invalid cursor', code: 'INVALID_REQUEST' });
                    return;
                }
                const limit = Math.max(1, Math.min(50, Number(url.searchParams.get('limit') || 30)));
                const includeNative = url.searchParams.get('includeNative') !== '0';
                const raw = await mcp.listSessions(cursor);
                const list = Array.isArray(raw.sessions) ? raw.sessions : [];
                let nativeRaw = [];
                if (includeNative && cursor === 0 && typeof mcp.listNativeSessions === 'function') {
                    nativeRaw = await fetchNativeSessionsBounded(4500);
                }
                if (cachedWorkspaces.length === 0 || includeNative) {
                    await refreshWorkspaces({ mcpSessions: list, nativeSessions: nativeRaw }).catch(() => null);
                }
                const knownThreadIds = new Set(
                    list.map((s) => (s && s.threadId ? String(s.threadId) : '')).filter(Boolean)
                );
                const managed = list
                    .map((s) => {
                        const sum = compactSessionSummary(s, metaForSession(s));
                        if (!sum) return null;
                        return {
                            ...sum,
                            title: String(s.title || sum.workspaceName || sum.backend || '会话').slice(0, 120),
                            source: 'mcp',
                            nativeThreadId: s.threadId ? String(s.threadId) : '',
                        };
                    })
                    .filter(Boolean);

                const nativeSummaries = [];
                for (const item of nativeRaw) {
                    if (!item || typeof item !== 'object') continue;
                    const tid = String(item.threadId || item.id || '').trim();
                    if (!tid || knownThreadIds.has(tid)) continue;
                    const cwd = String(item.cwd || (Array.isArray(item.roots) ? item.roots[0] : '') || '');
                    const matchedWs = cwd
                        ? (findWorkspaceByCanonicalPath(cachedWorkspaces, cwd) || findWorkspaceByRoot(config, cwd))
                        : null;
                    const updatedRaw = Number(item.updatedAt || item.createdAt || 0);
                    const updatedAt = updatedRaw > 0 && updatedRaw < 1e12 ? updatedRaw * 1000 : updatedRaw;
                    nativeSummaries.push({
                        id: `native:${tid}`,
                        nativeThreadId: tid,
                        conversationId: '',
                        roleId: 'gpt',
                        backend: String(item.backend || 'codex'),
                        workspaceId: matchedWs ? matchedWs.id : '',
                        // Rust native catalog's workspace is a display label only.
                        workspaceName: matchedWs ? matchedWs.name : path.basename(String(cwd || item.workspace || '')).slice(0, 80),
                        accountId: String(item.accountId || 'default'),
                        approvalMode: item.approvalMode || null,
                        busy: !!(item.busy || item.externalBusy || item.status === 'active'),
                        archived: !!item.archived,
                        title: String(item.title || item.preview || item.name || 'Codex 会话').slice(0, 120),
                        status: item.busy || item.externalBusy || item.status === 'active' ? 'running' : 'idle',
                        cursor: 0,
                        updatedAt,
                        pendingCount: 0,
                        workSummary: String(item.preview || item.title || '').slice(0, 80),
                        source: 'native',
                    });
                }

                const merged = [...managed, ...nativeSummaries]
                    .sort((a, b) => Number(b.updatedAt || 0) - Number(a.updatedAt || 0))
                    .slice(0, limit);
                sendJson(res, 200, { sessions: merged, nextCursor: raw.nextCursor ?? null });
                return;
            }

            // POST /v1/sessions/attach (attach existing MCP session or import native Codex thread)
            if (method === 'POST' && parts.length === 3 && parts[1] === 'sessions' && parts[2] === 'attach') {
                const body = await readJsonBody(req);
                const roleId = String(body.roleId || '').trim();
                const existingSessionId = String(body.sessionId || '').trim();
                const nativeThreadId = String(body.nativeThreadId || '').trim();
                const backend = String(body.backend || 'codex').trim();

                if (existingSessionId && !existingSessionId.startsWith('native:')) {
                    if (!VALID_ID_RE.test(existingSessionId)) {
                        sendJson(res, 400, { error: 'Invalid sessionId', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const snapshot = await checkedTarget(existingSessionId, body, true);
                    if (!snapshot.roleId) snapshot.roleId = roleId;
                    recordSessionMeta(existingSessionId, {
                        roleId: snapshot.roleId, workspaceId: snapshot.workspaceId,
                        workspaceName: snapshot.workspaceName, accountId: snapshot.accountId,
                    });
                    sendJson(res, 200, snapshot);
                    return;
                }

                const tid = nativeThreadId || (existingSessionId.startsWith('native:') ? existingSessionId.slice('native:'.length) : '');
                if (!VALID_ID_RE.test(tid) || !VALID_ID_RE.test(backend)) {
                    sendJson(res, 400, { error: 'Valid sessionId or nativeThreadId required', code: 'INVALID_REQUEST' });
                    return;
                }
                if (typeof mcp.openNativeSession !== 'function') {
                    sendJson(res, 501, { error: 'Native session attach is not supported by this MCP client', code: 'UNSUPPORTED_FEATURE' });
                    return;
                }
                if ((existingSessionId && existingSessionId !== 'native:' + tid)
                        || (body.accountId && body.accountId !== 'default')) targetMismatch();
                const opened = await mcp.openNativeSession(backend, tid);
                if (opened.threadId !== tid || opened.backend !== backend) targetMismatch();
                const meta = metaForSession(opened);
                const snapshot = compactSession(opened, meta);
                verifyTarget(snapshot, { ...body, sessionId: opened.id, accountId: 'default' }, { allowInitialRole: true });
                if (!snapshot.workspaceId || !resolveWorkspaceDynamic(snapshot.workspaceId)?.exists) targetMismatch();
                const resolvedRole = roleId || meta.roleId || 'gpt';
                recordSessionMeta(opened.id, {
                    roleId: resolvedRole,
                    workspaceId: meta.workspaceId,
                    workspaceName: meta.workspaceName,
                });
                notifyLiveSummary();
                sendJson(res, 200, compactSession(opened, { ...meta, roleId: resolvedRole }));
                return;
            }

            // POST /v1/sessions
            if (method === 'POST' && parts.length === 2 && parts[1] === 'sessions') {
                const body = await readJsonBody(req);
                const conversationId = String(body.conversationId || '').trim();
                const backend = String(body.backend || '').trim();
                const roleId = String(body.roleId || '').trim();
                const workspaceId = String(body.workspaceId || '').trim();
                if (!VALID_ID_RE.test(conversationId)) {
                    sendJson(res, 400, { error: 'Valid conversationId required', code: 'INVALID_REQUEST' });
                    return;
                }
                if (!VALID_ID_RE.test(backend)) {
                    sendJson(res, 400, { error: 'Valid backend ID required', code: 'INVALID_REQUEST' });
                    return;
                }
                let ws = resolveWorkspaceDynamic(workspaceId);
                if (!ws) {
                    await refreshWorkspaces().catch(() => null);
                    ws = resolveWorkspaceDynamic(workspaceId);
                }
                if (!ws) {
                    sendJson(res, 403, { error: `Workspace "${workspaceId}" is not in the host allowlist`, code: 'WORKSPACE_FORBIDDEN' });
                    return;
                }
                if (!ws.exists || !ws.canonicalPath) {
                    sendJson(res, 400, { error: `Workspace "${ws.name}" directory does not exist on host`, code: 'WORKSPACE_MISSING' });
                    return;
                }
                const mode = body.mode ? String(body.mode) : 'craft';
                if (!VALID_MODES.has(mode)) {
                    sendJson(res, 400, { error: 'Unsupported mode (expected craft, ask, or plan)', code: 'INVALID_REQUEST' });
                    return;
                }
                const payload = {
                    conversationId,
                    backend,
                    roots: [ws.canonicalPath],
                    rootNames: [ws.name],
                    mode,
                };
                if (typeof body.model === 'string' && body.model.trim()) payload.model = body.model.trim();
                let useAccountRoute = false;
                let normalizedAccountId = 'default';
                if (body.accountId !== undefined && typeof body.accountId !== 'string') {
                    sendJson(res, 400, { error: 'Invalid accountId', code: 'INVALID_REQUEST' });
                    return;
                }
                if (typeof body.accountId === 'string' && body.accountId.trim()) {
                    const acct = body.accountId.trim();
                    if (!VALID_ACCOUNT_ID_RE.test(acct)) {
                        sendJson(res, 400, { error: 'Invalid accountId', code: 'INVALID_REQUEST' });
                        return;
                    }
                    if (acct !== 'default') {
                        if (backend !== 'codex') {
                            sendJson(res, 400, { error: 'Named accountId is only supported for the codex backend', code: 'INVALID_REQUEST' });
                            return;
                        }
                        payload.accountId = acct;
                        normalizedAccountId = acct;
                        useAccountRoute = true;
                    }
                }
                await validatePolicy(backend, body.approvalMode);
                const useApprovalRoute = !!body.approvalMode && body.approvalMode !== 'default';
                if (body.approvalMode) payload.approvalMode = body.approvalMode;

                let created;
                try {
                    created = await mcp.createSession(payload, { useAccountRoute, useApprovalRoute });
                } catch (err) {
                    if (err instanceof McpUpstreamError && (err.status === 404 || err.status === 501) && (useAccountRoute || useApprovalRoute)) {
                        sendJson(res, 501, {
                            error: useAccountRoute
                                ? 'Upstream MCP daemon does not support named Codex account sessions'
                                : 'Upstream MCP daemon does not support explicit approvalMode contracts',
                            code: 'UNSUPPORTED_FEATURE',
                        });
                        return;
                    }
                    throw err;
                }
                const createdMeta = metaForSession(created);
                if (!created?.id || created.backend !== backend || created.conversationId !== conversationId
                        || (created.accountId || 'default') !== normalizedAccountId
                        || (useApprovalRoute && created.approvalMode !== body.approvalMode)
                        || (createdMeta.roleId && roleId && createdMeta.roleId !== roleId)
                        || ((createdMeta.workspaceId || created.roots?.length) && createdMeta.workspaceId !== ws.id)) {
                    targetMismatch();
                }
                recordSessionMeta(created.id, {
                    roleId,
                    workspaceId: ws.id,
                    workspaceName: ws.name,
                    accountId: normalizedAccountId,
                });
                notifyLiveSummary();
                sendJson(res, 200, compactSession(created, metaForSession(created)));
                return;
            }

            // /v1/sessions/:id[/action]
            if (parts[1] === 'sessions' && parts[2]) {
                const sessionId = parts[2];
                const action = parts[3] || '';
                if (!VALID_ID_RE.test(sessionId)) {
                    sendJson(res, 400, { error: 'Invalid session ID', code: 'INVALID_REQUEST' });
                    return;
                }

                // GET /v1/sessions/:id
                if (method === 'GET' && !action) {
                    const raw = await mcp.getSession(sessionId, { useAccountRoute: sessionUsesAccountRoute(sessionId) });
                    sendJson(res, 200, compactSession(raw, metaForSession(raw)));
                    return;
                }

                // A manual refresh may reconcile existing native history only.
                // Re-check capabilities here in case the daemon changed since pairing.
                if (method === 'POST' && parts.length === 4 && action === 'sync') {
                    const body = await readJsonBody(req);
                    if (Object.keys(body).length) {
                        sendJson(res, 400, { error: 'Sync expects an empty object', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const options = { useAccountRoute: sessionUsesAccountRoute(sessionId) };
                    const health = await mcp.health();
                    if (!health.online) {
                        sendJson(res, 503, { error: 'Sync unavailable', code: health.code || 'DAEMON_OFFLINE' });
                        return;
                    }
                    let raw;
                    if (health.data.agentProgressSyncApi === 'v1' && typeof mcp.syncSession === 'function') {
                        try {
                            raw = await mcp.syncSession(sessionId, options);
                        } catch (err) {
                            if (![404, 405, 501].includes(err.status) && err.code !== 'UNSUPPORTED_FEATURE') throw err;
                        }
                    }
                    if (!raw) raw = await mcp.getSession(sessionId, options);
                    sendJson(res, 200, compactSession(raw, metaForSession(raw)));
                    return;
                }

                // POST /v1/sessions/:id/turns
                if (method === 'POST' && action === 'turns') {
                    const body = await readJsonBody(req);
                    const requestId = String(body.requestId || '').trim();
                    const text = typeof body.text === 'string' ? body.text : '';
                    const inputMode = body.inputMode === undefined || body.inputMode === null
                        ? 'text'
                        : String(body.inputMode).trim();
                    if (!VALID_ID_RE.test(requestId)) {
                        sendJson(res, 400, { error: 'Valid requestId required', code: 'INVALID_REQUEST' });
                        return;
                    }
                    if (!text.trim() || text.length > 64000) {
                        sendJson(res, 400, { error: 'Non-empty text (<= 64000 chars) required', code: 'INVALID_REQUEST' });
                        return;
                    }
                    if (!VALID_INPUT_MODES.has(inputMode)) {
                        sendJson(res, 400, { error: 'Unsupported inputMode (expected text or voice)', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const payload = { requestId, text };
                    if (typeof body.model === 'string' && body.model.trim()) payload.model = body.model.trim();
                    if (typeof body.effort === 'string' && body.effort.trim()) payload.effort = body.effort.trim();
                    if (typeof body.mode === 'string' && VALID_MODES.has(body.mode)) payload.mode = body.mode;
                    const check = ['accountId', 'workspaceId', 'backend', 'roleId', 'approvalMode']
                        .some((key) => Object.hasOwn(body, key)) || sessionUsesAccountRoute(sessionId);
                    const target = check ? await checkedTarget(sessionId, body) : null;
                    if (body.workspaceId && !resolveWorkspaceDynamic(body.workspaceId)?.exists) targetMismatch();
                    if (target?.status === 'uncertain') {
                        throw new McpUpstreamError('Reconcile the previous submission first.', {
                            status: 409, code: 'SUBMISSION_UNKNOWN', acceptanceUnknown: true,
                        });
                    }
                    await validatePolicy(target?.backend, body.approvalMode);
                    const useApprovalRoute = !!body.approvalMode && body.approvalMode !== 'default';
                    if (body.approvalMode) payload.approvalMode = body.approvalMode;
                    const useAccountRoute = !!target && target.accountId !== 'default';

                    let reply;
                    try {
                        reply = await mcp.sendTurn(sessionId, payload, { useAccountRoute, useApprovalRoute });
                    } catch (err) {
                        if (err instanceof McpUpstreamError && (err.status === 404 || err.status === 501) && (useAccountRoute || useApprovalRoute)) {
                            sendJson(res, 501, {
                                error: useApprovalRoute
                                    ? 'Upstream MCP daemon does not support explicit approvalMode turns'
                                    : 'Upstream MCP daemon does not support named Codex account sessions',
                                code: 'UNSUPPORTED_FEATURE',
                            });
                            return;
                        }
                        throw err;
                    }
                    const rawSession = reply?.session || reply;
                    const submission = submissionFor(reply, sessionId, requestId);
                    recordSessionMeta(sessionId, { lastInputMode: inputMode, turnStartedAt: Date.now() });
                    notifyLiveSummary();
                    sendJson(res, 200, {
                        submission,
                        session: compactSession(rawSession, metaForSession(rawSession)),
                        ...(Array.isArray(reply.warnings) && reply.warnings.length ? { warnings: reply.warnings } : {}),
                    });
                    return;
                }

                // POST /v1/sessions/:id/interrupt
                if (method === 'POST' && action === 'interrupt') {
                    const raw = await mcp.interruptSession(sessionId, { useAccountRoute: sessionUsesAccountRoute(sessionId) });
                    notifyLiveSummary();
                    sendJson(res, 200, compactSession(raw, metaForSession(raw)));
                    return;
                }

                // POST /v1/sessions/:id/respond
                if (method === 'POST' && action === 'respond') {
                    const body = await readJsonBody(req);
                    const pendingId = String(body.id || '').trim();
                    if (!VALID_ID_RE.test(pendingId)) {
                        sendJson(res, 400, { error: 'Valid approval request id required', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const payload = { id: pendingId };
                    if (body.answers && typeof body.answers === 'object' && !Array.isArray(body.answers)) {
                        payload.answers = body.answers;
                    } else {
                        const decision = String(body.decision || '').trim();
                        if (!VALID_DECISIONS.has(decision)) {
                            sendJson(res, 400, { error: 'decision must be accept, decline, or cancel', code: 'INVALID_REQUEST' });
                            return;
                        }
                        payload.decision = decision;
                    }
                    const raw = await mcp.respondSession(sessionId, payload, { useAccountRoute: sessionUsesAccountRoute(sessionId) });
                    notifyLiveSummary();
                    sendJson(res, 200, compactSession(raw, metaForSession(raw)));
                    return;
                }

                // GET /v1/sessions/:id/events (NDJSON)
                if (method === 'GET' && action === 'events') {
                    const useAccountRoute = sessionUsesAccountRoute(sessionId);
                    // Verify session exists first so 404/503 returns JSON cleanly before streaming headers.
                    const initial = await mcp.getSession(sessionId, { useAccountRoute });
                    if (res.destroyed) return;

                    res.writeHead(200, {
                        'Content-Type': 'application/x-ndjson; charset=utf-8',
                        'Cache-Control': 'no-store',
                        'X-Relay-Protocol': String(PROTOCOL_VERSION),
                    });

                    let blocked = false;
                    let pendingFrame = null;
                    let ending = false;
                    let drainTimer = null;

                    const writeText = (chunk) => {
                        if (res.destroyed) return;
                        blocked = !res.write(chunk);
                        if (blocked) {
                            drainTimer = setTimeout(() => res.destroy(), 30000);
                            drainTimer.unref();
                        }
                    };
                    const flush = () => {
                        if (res.destroyed || blocked) return;
                        if (pendingFrame) {
                            const line = pendingFrame;
                            pendingFrame = null;
                            writeText(line);
                        }
                        if (ending && !blocked) res.end();
                    };
                    let lastCursor = -1;
                    const emitSnapshot = (rawSession, cursor) => {
                        if (!rawSession || rawSession.id !== sessionId || ending || res.destroyed) return;
                        const revision = Number(rawSession.cursor ?? cursor ?? 0);
                        if (!Number.isSafeInteger(revision) || revision < 0 || revision < lastCursor) return;
                        lastCursor = revision;
                        const compacted = compactSession(rawSession, metaForSession(rawSession));
                        compacted.cursor = revision;
                        pendingFrame = JSON.stringify({
                            cursor: revision,
                            session: compacted,
                        }) + '\n';
                        flush();
                    };

                    const heartbeat = setInterval(() => {
                        if (!res.destroyed && !blocked && !ending) writeText('\n');
                    }, 20000);
                    heartbeat.unref();

                    res.on('drain', () => {
                        if (drainTimer) clearTimeout(drainTimer);
                        drainTimer = null;
                        blocked = false;
                        flush();
                    });

                    emitSnapshot(initial, initial.cursor);

                    const abortUpstream = mcp.openEventStream(sessionId, {
                        onSnapshot(packet) {
                            if (packet && packet.session) {
                                emitSnapshot(packet.session, packet.cursor);
                                notifyLiveSummary();
                            }
                        },
                        onHeartbeat() {
                            if (!res.destroyed && !blocked && !ending) writeText('\n');
                        },
                        onError(err) {
                            if (!res.destroyed) {
                                // Preserve a buffered final snapshot for a slow reader before EOF.
                                pendingFrame ??= JSON.stringify({ error: 'Session stream disconnected', code: err.code || 'STREAM_ERROR' }) + '\n';
                                ending = true;
                                flush();
                            }
                        },
                        onClose() {
                            ending = true;
                            flush();
                        },
                    }, { useAccountRoute });

                    res.on('close', () => {
                        clearInterval(heartbeat);
                        if (drainTimer) clearTimeout(drainTimer);
                        abortUpstream();
                    });
                    return;
                }
            }

            // POST /v1/push/apns/register (iOS ActivityKit Live Activity push token registration)
            if (method === 'POST' && parts.length === 4 && parts[1] === 'push' && parts[2] === 'apns' && parts[3] === 'register') {
                const body = await readJsonBody(req);
                const pushToken = String(body.pushToken || '').trim().toLowerCase();
                const activityId = String(body.activityId || 'default').trim().slice(0, 80);
                if (!/^[a-f0-9]{32,256}$/.test(pushToken)) {
                    sendJson(res, 400, { error: 'Valid hex pushToken required', code: 'INVALID_REQUEST' });
                    return;
                }
                apnsTokens.set(activityId, {
                    activityId,
                    pushToken,
                    bundleId: String(body.bundleId || '').trim().slice(0, 128),
                    updatedAt: Date.now(),
                });
                if (apnsTokens.size > 16) {
                    const oldestKey = apnsTokens.keys().next().value;
                    if (oldestKey) apnsTokens.delete(oldestKey);
                }
                if (tunnelClient && typeof tunnelClient.registerApnsToken === 'function') {
                    void Promise.resolve(tunnelClient.registerApnsToken({
                        deviceId: config.deviceId,
                        activityId,
                        pushToken,
                        bundleId: String(body.bundleId || '').trim().slice(0, 128),
                    })).catch(() => {});
                }
                sendJson(res, 200, { ok: true, registered: true, activityId });
                return;
            }

            // /v1/mac/* — native Mac App / AXUIElement / Computer-Use control proxy
            if (parts[1] === 'mac') {
                const revision = macPreviewRevision;
                // GET /v1/mac/status
                if (method === 'GET' && parts.length === 3 && parts[2] === 'status') {
                    const data = await mcp.macStatus();
                    sendJson(res, 200, canShowMacPreview(revision, data)
                        ? data : JSON.parse(JSON.stringify(data, macMetadata)));
                    return;
                }

                // GET /v1/mac/apps
                if (method === 'GET' && parts.length === 3 && parts[2] === 'apps') {
                    const data = await mcp.macApps();
                    sendJson(res, 200, data);
                    return;
                }

                // POST /v1/mac/screenshot (compressed JPEG <= 300 KiB, Cache-Control: no-store)
                if (method === 'POST' && parts.length === 3 && parts[2] === 'screenshot') {
                    const body = await readJsonBody(req);
                    const maxWidth = Math.max(320, Math.min(1920, Number(body.maxWidth || 1280)));
                    const quality = Math.max(0.2, Math.min(0.9, Number(body.quality || 0.65)));
                    const maxBytes = Math.max(32 * 1024, Math.min(300 * 1024, Number(body.maxBytes || 250 * 1024)));
                    const payload = { maxWidth, quality, maxBytes };
                    if (typeof body.windowTitle === 'string' && body.windowTitle.trim()) {
                        payload.windowTitle = body.windowTitle.trim().slice(0, 120);
                    }
                    await checkMacCapture(revision);
                    const data = await mcp.macScreenshot(payload);
                    await checkMacCapture(revision);
                    sendJson(res, 200, data);
                    return;
                }

                // POST /v1/mac/actions (Tier 1 immediate execution, Tier 2 -> 202 approval_required)
                if (method === 'POST' && parts.length === 3 && parts[2] === 'actions') {
                    const body = await readJsonBody(req);
                    const tool = String(body.tool || '').trim();
                    if (!['mac_apps', 'mac_ui', 'computer_use'].includes(tool)) {
                        sendJson(res, 400, {
                            error: 'tool must be mac_apps, mac_ui, or computer_use',
                            code: 'INVALID_REQUEST',
                        });
                        return;
                    }
                    const capture = tool === 'computer_use' && String(body.action || '').trim() === 'screenshot';
                    if (capture) await checkMacCapture(revision);
                    const data = await mcp.macAction(body);
                    if (capture) await checkMacCapture(revision);
                    const statusCode = data && (data.status === 'pending_approval' || data.status === 'approval_required') ? 202 : 200;
                    if (statusCode === 202) notifyLiveSummary();
                    sendJson(res, statusCode, await macActionReceipt(revision, data));
                    return;
                }

                // POST /v1/mac/approvals/:id/respond
                if (method === 'POST' && parts.length === 5 && parts[2] === 'approvals' && parts[4] === 'respond') {
                    const approvalId = parts[3];
                    if (!VALID_ID_RE.test(approvalId)) {
                        sendJson(res, 400, { error: 'Invalid Mac approval ID', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const body = await readJsonBody(req);
                    const decision = String(body.decision || '').trim();
                    if (!VALID_DECISIONS.has(decision)) {
                        sendJson(res, 400, { error: 'decision must be accept, decline, or cancel', code: 'INVALID_REQUEST' });
                        return;
                    }
                    const data = await mcp.macRespondApproval(approvalId, { decision });
                    notifyLiveSummary();
                    sendJson(res, 200, await macActionReceipt(revision, data));
                    return;
                }

                // POST /v1/mac/stop (emergency kill-switch)
                if (method === 'POST' && parts.length === 3 && parts[2] === 'stop') {
                    const body = await readJsonBody(req);
                    const reason = typeof body.reason === 'string' && body.reason.trim()
                        ? body.reason.trim().slice(0, 120)
                        : 'mobile_emergency_stop';
                    macPreviewRevision++;
                    macRevoking++;
                    try {
                        const data = await mcp.macStop({ reason });
                        sendJson(res, 200, data);
                    } finally {
                        macRevoking--;
                        macPreviewRevision++;
                    }
                    return;
                }

                // POST /v1/mac/resume
                if (method === 'POST' && parts.length === 3 && parts[2] === 'resume') {
                    const data = await mcp.macResume();
                    sendJson(res, 200, data);
                    return;
                }

                // POST /v1/mac/screenshot-permission
                if (method === 'POST' && parts.length === 3 && parts[2] === 'screenshot-permission') {
                    const body = await readJsonBody(req);
                    const { alwaysAllowScreenshots, allow } = body;
                    const enabled = alwaysAllowScreenshots === undefined ? allow : alwaysAllowScreenshots;
                    if (typeof enabled !== 'boolean' || (allow !== undefined && enabled !== allow)) {
                        sendJson(res, 400, { error: 'Expected an unambiguous boolean', code: 'INVALID_REQUEST' });
                        return;
                    }
                    // The desktop admin endpoint is trusted. Never delegate its grant capability to a paired phone.
                    if (enabled) {
                        sendJson(res, 403, { error: '请在 Mac 上允许截图', code: 'SCREENSHOT_PERMISSION_REQUIRES_DESKTOP' });
                        return;
                    }
                    macPreviewRevision++;
                    macRevoking++;
                    try {
                        const data = await mcp.macSetScreenshotPermission({ alwaysAllowScreenshots: false });
                        sendJson(res, 200, data);
                    } finally {
                        macRevoking--;
                        macPreviewRevision++;
                    }
                    return;
                }

                // GET /v1/mac/events (NDJSON stream of Mac control events & approvals)
                if (method === 'GET' && parts.length === 3 && parts[2] === 'events') {
                    const initialStatus = await mcp.macStatus();
                    if (res.destroyed) return;

                    res.writeHead(200, {
                        'Content-Type': 'application/x-ndjson; charset=utf-8',
                        'Cache-Control': 'no-store',
                        'X-Relay-Protocol': String(PROTOCOL_VERSION),
                    });

                    let blocked = false;
                    let pendingFrame = null;
                    let ending = false;
                    let drainTimer = null;

                    const writeText = (chunk) => {
                        if (res.destroyed) return;
                        blocked = !res.write(chunk);
                        if (blocked) {
                            drainTimer = setTimeout(() => res.destroy(), 30000);
                            drainTimer.unref();
                        }
                    };
                    const flush = () => {
                        if (res.destroyed || blocked) return;
                        if (pendingFrame) {
                            const line = pendingFrame;
                            pendingFrame = null;
                            writeText(line);
                        }
                        if (ending && !blocked) res.end();
                    };

                    const heartbeat = setInterval(() => {
                        if (!res.destroyed && !blocked && !ending) writeText('\n');
                    }, 20000);
                    heartbeat.unref();

                    res.on('drain', () => {
                        if (drainTimer) clearTimeout(drainTimer);
                        drainTimer = null;
                        blocked = false;
                        flush();
                    });

                    writeText(JSON.stringify({ kind: 'status', status: initialStatus }, macMetadata) + '\n');

                    const abortUpstream = mcp.openMacEventStream({
                        onEvent(packet) {
                            if (!res.destroyed) {
                                pendingFrame = JSON.stringify(packet, macMetadata) + '\n';
                                flush();
                            }
                        },
                        onHeartbeat() {
                            if (!res.destroyed && !blocked && !ending) writeText('\n');
                        },
                        onError(err) {
                            if (!res.destroyed) {
                                pendingFrame = JSON.stringify({ error: err.message, code: err.code || 'STREAM_ERROR' }) + '\n';
                                ending = true;
                                flush();
                            }
                        },
                        onClose() {
                            ending = true;
                            flush();
                        },
                    });

                    res.on('close', () => {
                        clearInterval(heartbeat);
                        if (drainTimer) clearTimeout(drainTimer);
                        abortUpstream();
                    });
                    return;
                }
            }

            sendJson(res, 404, { error: 'Unknown mobile-relay endpoint', code: 'NOT_FOUND' });
        } catch (err) {
            const status = err instanceof McpUpstreamError ? err.status : 500;
            const code = err instanceof McpUpstreamError ? err.code : 'INTERNAL_ERROR';
            const acceptanceUnknown = err instanceof McpUpstreamError ? err.acceptanceUnknown : false;
            sendJson(res, status, {
                error: err.message || 'Relay request failed',
                code,
                acceptanceUnknown,
            });
        }
    }

    const dispatcher = (req, res) => {
        handleRequest(req, res).catch((err) => {
            sendJson(res, 500, { error: err.message || 'Internal relay error', code: 'INTERNAL_ERROR' });
        });
    };

    const server = http.createServer(dispatcher);

    async function stopLanListener() {
        if (mdnsHandle) {
            mdnsHandle.stop();
            mdnsHandle = null;
        }
        if (lanServer) {
            const target = lanServer;
            lanServer = null;
            await new Promise((resolve) => {
                target.close(() => resolve());
                if (typeof target.closeAllConnections === 'function') target.closeAllConnections();
            });
        }
        lanInfo = { enabled: false, host: '', port: 0, url: '', certSha256: '', mdnsActive: false };
    }

    async function bindLanListener(bindHost) {
        const certDir = path.dirname(config.configPath);
        const sanIps = listPrivateLanIps();
        if (!sanIps.includes(bindHost)) sanIps.unshift(bindHost);
        const cert = ensureLanCertificate({
            certDir,
            hostName: config.hostName,
            sanIps,
        });
        const nextServer = https.createServer({ cert: cert.certPem, key: cert.keyPem }, dispatcher);
        const boundLanPort = await new Promise((resolve, reject) => {
            nextServer.once('error', reject);
            nextServer.listen(config.lanTls.port, bindHost, () => {
                nextServer.off('error', reject);
                const addr = nextServer.address();
                resolve(addr && typeof addr === 'object' ? addr.port : config.lanTls.port);
            });
        });
        lanServer = nextServer;
        if (!options.disableMdns) {
            mdnsHandle = startMdnsAdvertisement({
                serviceName: config.hostName,
                port: boundLanPort,
                deviceId: config.deviceId,
                hostName: config.hostName,
                certSha256: cert.certSha256,
            });
        }
        lanInfo = {
            enabled: true,
            host: bindHost,
            port: boundLanPort,
            url: `https://${bindHost}:${boundLanPort}`,
            certSha256: cert.certSha256,
            mdnsActive: Boolean(mdnsHandle && mdnsHandle.active),
        };
        return lanInfo;
    }

    function startLanWatcherIfAuto() {
        if (options.disableLanWatch) return;
        const configured = String((config.lanTls && config.lanTls.bindHost) || 'auto').trim().toLowerCase();
        if (configured && configured !== 'auto') return;
        if (lanWatchTimer) return;
        lanWatchTimer = setInterval(async () => {
            if (lanRebinding) return;
            const currentIp = resolveLanBindHost('auto');
            if (!currentIp) {
                if (lanServer) {
                    lanRebinding = true;
                    try { await stopLanListener(); } finally { lanRebinding = false; }
                }
                return;
            }
            if (lanInfo.enabled && lanInfo.host === currentIp) return;
            lanRebinding = true;
            try {
                await stopLanListener();
                await bindLanListener(currentIp);
                console.log(`[mobile-relay] LAN TLS rebound to ${lanInfo.url} (pin=${lanInfo.certSha256.slice(0, 16)}…)`);
            } catch {
                // Retry on next tick if Wi-Fi interface is still settling.
            } finally {
                lanRebinding = false;
            }
        }, lanWatchIntervalMs);
        lanWatchTimer.unref();
    }

    return {
        server,
        get lanInfo() {
            return { ...lanInfo };
        },
        setTunnelClient(nextClient) {
            tunnelClient = nextClient || null;
        },
        getApnsTokens() {
            return Array.from(apnsTokens.values());
        },
        async listen() {
            const loopback = await new Promise((resolve, reject) => {
                server.once('error', reject);
                server.listen(config.listenPort, config.listenHost, () => {
                    server.off('error', reject);
                    const addr = server.address();
                    resolve({ host: config.listenHost, port: addr && typeof addr === 'object' ? addr.port : config.listenPort });
                });
            });

            if (config.lanTls && config.lanTls.enabled) {
                const bindHost = resolveLanBindHost(config.lanTls.bindHost);
                if (bindHost) {
                    await bindLanListener(bindHost);
                }
                startLanWatcherIfAuto();
            }

            if (!tunnelClient && config.cloudTunnelUrl && !options.disableCloudTunnel) {
                tunnelClient = new CloudTunnelClient({
                    tunnelUrl: config.cloudTunnelUrl,
                    deviceId: config.deviceId,
                    pairingToken: config.pairingToken,
                    localHost: loopback.host,
                    localPort: loopback.port,
                });
                tunnelClient.start();
            }

            return {
                ...loopback,
                lanTls: { ...lanInfo },
                cloudTunnelUrl: config.cloudTunnelUrl || '',
            };
        },
        async close() {
            activePairing = null;
            clearInteractivePair(true);
            if (tunnelClient && typeof tunnelClient.stop === 'function') {
                tunnelClient.stop();
                tunnelClient = null;
            }
            if (lanWatchTimer) {
                clearInterval(lanWatchTimer);
                lanWatchTimer = null;
            }
            if (liveSummaryTimer) {
                clearInterval(liveSummaryTimer);
                liveSummaryTimer = null;
            }
            liveSummarySubscribers.clear();
            await Promise.all([
                new Promise((resolve) => {
                    server.close(() => resolve());
                    if (typeof server.closeAllConnections === 'function') server.closeAllConnections();
                }),
                stopLanListener(),
            ]);
        },
    };
}

module.exports = {
    createRelayServer,
};
