'use strict';

const crypto = require('node:crypto');
const http = require('node:http');
const { computeAcceptKey, WsSocket, MAX_FRAME_BYTES } = require('./wsFrame.cjs');
const { ApnsLiveActivitySender } = require('./apns.cjs');

const DEVICE_ID_RE = /^[a-zA-Z0-9_-]{4,64}$/;
const MAX_BODY_BYTES = 1024 * 1024; // 1 MiB ceiling

function sha256Buf(str) {
    return crypto.createHash('sha256').update(String(str || ''), 'utf8').digest();
}

function timingSafeHashEqual(hashA, hashB) {
    if (!Buffer.isBuffer(hashA) || !Buffer.isBuffer(hashB) || hashA.length !== hashB.length) return false;
    return crypto.timingSafeEqual(hashA, hashB);
}

function extractBearer(authHeader) {
    if (typeof authHeader !== 'string' || !authHeader.startsWith('Bearer ')) return '';
    return authHeader.slice('Bearer '.length).trim();
}

function isValidEnvelope(obj) {
    return Boolean(
        obj
        && typeof obj === 'object'
        && obj.v === 1
        && typeof obj.nonce === 'string' && obj.nonce.length >= 12 && obj.nonce.length <= 64
        && typeof obj.ciphertext === 'string' && obj.ciphertext.length > 0
        && typeof obj.tag === 'string' && obj.tag.length >= 16 && obj.tag.length <= 64
    );
}

function sendJson(res, status, data) {
    if (res.headersSent) return;
    res.writeHead(status, {
        'Content-Type': 'application/json; charset=utf-8',
        'Cache-Control': 'no-store',
    });
    res.end(JSON.stringify(data));
}

function readJsonBody(req) {
    return new Promise((resolve, reject) => {
        const chunks = [];
        let total = 0;
        req.on('data', (c) => {
            total += c.length;
            if (total > MAX_BODY_BYTES) {
                const err = new Error('Payload exceeds 1 MiB limit');
                err.status = 413;
                err.code = 'BODY_TOO_LARGE';
                reject(err);
                req.destroy();
                return;
            }
            chunks.push(c);
        });
        req.on('end', () => {
            try {
                const raw = Buffer.concat(chunks).toString('utf8').trim();
                resolve(raw ? JSON.parse(raw) : {});
            } catch {
                const err = new Error('Malformed JSON body');
                err.status = 400;
                err.code = 'INVALID_JSON';
                reject(err);
            }
        });
        req.on('error', reject);
    });
}

/**
 * Zero-knowledge blind-forwarding E2EE reverse tunnel server + APNs Live Activity push proxy.
 * Never possesses any Mac `pairingToken` or `e2eeKey` — validates only derived `authKeyHex`.
 */
function createCloudTunnelServer(options = {}) {
    const rpcTimeoutMs = Math.max(2000, Number(options.rpcTimeoutMs || 30_000));
    const maxRpcPerMinute = Math.max(10, Number(options.maxRpcPerMinute || 240));
    const apns = options.apnsSender || new ApnsLiveActivitySender(options.apnsOptions || {});

    // deviceId -> { ws, authHash, connectedAt, pending: Map<rpcId, {resolve, reject, timer}>, rate: {windowStart, count} }
    const macs = new Map();
    // deviceId -> { authHash, tokens: Map<activityId, {pushToken, bundleId, updatedAt}> }
    const apnsRegistry = new Map();

    function checkRateLimit(entry) {
        const now = Date.now();
        if (now - entry.rate.windowStart >= 60_000) {
            entry.rate.windowStart = now;
            entry.rate.count = 0;
        }
        entry.rate.count += 1;
        return entry.rate.count <= maxRpcPerMinute;
    }

    const server = http.createServer(async (req, res) => {
        const url = new URL(req.url || '/', 'http://127.0.0.1');
        const method = req.method || 'GET';
        const parts = url.pathname.split('/').filter(Boolean);

        if (method === 'GET' && url.pathname === '/healthz') {
            sendJson(res, 200, {
                ok: true,
                service: 'baifan-cloud-tunnel',
                connectedMacs: macs.size,
                apnsConfigured: apns.isConfigured(),
            });
            return;
        }

        // POST /v1/tunnel/rpc/:deviceId — blind E2EE RPC forwarder
        if (method === 'POST' && parts.length === 4 && parts[0] === 'v1' && parts[1] === 'tunnel' && parts[2] === 'rpc') {
            const deviceId = decodeURIComponent(parts[3]);
            if (!DEVICE_ID_RE.test(deviceId)) {
                sendJson(res, 400, { error: 'Invalid deviceId', code: 'INVALID_DEVICE_ID' });
                return;
            }
            const entry = macs.get(deviceId);
            if (!entry || entry.ws.closed) {
                sendJson(res, 503, { error: 'Target Mac tunnel is offline', code: 'MAC_OFFLINE' });
                return;
            }
            const bearer = extractBearer(req.headers.authorization);
            if (!bearer || !timingSafeHashEqual(sha256Buf(bearer), entry.authHash)) {
                sendJson(res, 401, { error: 'Invalid tunnel authorization key', code: 'UNAUTHORIZED' });
                return;
            }
            if (!checkRateLimit(entry)) {
                sendJson(res, 429, { error: 'Rate limit exceeded', code: 'RATE_LIMITED' });
                return;
            }
            let envelope;
            try {
                envelope = await readJsonBody(req);
            } catch (err) {
                sendJson(res, err.status || 400, { error: err.message, code: err.code || 'INVALID_REQUEST' });
                return;
            }
            if (!isValidEnvelope(envelope)) {
                sendJson(res, 400, { error: 'Valid E2EE envelope {v:1,nonce,ciphertext,tag} required', code: 'INVALID_ENVELOPE' });
                return;
            }

            const rpcId = `rpc_${crypto.randomBytes(8).toString('hex')}`;
            try {
                const replyEnvelope = await new Promise((resolve, reject) => {
                    const timer = setTimeout(() => {
                        entry.pending.delete(rpcId);
                        const err = new Error('Mac tunnel RPC timed out');
                        err.status = 504;
                        err.code = 'TUNNEL_TIMEOUT';
                        reject(err);
                    }, rpcTimeoutMs);
                    timer.unref();
                    entry.pending.set(rpcId, { resolve, reject, timer });
                    const sent = entry.ws.sendText(JSON.stringify({ type: 'rpc', id: rpcId, envelope }));
                    if (!sent) {
                        clearTimeout(timer);
                        entry.pending.delete(rpcId);
                        const err = new Error('Mac tunnel socket closed');
                        err.status = 503;
                        err.code = 'MAC_OFFLINE';
                        reject(err);
                    }
                });
                sendJson(res, 200, replyEnvelope);
            } catch (err) {
                sendJson(res, err.status || 502, { error: err.message, code: err.code || 'TUNNEL_ERROR' });
            }
            return;
        }

        // POST /v1/push/apns/register — stores ActivityKit push token bound to deviceId + authHash
        if (method === 'POST' && url.pathname === '/v1/push/apns/register') {
            const bearer = extractBearer(req.headers.authorization);
            if (bearer.length < 32) {
                sendJson(res, 401, { error: 'Bearer tunnel authKey required', code: 'UNAUTHORIZED' });
                return;
            }
            try {
                const body = await readJsonBody(req);
                const deviceId = String(body.deviceId || '').trim();
                const activityId = String(body.activityId || 'default').trim().slice(0, 80);
                const pushToken = String(body.pushToken || '').trim().toLowerCase();
                const bundleId = String(body.bundleId || '').trim().slice(0, 128);
                if (!DEVICE_ID_RE.test(deviceId) || !/^[a-f0-9]{32,256}$/.test(pushToken)) {
                    sendJson(res, 400, { error: 'Valid deviceId and hex pushToken required', code: 'INVALID_REQUEST' });
                    return;
                }
                const authHash = sha256Buf(bearer);
                const connected = macs.get(deviceId);
                if (connected && !timingSafeHashEqual(authHash, connected.authHash)) {
                    sendJson(res, 401, { error: 'Tunnel authKey mismatch', code: 'UNAUTHORIZED' });
                    return;
                }
                let reg = apnsRegistry.get(deviceId);
                if (!reg) {
                    reg = { authHash, tokens: new Map() };
                    apnsRegistry.set(deviceId, reg);
                } else if (!timingSafeHashEqual(authHash, reg.authHash)) {
                    sendJson(res, 401, { error: 'Tunnel authKey mismatch', code: 'UNAUTHORIZED' });
                    return;
                }
                reg.tokens.set(activityId, { pushToken, bundleId, updatedAt: Date.now() });
                sendJson(res, 200, { ok: true, registered: true, activityId });
            } catch (err) {
                sendJson(res, err.status || 400, { error: err.message, code: err.code || 'INVALID_REQUEST' });
            }
            return;
        }

        // POST /v1/push/apns/live-activity — dispatches redacted LiveSummary to Apple APNs
        if (method === 'POST' && url.pathname === '/v1/push/apns/live-activity') {
            const bearer = extractBearer(req.headers.authorization);
            if (bearer.length < 32) {
                sendJson(res, 401, { error: 'Bearer tunnel authKey required', code: 'UNAUTHORIZED' });
                return;
            }
            try {
                const body = await readJsonBody(req);
                const deviceId = String(body.deviceId || '').trim();
                if (!DEVICE_ID_RE.test(deviceId)) {
                    sendJson(res, 400, { error: 'Valid deviceId required', code: 'INVALID_REQUEST' });
                    return;
                }
                const authHash = sha256Buf(bearer);
                const reg = apnsRegistry.get(deviceId);
                const targets = [];
                if (Array.isArray(body.tokens) && body.tokens.length > 0) {
                    const connected = macs.get(deviceId);
                    if (connected && !timingSafeHashEqual(authHash, connected.authHash)) {
                        sendJson(res, 401, { error: 'Tunnel authKey mismatch', code: 'UNAUTHORIZED' });
                        return;
                    }
                    for (const t of body.tokens.slice(0, 8)) {
                        if (t && t.pushToken) targets.push({ pushToken: t.pushToken, bundleId: t.bundleId || '' });
                    }
                } else if (reg) {
                    if (!timingSafeHashEqual(authHash, reg.authHash)) {
                        sendJson(res, 401, { error: 'Tunnel authKey mismatch', code: 'UNAUTHORIZED' });
                        return;
                    }
                    for (const t of reg.tokens.values()) targets.push(t);
                }

                const results = [];
                for (const target of targets) {
                    const out = await apns.sendUpdate({
                        pushToken: target.pushToken,
                        bundleId: target.bundleId,
                        summary: body.summary || {},
                    });
                    results.push(out);
                }
                sendJson(res, 200, { ok: true, sent: results.length, results });
            } catch (err) {
                sendJson(res, err.status || 400, { error: err.message, code: err.code || 'INVALID_REQUEST' });
            }
            return;
        }

        sendJson(res, 404, { error: 'Not found', code: 'NOT_FOUND' });
    });

    // Outbound Mac reverse WebSocket upgrade: GET /v1/tunnel/mac?deviceId=<id>
    server.on('upgrade', (req, socket) => {
        const url = new URL(req.url || '/', 'http://127.0.0.1');
        if (url.pathname !== '/v1/tunnel/mac') {
            socket.write('HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n');
            socket.destroy();
            return;
        }
        const deviceId = String(url.searchParams.get('deviceId') || '').trim();
        const bearer = extractBearer(req.headers.authorization);
        const wsKey = req.headers['sec-websocket-key'];
        if (!DEVICE_ID_RE.test(deviceId) || bearer.length < 32 || !wsKey) {
            socket.write('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n');
            socket.destroy();
            return;
        }

        const accept = computeAcceptKey(wsKey);
        socket.write([
            'HTTP/1.1 101 Switching Protocols',
            'Upgrade: websocket',
            'Connection: Upgrade',
            `Sec-WebSocket-Accept: ${accept}`,
            '',
            '',
        ].join('\r\n'));

        const ws = new WsSocket(socket, { isClient: false, maxPayloadBytes: MAX_FRAME_BYTES });
        const prev = macs.get(deviceId);
        if (prev) {
            for (const p of prev.pending.values()) {
                clearTimeout(p.timer);
                p.reject(Object.assign(new Error('Mac tunnel replaced'), { status: 503, code: 'MAC_RECONNECTED' }));
            }
            prev.ws.close(1000);
        }

        const entry = {
            ws,
            authHash: sha256Buf(bearer),
            connectedAt: Date.now(),
            pending: new Map(),
            rate: { windowStart: Date.now(), count: 0 },
        };
        macs.set(deviceId, entry);

        ws.sendText(JSON.stringify({ type: 'ready', deviceId }));

        ws.on('message', (text) => {
            try {
                const msg = JSON.parse(text);
                if (msg && msg.type === 'rpc_reply' && typeof msg.id === 'string') {
                    const waiter = entry.pending.get(msg.id);
                    if (waiter) {
                        clearTimeout(waiter.timer);
                        entry.pending.delete(msg.id);
                        if (isValidEnvelope(msg.envelope)) {
                            waiter.resolve(msg.envelope);
                        } else {
                            waiter.reject(Object.assign(new Error('Invalid reply envelope from Mac'), { status: 502, code: 'BAD_MAC_REPLY' }));
                        }
                    }
                }
            } catch {
                // Ignore malformed control frame.
            }
        });

        ws.on('close', () => {
            if (macs.get(deviceId) === entry) {
                macs.delete(deviceId);
            }
            for (const p of entry.pending.values()) {
                clearTimeout(p.timer);
                p.reject(Object.assign(new Error('Mac tunnel disconnected'), { status: 503, code: 'MAC_OFFLINE' }));
            }
            entry.pending.clear();
        });
    });

    const pingTimer = setInterval(() => {
        for (const entry of macs.values()) {
            entry.ws.ping();
        }
    }, 25_000);
    pingTimer.unref();

    return {
        server,
        listen(port = Number(process.env.PORT || 8787), host = process.env.HOST || '127.0.0.1') {
            return new Promise((resolve, reject) => {
                server.once('error', reject);
                server.listen(port, host, () => {
                    server.off('error', reject);
                    const addr = server.address();
                    resolve({ host, port: addr && typeof addr === 'object' ? addr.port : port });
                });
            });
        },
        close() {
            clearInterval(pingTimer);
            for (const entry of macs.values()) entry.ws.close(1001);
            macs.clear();
            return new Promise((resolve) => {
                server.close(() => resolve());
                if (typeof server.closeAllConnections === 'function') server.closeAllConnections();
            });
        },
    };
}

module.exports = {
    createCloudTunnelServer,
};
