'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const { hkdfSha256_32, deriveTunnelKeys, encryptEnvelope, decryptEnvelope } = require('../src/e2ee.cjs');
const { initConfig, loadConfig } = require('../src/config.cjs');
const { createRelayServer } = require('../src/server.cjs');
const { CloudTunnelClient } = require('../src/tunnelClient.cjs');

test('e2ee.cjs HKDF-SHA256 matches RFC 5869 Appendix A.1 bit-for-bit with Rust e2ee.rs', () => {
    const ikm = Buffer.alloc(22, 0x0b);
    const salt = Buffer.from([0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c]);
    const info = Buffer.from([0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9]);
    const okm = hkdfSha256_32(ikm, salt, info).toString('hex');
    assert.equal(okm, '3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf');

    const keys = deriveTunnelKeys('0123456789abcdef0123456789abcdef', 'mac-dev-01');
    assert.notEqual(keys.authKeyHex, keys.e2eeKeyHex);
    assert.equal(keys.authKeyHex.length, 64);
    assert.equal(keys.e2eeKeyHex.length, 64);

    // AES-256-GCM seal/open + tamper rejection
    const env = encryptEnvelope({ hello: 'mac' }, keys.e2eeKey);
    assert.deepEqual(decryptEnvelope(env, keys.e2eeKey), { hello: 'mac' });
    const tampered = { ...env, ciphertext: Buffer.from('tampered').toString('base64') };
    assert.throws(() => decryptEnvelope(tampered, keys.e2eeKey));
});

test('CloudTunnelClient connects outbound, decrypts E2EE RPC, dispatches to loopback relay, and re-encrypts reply', async (t) => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-relay-e2ee-'));
    t.after(() => fs.rmSync(tmpDir, { recursive: true, force: true }));

    // Minimal fake MCP server
    const fakeMcp = http.createServer((req, res) => {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        if (req.url === '/health') {
            res.end(JSON.stringify({ ok: true, runtimeEngine: 'rust', macControlApi: 'v1', screenshotApi: 'v1', agentSessionApi: 'v1' }));
            return;
        }
        if (req.url === '/mac/status') {
            res.end(JSON.stringify({ ok: true, supported: true, stopped: false, pendingApprovals: [] }));
            return;
        }
        res.end(JSON.stringify({}));
    });
    await new Promise((r) => fakeMcp.listen(0, '127.0.0.1', r));
    t.after(() => { fakeMcp.close(); fakeMcp.closeAllConnections?.(); });

    // Inline zero-dep WS stub simulating cloud-tunnel blind forwarder (no cross-app import!)
    const WS_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';
    let macSocket = null;
    let pendingReplyResolve = null;

    function sendServerTextFrame(socket, str) {
        const data = Buffer.from(str, 'utf8');
        let hdr;
        if (data.length < 126) {
            hdr = Buffer.from([0x81, data.length]);
        } else {
            hdr = Buffer.alloc(4);
            hdr[0] = 0x81;
            hdr[1] = 126;
            hdr.writeUInt16BE(data.length, 2);
        }
        socket.write(Buffer.concat([hdr, data]));
    }

    const fakeTunnel = http.createServer((req, res) => {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end('{"ok":true}');
    });
    fakeTunnel.on('upgrade', (req, socket) => {
        const accept = crypto.createHash('sha1').update(req.headers['sec-websocket-key'] + WS_GUID).digest('base64');
        socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
        macSocket = socket;
        let buf = Buffer.alloc(0);
        socket.on('data', (chunk) => {
            buf = Buffer.concat([buf, chunk]);
            while (buf.length >= 6) {
                let len = buf[1] & 0x7f;
                let off = 2;
                if (len === 126) {
                    if (buf.length < 8) return;
                    len = buf.readUInt16BE(2);
                    off = 4;
                }
                if (buf.length < off + 4 + len) return;
                const mask = buf.subarray(off, off + 4);
                const raw = buf.subarray(off + 4, off + 4 + len);
                const dec = Buffer.allocUnsafe(len);
                for (let i = 0; i < len; i += 1) dec[i] = raw[i] ^ mask[i & 3];
                buf = buf.subarray(off + 4 + len);
                if ((buf.length >= 0) && pendingReplyResolve) {
                    try {
                        const msg = JSON.parse(dec.toString('utf8'));
                        if (msg.type === 'rpc_reply') {
                            const fn = pendingReplyResolve;
                            pendingReplyResolve = null;
                            fn(msg.envelope);
                        }
                    } catch { /* ignore */ }
                }
            }
        });
    });
    await new Promise((r) => fakeTunnel.listen(0, '127.0.0.1', r));
    t.after(() => {
        if (macSocket && !macSocket.destroyed) macSocket.destroy();
        fakeTunnel.close();
        fakeTunnel.closeAllConnections?.();
    });

    const configPath = path.join(tmpDir, 'mobile-relay.json');
    initConfig({
        configPath,
        listenHost: '127.0.0.1',
        listenPort: 0,
        mcpUrl: `http://127.0.0.1:${fakeMcp.address().port}`,
        workspaces: [{ id: 'ws', name: 'WS', path: tmpDir }],
    });
    const config = loadConfig(configPath);
    const relay = createRelayServer(config, { disableMdns: true, disableLanWatch: true, disableCloudTunnel: true, petAssets: null });
    const relayAddr = await relay.listen();
    t.after(() => relay.close());

    const client = new CloudTunnelClient({
        tunnelUrl: `http://127.0.0.1:${fakeTunnel.address().port}`,
        deviceId: config.deviceId,
        pairingToken: config.pairingToken,
        localHost: relayAddr.host,
        localPort: relayAddr.port,
    });
    client.start();
    t.after(() => client.stop());

    const ready = await client.waitUntilConnected(4000);
    assert.equal(ready, true);
    assert.ok(macSocket);

    // Phone encrypts a GET /v1/mac/status request and sends it through the blind tunnel
    const phoneKeys = deriveTunnelKeys(config.pairingToken, config.deviceId);
    const reqEnv = encryptEnvelope({ method: 'GET', path: '/v1/mac/status' }, phoneKeys.e2eeKey);
    const replyEnv = await new Promise((resolve) => {
        pendingReplyResolve = resolve;
        sendServerTextFrame(macSocket, JSON.stringify({ type: 'rpc', id: 'rpc-1', envelope: reqEnv }));
    });
    const innerReply = decryptEnvelope(replyEnv, phoneKeys.e2eeKey);
    assert.equal(innerReply.status, 200);
    const parsedBody = JSON.parse(Buffer.from(innerReply.bodyBase64, 'base64').toString('utf8'));
    assert.equal(parsedBody.ok, true);
    assert.equal(parsedBody.supported, true);
});
