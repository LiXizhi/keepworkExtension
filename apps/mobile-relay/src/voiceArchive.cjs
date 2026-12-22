'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs/promises');
const path = require('node:path');
const { defaultConfigPath } = require('./config.cjs');
const { McpUpstreamError } = require('./mcpClient.cjs');

// seq is the phone's permanent row number. Gaps and out-of-order retries are normal.
const BLOCK_SIZE = 32;
const HASH = /^[0-9a-f]{64}$/;
const FIELDS = ['conversationId', 'callId', 'seq', 'timeMs', 'role', 'speaker', 'text', 'id'];
const positive = n => Number.isSafeInteger(n) && n > 0;
const hash = s => typeof s === 'string' && HASH.test(s);

function valid(m) {
    return m && typeof m === 'object' && Object.keys(m).length === FIELDS.length
        && hash(m.conversationId) && hash(m.callId) && hash(m.id)
        && positive(m.seq) && positive(m.timeMs)
        && typeof m.role === 'string' && /^[a-zA-Z0-9._-]{1,64}$/.test(m.role)
        && (m.speaker === 'user' || m.speaker === 'assistant')
        && typeof m.text === 'string' && m.text.trim().length > 0 && !/[\uD800-\uDFFF]/u.test(m.text)
        && m.id === crypto.createHash('sha256').update(`${m.conversationId}:${m.callId}:${m.seq}`).digest('hex');
}

function blockPath(root, m) {
    const first = m.seq - (m.seq - 1) % BLOCK_SIZE;
    return path.join(root, m.conversationId, m.callId, String(first).padStart(16, '0') + '.json');
}

function privateEntry(stat) {
    return process.platform === 'win32' || (stat.uid === process.getuid() && (stat.mode & 0o077) === 0);
}

async function privateDirectory(dir) {
    try {
        await fs.mkdir(dir, { mode: 0o700 });
    } catch (err) {
        if (err.code !== 'EEXIST') throw err;
    }
    const stat = await fs.lstat(dir);
    if (!stat.isDirectory() || !privateEntry(stat)) throw new Error('Unsafe voice archive directory');
}

async function readBlock(root, file) {
    const stat = await fs.lstat(file).catch(err => {
        if (err.code !== 'ENOENT') throw err;
        return null;
    });
    const saved = new Map();
    if (!stat) return saved;
    if (!stat.isFile() || stat.nlink !== 1 || !privateEntry(stat)) throw new Error('Unsafe archive file');
    const raw = new TextDecoder('utf-8', { fatal: true }).decode(await fs.readFile(file));
    const rows = JSON.parse(raw);
    if (!Array.isArray(rows) || rows.length > BLOCK_SIZE) throw new Error('Damaged archive block');
    for (const m of rows) {
        if (!valid(m) || blockPath(root, m) !== file || saved.has(m.seq)) throw new Error('Damaged archive row');
        saved.set(m.seq, m);
    }
    return saved;
}

async function writeBlocks(root, groups) {
    // Validate and stage every affected block before replacing any. If the process
    // exits between renames, retrying the same batch completes only missing rows.
    const staged = new Map();
    try {
        await privateDirectory(root);
        for (const [file, additions] of groups) {
            await privateDirectory(path.dirname(path.dirname(file)));
            await privateDirectory(path.dirname(file));
            const saved = await readBlock(root, file);
            const before = saved.size;
            for (const m of additions) {
                const prior = saved.get(m.seq);
                if (prior && FIELDS.some(k => prior[k] !== m[k])) {
                    throw new McpUpstreamError('Voice message does not match its original', {
                        status: 409, code: 'VOICE_ARCHIVE_CONFLICT',
                    });
                }
                saved.set(m.seq, m);
            }
            if (saved.size === before) continue;
            const rows = [...saved.values()].sort((a, b) => a.seq - b.seq);
            const tmp = path.join(path.dirname(file), `.${crypto.randomUUID()}.tmp`);
            const handle = await fs.open(tmp, 'wx', 0o600);
            staged.set(tmp, file);
            try {
                await handle.writeFile(JSON.stringify(rows, null, 2) + '\n');
                await handle.sync();
            } finally {
                await handle.close();
            }
        }
        for (const [tmp, file] of staged) {
            await fs.rename(tmp, file);
            staged.delete(tmp);
        }
    } catch (error) {
        if (error instanceof McpUpstreamError) throw error;
        // Filesystem and JSON errors can contain local paths or conversation text.
        throw new McpUpstreamError('Cannot save voice archive on this computer', {
            status: 503, code: 'VOICE_ARCHIVE_UNAVAILABLE',
        });
    } finally {
        for (const tmp of staged.keys()) await fs.unlink(tmp).catch(() => {});
    }
}

function createVoiceArchive(config) {
    const root = path.join(path.dirname(config.configPath || defaultConfigPath()), 'voice-archive');
    // LAN, tunnel and loopback requests share one writer. Never wait on the MCP daemon.
    let pending = Promise.resolve();
    return async function archive(body) {
        if (!config.deviceId || body.deviceId !== config.deviceId) {
            throw new McpUpstreamError('Paired computer does not match', { status: 409, code: 'TARGET_MISMATCH' });
        }
        const messages = body.messages;
        if (Object.keys(body).length !== 2 || !Array.isArray(messages)
                || messages.length < 1 || messages.length > 32 || !messages.every(valid)
                || new Set(messages.map(m => m.id)).size !== messages.length) {
            throw new McpUpstreamError('Invalid voice archive batch', { status: 400, code: 'INVALID_VOICE_ARCHIVE' });
        }
        const groups = new Map();
        for (const m of messages) {
            const file = blockPath(root, m);
            if (!groups.has(file)) groups.set(file, []);
            groups.get(file).push(m);
        }
        const write = pending.then(() => writeBlocks(root, groups));
        pending = write.catch(() => {});
        await write;
        return { deviceId: config.deviceId, accepted: messages.map(m => m.id) };
    };
}

module.exports = { createVoiceArchive };
