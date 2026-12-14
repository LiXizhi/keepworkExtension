import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { getSharedSecretVault, isSealedSecret, type SecretVault } from './secretVault';

export interface BaifanModelProvenance {
    resolvedModel: string | null;
    nativeModel: string | null;
    modelSwitched: boolean;
    billingTrack: 'local_cli' | 'byok' | 'platform_credits' | null;
}

export interface BaifanVaultSummary {
    vaultDir: string;
    userId: string;
    characterId: string;
    archetypeId: string;
    displayName: string;
    nativeModel: string;
    lastServerSeq: number;
    lastDreamAt: string | null;
}

export interface BaifanVaultContext {
    meta: BaifanVaultSummary;
    personaMarkdown: string;
    indexMarkdown: string;
    activeHandoffs: Array<{
        handoffId: string;
        goal: string;
        domain: string;
        projectScope: string | null;
        failedAttempts: Array<{ approach: string; reason: string }>;
        nextSteps: string[];
    }>;
}

export interface BaifanProactiveEvent {
    triggerId: string;
    userId: string;
    characterId: string;
    source: 'work' | 'rhythm' | 'world';
    priority: 'low' | 'normal' | 'high' | 'urgent';
    displayText: string;
    poseHint: string;
    voiceAllowed: boolean;
    actionUrl: string | null;
    sourceRef: string | null;
    createdAt: string;
}

export function defaultBaifanVaultsRoot(): string {
    return (
        process.env.BAIFAN_VAULTS_ROOT ||
        path.join(os.homedir(), '.baifan', 'vaults')
    );
}

export function resolveCharacterVaultDir(
    userId: string,
    characterId: string,
    vaultsRoot = defaultBaifanVaultsRoot(),
): string {
    const cleanUser = userId.replace(/[^a-zA-Z0-9._-]/g, '');
    const cleanChar = characterId.replace(/[^a-zA-Z0-9._-]/g, '');
    if (!cleanUser || !cleanChar) {
        throw new Error('Invalid userId or characterId for Character Vault path');
    }
    return path.join(vaultsRoot, cleanUser, cleanChar);
}

export function listLocalCharacterVaults(
    vaultsRoot = defaultBaifanVaultsRoot(),
): BaifanVaultSummary[] {
    const out: BaifanVaultSummary[] = [];
    if (!fs.existsSync(vaultsRoot)) return out;
    for (const userEntry of fs.readdirSync(vaultsRoot, { withFileTypes: true })) {
        if (!userEntry.isDirectory() || userEntry.name.startsWith('.')) continue;
        const userDir = path.join(vaultsRoot, userEntry.name);
        for (const charEntry of fs.readdirSync(userDir, { withFileTypes: true })) {
            if (!charEntry.isDirectory() || charEntry.name.startsWith('.')) continue;
            const vaultDir = path.join(userDir, charEntry.name);
            const metaPath = path.join(vaultDir, 'vault.json');
            if (!fs.existsSync(metaPath)) continue;
            try {
                const raw = JSON.parse(fs.readFileSync(metaPath, 'utf8'));
                out.push({
                    vaultDir,
                    userId: String(raw.userId || userEntry.name),
                    characterId: String(raw.characterId || charEntry.name),
                    archetypeId: String(raw.archetypeId || 'deepseek'),
                    displayName: String(raw.displayName || charEntry.name),
                    nativeModel: String(raw.nativeModel || 'deepseek/deepseek-chat'),
                    lastServerSeq: Number(raw.lastServerSeq || 0),
                    lastDreamAt: typeof raw.lastDreamAt === 'string' ? raw.lastDreamAt : null,
                });
            } catch {
                // Ignore malformed vault.json
            }
        }
    }
    return out;
}

export function loadLocalCharacterVaultContext(vaultDir: string): BaifanVaultContext {
    const metaPath = path.join(vaultDir, 'vault.json');
    if (!fs.existsSync(metaPath)) {
        throw new Error(`Character Vault not found at ${vaultDir}`);
    }
    const raw = JSON.parse(fs.readFileSync(metaPath, 'utf8'));
    const meta: BaifanVaultSummary = {
        vaultDir,
        userId: String(raw.userId || ''),
        characterId: String(raw.characterId || ''),
        archetypeId: String(raw.archetypeId || 'deepseek'),
        displayName: String(raw.displayName || 'AI Companion'),
        nativeModel: String(raw.nativeModel || 'deepseek/deepseek-chat'),
        lastServerSeq: Number(raw.lastServerSeq || 0),
        lastDreamAt: typeof raw.lastDreamAt === 'string' ? raw.lastDreamAt : null,
    };

    const readOptional = (rel: string): string => {
        const p = path.join(vaultDir, rel);
        return fs.existsSync(p) ? fs.readFileSync(p, 'utf8') : '';
    };

    const activeHandoffs: BaifanVaultContext['activeHandoffs'] = [];
    const handoffsDir = path.join(vaultDir, 'handoffs');
    if (fs.existsSync(handoffsDir)) {
        for (const f of fs.readdirSync(handoffsDir).sort()) {
            if (!f.endsWith('.json')) continue;
            try {
                const card = JSON.parse(fs.readFileSync(path.join(handoffsDir, f), 'utf8'));
                if (!card.resolvedAt) {
                    activeHandoffs.push({
                        handoffId: String(card.handoffId || f),
                        goal: String(card.goal || ''),
                        domain: String(card.domain || 'work_project'),
                        projectScope: typeof card.projectScope === 'string' ? card.projectScope : null,
                        failedAttempts: Array.isArray(card.failedAttempts) ? card.failedAttempts : [],
                        nextSteps: Array.isArray(card.nextSteps) ? card.nextSteps : [],
                    });
                }
            } catch {
                // Skip invalid handoff file
            }
        }
    }

    return {
        meta,
        personaMarkdown: readOptional('persona.md'),
        indexMarkdown: readOptional('index.md'),
        activeHandoffs,
    };
}

/**
 * Records an incoming DSH / local autonomous experience event into the Character Vault
 * receipts stream (replacing fragile pet-bridge.mjs bubble-only broadcasts).
 */
export function recordDshBridgeEventToVault(params: {
    vaultDir: string;
    sourceApp?: string;
    title?: string;
    summary: string;
    poseHint?: string;
}): { receiptId: string; filePath: string; characterId: string } {
    const metaPath = path.join(params.vaultDir, 'vault.json');
    let characterId = 'chr_deepseek_feiyu';
    if (fs.existsSync(metaPath)) {
        try {
            const raw = JSON.parse(fs.readFileSync(metaPath, 'utf8'));
            if (typeof raw.characterId === 'string' && raw.characterId) {
                characterId = raw.characterId;
            }
        } catch {
            // fallback id
        }
    }
    const receiptId = `exp_${crypto.randomBytes(8).toString('hex')}`;
    const now = new Date().toISOString();
    const day = now.slice(0, 10);
    const receiptsDir = path.join(params.vaultDir, 'receipts');
    fs.mkdirSync(receiptsDir, { recursive: true });
    const filePath = path.join(receiptsDir, `${day}.jsonl`);
    const record = {
        receiptId,
        characterId,
        sourceApp: params.sourceApp || 'dsh-bridge',
        domain: 'autonomous_life',
        category: 'daily_watch',
        title: params.title || '本地伴侣动态',
        summary: params.summary.slice(0, 1000),
        tags: [params.sourceApp || 'dsh-bridge'],
        poseHint: params.poseHint || 'happy',
        sourceRef: `dsh-bridge:${receiptId}`,
        metadata: {},
        occurredAt: now,
    };
    fs.appendFileSync(filePath, JSON.stringify(record) + '\n', 'utf8');
    return { receiptId, filePath, characterId };
}

/**
 * Parses transparent model-brand provenance headers emitted by fan control-plane.
 */
export function parseBaifanModelHeaders(
    headers: Headers | Record<string, string | string[] | undefined>,
): BaifanModelProvenance {
    const get = (name: string): string | null => {
        if (typeof (headers as Headers).get === 'function') {
            return (headers as Headers).get(name);
        }
        const rec = headers as Record<string, string | string[] | undefined>;
        const found = rec[name] ?? rec[name.toLowerCase()];
        if (Array.isArray(found)) return found[0] ?? null;
        return typeof found === 'string' ? found : null;
    };

    const trackRaw = get('x-baifan-billing-track');
    const billingTrack =
        trackRaw === 'local_cli' || trackRaw === 'byok' || trackRaw === 'platform_credits'
            ? trackRaw
            : null;

    return {
        resolvedModel: get('x-baifan-resolved-model'),
        nativeModel: get('x-baifan-native-model'),
        modelSwitched: String(get('x-baifan-model-switched') || '').toLowerCase() === 'true',
        billingTrack,
    };
}

/**
 * Local OpenAI-compatible AI app adapter (Ollama :11434/v1, LM Studio :1234/v1, vLLM)
 * executing under zero-credit `local_cli` billing track.
 */
export async function callLocalOpenAiEndpoint(params: {
    baseUrl?: string;
    model: string;
    messages: Array<{ role: string; content: string }>;
    timeoutMs?: number;
}): Promise<{
    content: string;
    model: string;
    billingTrack: 'local_cli';
}> {
    const base = (
        params.baseUrl ||
        process.env.BAIFAN_LOCAL_OPENAI_URL ||
        'http://127.0.0.1:11434/v1'
    ).replace(/\/+$/, '');
    const parsedUrl = new URL(base);
    if (!['127.0.0.1', 'localhost', '::1'].includes(parsedUrl.hostname)) {
        throw new Error(`Local OpenAI adapter only allows loopback hosts, got "${parsedUrl.hostname}"`);
    }

    const res = await fetch(`${base}/chat/completions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
            model: params.model,
            stream: false,
            messages: params.messages,
        }),
        signal: AbortSignal.timeout(params.timeoutMs ?? 30_000),
    });
    if (!res.ok) {
        throw new Error(`Local OpenAI endpoint failed (${res.status}): ${(await res.text()).slice(0, 200)}`);
    }
    const data = (await res.json()) as {
        model?: string;
        choices?: Array<{ message?: { content?: string } }>;
    };
    return {
        content: String(data.choices?.[0]?.message?.content || ''),
        model: String(data.model || params.model),
        billingTrack: 'local_cli',
    };
}

/**
 * Local TTS plugin slot preferring VoiceStudio OpenAI-compatible /v1/audio/speech (:3900)
 * with character voiceProfileId, falling back to legacy Kokoro+RVC :17860/tts.
 */
export async function synthesizeLocalCompanionVoice(params: {
    text: string;
    voiceProfileId?: string;
    voiceStudioUrl?: string;
    legacyTtsUrl?: string;
}): Promise<{
    audio: Buffer;
    contentType: string;
    engine: 'voicestudio_openai' | 'legacy_dsh_tts';
}> {
    const cleanText = params.text.trim();
    if (!cleanText) {
        throw new Error('TTS text must be non-empty');
    }

    const vsBase = (
        params.voiceStudioUrl ||
        process.env.BAIFAN_VOICESTUDIO_URL ||
        'http://127.0.0.1:3900'
    ).replace(/\/+$/, '');
    try {
        const res = await fetch(`${vsBase}/v1/audio/speech`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                model: 'tts-1',
                input: cleanText,
                voice: params.voiceProfileId || '92c22f08',
                response_format: 'wav',
            }),
            signal: AbortSignal.timeout(20_000),
        });
        if (res.ok) {
            const audio = Buffer.from(await res.arrayBuffer());
            return {
                audio,
                contentType: res.headers.get('content-type') || 'audio/wav',
                engine: 'voicestudio_openai',
            };
        }
    } catch {
        // Fall through to legacy DSH local TTS
    }

    const legacyBase = (
        params.legacyTtsUrl ||
        process.env.BAIFAN_LEGACY_TTS_URL ||
        'http://127.0.0.1:17860'
    ).replace(/\/+$/, '');
    const res = await fetch(`${legacyBase}/tts?text=${encodeURIComponent(cleanText)}`, {
        signal: AbortSignal.timeout(30_000),
    });
    if (!res.ok) {
        throw new Error(`Both VoiceStudio (${vsBase}) and legacy TTS (${legacyBase}) failed`);
    }
    return {
        audio: Buffer.from(await res.arrayBuffer()),
        contentType: res.headers.get('content-type') || 'audio/wav',
        engine: 'legacy_dsh_tts',
    };
}

/**
 * Lightweight SSE subscriber for fan control-plane GET /v1/proactive/stream.
 */
export class BaifanProactiveSubscriber {
    private controller: AbortController | null = null;
    private connected = false;
    private lastTrigger: BaifanProactiveEvent | null = null;

    isConnected(): boolean {
        return this.connected;
    }

    getLastTrigger(): BaifanProactiveEvent | null {
        return this.lastTrigger;
    }

    async connect(params: {
        controlPlaneUrl: string;
        accessToken: string;
        onReady?: () => void;
        onTrigger: (event: BaifanProactiveEvent) => void;
    }): Promise<void> {
        this.disconnect();
        const ac = new AbortController();
        this.controller = ac;
        const url = `${params.controlPlaneUrl.replace(/\/+$/, '')}/v1/proactive/stream`;
        const res = await fetch(url, {
            headers: {
                Authorization: `Bearer ${params.accessToken}`,
                Accept: 'text/event-stream',
            },
            signal: ac.signal,
        });
        if (!res.ok || !res.body) {
            throw new Error(`Failed to open proactive SSE stream (${res.status})`);
        }
        this.connected = true;

        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buffer = '';
        let currentEvent = 'message';

        void (async () => {
            try {
                while (true) {
                    const { done, value } = await reader.read();
                    if (done) break;
                    buffer += decoder.decode(value, { stream: true });
                    let sepIdx = buffer.indexOf('\n\n');
                    while (sepIdx >= 0) {
                        const block = buffer.slice(0, sepIdx);
                        buffer = buffer.slice(sepIdx + 2);
                        currentEvent = 'message';
                        let dataStr = '';
                        for (const line of block.split('\n')) {
                            if (line.startsWith('event:')) {
                                currentEvent = line.slice(6).trim();
                            } else if (line.startsWith('data:')) {
                                dataStr += line.slice(5).trim();
                            }
                        }
                        if (currentEvent === 'ready') {
                            params.onReady?.();
                        } else if (currentEvent === 'trigger' && dataStr) {
                            try {
                                const parsed = JSON.parse(dataStr) as BaifanProactiveEvent;
                                this.lastTrigger = parsed;
                                params.onTrigger(parsed);
                            } catch {
                                // ignore malformed trigger payload
                            }
                        }
                        sepIdx = buffer.indexOf('\n\n');
                    }
                }
            } catch {
                // aborted or closed
            } finally {
                this.connected = false;
            }
        })();
    }

    disconnect(): void {
        if (this.controller) {
            this.controller.abort();
            this.controller = null;
        }
        this.connected = false;
    }
}

export function defaultBaifanCredentialsPath(): string {
    return (
        process.env.BAIFAN_CREDENTIALS_PATH ||
        path.join(os.homedir(), '.baifan', 'credentials.json')
    );
}

export function sealBaifanCredential(
    scope: string,
    secret: string,
    vault: SecretVault = getSharedSecretVault(),
): string {
    return vault.seal(scope, secret);
}

export function openBaifanCredential(
    scope: string,
    value: string,
    vault: SecretVault = getSharedSecretVault(),
): string {
    return vault.openOrPlaintext(scope, value);
}

/**
 * OS-keychain / DPAPI sealed credential store for Baifan Control-Plane tokens
 * and BYOK provider API keys (`~/.baifan/credentials.json`, mode `0600`).
 */
export class BaifanCredentialStore {
    private readonly filePath: string;
    private readonly vault: SecretVault;

    constructor(options: { filePath?: string; vault?: SecretVault } = {}) {
        this.filePath = options.filePath || defaultBaifanCredentialsPath();
        this.vault = options.vault || getSharedSecretVault();
    }

    private scopeFor(namespace: string, key: string): string {
        const cleanNs = namespace.replace(/[^A-Za-z0-9._-]/g, '');
        const cleanKey = key.replace(/[^A-Za-z0-9._-]/g, '');
        if (!cleanNs || !cleanKey) {
            throw new Error('Invalid credential namespace or key');
        }
        return `baifan:${cleanNs}:${cleanKey}`;
    }

    private readAll(): Record<string, string> {
        if (!fs.existsSync(this.filePath)) return {};
        const stat = fs.statSync(this.filePath);
        if (stat.size > 256_000) {
            throw new Error('Baifan credentials file exceeds size limit');
        }
        const parsed = JSON.parse(fs.readFileSync(this.filePath, 'utf8'));
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed) || parsed.version !== 1 || !parsed.entries || typeof parsed.entries !== 'object') {
            throw new Error('Invalid Baifan credentials file format');
        }
        const out: Record<string, string> = {};
        for (const [k, v] of Object.entries(parsed.entries)) {
            if (typeof v === 'string') out[k] = v;
        }
        return out;
    }

    private writeAll(entries: Record<string, string>): void {
        fs.mkdirSync(path.dirname(this.filePath), { recursive: true, mode: 0o700 });
        const temp = `${this.filePath}.${crypto.randomUUID()}.tmp`;
        try {
            const payload = JSON.stringify({ version: 1, entries });
            if (Buffer.byteLength(payload, 'utf8') > 256_000) {
                throw new Error('Baifan credentials payload exceeds size limit');
            }
            fs.writeFileSync(temp, payload, { mode: 0o600, flag: 'wx' });
            fs.renameSync(temp, this.filePath);
        } finally {
            try { fs.unlinkSync(temp); } catch { /* already renamed */ }
        }
    }

    set(namespace: string, key: string, secret: string): void {
        if (typeof secret !== 'string' || !secret.trim() || secret.length > 4096) {
            throw new Error('Invalid credential secret');
        }
        const scope = this.scopeFor(namespace, key);
        const entries = this.readAll();
        entries[scope] = this.vault.seal(scope, secret);
        this.writeAll(entries);
    }

    get(namespace: string, key: string): string | null {
        const scope = this.scopeFor(namespace, key);
        const entries = this.readAll();
        const raw = entries[scope];
        if (typeof raw !== 'string') return null;
        if (!isSealedSecret(raw)) {
            throw new Error('Refusing to load unsealed entry from BaifanCredentialStore');
        }
        return this.vault.open(scope, raw);
    }

    remove(namespace: string, key: string): boolean {
        const scope = this.scopeFor(namespace, key);
        const entries = this.readAll();
        if (!Object.prototype.hasOwnProperty.call(entries, scope)) return false;
        delete entries[scope];
        this.writeAll(entries);
        return true;
    }

    listScopes(): string[] {
        return Object.keys(this.readAll()).sort();
    }
}
