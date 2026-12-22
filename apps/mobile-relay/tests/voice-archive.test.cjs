'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { initConfig, loadConfig } = require('../src/config.cjs');
const { createRelayServer } = require('../src/server.cjs');
const { createVoiceArchive } = require('../src/voiceArchive.cjs');

function fixture(t) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kw-voice-archive-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const configPath = path.join(dir, 'mobile-relay.json');
    initConfig({ configPath, listenPort: 0 });
    const config = loadConfig(configPath);
    const root = path.join(dir, 'voice-archive');
    const batch = (...messages) => ({ deviceId: config.deviceId, messages });
    return { root, config, batch, archive: createVoiceArchive(config) };
}

function row(seq, callId = 'b'.repeat(64), conversationId = 'a'.repeat(64)) {
    return {
        conversationId, callId, seq, role: 'gpt', speaker: seq % 2 ? 'user' : 'assistant',
        timeMs: 1797120000000 + seq, text: `  测试 ${seq} 🎤 "引号"\n第二行  `,
        id: crypto.createHash('sha256').update([conversationId, callId, seq].join(':')).digest('hex'),
    };
}

function read(root, message) {
    const folder = path.join(root, message.conversationId, message.callId);
    return fs.readdirSync(folder).sort().flatMap(name => {
        assert.match(name, /^\d{16}\.json$/);
        const file = path.join(folder, name);
        if (process.platform !== 'win32') {
            for (const dir of [root, path.dirname(folder), folder]) {
                assert.equal(fs.statSync(dir).mode & 0o777, 0o700);
            }
            assert.equal(fs.statSync(file).mode & 0o777, 0o600);
        }
        return JSON.parse(fs.readFileSync(file, 'utf8'));
    });
}

test('paired write-only endpoint and identity probe work with the MCP offline', async t => {
    const { config, root, batch } = fixture(t);
    const relay = createRelayServer(config, {
        mcpClient: { health: async () => ({ online: false }) },
        petAssets: null, pairApprover: null, disableCloudTunnel: true,
    });
    const { port } = await relay.listen();
    t.after(() => relay.close());
    async function request(method, body, status, token = config.pairingToken, route = 'voice-archive') {
        const res = await fetch(`http://127.0.0.1:${port}/v1/${route}`, {
            method,
            headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/json' },
            body: Buffer.isBuffer(body) ? body : JSON.stringify(body),
        });
        assert.equal(res.status, status);
        const json = await res.json();
        assert.doesNotMatch(JSON.stringify(json), /第二行/);
        return json;
    }
    const { deviceId, pairingToken } = config;
    await request('GET', undefined, 401, 'wrong');
    await request('POST', batch(row(1)), 401, 'wrong');
    const hs = await request('GET', undefined, 200, pairingToken, 'handshake');
    assert.equal(hs.capabilities.voiceArchive, true);
    assert.deepEqual(await request('GET', undefined, 200), { deviceId, voiceArchive: true });
    await request('POST', { ...batch(row(1)), deviceId: 'other-device' }, 409);
    await request('POST', batch({ ...row(1), text: 'x'.repeat(524288) }), 413);
    await request('POST', batch({ ...row(1), text: '\ud800' }), 400);
    const broken = Buffer.from(JSON.stringify(batch(row(1))));
    broken[broken.indexOf('测')] = 0xff;
    await request('POST', broken, 400);
    assert.equal(fs.existsSync(root), false);
    const m = row(123);
    assert.equal(m.id, 'cae2fa6291fa74aa282979c86578a167cd9e247322d5375d87a34f68d9a2e576');
    for (let attempt = 0; attempt < 2; attempt++) {
        assert.deepEqual(await request('POST', batch(m), 200), { deviceId, accepted: [m.id] });
    }
    assert.deepEqual(await request('GET', undefined, 200), { deviceId, voiceArchive: true });
    await request('GET', undefined, 404, pairingToken, 'voice-archive/' + m.id);
    await request('POST', batch({ ...m, text: 'changed' }), 409);
    assert.deepEqual(read(root, m), [m]);
});

test('long calls, interleaved calls, concurrent batches and retries after restart', async t => {
    const { root, config, archive, batch } = fixture(t);
    const messages = Array.from({ length: 513 }, (_, i) => row(1 + i * 2));
    messages[0].text = '长内容，保留原始字符和换行。\n'.repeat(2000);
    const other = row(2, 'c'.repeat(64));
    const another = row(3, other.callId, 'd'.repeat(64));
    const writes = [];
    for (let i = 0; i < messages.length; i += 11) {
        const slice = messages.slice(i, i + 11).reverse();
        writes.push(archive(batch(...slice)).then(reply => {
            assert.deepEqual(reply.accepted, slice.map(m => m.id));
        }));
    }
    writes.push(archive(batch(other, another, messages[0])));
    await Promise.all(writes);
    const restart = createVoiceArchive(config);
    await restart(batch(messages.at(-1), messages[0], other));
    assert.deepEqual(read(root, messages[0]), messages);
    assert.deepEqual(read(root, other), [other]);
    assert.deepEqual(read(root, another), [another]);
});

test('validation and conflicts leave existing messages intact', async t => {
    const { root, batch, archive } = fixture(t);
    const m = row(3);
    for (const changes of [
        { speaker: 'system' }, { seq: 4 }, { seq: 0 }, { timeMs: -3 }, { text: '  ' },
        { conversationId: '../../outside' }, { callId: '../' }, { role: 'a/b' },
        { id: 'a'.repeat(64) }, { path: '/tmp' }, { text: { raw: 'text' } },
    ]) {
        await assert.rejects(archive(batch(m, { ...row(9), ...changes })), { status: 400 });
    }
    await assert.rejects(archive(batch()), { status: 400 });
    await assert.rejects(archive(batch(m, m)), { status: 400 });
    await assert.rejects(archive(batch(...Array.from({ length: 33 }, (_, i) => row(i + 1)))), { status: 400 });
    assert.equal(fs.existsSync(root), false);
    await archive(batch(m));
    await assert.rejects(archive(batch(row(91), { ...m, text: 'different' })), { status: 409 });
    await archive(batch(row(2)));
    assert.deepEqual(read(root, m), [row(2), m]);
});

test('linked paths and corrupted blocks fail closed without exposing or replacing content', {
    skip: process.platform === 'win32',
}, async t => {
    const { root, batch, archive } = fixture(t);
    const m = row(1);
    const outside = path.join(path.dirname(root), 'outside');
    fs.mkdirSync(outside, { mode: 0o700 });
    const unavailable = { status: 503, message: 'Cannot save voice archive on this computer' };
    fs.symlinkSync(outside, root);
    await assert.rejects(archive(batch(m)), unavailable);
    assert.deepEqual(fs.readdirSync(outside), []);
    fs.unlinkSync(root);
    await archive(batch(m));
    const dir = path.join(root, m.conversationId, m.callId);
    const file = path.join(dir, fs.readdirSync(dir)[0]);
    fs.writeFileSync(file, 'sensitive malformed body');
    await assert.rejects(archive(batch(row(2))), unavailable);
    assert.equal(fs.readFileSync(file, 'utf8'), 'sensitive malformed body');
    fs.unlinkSync(file);
    const target = path.join(outside, 'secret');
    fs.writeFileSync(target, '[]', { mode: 0o600 });
    fs.symlinkSync(target, file);
    await assert.rejects(archive(batch(m)), unavailable);
    assert.equal(fs.readFileSync(target, 'utf8'), '[]');
});
