'use strict';

const crypto = require('node:crypto');
const http2 = require('node:http2');

function base64UrlEncode(input) {
    const buf = Buffer.isBuffer(input) ? input : Buffer.from(String(input), 'utf8');
    return buf.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

/**
 * Generates an Apple APNs ES256 provider JWT (IEEE-P1363 raw r||s signature).
 */
function signApnsJwt({ keyPem, keyId, teamId, nowSeconds = Math.floor(Date.now() / 1000) }) {
    if (!keyPem || !keyId || !teamId) {
        throw new Error('APNs keyPem, keyId, and teamId are required');
    }
    const header = base64UrlEncode(JSON.stringify({ alg: 'ES256', kid: keyId }));
    const claims = base64UrlEncode(JSON.stringify({ iss: teamId, iat: nowSeconds }));
    const signingInput = `${header}.${claims}`;
    const signature = crypto.sign('sha256', Buffer.from(signingInput, 'utf8'), {
        key: keyPem,
        dsaEncoding: 'ieee-p1363',
    });
    return `${signingInput}.${base64UrlEncode(signature)}`;
}

/**
 * Builds a privacy-redacted Apple ActivityKit Live Activity push payload.
 * Never includes absolute paths, raw commands, transcripts, or pairing tokens.
 */
function buildLiveActivityPayload(summary, nowSeconds = Math.floor(Date.now() / 1000)) {
    const focus = summary && summary.focus && typeof summary.focus === 'object' ? summary.focus : null;
    const contentState = {
        roleID: String(focus && focus.roleId ? focus.roleId : 'gpt').slice(0, 24),
        roleName: String(focus && focus.roleName ? focus.roleName : '小龙女').slice(0, 24),
        backendLabel: String(focus && focus.backendLabel ? focus.backendLabel : (summary && summary.hostName ? summary.hostName : 'Mac')).slice(0, 24),
        workspaceName: String(focus && focus.workspaceName ? focus.workspaceName : '').slice(0, 32),
        phase: String(focus && focus.phase ? focus.phase : (summary && summary.daemonOnline ? 'idle' : 'offline')).slice(0, 24),
        statusHeadline: String(focus && focus.headline ? focus.headline : (summary && summary.daemonOnline ? '待命中' : '远程电脑未在线')).slice(0, 48),
        actionSlug: String(focus && focus.action ? focus.action : '').slice(0, 24),
        pendingApprovalCount: Math.max(0, Math.min(9, Number(focus ? focus.pendingCount : (summary && summary.pendingApprovalTotal) || 0))),
        ended: false,
    };
    return {
        aps: {
            timestamp: nowSeconds,
            event: 'update',
            'content-state': contentState,
            ...(contentState.pendingApprovalCount > 0 ? {
                alert: {
                    title: `${contentState.roleName} 等待你的审批`,
                    body: contentState.statusHeadline,
                },
            } : {}),
        },
    };
}

class ApnsLiveActivitySender {
    constructor(options = {}) {
        this.keyPem = options.keyPem || process.env.APNS_KEY_PEM || '';
        this.keyId = options.keyId || process.env.APNS_KEY_ID || '';
        this.teamId = options.teamId || process.env.APNS_TEAM_ID || '';
        this.bundleId = options.bundleId || process.env.APNS_BUNDLE_ID || 'com.keepwork.baifan.dev';
        this.sandbox = options.sandbox !== undefined
            ? Boolean(options.sandbox)
            : String(process.env.APNS_SANDBOX || '1') !== '0';
        this.transport = options.transport || null; // optional mock injector for unit tests
        this._cachedJwt = '';
        this._cachedJwtAt = 0;
    }

    isConfigured() {
        return Boolean(this.transport || (this.keyPem && this.keyId && this.teamId));
    }

    getJwt(nowSeconds = Math.floor(Date.now() / 1000)) {
        if (this._cachedJwt && (nowSeconds - this._cachedJwtAt) < 2700) {
            return this._cachedJwt;
        }
        this._cachedJwt = signApnsJwt({
            keyPem: this.keyPem,
            keyId: this.keyId,
            teamId: this.teamId,
            nowSeconds,
        });
        this._cachedJwtAt = nowSeconds;
        return this._cachedJwt;
    }

    async sendUpdate({ pushToken, bundleId, summary }) {
        const cleanToken = String(pushToken || '').trim().toLowerCase();
        if (!/^[a-f0-9]{32,256}$/.test(cleanToken)) {
            return { ok: false, status: 400, reason: 'INVALID_PUSH_TOKEN' };
        }
        if (!this.isConfigured()) {
            return { ok: false, status: 503, reason: 'APNS_NOT_CONFIGURED' };
        }
        const topic = `${(bundleId || this.bundleId).replace(/\.push-type\.liveactivity$/, '')}.push-type.liveactivity`;
        const payload = buildLiveActivityPayload(summary);
        const bodyStr = JSON.stringify(payload);
        const host = this.sandbox ? 'https://api.sandbox.push.apple.com' : 'https://api.push.apple.com';
        const headers = {
            ':method': 'POST',
            ':path': `/3/device/${cleanToken}`,
            authorization: `bearer ${this.keyPem ? this.getJwt() : 'mock-jwt'}`,
            'apns-push-type': 'liveactivity',
            'apns-topic': topic,
            'apns-priority': payload.aps['content-state'].pendingApprovalCount > 0 ? '10' : '5',
            'content-type': 'application/json',
        };

        if (this.transport) {
            return this.transport({ host, headers, payload, body: bodyStr });
        }

        return new Promise((resolve) => {
            const client = http2.connect(host);
            client.on('error', (err) => {
                resolve({ ok: false, status: 502, reason: err.message });
            });
            const req = client.request(headers);
            let status = 502;
            const chunks = [];
            req.on('response', (respHeaders) => {
                status = Number(respHeaders[':status'] || 502);
            });
            req.on('data', (c) => chunks.push(c));
            req.on('end', () => {
                client.close();
                const raw = Buffer.concat(chunks).toString('utf8');
                resolve({
                    ok: status >= 200 && status < 300,
                    status,
                    reason: raw || (status === 200 ? 'ok' : `HTTP ${status}`),
                });
            });
            req.on('error', (err) => {
                client.close();
                resolve({ ok: false, status: 502, reason: err.message });
            });
            req.end(bodyStr);
        });
    }
}

module.exports = {
    signApnsJwt,
    buildLiveActivityPayload,
    ApnsLiveActivitySender,
};
