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

function resolveVaultDir({ vaultsRoot = defaultVaultsRoot(), userId = '', characterId = '' } = {}) {
    const cleanUser = sanitizeSegment(userId);
    const cleanChar = sanitizeSegment(characterId);
    if (cleanUser && cleanChar) {
        const target = path.resolve(vaultsRoot, cleanUser, cleanChar);
        const rel = path.relative(path.resolve(vaultsRoot), target);
        if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) {
            throw new Error('Invalid Character Vault path');
        }
        return { vaultDir: target, userId: cleanUser, characterId: cleanChar };
    }
    const vaults = listLocalVaults(vaultsRoot);
    if (vaults.length === 0) return null;
    if (cleanUser) {
        const match = vaults.find((v) => v.userId === cleanUser);
        return match || null;
    }
    if (cleanChar) {
        const match = vaults.find((v) => v.characterId === cleanChar);
        return match || null;
    }
    return vaults[0];
}

/**
 * Loads a strictly <= 2 KiB privacy-scrubbed Character Vault context summary
 * (`persona.md` + unresolved `activeHandoffs`) for injecting into realtime voice instructions.
 */
function loadVoiceContextSummary({ vaultsRoot = defaultVaultsRoot(), userId = '', characterId = '' } = {}) {
    const resolved = resolveVaultDir({ vaultsRoot, userId, characterId });
    if (!resolved || !fs.existsSync(path.join(resolved.vaultDir, 'vault.json'))) {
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
    let meta = {};
    try {
        meta = JSON.parse(fs.readFileSync(path.join(resolved.vaultDir, 'vault.json'), 'utf8'));
    } catch {
        meta = {};
    }
    const displayName = scrubSecrets(String(meta.displayName || resolved.characterId)).slice(0, 64);

    let personaText = '';
    const personaPath = path.join(resolved.vaultDir, 'persona.md');
    if (fs.existsSync(personaPath)) {
        try {
            personaText = scrubSecrets(fs.readFileSync(personaPath, 'utf8')).trim();
        } catch {
            personaText = '';
        }
    }

    const activeHandoffs = [];
    const handoffsDir = path.join(resolved.vaultDir, 'handoffs');
    if (fs.existsSync(handoffsDir)) {
        for (const name of fs.readdirSync(handoffsDir).sort()) {
            if (!name.endsWith('.json')) continue;
            try {
                const card = JSON.parse(fs.readFileSync(path.join(handoffsDir, name), 'utf8'));
                if (!card || card.resolvedAt) continue;
                const goal = scrubSecrets(String(card.goal || '')).trim().slice(0, 140);
                if (!goal) continue;
                const nextSteps = Array.isArray(card.nextSteps)
                    ? card.nextSteps.slice(0, 2).map((s) => scrubSecrets(String(s)).trim().slice(0, 80)).filter(Boolean)
                    : [];
                activeHandoffs.push({
                    handoffId: String(card.handoffId || name).slice(0, 64),
                    goal,
                    nextSteps,
                });
                if (activeHandoffs.length >= 4) break;
            } catch {
                // Skip invalid handoff file
            }
        }
    }

    const sections = [];
    if (personaText) {
        sections.push(truncateUtf8(personaText, 1100));
    }
    if (activeHandoffs.length > 0) {
        const lines = activeHandoffs.map((h) => {
            const next = h.nextSteps.length ? `（下一步：${h.nextSteps.join('；')}）` : '';
            return `- ${h.goal}${next}`;
        });
        sections.push(`当前未完成工作交接：\n${lines.join('\n')}`);
    }
    const instructionsSummary = truncateUtf8(sections.join('\n\n'), MAX_VOICE_CONTEXT_BYTES);
    const byteLength = Buffer.byteLength(instructionsSummary, 'utf8');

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
    let resolved = resolveVaultDir({ vaultsRoot, userId, characterId });
    if (!resolved) {
        const fallbackUser = sanitizeSegment(userId) || 'default';
        const fallbackChar = sanitizeSegment(characterId) || 'chr_deepseek_feiyu';
        resolved = {
            vaultDir: path.resolve(vaultsRoot, fallbackUser, fallbackChar),
            userId: fallbackUser,
            characterId: fallbackChar,
        };
    }
    const receiptsDir = path.join(resolved.vaultDir, 'receipts');
    fs.mkdirSync(receiptsDir, { recursive: true, mode: 0o700 });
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
    fs.appendFileSync(filePath, JSON.stringify(record) + '\n', { encoding: 'utf8', mode: 0o600 });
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
    listLocalVaults,
    loadVoiceContextSummary,
    appendVoiceReceipt,
    scrubSecrets,
};
