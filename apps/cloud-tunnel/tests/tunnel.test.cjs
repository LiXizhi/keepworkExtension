'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const http = require('node:http');

const { createCloudTunnelServer } = require('../src/server.cjs');
const { computeAcceptKey, WsSocket } = require('../src/wsFrame.cjs');
const { signApnsJwt, buildLiveActivityPayload, ApnsLiveActivitySender } = require('../src/apns.cjs');

function postJson(port, reqPath, { bearer = '', body = {} } = {}) {
    return new Promise((resolve, reject) => {
        const raw = Buffer.from(JSON.stringify(body), 'utf8');
        const headers = {
            'Content-Type': 'application/json',
            'Content-Length': String(raw.length),
        };
        if (bearer) headers.Authorization = `Bearer ${bearer}`;
        const req = http.request({
            hostname: '127.0.0.1',
            port,
            path: reqPath,
            method: 'POST',
            headers,
        }, (res) => {
            const chunks = [];
            res.on('data', (c) => chunks.push(c));
            res.on('end', () => {
                const txt = Buffer.concat(chunks).toString('utf8');
                let json = null;
                try { json = txt ? JSON.parse(txt) : null; } catch { json = null; }
                resolve({ status: res.statusCode, json, raw: txt });
            });
        });
        req.on('error', reject);
        req.write(raw);
        req.end();
    });
}

function connectMacWs(port, deviceId, authKeyHex) {
    return new Promise((resolve, reject) => {
        const wsKey = crypto.randomBytes(16).toString('base64');
        const req = http.request({
            hostname: '127.0.0.1',
            port,
            path: `/v1/tunnel/mac?deviceId=${encodeURIComponent(deviceId)}`,
            method: 'GET',
            headers: {
                Upgrade: 'websocket',
                Connection: 'Upgrade',
                'Sec-WebSocket-Key': wsKey,
                'Sec-WebSocket-Version': '13',
                Authorization: `Bearer ${authKeyHex}`,
            },
        });
        req.on('upgrade', (res, socket) => {
            assert.equal(res.headers['sec-websocket-accept'], computeAcceptKey(wsKey));
            resolve(new WsSocket(socket, { isClient: true }));
        });
        req.on('response', (res) => reject(new Error(`WS rejected HTTP ${res.statusCode}`)));
        req.on('error', reject);
        req.end();
    });
}

test('cloud-tunnel blindly forwards E2EE envelopes, rejects bad auth, and returns 503 when Mac is offline', async (t) => {
    const tunnel = createCloudTunnelServer({ rpcTimeoutMs: 5000 });
    const addr = await tunnel.listen(0, '127.0.0.1');
    t.after(() => tunnel.close());

    const deviceId = 'dev-mac-test01';
    const authKey = crypto.randomBytes(32).toString('hex');
    const wrongAuthKey = crypto.randomBytes(32).toString('hex');
    const e2eeKey = crypto.randomBytes(32);

    // 1. Offline Mac returns 503 MAC_OFFLINE
    const offline = await postJson(addr.port, `/v1/tunnel/rpc/${deviceId}`, {
        bearer: authKey,
        body: { v: 1, nonce: 'AAAAAAAAAAAAAAAA', ciphertext: 'AAAA', tag: 'AAAAAAAAAAAAAAAAAAAAAA==' },
    });
    assert.equal(offline.status, 503);
    assert.equal(offline.json.code, 'MAC_OFFLINE');

    // 2. Mac connects outbound and echoes decrypted-then-re-encrypted response
    const macWs = await connectMacWs(addr.port, deviceId, authKey);
    t.after(() => macWs.close());

    const seenByMac = [];
    macWs.on('message', (txt) => {
        const msg = JSON.parse(txt);
        if (msg.type === 'rpc') {
            seenByMac.push(msg.envelope);
            const nonce = Buffer.from(msg.envelope.nonce, 'base64');
            const ct = Buffer.from(msg.envelope.ciphertext, 'base64');
            const tag = Buffer.from(msg.envelope.tag, 'base64');
            const dec = crypto.createDecipheriv('aes-256-gcm', e2eeKey, nonce);
            dec.setAuthTag(tag);
            const inner = JSON.parse(Buffer.concat([dec.update(ct), dec.final()]).toString('utf8'));
            assert.equal(inner.path, '/v1/mac/status');

            const replyPlain = Buffer.from(JSON.stringify({ status: 200, bodyBase64: Buffer.from('{"ok":true}').toString('base64') }));
            const rNonce = crypto.randomBytes(12);
            const enc = crypto.createCipheriv('aes-256-gcm', e2eeKey, rNonce);
            const rCt = Buffer.concat([enc.update(replyPlain), enc.final()]);
            macWs.sendText(JSON.stringify({
                type: 'rpc_reply',
                id: msg.id,
                envelope: {
                    v: 1,
                    nonce: rNonce.toString('base64'),
                    ciphertext: rCt.toString('base64'),
                    tag: enc.getAuthTag().toString('base64'),
                },
            }));
        }
    });

    // Wait briefly for server to register socket
    await new Promise((r) => setTimeout(r, 40));

    // 3. Wrong auth key rejected with 401
    const unauth = await postJson(addr.port, `/v1/tunnel/rpc/${deviceId}`, {
        bearer: wrongAuthKey,
        body: { v: 1, nonce: 'AAAAAAAAAAAAAAAA', ciphertext: 'AAAA', tag: 'AAAAAAAAAAAAAAAAAAAAAA==' },
    });
    assert.equal(unauth.status, 401);

    // 4. Valid phone E2EE RPC round-trip
    const reqNonce = crypto.randomBytes(12);
    const reqEnc = crypto.createCipheriv('aes-256-gcm', e2eeKey, reqNonce);
    const reqPlain = Buffer.from(JSON.stringify({ method: 'GET', path: '/v1/mac/status' }));
    const reqCt = Buffer.concat([reqEnc.update(reqPlain), reqEnc.final()]);
    const ok = await postJson(addr.port, `/v1/tunnel/rpc/${deviceId}`, {
        bearer: authKey,
        body: {
            v: 1,
            nonce: reqNonce.toString('base64'),
            ciphertext: reqCt.toString('base64'),
            tag: reqEnc.getAuthTag().toString('base64'),
        },
    });
    assert.equal(ok.status, 200);
    assert.equal(seenByMac.length, 1);

    // Decrypt reply on phone side
    const d = crypto.createDecipheriv('aes-256-gcm', e2eeKey, Buffer.from(ok.json.nonce, 'base64'));
    d.setAuthTag(Buffer.from(ok.json.tag, 'base64'));
    const decReply = JSON.parse(Buffer.concat([d.update(Buffer.from(ok.json.ciphertext, 'base64')), d.final()]).toString('utf8'));
    assert.equal(decReply.status, 200);
    assert.equal(Buffer.from(decReply.bodyBase64, 'base64').toString('utf8'), '{"ok":true}');
});

test('APNs ES256 JWT signing and privacy-redacted Live Activity push forwarder work cleanly', async (t) => {
    const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
    const keyPem = privateKey.export({ type: 'pkcs8', format: 'pem' });
    const jwt = signApnsJwt({ keyPem, keyId: 'KEY1234567', teamId: 'TEAM123456', nowSeconds: 1700000000 });
    const [hdr, claims, sig] = jwt.split('.');
    assert.ok(hdr && claims && sig);
    const verified = crypto.verify(
        'sha256',
        Buffer.from(`${hdr}.${claims}`, 'utf8'),
        { key: publicKey, dsaEncoding: 'ieee-p1363' },
        Buffer.from(sig, 'base64url')
    );
    assert.equal(verified, true);

    const payload = buildLiveActivityPayload({
        hostName: 'Mark-Mac',
        daemonOnline: true,
        focus: {
            roleId: 'gpt',
            roleName: '小龙女',
            backendLabel: 'Codex',
            workspaceName: 'keepwork',
            phase: 'waitingApproval',
            headline: '允许点击 Mac 屏幕？',
            pendingCount: 2,
        },
    });
    assert.equal(payload.aps['content-state'].pendingApprovalCount, 2);
    assert.equal(payload.aps.alert.title, '小龙女 等待你的审批');

    const sentPushes = [];
    const sender = new ApnsLiveActivitySender({
        keyPem,
        keyId: 'KEY1234567',
        teamId: 'TEAM123456',
        transport: async (req) => {
            sentPushes.push(req);
            return { ok: true, status: 200, reason: 'ok' };
        },
    });
    const tunnel = createCloudTunnelServer({ apnsSender: sender });
    const addr = await tunnel.listen(0, '127.0.0.1');
    t.after(() => tunnel.close());

    const authKey = crypto.randomBytes(32).toString('hex');
    const reg = await postJson(addr.port, '/v1/push/apns/register', {
        bearer: authKey,
        body: { deviceId: 'dev-apns-01', activityId: 'act-9', pushToken: 'b'.repeat(64), bundleId: 'com.keepwork.baifan.dev' },
    });
    assert.equal(reg.status, 200);

    const push = await postJson(addr.port, '/v1/push/apns/live-activity', {
        bearer: authKey,
        body: {
            deviceId: 'dev-apns-01',
            summary: {
                hostName: 'Mark-Mac',
                daemonOnline: true,
                focus: { roleId: 'gpt', roleName: '小龙女', phase: 'waitingApproval', headline: '等待审批', pendingCount: 1 },
            },
        },
    });
    assert.equal(push.status, 200);
    assert.equal(push.json.sent, 1);
    assert.equal(sentPushes.length, 1);
    assert.equal(sentPushes[0].headers['apns-push-type'], 'liveactivity');
    assert.equal(sentPushes[0].headers['apns-topic'], 'com.keepwork.baifan.dev.push-type.liveactivity');
});
