'use strict';

const crypto = require('node:crypto');
const http = require('node:http');
const https = require('node:https');
const { deriveTunnelKeys, encryptEnvelope, decryptEnvelope } = require('./e2ee.cjs');

const WS_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';
const MAX_FRAME_BYTES = 1024 * 1024;

function encodeClientFrame(opcode, payloadBuf) {
    const data = Buffer.isBuffer(payloadBuf) ? payloadBuf : Buffer.from(String(payloadBuf || ''), 'utf8');
    const len = data.length;
    let headerLen = 6; // 2 + 4 mask
    if (len >= 126 && len < 65536) headerLen += 2;
    else if (len >= 65536) headerLen += 8;

    const out = Buffer.allocUnsafe(headerLen + len);
    out[0] = 0x80 | (opcode & 0x0f);
    let offset = 2;
    if (len < 126) {
        out[1] = 0x80 | len;
    } else if (len < 65536) {
        out[1] = 0x80 | 126;
        out.writeUInt16BE(len, 2);
        offset = 4;
    } else {
        out[1] = 0x80 | 127;
        out.writeBigUInt64BE(BigInt(len), 2);
        offset = 10;
    }
    const mask = crypto.randomBytes(4);
    mask.copy(out, offset);
    offset += 4;
    for (let i = 0; i < len; i += 1) {
        out[offset + i] = data[i] ^ mask[i & 3];
    }
    return out;
}

/**
 * Outbound E2EE reverse tunnel client run by Mac `mobile-relay`.
 * Connects outbound to `config.cloudTunnelUrl`, decrypts E2EE phone RPCs,
 * dispatches them strictly to local loopback `127.0.0.1`, and encrypts replies.
 */
class CloudTunnelClient {
    constructor({ tunnelUrl, deviceId, pairingToken, localHost = '127.0.0.1', localPort }) {
        this.tunnelUrl = String(tunnelUrl || '').trim().replace(/\/+$/, '');
        this.deviceId = String(deviceId || '').trim();
        this.pairingToken = String(pairingToken || '').trim();
        this.localHost = localHost;
        this.localPort = localPort;
        this.keys = deriveTunnelKeys(this.pairingToken, this.deviceId);
        this.connected = false;
        this._stopped = false;
        this._socket = null;
        this._buf = Buffer.alloc(0);
        this._reconnectTimer = null;
        this._backoffMs = 2000;
        this._readyResolvers = [];
    }

    start() {
        this._stopped = false;
        this._connect();
    }

    waitUntilConnected(timeoutMs = 5000) {
        if (this.connected) return Promise.resolve(true);
        return new Promise((resolve) => {
            const timer = setTimeout(() => resolve(false), timeoutMs);
            timer.unref();
            this._readyResolvers.push((ok) => {
                clearTimeout(timer);
                resolve(ok);
            });
        });
    }

    stop() {
        this._stopped = true;
        this.connected = false;
        if (this._reconnectTimer) {
            clearTimeout(this._reconnectTimer);
            this._reconnectTimer = null;
        }
        if (this._socket) {
            try {
                this._socket.write(encodeClientFrame(0x8, Buffer.alloc(0)));
                this._socket.destroy();
            } catch {
                try { this._socket.destroy(); } catch { /* ignore */ }
            }
            this._socket = null;
        }
    }

    _notifyReady(ok) {
        const list = this._readyResolvers.splice(0, this._readyResolvers.length);
        for (const fn of list) fn(ok);
    }

    _scheduleReconnect() {
        if (this._stopped || this._reconnectTimer) return;
        const wait = this._backoffMs;
        this._backoffMs = Math.min(30_000, this._backoffMs * 2);
        this._reconnectTimer = setTimeout(() => {
            this._reconnectTimer = null;
            if (!this._stopped) this._connect();
        }, wait);
        this._reconnectTimer.unref();
    }

    _connect() {
        if (this._stopped || !this.tunnelUrl) return;
        let parsed;
        try {
            parsed = new URL(this.tunnelUrl);
        } catch {
            return;
        }
        const isTls = parsed.protocol === 'https:' || parsed.protocol === 'wss:';
        const transport = isTls ? https : http;
        const wsKey = crypto.randomBytes(16).toString('base64');
        const expectedAccept = crypto.createHash('sha1').update(wsKey + WS_GUID).digest('base64');
        const reqPath = `${parsed.pathname.replace(/\/+$/, '')}/v1/tunnel/mac?deviceId=${encodeURIComponent(this.deviceId)}`;

        const req = transport.request({
            hostname: parsed.hostname,
            port: parsed.port || (isTls ? 443 : 80),
            path: reqPath,
            method: 'GET',
            headers: {
                Upgrade: 'websocket',
                Connection: 'Upgrade',
                'Sec-WebSocket-Key': wsKey,
                'Sec-WebSocket-Version': '13',
                Authorization: `Bearer ${this.keys.authKeyHex}`,
            },
        });

        req.on('upgrade', (res, socket, head) => {
            if (res.headers['sec-websocket-accept'] !== expectedAccept) {
                socket.destroy();
                this._scheduleReconnect();
                return;
            }
            this._socket = socket;
            this._buf = head && head.length ? Buffer.from(head) : Buffer.alloc(0);
            this.connected = true;
            this._backoffMs = 2000;
            this._notifyReady(true);

            socket.on('data', (chunk) => this._onData(chunk));
            socket.on('close', () => {
                if (this._socket === socket) {
                    this._socket = null;
                    this.connected = false;
                }
                this._scheduleReconnect();
            });
            socket.on('error', () => {
                try { socket.destroy(); } catch { /* ignore */ }
            });
            if (this._buf.length > 0) this._drainFrames();
        });

        req.on('response', (res) => {
            res.resume();
            this._scheduleReconnect();
        });

        req.on('error', () => {
            this._scheduleReconnect();
        });
        req.end();
    }

    _onData(chunk) {
        this._buf = Buffer.concat([this._buf, chunk]);
        this._drainFrames();
    }

    _drainFrames() {
        while (this._buf.length >= 2) {
            const opcode = this._buf[0] & 0x0f;
            const masked = (this._buf[1] & 0x80) !== 0;
            let len = this._buf[1] & 0x7f;
            let offset = 2;
            if (len === 126) {
                if (this._buf.length < 4) return;
                len = this._buf.readUInt16BE(2);
                offset = 4;
            } else if (len === 127) {
                if (this._buf.length < 10) return;
                len = Number(this._buf.readBigUInt64BE(2));
                offset = 10;
            }
            if (len > MAX_FRAME_BYTES) {
                if (this._socket) this._socket.destroy();
                return;
            }
            const maskLen = masked ? 4 : 0;
            if (this._buf.length < offset + maskLen + len) return;

            let payload;
            if (masked) {
                const maskKey = this._buf.subarray(offset, offset + 4);
                const raw = this._buf.subarray(offset + 4, offset + 4 + len);
                payload = Buffer.allocUnsafe(len);
                for (let i = 0; i < len; i += 1) payload[i] = raw[i] ^ maskKey[i & 3];
            } else {
                payload = Buffer.from(this._buf.subarray(offset, offset + len));
            }
            this._buf = this._buf.subarray(offset + maskLen + len);

            if (opcode === 0x1) {
                void this._handleTextMessage(payload.toString('utf8'));
            } else if (opcode === 0x9 && this._socket && !this._socket.destroyed) {
                this._socket.write(encodeClientFrame(0xA, payload));
            } else if (opcode === 0x8) {
                if (this._socket) this._socket.destroy();
                return;
            }
        }
    }

    async _handleTextMessage(text) {
        let packet;
        try {
            packet = JSON.parse(text);
        } catch {
            return;
        }
        if (!packet || packet.type !== 'rpc' || typeof packet.id !== 'string') return;
        let replyObj;
        try {
            const inner = decryptEnvelope(packet.envelope, this.keys.e2eeKey);
            replyObj = await this._dispatchLocalLoopback(inner);
        } catch (err) {
            replyObj = {
                status: 400,
                headers: { 'content-type': 'application/json; charset=utf-8' },
                bodyBase64: Buffer.from(JSON.stringify({
                    error: err.message || 'Tunnel decrypt/dispatch failed',
                    code: 'TUNNEL_LOCAL_ERROR',
                }), 'utf8').toString('base64'),
            };
        }
        if (this._socket && !this._socket.destroyed) {
            const encryptedReply = encryptEnvelope(replyObj, this.keys.e2eeKey);
            this._socket.write(encodeClientFrame(0x1, Buffer.from(JSON.stringify({
                type: 'rpc_reply',
                id: packet.id,
                envelope: encryptedReply,
            }), 'utf8')));
        }
    }

    _dispatchLocalLoopback(inner) {
        return new Promise((resolve, reject) => {
            const reqPath = String(inner && inner.path || '');
            if (!reqPath.startsWith('/v1/')) {
                reject(new Error('Refusing non-/v1/ tunnel path'));
                return;
            }
            const method = String(inner.method || 'GET').toUpperCase();
            if (!['GET', 'POST'].includes(method)) {
                reject(new Error(`Unsupported tunnel HTTP method: ${method}`));
                return;
            }
            const bodyBuf = typeof inner.bodyBase64 === 'string' && inner.bodyBase64
                ? Buffer.from(inner.bodyBase64, 'base64')
                : null;
            const headers = {
                Authorization: `Bearer ${this.pairingToken}`,
                'Cache-Control': 'no-store',
                ...(bodyBuf ? {
                    'Content-Type': 'application/json; charset=utf-8',
                    'Content-Length': String(bodyBuf.length),
                } : {}),
            };
            const req = http.request({
                hostname: this.localHost,
                port: this.localPort,
                path: reqPath,
                method,
                headers,
                timeout: 28_000,
            }, (res) => {
                const chunks = [];
                let total = 0;
                res.on('data', (c) => {
                    total += c.length;
                    if (total > 768 * 1024) {
                        req.destroy(new Error('Local relay response exceeded tunnel limit'));
                        return;
                    }
                    chunks.push(c);
                });
                res.on('end', () => {
                    resolve({
                        status: res.statusCode || 502,
                        headers: { 'content-type': String(res.headers['content-type'] || 'application/json') },
                        bodyBase64: Buffer.concat(chunks).toString('base64'),
                    });
                });
            });
            req.on('error', reject);
            req.on('timeout', () => req.destroy(new Error('Local loopback dispatch timed out')));
            if (bodyBuf) req.write(bodyBuf);
            req.end();
        });
    }

    _postTunnelJson(reqPath, payload) {
        return new Promise((resolve, reject) => {
            if (!this.tunnelUrl) {
                resolve({ status: 0, ok: false });
                return;
            }
            const parsed = new URL(this.tunnelUrl);
            const isTls = parsed.protocol === 'https:' || parsed.protocol === 'wss:';
            const transport = isTls ? https : http;
            const bodyBuf = Buffer.from(JSON.stringify(payload), 'utf8');
            const req = transport.request({
                hostname: parsed.hostname,
                port: parsed.port || (isTls ? 443 : 80),
                path: `${parsed.pathname.replace(/\/+$/, '')}${reqPath}`,
                method: 'POST',
                headers: {
                    Authorization: `Bearer ${this.keys.authKeyHex}`,
                    'Content-Type': 'application/json; charset=utf-8',
                    'Content-Length': String(bodyBuf.length),
                },
                timeout: 10_000,
            }, (res) => {
                const chunks = [];
                res.on('data', (c) => chunks.push(c));
                res.on('end', () => {
                    resolve({ status: res.statusCode || 502, ok: (res.statusCode || 502) < 300 });
                });
            });
            req.on('error', reject);
            req.write(bodyBuf);
            req.end();
        });
    }

    registerApnsToken({ deviceId, activityId, pushToken, bundleId }) {
        return this._postTunnelJson('/v1/push/apns/register', {
            deviceId: deviceId || this.deviceId,
            activityId,
            pushToken,
            bundleId,
        });
    }

    pushLiveActivitySummary(summary, tokens) {
        return this._postTunnelJson('/v1/push/apns/live-activity', {
            deviceId: this.deviceId,
            summary,
            tokens,
        });
    }
}

module.exports = {
    CloudTunnelClient,
};
