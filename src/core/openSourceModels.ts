export const OPEN_SOURCE_MODELS_API = 'v1' as const;

export type OpenSourceModelFamily =
    | 'deepseek'
    | 'qwen'
    | 'llama'
    | 'gemma'
    | 'mistral'
    | 'glm'
    | 'kimi'
    | 'minimax'
    | 'phi'
    | 'yi'
    | 'internlm'
    | 'baichuan'
    | 'starcoder'
    | 'gpt-oss'
    | 'other';

export interface OpenSourceModelEntry {
    id: string;
    name: string;
    family: OpenSourceModelFamily;
    capabilities: string[];
    runtimeId?: string;
    runtimeName?: string;
    baseUrl?: string;
    parameterSize?: string;
    quantization?: string;
}

export interface OpenSourceRuntimeStatus {
    id: string;
    name: string;
    baseUrl: string;
    available: boolean;
    status: 'ok' | 'empty' | 'unreachable' | 'timeout' | 'error';
    requiresApiKey: boolean;
    models: OpenSourceModelEntry[];
    message?: string;
}

export interface OpenSourceCloudPreset {
    id: string;
    name: string;
    baseUrl: string;
    family: OpenSourceModelFamily | 'multi';
    requiresApiKey: boolean;
    sampleModels: string[];
}

export interface OpenSourceModelsSnapshot {
    version: 1;
    runtimes: OpenSourceRuntimeStatus[];
    models: OpenSourceModelEntry[];
    presets: OpenSourceCloudPreset[];
}

interface ProbeSpec {
    id: string;
    name: string;
    baseUrl: string;
    ollamaOrigin?: string;
}

const PROBE_TIMEOUT_MS = 900;
const PROBE_BODY_LIMIT = 1_000_000;
const MAX_RUNTIME_MODELS = 200;
const CACHE_TTL_MS = 15_000;
const SAFE_MODEL_RE = /^[A-Za-z0-9@._~+-][A-Za-z0-9@._:/~+=-]{0,199}$/;
const UNSAFE_CHARS_RE = /[\x00-\x1f\x7f{}]/;

export const OPEN_SOURCE_CLOUD_PRESETS: readonly OpenSourceCloudPreset[] = Object.freeze([
    {
        id: 'deepseek',
        name: 'DeepSeek',
        baseUrl: 'https://api.deepseek.com/v1',
        family: 'deepseek',
        requiresApiKey: true,
        sampleModels: ['deepseek-chat', 'deepseek-reasoner'],
    },
    {
        id: 'qwen-dashscope',
        name: 'Qwen (DashScope)',
        baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
        family: 'qwen',
        requiresApiKey: true,
        sampleModels: ['qwen3-coder-plus', 'qwen-max', 'qwq-plus'],
    },
    {
        id: 'zhipu-glm',
        name: 'Zhipu GLM',
        baseUrl: 'https://open.bigmodel.cn/api/paas/v4',
        family: 'glm',
        requiresApiKey: true,
        sampleModels: ['glm-4.5', 'glm-4-plus'],
    },
    {
        id: 'moonshot-kimi',
        name: 'Moonshot Kimi',
        baseUrl: 'https://api.moonshot.cn/v1',
        family: 'kimi',
        requiresApiKey: true,
        sampleModels: ['kimi-k2-0711-preview'],
    },
    {
        id: 'minimax',
        name: 'MiniMax',
        baseUrl: 'https://api.minimaxi.com/v1',
        family: 'minimax',
        requiresApiKey: true,
        sampleModels: ['MiniMax-M1'],
    },
    {
        id: 'siliconflow',
        name: 'SiliconFlow',
        baseUrl: 'https://api.siliconflow.cn/v1',
        family: 'multi',
        requiresApiKey: true,
        sampleModels: ['deepseek-ai/DeepSeek-V3', 'deepseek-ai/DeepSeek-R1', 'Qwen/Qwen3-235B-A22B'],
    },
    {
        id: 'openrouter',
        name: 'OpenRouter',
        baseUrl: 'https://openrouter.ai/api/v1',
        family: 'multi',
        requiresApiKey: true,
        sampleModels: ['deepseek/deepseek-chat', 'meta-llama/llama-4-maverick', 'google/gemma-3-27b-it', 'mistralai/devstral-small'],
    },
    {
        id: 'groq',
        name: 'Groq',
        baseUrl: 'https://api.groq.com/openai/v1',
        family: 'multi',
        requiresApiKey: true,
        sampleModels: ['llama-3.3-70b-versatile', 'qwen-qwq-32b'],
    },
    {
        id: 'together',
        name: 'Together AI',
        baseUrl: 'https://api.together.xyz/v1',
        family: 'multi',
        requiresApiKey: true,
        sampleModels: ['deepseek-ai/DeepSeek-V3', 'meta-llama/Llama-3.3-70B-Instruct-Turbo'],
    },
]);

export function isLoopbackHttpUrl(rawUrl: string): boolean {
    if (!rawUrl || UNSAFE_CHARS_RE.test(rawUrl) || /[?#\\]/.test(rawUrl)) return false;
    try {
        const parsed = new URL(rawUrl);
        if (parsed.protocol !== 'http:' || parsed.username || parsed.password) return false;
        const host = parsed.hostname.toLowerCase();
        return host === '127.0.0.1' || host === 'localhost' || host === '::1' || host === '[::1]';
    } catch {
        return false;
    }
}

function normalizeLoopbackUrl(raw: string): string | null {
    const trimmed = raw.trim();
    if (!trimmed) return null;
    const candidate = /^https?:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
    if (!isLoopbackHttpUrl(candidate)) return null;
    const parsed = new URL(candidate);
    return parsed.href.replace(/\/+$/, '');
}

export function classifyOpenSourceModel(
    id: string,
    hintFamily?: string,
): { family: OpenSourceModelFamily; capabilities: string[] } {
    const lower = `${id} ${hintFamily || ''}`.toLowerCase();
    let family: OpenSourceModelFamily = 'other';
    if (lower.includes('deepseek')) family = 'deepseek';
    else if (lower.includes('qwen') || lower.includes('qwq')) family = 'qwen';
    else if (lower.includes('llama')) family = 'llama';
    else if (lower.includes('gemma')) family = 'gemma';
    else if (lower.includes('mistral') || lower.includes('mixtral') || lower.includes('codestral') || lower.includes('devstral') || lower.includes('pixtral')) family = 'mistral';
    else if (lower.includes('glm') || lower.includes('chatglm')) family = 'glm';
    else if (lower.includes('kimi') || lower.includes('moonshot')) family = 'kimi';
    else if (lower.includes('minimax')) family = 'minimax';
    else if (/\bphi[-_0-9]/.test(lower) || lower.startsWith('phi')) family = 'phi';
    else if (/\byi[-_0-9]/.test(lower) || lower.includes('/yi-')) family = 'yi';
    else if (lower.includes('internlm')) family = 'internlm';
    else if (lower.includes('baichuan')) family = 'baichuan';
    else if (lower.includes('starcoder')) family = 'starcoder';
    else if (lower.includes('gpt-oss')) family = 'gpt-oss';

    const capabilities: string[] = [];
    if (/(?:^|[-_/:])(r1|qwq|reasoner|thinking)(?:$|[-_/:0-9])/i.test(id)) {
        capabilities.push('reasoning');
    }
    if (/(coder|codestral|devstral|starcoder|code)/i.test(id)) {
        capabilities.push('coding');
    }
    if (/(?:^|[-_/:])(vl|vision|llava|pixtral)(?:$|[-_/:0-9])|minicpm-v|qwen2\.5vl|qwen3-vl/i.test(id)) {
        capabilities.push('vision');
    }
    return { family, capabilities };
}

function cleanText(value: unknown, maxLen = 200): string | undefined {
    if (typeof value !== 'string') return undefined;
    const cleaned = value.replace(UNSAFE_CHARS_RE, '').trim();
    return cleaned && Buffer.byteLength(cleaned) <= maxLen ? cleaned : undefined;
}

function defaultProbes(env: NodeJS.ProcessEnv = process.env): ProbeSpec[] {
    const rawOllama = env.OLLAMA_HOST ? normalizeLoopbackUrl(env.OLLAMA_HOST) : null;
    const ollamaOrigin = rawOllama ? rawOllama.replace(/\/v1$/i, '') : 'http://127.0.0.1:11434';
    const specs: ProbeSpec[] = [
        { id: 'ollama', name: 'Ollama', baseUrl: `${ollamaOrigin}/v1`, ollamaOrigin },
        { id: 'lmstudio', name: 'LM Studio', baseUrl: 'http://127.0.0.1:1234/v1' },
        { id: 'vllm', name: 'vLLM', baseUrl: 'http://127.0.0.1:8000/v1' },
        { id: 'llamacpp', name: 'llama.cpp', baseUrl: 'http://127.0.0.1:8080/v1' },
        { id: 'sglang', name: 'SGLang', baseUrl: 'http://127.0.0.1:30000/v1' },
        { id: 'jan', name: 'Jan', baseUrl: 'http://127.0.0.1:1337/v1' },
    ];
    const seenUrls = new Set(specs.map(s => s.baseUrl.toLowerCase()));
    const addCustom = (rawId: string, rawName: string, rawUrl: string) => {
        const normalized = normalizeLoopbackUrl(rawUrl);
        if (!normalized || seenUrls.has(normalized.toLowerCase())) return;
        seenUrls.add(normalized.toLowerCase());
        const id = rawId.replace(/[^a-zA-Z0-9_-]/g, '').slice(0, 40) || `custom-${specs.length + 1}`;
        specs.push({ id, name: rawName.slice(0, 60) || id, baseUrl: normalized });
    };
    if (env.BAIFAN_LOCAL_OPENAI_URL) {
        addCustom('local-openai', 'Local OpenAI', env.BAIFAN_LOCAL_OPENAI_URL);
    }
    if (env.KEEPWORK_LOCAL_MODEL_ENDPOINTS) {
        const entries = env.KEEPWORK_LOCAL_MODEL_ENDPOINTS.split(',').map(s => s.trim()).filter(Boolean).slice(0, 8);
        for (let i = 0; i < entries.length; i += 1) {
            const entry = entries[i];
            const eq = entry.indexOf('=');
            if (eq > 0 && !entry.slice(0, eq).includes('://')) {
                const label = entry.slice(0, eq).trim();
                addCustom(label.toLowerCase(), label, entry.slice(eq + 1));
            } else {
                addCustom(`custom-${i + 1}`, `Local Runtime ${i + 1}`, entry);
            }
        }
    }
    return specs;
}

async function fetchJsonBounded(url: string, timeoutMs: number): Promise<{ ok: boolean; status?: number; timeout?: boolean; data?: any }> {
    let response: Response;
    try {
        response = await fetch(url, {
            headers: { accept: 'application/json' },
            redirect: 'error',
            signal: AbortSignal.timeout(timeoutMs),
        });
    } catch (error: any) {
        const timeout = error?.name === 'TimeoutError' || error?.name === 'AbortError';
        return { ok: false, timeout };
    }
    if (!response.ok) {
        try { await response.body?.cancel(); } catch { /* ignore */ }
        return { ok: false, status: response.status };
    }
    const reader = response.body?.getReader();
    if (!reader) return { ok: true, data: undefined };
    const chunks: Buffer[] = [];
    let size = 0;
    try {
        for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            size += value.byteLength;
            if (size > PROBE_BODY_LIMIT) {
                await reader.cancel().catch(() => undefined);
                return { ok: false, status: 413 };
            }
            chunks.push(Buffer.from(value));
        }
    } finally {
        reader.releaseLock?.();
    }
    try {
        return { ok: true, data: JSON.parse(Buffer.concat(chunks).toString('utf8')) };
    } catch {
        return { ok: false, status: 502 };
    }
}

function parseOpenAiModels(payload: any, spec: ProbeSpec): OpenSourceModelEntry[] {
    const rows = Array.isArray(payload) ? payload : Array.isArray(payload?.data) ? payload.data : Array.isArray(payload?.models) ? payload.models : null;
    if (!rows) return [];
    const seen = new Set<string>();
    const out: OpenSourceModelEntry[] = [];
    for (const row of rows) {
        const id = typeof row === 'string' ? row : row?.id ?? row?.model ?? row?.name;
        if (typeof id !== 'string' || !SAFE_MODEL_RE.test(id) || seen.has(id)) continue;
        seen.add(id);
        const name = cleanText(row?.name ?? row?.display_name ?? row?.displayName) || id;
        const hintFamily = cleanText(row?.details?.family);
        const { family, capabilities } = classifyOpenSourceModel(id, hintFamily);
        const entry: OpenSourceModelEntry = {
            id,
            name,
            family,
            capabilities,
            runtimeId: spec.id,
            runtimeName: spec.name,
            baseUrl: spec.baseUrl,
        };
        const parameterSize = cleanText(row?.details?.parameter_size, 40);
        const quantization = cleanText(row?.details?.quantization_level, 40);
        if (parameterSize) entry.parameterSize = parameterSize;
        if (quantization) entry.quantization = quantization;
        out.push(entry);
        if (out.length >= MAX_RUNTIME_MODELS) break;
    }
    return out;
}

async function probeRuntime(spec: ProbeSpec, timeoutMs: number): Promise<OpenSourceRuntimeStatus> {
    if (spec.ollamaOrigin) {
        const tags = await fetchJsonBounded(`${spec.ollamaOrigin}/api/tags`, timeoutMs);
        if (tags.ok && tags.data && Array.isArray(tags.data.models)) {
            const models = parseOpenAiModels(tags.data, spec);
            return {
                id: spec.id,
                name: spec.name,
                baseUrl: spec.baseUrl,
                available: true,
                status: models.length ? 'ok' : 'empty',
                requiresApiKey: false,
                models,
            };
        }
    }
    const res = await fetchJsonBounded(`${spec.baseUrl}/models`, timeoutMs);
    if (!res.ok) {
        if (res.timeout) {
            return { id: spec.id, name: spec.name, baseUrl: spec.baseUrl, available: false, status: 'timeout', requiresApiKey: false, models: [] };
        }
        if (res.status !== undefined) {
            return {
                id: spec.id,
                name: spec.name,
                baseUrl: spec.baseUrl,
                available: false,
                status: 'error',
                requiresApiKey: false,
                models: [],
                message: `HTTP ${res.status}`,
            };
        }
        return { id: spec.id, name: spec.name, baseUrl: spec.baseUrl, available: false, status: 'unreachable', requiresApiKey: false, models: [] };
    }
    const models = parseOpenAiModels(res.data, spec);
    return {
        id: spec.id,
        name: spec.name,
        baseUrl: spec.baseUrl,
        available: true,
        status: models.length ? 'ok' : 'empty',
        requiresApiKey: false,
        models,
    };
}

let cachedSnapshot: { at: number; key: string; snapshot: OpenSourceModelsSnapshot } | null = null;

function envCacheKey(env: NodeJS.ProcessEnv): string {
    return `${env.OLLAMA_HOST || ''}|${env.BAIFAN_LOCAL_OPENAI_URL || ''}|${env.KEEPWORK_LOCAL_MODEL_ENDPOINTS || ''}`;
}

export async function discoverOpenSourceModels(options?: {
    refresh?: boolean;
    env?: NodeJS.ProcessEnv;
    timeoutMs?: number;
}): Promise<OpenSourceModelsSnapshot> {
    const env = options?.env || process.env;
    const key = envCacheKey(env);
    const now = Date.now();
    if (!options?.refresh && cachedSnapshot && cachedSnapshot.key === key && now - cachedSnapshot.at < CACHE_TTL_MS) {
        return cachedSnapshot.snapshot;
    }
    const timeoutMs = Math.max(150, Math.min(5_000, options?.timeoutMs ?? PROBE_TIMEOUT_MS));
    const specs = defaultProbes(env);
    const runtimes = await Promise.all(specs.map(spec => probeRuntime(spec, timeoutMs)));
    const models = runtimes.flatMap(runtime => runtime.models);
    const snapshot: OpenSourceModelsSnapshot = {
        version: 1,
        runtimes,
        models,
        presets: [...OPEN_SOURCE_CLOUD_PRESETS],
    };
    cachedSnapshot = { at: now, key, snapshot };
    return snapshot;
}
