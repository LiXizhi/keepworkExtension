'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const MAX_VOICE_CONTEXT_BYTES = 2048;
const MAX_SUMMARY_CHARS = 1000;
const SAFE_SEGMENT_RE = /^[a-zA-Z0-9._-]{1,64}$/;

function defaultVaultsRoot() {
    return process.env.BAIFAN_VAULTS_ROOT || path.join(os.homedir(), '.baifan', 'vaults');
}

function sanitizeSegment(raw) {
    const clean = String(raw || '').trim();
    if (!SAFE_SEGMENT_RE.test(clean) || clean === '.' || clean === '..' || clean.includes('..')) {
        return '';
    }
    return clean;
}

function scrubSecrets(text) {
    return String(text || '')
        .replace(/Bearer\s+[A-Za-z0-9._~+/=-]{12,}/gi, 'Bearer [REDACTED]')
        .replace(/\b(?:sk|pk|kwcrm|bf|ghp|gho|xoxb|xoxp)[-_][A-Za-z0-9_-]{12,}\b/g, '[REDACTED]')
        .replace(/gcm1:[a-f0-9]{64}:[A-Za-z0-9+/]+=*/g, '[REDACTED]')
        .replace(/dpapi1:[A-Za-z0-9+/]+=*/g, '[REDACTED]');
}

function truncateUtf8(text, maxBytes) {
    const str = String(text || '');
    if (Buffer.byteLength(str, 'utf8') <= maxBytes) return str;
    let out = str;
    while (out.length > 0 && Buffer.byteLength(out + '…', 'utf8') > maxBytes) {
        out = out.slice(0, Math.max(0, out.length - Math.ceil((Buffer.byteLength(out, 'utf8') - maxBytes) / 2) - 1));
    }
    return out + '…';
}

function listLocalVaults(vaultsRoot = defaultVaultsRoot()) {
    const out = [];
    if (!fs.existsSync(vaultsRoot)) return out;
    let rootReal;
    try {
        rootReal = fs.realpathSync(vaultsRoot);
    } catch {
        return out;
    }
    for (const userEntry of fs.readdirSync(rootReal, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
        if (!userEntry.isDirectory() || userEntry.name.startsWith('.')) continue;
        const userId = sanitizeSegment(userEntry.name);
        if (!userId) continue;
        const userDir = path.join(rootReal, userId);
        for (const charEntry of fs.readdirSync(userDir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
            if (!charEntry.isDirectory() || charEntry.name.startsWith('.')) continue;
            const characterId = sanitizeSegment(charEntry.name);
            if (!characterId) continue;
            const vaultDir = path.join(userDir, characterId);
            const metaPath = path.join(vaultDir, 'vault.json');
            if (!fs.existsSync(metaPath)) continue;
            try {
                const raw = JSON.parse(fs.readFileSync(metaPath, 'utf8'));
                out.push({
                    vaultDir,
                    userId: sanitizeSegment(raw.userId) || userId,
                    characterId: sanitizeSegment(raw.characterId) || characterId,
                    displayName: String(raw.displayName || characterId).slice(0, 64),
                });
            } catch {
                // Skip malformed vault.json
            }
        }
    }
    return out;
}

// A missing, ambiguous, moved, or unverified vault must never fall back to another persona.
function resolveVaultDir({ vaultsRoot, userId, characterId }) {
    if (!userId || !characterId || sanitizeSegment(userId) !== userId
            || sanitizeSegment(characterId) !== characterId) return null;
    try {
        const root = fs.realpathSync(vaultsRoot);
        const vaultDir = path.join(root, userId, characterId);
        if (!fs.lstatSync(path.join(root, userId)).isDirectory()
            || !fs.lstatSync(vaultDir).isDirectory()) return null;
        const file = path.join(vaultDir, 'vault.json');
        if (!fs.lstatSync(file).isFile()) return null;
        const meta = JSON.parse(fs.readFileSync(file, 'utf8'));
        if (meta.userId !== userId || meta.characterId !== characterId) return null;
        return { vaultDir, userId, characterId, meta };
    } catch {
        return null;
    }
}

// Handoffs are data, never role instructions. Only a validated session target
// may opt in to receiving matching, unresolved work cards.
function loadVoiceContextSummary({ vaultsRoot = defaultVaultsRoot(), userId = '', characterId = '', target = null } = {}) {
    const resolved = resolveVaultDir({ vaultsRoot, userId, characterId });
    if (!resolved) {
        return {
            ok: true,
            found: false,
            userId: sanitizeSegment(userId) || '',
            characterId: sanitizeSegment(characterId) || '',
            displayName: '',
            instructionsSummary: '',
            activeHandoffs: [],
            byteLength: 0,
        };
    }
    const { meta } = resolved;
    const displayName = scrubSecrets(String(meta.displayName || resolved.characterId)).slice(0, 64);

    let personaText = '';
    const personaPath = path.join(resolved.vaultDir, 'persona.md');
    if (fs.existsSync(personaPath)) {
        try {
            if (fs.lstatSync(personaPath).isFile()) {
                personaText = scrubSecrets(fs.readFileSync(personaPath, 'utf8')).trim();
            }
        } catch {
            personaText = '';
        }
    }

    const instructionsSummary = truncateUtf8(personaText, 1100);
    let byteLength = Buffer.byteLength(instructionsSummary, 'utf8');
    const activeHandoffs = [];
    const handoffsDir = path.join(resolved.vaultDir, 'handoffs');
    if (target?.sessionId && target.workspaceId && target.accountId
            && fs.lstatSync(handoffsDir, { throwIfNoEntry: false })?.isDirectory()) {
        for (const name of fs.readdirSync(handoffsDir).sort()) {
            if (!name.endsWith('.json')) continue;
            try {
                const file = path.join(handoffsDir, name);
                if (!fs.lstatSync(file).isFile()) continue;
                const card = JSON.parse(fs.readFileSync(file, 'utf8'));
                if (!card || card.resolvedAt || card.sessionId !== target.sessionId
                    || card.workspaceId !== target.workspaceId || card.accountId !== target.accountId) continue;
                const goal = scrubSecrets(String(card.goal || '')).trim().slice(0, 140);
                if (!goal) continue;
                const nextSteps = Array.isArray(card.nextSteps)
                    ? card.nextSteps.slice(0, 2).map((s) => scrubSecrets(String(s)).trim().slice(0, 80)).filter(Boolean)
                    : [];
                const handoff = {
                    handoffId: String(card.handoffId || name).slice(0, 64),
                    goal,
                    nextSteps,
                };
                const size = Buffer.byteLength(JSON.stringify(handoff), 'utf8');
                if (size + byteLength > MAX_VOICE_CONTEXT_BYTES) continue;
                byteLength += size;
                activeHandoffs.push(handoff);
                if (activeHandoffs.length >= 4) break;
            } catch {
                // Skip invalid handoff file
            }
        }
    }

    return {
        ok: true,
        found: true,
        userId: resolved.userId,
        characterId: resolved.characterId,
        displayName,
        instructionsSummary,
        activeHandoffs,
        byteLength,
    };
}

/**
 * Appends a realtime voice session or Mac task receipt into `<vaultDir>/receipts/<YYYY-MM-DD>.jsonl`
 * matching `src/core/baifanBridge.ts::recordDshBridgeEventToVault`.
 */
function appendVoiceReceipt({
    vaultsRoot = defaultVaultsRoot(),
    userId = '',
    characterId = '',
    sourceApp = 'mobile-realtime-voice',
    title = '移动端实时语音动态',
    summary = '',
    poseHint = 'happy',
    metadata = {},
} = {}) {
    const cleanSummary = scrubSecrets(String(summary || '')).trim().slice(0, MAX_SUMMARY_CHARS);
    if (!cleanSummary) {
        throw new Error('Non-empty summary is required for Character Vault receipt');
    }
    const resolved = resolveVaultDir({ vaultsRoot, userId, characterId });
    if (!resolved) return { ok: false, found: false };
    const receiptsDir = path.join(resolved.vaultDir, 'receipts');
    if (!fs.existsSync(receiptsDir)) fs.mkdirSync(receiptsDir, { mode: 0o700 });
    if (!fs.lstatSync(receiptsDir).isDirectory()) return { ok: false, found: false };
    const now = new Date().toISOString();
    const day = now.slice(0, 10);
    const receiptId = `exp_${crypto.randomBytes(8).toString('hex')}`;
    const safeSource = String(sourceApp || 'mobile-realtime-voice').replace(/[^a-zA-Z0-9._-]/g, '').slice(0, 48) || 'mobile-realtime-voice';
    const safeTitle = scrubSecrets(String(title || '移动端实时语音动态')).trim().slice(0, 120) || '移动端实时语音动态';
    const safePose = String(poseHint || 'happy').replace(/[^a-zA-Z0-9_-]/g, '').slice(0, 32) || 'happy';
    const record = {
        receiptId,
        characterId: resolved.characterId,
        sourceApp: safeSource,
        domain: 'realtime_voice',
        category: 'voice_session',
        title: safeTitle,
        summary: cleanSummary,
        tags: [safeSource, 'realtime-voice'],
        poseHint: safePose,
        sourceRef: `${safeSource}:${receiptId}`,
        metadata: metadata && typeof metadata === 'object' && !Array.isArray(metadata) ? metadata : {},
        occurredAt: now,
    };
    const filePath = path.join(receiptsDir, `${day}.jsonl`);
    const file = fs.lstatSync(filePath, { throwIfNoEntry: false });
    if (file && (!file.isFile() || file.nlink > 1)) return { ok: false, found: false };
    const { O_WRONLY, O_CREAT, O_APPEND, O_NOFOLLOW } = fs.constants;
    const fd = fs.openSync(filePath, O_WRONLY | O_CREAT | O_APPEND | (O_NOFOLLOW || 0), 0o600);
    try {
        fs.writeFileSync(fd, JSON.stringify(record) + '\n');
    } finally {
        fs.closeSync(fd);
    }
    return {
        ok: true,
        receiptId,
        userId: resolved.userId,
        characterId: resolved.characterId,
        occurredAt: now,
    };
}

module.exports = {
    MAX_VOICE_CONTEXT_BYTES,
    defaultVaultsRoot,
    sanitizeSegment,
    listLocalVaults,
    loadVoiceContextSummary,
    appendVoiceReceipt,
    scrubSecrets,
};
