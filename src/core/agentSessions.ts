import {codexWorkspace, NativeWorkspace} from './codexWorkspace';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { CodexHarness, HarnessAdapter } from './codexHarness';
import { AcpHarness, acpLoginRequired } from './acpHarness';
import { AntigravityHarness } from './antigravityHarness';
import { TraeHarness } from './traeHarness';
import { CopilotHarness } from './copilotHarness';
import { ClaudeHarness } from './claudeHarness';
import { OpenCodeConfig } from './opencodeConfig';
import { OpenCodeHarness } from './opencodeHarness';
import { agentAccountDisplay } from './agentAccount';
import { approvalDecision, execpolicyDecisions, canAutoApprove, toolApprovalDecision } from './agentApproval';
import { AGENT_BACKENDS, AGENT_CLI, RETIRED_BACKEND_ERRORS, RetiredAgentBackend, isRetiredAgentBackend } from './agentCliBackends';
import { resolveAgentCli } from './agentCliProcess';
import { AichatToolBridge } from './aichatToolBridge';
import { AichatWorkspaceFiles, WORKSPACE_FILE_TOOL } from './aichatWorkspaceFiles';
import { agentMode, agentAccess, agentApprovalMode, agentApprovalCapabilities, usesToolApproval, AgentApprovalMode, AgentMode, PLAN_FALLBACK } from './agentModes';
import { visibleReasoning, mergeStreamItem, isItemDelta, applyItemDelta } from './agentItemStream';
export { AGENT_BACKENDS } from './agentCliBackends';
type Backend = typeof AGENT_BACKENDS[number];

type Item = { id: string; type: string; [key: string]: any };
type Session = {
    native?: boolean; externalBusy?: boolean; backend: Backend | RetiredAgentBackend; id: string; owner: string; conversationId: string; threadId: string; title: string;
    roots: string[]; nativeWorkspace?: NativeWorkspace; rootNames?: string[]; worktrees: string[]; sandboxPolicy?: any; model?: string; effort?: string; archived: boolean; removed: boolean; aichatContext?: boolean;
    status: string; mode?: AgentMode; approvalMode?: AgentApprovalMode; nativePlan?: boolean; turnId?: string; error?: string; retrying?: boolean; cursor: number; items: Item[]; pending: any[];
    submissions: Record<string, { state: string; turnId?: string }>;
    events: any[]; updatedAt: number;
};
const ACTIVE = new Set(['starting', 'running', 'waiting', 'uncertain']);
const AICHAT_CONTEXT_PREFIX = '<aichat_context revision="';
const AICHAT_USER_MARKER = '\n</aichat_context>\n<aichat_user_message>\n';
function visibleUserText(text: string): string {
    if (!text.startsWith(AICHAT_CONTEXT_PREFIX)) return text;
    const marker = text.indexOf(AICHAT_USER_MARKER);
    return marker < 0 ? '' : text.slice(marker + AICHAT_USER_MARKER.length);
}
function nativeTitle(thread: any, backend: Backend): string {
    const preview = String(thread.name || thread.preview || '');
    if (!preview.startsWith(AICHAT_CONTEXT_PREFIX)) return (preview || AGENT_CLI[backend].name).slice(0, 160);
    const visible = visibleUserText(preview).trim();
    if (visible) return visible.slice(0, 160);
    // A clipped preview can still be recovered when opening its history.
    const turns = Array.isArray(thread.turns) ? thread.turns : [];
    for (const turn of turns) {
        const firstUser = Array.isArray(turn?.items) && turn.items.find((item: Item) => item?.type === 'userMessage');
        if (!firstUser) continue;
        const parts = Array.isArray(firstUser.content) ? firstUser.content : [];
        const firstText = parts.find((part: any) => part?.type === 'text' && typeof part.text === 'string')?.text;
        return ((firstText && visibleUserText(firstText).trim()) || AGENT_CLI[backend].name).slice(0, 160);
    }
    return AGENT_CLI[backend].name;
}
function visibleItem(item: any) {
    item = visibleReasoning(item);
    if (item?.type !== 'userMessage' || !Array.isArray(item.content)) return item;
    return { ...item, content: item.content.map((part: any) => part.type === 'image' && (part.data || part.source?.data || /^data:/i.test(part.url)) ? {type:'image'} : part.type === 'text' && typeof part.text === 'string' ? { ...part, text: visibleUserText(part.text) } : part) };
}
// Only inline raster data is accepted; never turn a caller-supplied path or URL into a file read.
export function agentImageParts(backend: Backend, images: unknown) {
    if (images === undefined) return [];
    if (!Array.isArray(images) || !images.length || images.length > 4) throw new Error('Attach 1 to 4 images');
    if (['antigravity', 'trae'].includes(AGENT_CLI[backend].protocol)) throw new Error('This CLI accepts text only; remove the images or switch agents.');
    let bytes = 0;
    return images.map(url => {
        if (typeof url !== 'string' || url.length > 5_600_000) throw new Error('Image too large');
        const match = /^data:(image\/(?:png|jpeg|webp|gif));base64,/.exec(url);
        const data = match && url.slice(match[0].length);
        if (!data || data.length % 4 || !/^[A-Za-z0-9+/]+={0,2}$/.test(data)) throw new Error('Expected a base64 raster image');
        bytes += Buffer.byteLength(data, 'base64');
        if (bytes > 4 * 1024 * 1024) throw new Error('Image limit is 4 MiB per turn');
        if (backend === 'codex') return {type: 'image', url};
        if (backend === 'claude') return {type: 'image', source: {type: 'base64', media_type: match[1], data}};
        return {type: 'image', mimeType: match[1], data};
    });
}
const RESPONDABLE = new Set(['item/commandExecution/requestApproval', 'item/fileChange/requestApproval', 'item/permissions/requestApproval', 'item/tool/requestUserInput']);
function bounded(value: any, budget = { remaining: 2_000_000 }, depth = 0): any {
    if (budget.remaining <= 0 || depth > 24) return '';
    budget.remaining -= 16;
    if (typeof value === 'string') { const out = value.slice(0, Math.max(0, Math.min(131072, budget.remaining))); budget.remaining -= out.length; return out; }
    if (Array.isArray(value)) {
        const out: any[] = [];
        for (const item of value.slice(0, 2000)) { if (budget.remaining <= 0) break; out.push(bounded(item, budget, depth + 1)); }
        return out;
    }
    if (value && typeof value === 'object') {
        const entries: [string, any][] = [];
        for (const [k,v] of Object.entries(value)) {
            if (budget.remaining <= 0 || entries.length >= 2000) break;
            if (/token|password|secret|authorization|cookie/i.test(k)) continue;
            budget.remaining -= k.length;
            entries.push([k, bounded(v, budget, depth + 1)]);
        }
        return Object.fromEntries(entries);
    }
    return value;
}
export function ownerKey(origin: string, owner: string) {
    if (!/^[a-zA-Z0-9-]{32,128}$/.test(owner)) throw new Error('Agent owner key required');
    return createHash('sha256').update(origin + '\0' + owner).digest('hex');
}
export function canonicalRoot(input: string) {
    if (!path.isAbsolute(input) || !fs.statSync(input).isDirectory()) throw new Error('Existing absolute local folder required');
    const real = fs.realpathSync(input);
    return process.platform === 'win32' ? real.toLowerCase() : real;
}
const nativeBackendKey = (backend: string) => ['workbuddy','codebuddy'].includes(backend) ? 'buddy' : backend;
function overlap(a: string, b: string) { return a === b || a.startsWith(b.endsWith(path.sep) ? b : b + path.sep) || b.startsWith(a.endsWith(path.sep) ? a : a + path.sep); }
function inside(root: string, file: string) { return file === root || file.startsWith(root.endsWith(path.sep) ? root : root + path.sep); }
function verifyRoots(roots: string[]) {
    for (const root of roots) if (canonicalRoot(root) !== root) throw new Error('Workspace root changed; reconnect the original local folder');
}
export function workspacePrompt(text: string, roots: string[], names = roots.map(root => path.basename(root))) {
    const refs = text.replace(/\[#ref\s+([^\]]+?)\]/g, (_tag, raw: string) => {
        const ref = raw.trim().replace(/\\/g, '/');
        if (/^(?:\/\/)?\.(?:brain|calendar|paraworld)(?:\/|$)/.test(ref)) throw new Error('Global workspace aliases are not available in CLI sessions; select a local workspace file');
        let candidate: string;
        if (path.isAbsolute(ref) && !ref.startsWith('//')) candidate = ref;
        else {
            const normalized = ref.replace(/^\/\//, ''), slash = normalized.indexOf('/');
            const matching = names.map((name, index) => name === normalized.slice(0, slash) ? index : -1).filter(index => index >= 0);
            if (matching.length > 1) throw new Error('Ambiguous workspace file reference; use its absolute local path');
            candidate = matching.length ? path.resolve(roots[matching[0]], normalized.slice(slash + 1)) : path.resolve(roots[0], normalized);
        }
        if (!fs.existsSync(candidate)) throw new Error('Referenced local file is unavailable: ' + raw);
        const real = fs.realpathSync(candidate), canonical = process.platform === 'win32' ? real.toLowerCase() : real;
        if (!roots.some(root => inside(root, canonical))) throw new Error('File reference is outside the session workspace roots');
        return `[#ref ${real}]`;
    });
    return `Workspace folders (primary first):\n${roots.map((r,i) => `${i+1}. ${names[i] || path.basename(r)}: ${r}`).join('\n')}\n\n${refs}`;
}

export class AgentSessions {
    readonly toolBridge = new AichatToolBridge();
    readonly workspaceFiles: AichatWorkspaceFiles;
    registerWorkspaceGrant(owner: string, conversationId: string, input: any) {
        if (!this.toolBridge.has(owner, conversationId)) throw new Error('Register context first');
        const result = this.workspaceFiles.register(owner, conversationId, input);
        this.toolBridge.setBackend(owner, conversationId, [WORKSPACE_FILE_TOOL], (_name, args) => this.workspaceFiles.execute(owner, conversationId, args));
        return result;
    }
    private sessions = new Map<string, Session>();
    private autoApproval = new Set<string>();
    private turnApprovals = new Map<string, { requestId: string; execute: () => Promise<any> }>();
    private listeners = new Map<string, Set<(event: any) => void>>();
    private loaded = new Set<string>();
    private loading = new Map<string, Promise<void>>();
    private attaching = new Map<string, Promise<any>>();
    private creating = new Map<string, Promise<any>>();
    private flushTimers = new Map<string, NodeJS.Timeout>();
    private closing = false;
    private adapters: Record<string, HarnessAdapter>;
    private capabilities = new Map<string, Promise<any>>();
    private contextSessions(owner: string, id: string) {
        const sessions = [...this.sessions.values()].filter(s => s.owner === owner && s.conversationId === id && !s.removed && !s.archived);
        const active = sessions.filter(s => ACTIVE.has(s.status));
        return active.length ? active : sessions.sort((a, b) => b.updatedAt - a.updatedAt).slice(0, 1);
    }
    constructor(private file: string, adapter: HarnessAdapter = new CodexHarness(), adapters?: Record<string, HarnessAdapter>) {
        this.toolBridge.setApprovalPolicy((owner, id) => {
            // Legacy clients may reuse a context across backends. Concurrent
            // sessions share the strictest policy rather than an earlier grant.
            const rank = ['read-only', 'readonly', 'ask', 'edit', 'app', 'on-request', 'untrusted', 'auto', 'never'];
            return this.contextSessions(owner, id).map(s => s.approvalMode).filter((mode): mode is AgentApprovalMode => !!mode)
                .sort((a, b) => rank.indexOf(a) - rank.indexOf(b))[0];
        });
        this.toolBridge.setPolicy((owner, id, name, execution, args) => {
            const sessions = this.contextSessions(owner, id);
            const readOnly = sessions.some(s => s.approvalMode && (s.approvalMode === 'read-only' || s.approvalMode === 'readonly' || s.mode !== 'craft'));
            if (readOnly) {
                if (execution === 'native') return ['web_search', 'fetch_url', 'grep', 'grep_files', 'mcp_status'].includes(name);
                if (execution === 'backend') return name === 'workspace_file' && (!args || ['read', 'list', 'search'].includes(args.operation));
                return ['read_file', 'list_dir', 'search_files'].includes(name);
            }
            const planning = sessions.some(s => s.mode === 'plan');
            if (!planning) return true;
            if (execution === 'native') return ['web_search', 'fetch_url', 'grep', 'grep_files'].includes(name);
            if (execution === 'backend') return name === 'workspace_file' && (!args || ['read', 'list', 'search'].includes(args.operation));
            return ['read_file', 'list_dir', 'search_files', 'create_file', 'replace_string_in_file'].includes(name);
        });
        this.workspaceFiles = new AichatWorkspaceFiles(path.join(path.dirname(file), 'agent-git-drafts'));
        this.adapters = adapters || Object.fromEntries(AGENT_BACKENDS.map(backend => {
            const directory = file + '.' + backend;
            switch (backend) {
                case 'codex': return [backend, adapter];
                case 'claude': return [backend, new ClaudeHarness(directory)];
                case 'gemini': return [backend, new AntigravityHarness(directory)];
                case 'trae': return [backend, new TraeHarness(directory)];
                case 'copilot': return [backend, new CopilotHarness(directory)];
                case 'opencode': return [backend, new OpenCodeHarness(directory,
                    new OpenCodeConfig(path.join(path.dirname(file), 'opencode-provider-v1.json')),
                    threadId => ![...this.sessions.values()].some(s => s.backend === backend && s.threadId === threadId && ACTIVE.has(s.status)))];
                default: return [backend, new AcpHarness(backend, directory)];
            }
        }));
        try {
            const rows = JSON.parse(fs.readFileSync(file, 'utf8'));
            for (const row of rows) if (row.id && row.owner && row.threadId) this.sessions.set(row.id, { ...row, backend: row.backend || 'codex', status: ACTIVE.has(row.status) ? 'interrupted' : row.status, pending: [], events: [], items: [] });
        } catch { /* first run */ }
        for (const [backend, adapter] of Object.entries(this.adapters)) {
            adapter.on('capabilitiesChanged', () => this.clearCapabilities(backend));
            adapter.on('notification', m => this.notification(m, backend));
            adapter.on('request', m => this.request(m, backend));
            adapter.on('exit', (_message, scope?: string[] | { exclude: string[] }) => {
                this.clearCapabilities(backend);
                if (this.closing) return;
                for (const s of this.sessions.values()) {
                    if (s.backend !== backend) continue;
                    if (scope && (Array.isArray(scope) ? !scope.includes(s.threadId) : scope.exclude.includes(s.threadId))) continue;
                    this.turnApprovals.delete(s.id);
                    this.loaded.delete(s.id); this.loading.delete(s.id); s.pending = [];
                    if (ACTIVE.has(s.status)) { s.status = 'interrupted'; this.emit(s); }
                }
            });
        }
    }
    private adapterFor(backend: string = 'codex') {
        if (!AGENT_BACKENDS.includes(backend as Backend) || !this.adapters[backend]) throw new Error('Unsupported agent backend');
        return this.adapters[backend];
    }
    private forSession(s: Session) { return this.adapterFor(s.backend); }
    private clearCapabilities(backend: string, modelsOnly = false) {
        this.capabilities.delete(backend + ':model/list');
        if (!modelsOnly) this.capabilities.delete(backend + ':account/read');
    }
    private capability(backend: string, method: string) {
        const key = backend + ':' + method;
        if (this.capabilities.has(key)) return this.capabilities.get(key)!;
        const task = Promise.resolve().then(() => this.adapterFor(backend).call(method, method === 'account/read' ? { refreshToken: false } : { limit: 100 })).then(result => {
            if (method === 'model/list' && !result.data?.length && this.capabilities.get(key) === task) this.capabilities.delete(key);
            return result;
        });
        this.capabilities.set(key, task);
        void task.catch(() => { if (this.capabilities.get(key) === task) this.capabilities.delete(key); });
        return task;
    }
    async backends() {
        return Object.fromEntries(await Promise.all(AGENT_BACKENDS.map(async backend => [backend, await this.status(backend)])));
    }
    async claudeConfig(method: 'read' | 'create' | 'update' | 'delete' | 'activate', input: any = {}) {
        return this.adapterFor('claude').call('config/' + method, input);
    }
    async opencodeConfig(method: 'GET' | 'PATCH' | 'DELETE', input: unknown) {
        return this.adapterFor('opencode').call('config/' + method, input);
    }
    async opencodeModels(input: unknown) {
        return this.adapterFor('opencode').call('config/models', input);
    }
    inventory() {
        // Installation discovery only: never start eleven native servers for a picker.
        return Object.fromEntries(AGENT_BACKENDS.map(backend => {
            const spec = AGENT_CLI[backend];
            try {
                const cli = resolveAgentCli(backend, spec.args);
                return [backend, { name: spec.name, installUrl: spec.installUrl, ...agentApprovalCapabilities(backend), ...(backend === 'trae' ? { aichatContext: false, executionMode: 'one-shot', supportedModes: ['craft'] } : {}), available: true, authenticated: null, probe: 'executable', cli: { path: cli.path, source: cli.source }, models: [] }];
            } catch (error) {
                return [backend, { name: spec.name, installUrl: spec.installUrl, ...agentApprovalCapabilities(backend), ...(backend === 'trae' ? { aichatContext: false, executionMode: 'one-shot', supportedModes: ['craft'] } : {}), available: false, probe: 'executable', models: [], error: (error as Error).message }];
            }
        }));
    }
    private save() {
        fs.mkdirSync(path.dirname(this.file), { recursive: true });
        const rows = [...this.sessions.values()].map(({ items, events, pending, ...row }) => row);
        fs.writeFileSync(this.file + '.tmp', JSON.stringify(rows), { mode: 0o600 });
        fs.renameSync(this.file + '.tmp', this.file);
    }
    private get(id: string, owner: string) {
        const s = this.sessions.get(id);
        if (!s || s.owner !== owner || s.removed) throw new Error('Agent session not found');
        return s;
    }
    private view(s: Session, includeItems = true) {
        const { owner, submissions, events, worktrees, sandboxPolicy, items, pending, ...view } = s;
        const last = Object.entries(submissions).at(-1);
        const visibleItems = items.map(item => item.type === 'userMessage' ? visibleItem(item) : item);
        const visiblePending = pending.map(request => ({ ...request,
            decisionCapabilities: { execpolicyAmendment: execpolicyDecisions(s.backend, request).length > 0, autoApproval: !s.approvalMode && canAutoApprove(request) },
        }));
        return { ...bounded(view), ...(s.aichatContext ? { context: { ...this.toolBridge.snapshot(s.owner, s.conversationId), workspace: this.workspaceFiles.snapshot(s.owner, s.conversationId) } } : {}), items: includeItems ? bounded(visibleItems) : [], pending: includeItems ? bounded(visiblePending, {remaining:500000}) : [], lastSubmission: last ? { requestId: last[0], ...last[1] } : null };
    }
    private emit(s: Session, delayed = false) {
        if (this.closing) return;
        if (delayed) {
            if (!this.flushTimers.has(s.id)) this.flushTimers.set(s.id, setTimeout(() => { this.flushTimers.delete(s.id); this.emit(s); }, 100));
            return;
        }
        const timer = this.flushTimers.get(s.id); if (timer) { clearTimeout(timer); this.flushTimers.delete(s.id); }
        s.updatedAt = Date.now(); s.cursor++;
        // Keep replay/output bounded even when a tool emits very large results.
        while (s.items.length > 1 && JSON.stringify(s.items).length > 2_000_000) s.items.shift();
        // Events carry snapshots: reconnects and duplicate events are idempotent.
        const event = { cursor: s.cursor, session: this.view(s) };
        s.events = [event]; this.save();
        for (const listener of this.listeners.get(s.id) || []) listener(event);
    }
    async status(backend: string = 'codex', scope: { owner?: string; cwd?: string; conversationId?: string; sessionId?: string; model?: string; refresh?: boolean; includeManagedOpenCode?: boolean } = {}) {
        // Resolve scope before provider I/O. Never reveal or configure another owner's session.
        let session: Session | undefined;
        if (scope.sessionId) { session = this.get(scope.sessionId, scope.owner || ''); if (session.backend !== backend) throw new Error('Agent backend mismatch'); }
        const cwd = scope.cwd ? canonicalRoot(scope.cwd) : undefined;
        if (scope.conversationId && !/^[\w-]{1,160}$/.test(scope.conversationId)) throw new Error('Invalid conversation ID');
        let adapter: HarnessAdapter | undefined;
        try {
            adapter = this.adapterFor(backend);
            if (scope.refresh) { this.clearCapabilities(backend); adapter.refreshCapabilities?.(); }
            const account = await this.capability(backend, 'account/read');
            let result: any = {}, modelsError: string | undefined;
            try { result = AGENT_CLI[backend as Backend].protocol === 'acp' ? await adapter.call('model/list', { limit: 100, cwd, threadId: session?.threadId,
                // Qoder reports missing authorization in session/new, even when initialize succeeded.
                catalogKey: scope.owner && scope.conversationId ? scope.owner + ':' + scope.conversationId
                    : backend === 'qodercn' && !session ? (scope.owner || '') + ':@setup' : undefined,
                ...(backend === 'opencode' ? { routeModel: session?.model, includeManagedOpenCode: scope.includeManagedOpenCode } : {}),
                readOnly: !!session && (session.archived || ACTIVE.has(session.status)
                    || (backend === 'opencode' && session.aichatContext && !this.loaded.has(session.id))),
                model: session && (session.archived || ACTIVE.has(session.status)) ? undefined : scope.model }) : await this.capability(backend, 'model/list'); }
            catch (error) { modelsError = (error as Error).message; }
            modelsError ||= result.modelsError;
            const loginRequired = !!modelsError && acpLoginRequired(backend, modelsError);
            const authenticated = loginRequired ? false : account.authUnknown ? null : !!account.account || account.requiresOpenaiAuth === false;
            return { name: AGENT_CLI[backend as Backend]?.name, protocol: AGENT_CLI[backend as Backend]?.protocol, installUrl: AGENT_CLI[backend as Backend]?.installUrl, ...(backend === 'trae' ? { aichatContext: false, executionMode: 'one-shot', supportedModes: ['craft'] } : {}), probe: account.probe || 'protocol', account: loginRequired ? undefined : agentAccountDisplay(account.account), available: true, cli: adapter.cliInfo?.(), authenticated, authState: authenticated === null ? 'unknown' : authenticated ? 'verified' : 'required', models: bounded(result.data || []), ...agentApprovalCapabilities(backend), ...(modelsError ? { modelsError } : {}) };
        } catch (error) { return { name: AGENT_CLI[backend as Backend]?.name, protocol: AGENT_CLI[backend as Backend]?.protocol, installUrl: AGENT_CLI[backend as Backend]?.installUrl, ...(backend === 'trae' ? { aichatContext: false, executionMode: 'one-shot', supportedModes: ['craft'] } : {}), available: false, cli: adapter?.cliInfo?.(), authenticated: false, models: [], error: (error as Error).message }; }
    }
    async login(backend: string = 'codex') {
        this.clearCapabilities(backend);
        if (backend !== 'codex') { this.adapterFor(backend); return { command: AGENT_CLI[backend as Backend].login, message: backend === 'trae' ? 'Configure trae_config.yaml or TRAE_CONFIG_FILE with your model provider and API key, then reconnect. Trae Agent has no CLI account login.' : 'Run this command in your terminal to sign in, then reconnect.' }; }
        const result = await this.adapterFor(backend).call('account/login/start', { type: 'chatgpt' });
        if (typeof result.authUrl !== 'string' || !result.authUrl.startsWith('https://')) throw new Error('Codex did not return a browser login URL');
        return { url: result.authUrl };
    }
    list(owner: string, offset = 0, limit = 100) { return [...this.sessions.values()].filter(s => s.owner === owner && !s.removed).slice(offset, offset + limit).map(s => this.view(s, false)); }
    async nativeCatalog(owner: string, cursor?: string, backend: Backend = 'codex') {
        const result = await this.adapterFor(backend).call('thread/list', {limit: 100, sortKey: 'updated_at', archived: false, modelProviders: [], sourceKinds: ['cli', 'vscode', 'exec', 'appServer'], ...(cursor ? {cursor} : {})});
        const sessions = (result.data || []).filter((thread: any) => typeof thread.id === 'string'
            && ![...this.sessions.values()].some(s => nativeBackendKey(s.backend) === nativeBackendKey(backend) && s.threadId === thread.id && s.owner !== owner)).map((thread: any) => ({
                backend, threadId: thread.id, title: nativeTitle(thread, backend),
                workspace: path.basename(String(thread.cwd || '')), updatedAt: Number(thread.updatedAt) * 1000 || 0,
                busy: thread.status?.type === 'active',
            }));
        return {sessions, nextCursor: result.nextCursor || null};
    }
    async nativeSession(owner: string, threadId: string, backend: Backend = 'codex'): Promise<any> {
        const key = nativeBackendKey(backend) + ':' + threadId;
        const pending = this.attaching.get(key);
        if (pending) { await pending; return this.attachNativeSession(owner, threadId, backend); }
        const task = this.attachNativeSession(owner, threadId, backend); this.attaching.set(key, task);
        try { return await task; } finally { if (this.attaching.get(key) === task) this.attaching.delete(key); }
    }
    private async attachNativeSession(owner: string, threadId: string, backend: Backend): Promise<any> {
        if (!/^[a-zA-Z0-9_-]{1,160}$/.test(threadId)) throw new Error('Invalid native thread ID');
        const existing = [...this.sessions.values()].find(s => nativeBackendKey(s.backend) === nativeBackendKey(backend) && s.threadId === threadId);
        if (existing) {
            if (existing.owner !== owner || existing.removed || !existing.native) throw new Error('Native session unavailable');
            return this.read(existing.id, owner);
        }
        const result = await this.adapterFor(backend).call(backend === 'codex' ? 'thread/read' : 'thread/native/read', {threadId, includeTurns: true});
        const thread = result.thread;
        if (thread?.id !== threadId) throw new Error('Native thread unavailable');
        // Recheck after I/O so concurrent opens cannot attach the same thread twice.
        if ([...this.sessions.values()].some(s => nativeBackendKey(s.backend) === nativeBackendKey(backend) && s.threadId === threadId)) return this.attachNativeSession(owner, threadId, backend);
        if (this.sessions.size >= 1000) throw new Error('Agent session limit reached');
        const s: Session = {native: true, backend, id: randomUUID(), owner, conversationId: 'native-' + backend + '-' + threadId,
            threadId, title: nativeTitle(thread, backend), roots: [canonicalRoot(thread.cwd)], worktrees: [],
            archived: false, removed: false, mode: 'ask', status: 'idle', cursor: 0, items: [], pending: [], submissions: {}, events: [], updatedAt: Number(thread.updatedAt) * 1000 || Date.now()};
        this.sessions.set(s.id, s);
        if (backend === 'codex') s.nativeWorkspace = await codexWorkspace(thread, s.roots[0]);
        this.refreshNative(s, thread); this.save(); return this.view(s);
    }
    private refreshNative(s: Session, thread: any) {
        if (thread.id === s.threadId && s.title.startsWith(AICHAT_CONTEXT_PREFIX)) s.title = nativeTitle(thread, s.backend as Backend);
        s.items = (thread.turns || []).flatMap((turn: any) => turn.items || []).slice(-2000).map((item: any) => bounded(visibleItem(item)));
        s.externalBusy = thread.status?.type === 'active';
    }
    async create(owner: string, input: any) {
        if (typeof input.conversationId !== 'string' || !/^[\w-]{1,160}$/.test(input.conversationId)) throw new Error('Conversation ID required');
        const backend = input.backend || 'codex'; this.adapterFor(backend);
        agentApprovalMode(input.approvalMode, backend);
        const existing = [...this.sessions.values()].find(s => s.owner === owner && s.conversationId === input.conversationId && s.backend === backend && !s.removed);
        if (existing) return this.view(existing);
        const key = owner + backend + input.conversationId;
        if (this.creating.has(key)) return this.creating.get(key);
        const task = this.createNew(owner, input); this.creating.set(key, task);
        try { return await task; } finally { this.creating.delete(key); }
    }
    private async createNew(owner: string, input: any) {
        const aichatContext = input.contextVersion === 1;
        if (aichatContext && !this.toolBridge.has(owner, input.conversationId)) throw new Error('Register AIChat tool context before creating a session');
        if (aichatContext && (!input.roots?.length || input.cloudPrimary)) {
            const cwd = path.join(path.dirname(this.file), 'agent-workspaces', owner, input.conversationId);
            fs.mkdirSync(cwd, { recursive: true });
            input = { ...input, roots: [cwd, ...(input.roots || [])], rootNames: ['CLI temporary runtime', ...(input.rootNames || [])] };
        }
        if (!Array.isArray(input.roots) || !input.roots.length || input.roots.length > 16) throw new Error('Select 1–16 local workspace folders');
        if ([...this.sessions.values()].filter(s => !s.removed).length >= 1000) throw new Error('Agent session limit reached');
        const roots = [...new Set<string>(input.roots.map((p: any) => canonicalRoot(String(p))))];
        const rootNames = roots.map(root => {
            const index = input.roots.findIndex((r: string) => canonicalRoot(r) === root);
            return String(input.rootNames?.[index] || path.basename(root)).replace(/[\r\n]/g, ' ').slice(0, 200);
        });
        const worktrees = roots.map(root => {
            try { return canonicalRoot(execFileSync('git', ['-C', root, 'rev-parse', '--show-toplevel'], { encoding: 'utf8', windowsHide: true, timeout: 3000, stdio: ['ignore', 'pipe', 'ignore'] }).trim()); }
            catch { return root; }
        });
        const backend: Backend = input.backend || 'codex';
        const bridgeOptions = aichatContext ? await this.bridgeOptions(owner, input.conversationId, backend) : {};
        const approvalMode = agentApprovalMode(input.approvalMode, backend);
        const mode = agentMode(input.mode), { sandbox, approvalPolicy } = agentAccess(mode, approvalMode, roots, backend);
        const accessConfig = sandbox === 'workspace-write' ? { config: { ...(bridgeOptions as any).config,
            sandbox_workspace_write: { writable_roots: roots, network_access: false } } } : {};
        const result = await this.adapterFor(backend).call('thread/start', { cwd: roots[0], roots, catalogKey: owner + ':' + input.conversationId, ...bridgeOptions, ...accessConfig, sandbox, approvalPolicy, ...(input.model ? { model: String(input.model) } : {}) });
        if (!result.thread?.id) throw new Error('Incompatible agent provider: no thread ID');
        const s: Session = { backend, id: randomUUID(), owner, conversationId: input.conversationId, threadId: result.thread.id, roots, rootNames, worktrees, sandboxPolicy: result.sandbox, title: AGENT_CLI[backend].name, model: input.model, archived: false, removed: false, status: 'idle', cursor: 0, items: [], pending: [], submissions: {}, events: [], updatedAt: Date.now(), ...(aichatContext ? { aichatContext: true } : {}) };
        s.mode = mode; s.approvalMode = approvalMode;
        this.sessions.set(s.id, s); this.loaded.add(s.id); this.emit(s); return this.view(s);
    }
    revokeContext(owner: string) {
        this.toolBridge.revoke(owner); this.workspaceFiles.revoke(owner);
        for (const session of this.sessions.values()) if (session.owner === owner && session.aichatContext) {
            this.cancelTurnApproval(session); this.loaded.delete(session.id);
        }
    }
    private async bridgeOptions(owner: string, conversationId: string, backend: string) {
        const server = await this.toolBridge.descriptor(owner, conversationId);
        const instructions = 'AIChat context is supplied in the versioned aichat_context block each turn. Discover tools through keepwork_aichat. Preserve your native instructions.';
        if (backend === 'codex') return { developerInstructions: instructions, config: { mcp_servers: { keepwork_aichat: { command: server.command, args: server.args, env: Object.fromEntries(server.env.map(e => [e.name, e.value])) } } } };
        return { mcpServers: [server], aichatInstructions: instructions };
    }
    private async load(s: Session) {
        if (this.loaded.has(s.id)) return;
        if (this.loading.has(s.id)) return this.loading.get(s.id);
        const task = (async () => {
            verifyRoots(s.roots);
            if (s.aichatContext && !this.toolBridge.has(s.owner, s.conversationId)) {
                const result = await this.forSession(s).call('thread/read', { threadId: s.threadId, includeTurns: true });
                s.items = (result.thread?.turns || []).flatMap((turn: any) => turn.items || []).slice(-2000).map((item: any) => bounded(visibleItem(item)));
                return; // History is readable without restoring a capability or resuming execution.
            }
            const bridgeOptions = s.aichatContext && !s.archived ? await this.bridgeOptions(s.owner, s.conversationId, s.backend) : {};
            const access = agentAccess(agentMode(s.mode), s.approvalMode, s.roots, s.backend);
            const accessConfig = access.sandbox === 'workspace-write' ? { config: { ...(bridgeOptions as any).config,
                sandbox_workspace_write: { writable_roots: s.roots, network_access: false } } } : {};
            const result = await this.forSession(s).call(s.archived ? 'thread/read' : 'thread/resume', { threadId: s.threadId, cwd: s.roots[0], includeTurns: true, ...bridgeOptions,
                ...(s.backend === 'opencode' ? { routeModel: s.model } : {}),
                ...(!s.archived ? { ...accessConfig, sandbox: access.sandbox, approvalPolicy: access.approvalPolicy } : {}) });
            if (result.sandbox) s.sandboxPolicy = result.sandbox;
            s.items = (result.thread?.turns || []).flatMap((turn: any) => turn.items || []).slice(-2000).map((item: any) => bounded(visibleItem(item)));
            this.loaded.add(s.id); this.emit(s);
        })();
        this.loading.set(s.id, task);
        try { await task; } finally { this.loading.delete(s.id); }
    }
    async read(id: string, owner: string) {
        const s = this.get(id, owner);
        if (isRetiredAgentBackend(s.backend)) {
            // Retired sessions have only their local ACP cache. Never resume with a different provider.
            if (!this.loaded.has(id) && /^[\w-]{1,160}$/.test(s.threadId)) {
                try {
                    const directory = this.file + '.' + s.backend;
                    const file = path.join(directory, s.threadId + '.json');
                    const stat = fs.lstatSync(file);
                    if (!fs.lstatSync(directory).isDirectory() || !stat.isFile() || stat.size > 16 * 1024 * 1024) return this.view(s);
                    const thread = JSON.parse(fs.readFileSync(file, 'utf8'));
                    s.items = thread.turns.flatMap((turn: any) => turn.items || []).slice(-2000).map((item: any) => bounded(visibleItem(item)));
                    this.loaded.add(id);
                } catch { /* Still expose session metadata if the local cache is missing. */ }
            }
            return this.view(s);
        }
        if (s.native && !ACTIVE.has(s.status)) {
            const result = await this.forSession(s).call(s.backend === 'codex' ? 'thread/read' : 'thread/native/read', {threadId: s.threadId, includeTurns: true});
            if (s.backend === 'codex') s.nativeWorkspace = await codexWorkspace(result.thread, s.roots[0]);
            this.refreshNative(s, result.thread || {});
            return this.view(s);
        }
        await this.load(s);
        if (s.status === 'uncertain') {
            const result = await this.forSession(s).call('thread/read', { threadId: s.threadId, includeTurns: true });
            const turns = result.thread?.turns || [], last = turns[turns.length - 1];
            if (result.thread?.status?.type === 'active') s.status = 'running';
            else if (last && last.id === s.turnId && ['completed','failed','interrupted'].includes(last.status)) s.status = last.status;
            if (s.status !== 'uncertain' && s.turnId) {
                const submission = Object.values(s.submissions).at(-1);
                if (submission?.state === 'unknown') { submission.state = 'accepted'; submission.turnId = s.turnId; }
            }
            // Unknown acceptance remains locked until a definitive provider event or restart.
            this.emit(s);
        }
        return this.view(s);
    }
    async turn(id: string, owner: string, input: any) {
        const s = this.get(id, owner);
        if (input.contextVersion === 1 && !s.aichatContext) throw new Error('This older CLI session has no AIChat MCP connection; start a new chat to enable context and tools');
        if (!/^[\w-]{1,160}$/.test(input.requestId || '')) throw new Error('requestId required');
        if (s.submissions[input.requestId]) return { submission: s.submissions[input.requestId], session: this.view(s) };
        if (isRetiredAgentBackend(s.backend)) throw new Error(RETIRED_BACKEND_ERRORS[s.backend]);
        if (typeof input.text !== 'string' || !input.text.trim() || input.text.length > 200000) throw new Error('Text required (maximum 200000 characters)');
        if (s.archived || s.externalBusy || ACTIVE.has(s.status)) throw new Error('Session is archived or already running');
        const images = agentImageParts(s.backend, input.images);
        const mode = agentMode(input.mode ?? s.mode);
        const approvalMode = input.approvalMode === undefined ? s.approvalMode : agentApprovalMode(input.approvalMode, s.backend);
        verifyRoots(s.roots);
        const context = s.aichatContext ? this.toolBridge.context(owner, s.conversationId) : null;
        const text = context ? `<aichat_context revision="${context.revision.replace(/[^\w-]/g, '')}">\n${context.instructions}\n</aichat_context>\n<aichat_user_message>\n${input.text}` : workspacePrompt(input.text, s.roots, s.rootNames);
        const overlapping = [...this.sessions.values()].filter(other => other.id !== id && !other.removed && ACTIVE.has(other.status)
            && (s.roots.some(a => other.roots.some(b => overlap(a,b))) || s.worktrees.some(a => other.worktrees.includes(a))));
        // Overlap is advisory. Only expose session identities belonging to this owner.
        const warnings = overlapping.length ? [{ code: 'workspace_overlap',
            sessions: overlapping.filter(other => other.owner === owner).slice(0, 10).map(other => ({ id: other.id, title: other.title.slice(0, 160) })),
        }] : [];
        // Claim before the first await, including resume/config lookup.
        s.mode = mode; s.approvalMode = approvalMode; s.status = 'starting'; s.error = ''; s.retrying = false; s.turnId = undefined;
        if (Object.keys(s.submissions).length > 500) s.submissions = Object.fromEntries(Object.entries(s.submissions).slice(-250));
        s.submissions[input.requestId] = { state: 'starting' }; this.emit(s);
        if (approvalMode === 'app' && ['trae', 'gemini'].includes(s.backend)) {
            const gateId = 'turn:' + input.requestId;
            const binding = s.aichatContext ? this.contextMarker(s) : undefined;
            this.turnApprovals.set(s.id, { requestId: input.requestId,
                execute: () => this.executeTurn(s, input, text, images, context, warnings, binding) });
            s.pending.push({ id: gateId, method: 'item/commandExecution/requestApproval', params: {
                threadId: s.threadId, requestId: input.requestId, requiresUserDecision: true, approvalScope: 'turn',
                availableDecisions: ['accept', 'decline', 'cancel'],
                command: `${AGENT_CLI[s.backend].name}: approve the entire turn in ${s.roots.join(', ')}. Once approved, this CLI may run all its native tools without further App prompts.`,
            } });
            s.submissions[input.requestId] = { state: 'accepted' }; s.status = 'waiting'; this.emit(s);
            return { submission: s.submissions[input.requestId], session: this.view(s), warnings };
        }
        return this.executeTurn(s, input, text, images, context, warnings);
    }
    private contextMarker(s: Session) {
        const binding = this.toolBridge.snapshot(s.owner, s.conversationId) as any;
        return JSON.stringify([binding.pageId, binding.generation, binding.revision]);
    }
    private async executeTurn(s: Session, input: any, text: string, images: any[], context: any, warnings: any[], binding?: string) {
        const { mode, approvalMode } = s;
        let dispatched = false;
        try {
            verifyRoots(s.roots);
            if (s.aichatContext && !this.toolBridge.has(s.owner, s.conversationId)) throw new Error('Reconnect AIChat context before execution');
            if (binding !== undefined && binding !== this.contextMarker(s)) throw new Error('AIChat context changed while awaiting approval; submit a new request');
            await this.load(s);
            const configured = await this.forSession(s).call('thread/mode/set', { threadId: s.threadId, mode, approvalMode, model: input.model || s.model, effort: input.effort });
            s.nativePlan = mode === 'plan' && configured?.nativePlan === true;
            const { sandboxPolicy, approvalPolicy } = agentAccess(agentMode(mode), approvalMode, s.roots, s.backend);
            const prompt = mode === 'plan' && !s.nativePlan ? (context
                ? text.replace('\n</aichat_context>', PLAN_FALLBACK + '\n</aichat_context>')
                : PLAN_FALLBACK + text) : text;
            if (binding !== undefined && (!this.toolBridge.has(s.owner, s.conversationId) || binding !== this.contextMarker(s)))
                throw new Error('AIChat context changed while awaiting approval; submit a new request');
            verifyRoots(s.roots);
            dispatched = true;
            const result = await this.forSession(s).call('turn/start', { threadId: s.threadId, input: [{ type: 'text', text: prompt }, ...images], cwd: s.roots[0], sandboxPolicy, approvalPolicy, ...(input.model ? { model: input.model } : {}), ...(input.effort ? { effort: input.effort } : {}), ...configured?.turnOverrides, ...(approvalMode ? { sandboxPolicy, approvalPolicy } : {}) });
            s.turnId = result.turn?.id; s.model = input.model || s.model; s.effort = input.effort;
            s.submissions[input.requestId] = { state: 'accepted', turnId: s.turnId };
            if (s.status === 'starting') s.status = 'running';
            this.emit(s); return { submission: s.submissions[input.requestId], session: this.view(s), warnings };
        } catch (error) {
            const unknown = dispatched && !(error as any).rpcRejected;
            s.submissions[input.requestId].state = unknown ? 'unknown' : 'rejected';
            s.status = unknown ? (s.status === 'interrupted' ? 'interrupted' : 'uncertain') : 'error'; s.error = (error as Error).message;
            this.emit(s); throw Object.assign(error as Error, { acceptanceUnknown: unknown });
        }
    }
    async interrupt(id: string, owner: string) {
        const s = this.get(id, owner);
        if (this.turnApprovals.has(s.id)) { this.cancelTurnApproval(s); return this.view(s); }
        if (s.status === 'starting' && !s.turnId) throw new Error('Turn is starting; retry Stop shortly');
        if (s.aichatContext) this.toolBridge.cancel(owner, s.conversationId);
        if (ACTIVE.has(s.status) && s.turnId) await this.forSession(s).call('turn/interrupt', { threadId: s.threadId, turnId: s.turnId });
        return this.view(s);
    }
    private cancelTurnApproval(s: Session) {
        const gate = this.turnApprovals.get(s.id);
        if (!gate) return;
        this.turnApprovals.delete(s.id); s.pending = []; s.status = 'interrupted';
        s.submissions[gate.requestId] = { state: 'rejected' }; this.emit(s);
    }
    async update(id: string, owner: string, input: any) {
        const s = this.get(id, owner);
        if (s.archived && input.archived === false) {
            await this.forSession(s).call('thread/unarchive', { threadId: s.threadId }); s.archived = false; this.loaded.delete(s.id);
        }
        if (typeof input.title === 'string') {
            const title = input.title.trim().slice(0, 200); if (!title) throw new Error('Title required');
            await this.forSession(s).call('thread/name/set', { threadId: s.threadId, name: title }); s.title = title;
        }
        if (typeof input.archived === 'boolean' || input.remove === true) {
            const archive = input.remove === true || input.archived;
            if (ACTIVE.has(s.status)) {
                await this.interrupt(id, owner);
                // Wait for the provider's completion event before releasing workspace ownership.
                const deadline = Date.now() + 5000;
                while (ACTIVE.has(s.status) && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 50));
                if (ACTIVE.has(s.status)) throw new Error('CLI has not confirmed interruption; retry archive/removal after it stops');
            }
            if (archive) await this.forSession(s).call('thread/archive', { threadId: s.threadId });
            s.archived = !!archive; s.removed = input.remove === true;
            if (archive) { this.loaded.delete(s.id); this.autoApproval.delete(s.id); }
        }
        this.emit(s); return this.view(s);
    }
    configureAutoApproval(id: string, owner: string, enabled: boolean) {
        const s = this.get(id, owner);
        if (!enabled) { this.autoApproval.delete(id); return; }
        if (s.approvalMode) throw Error('Independent approval cannot be overridden by automatic approval');
        if (s.mode === 'plan') throw Error('Plan sessions cannot auto-approve operations');
        this.autoApproval.add(id);
        for (const request of [...s.pending]) {
            if (canAutoApprove(request)) this.respond(id, owner, { id: request.id, decision: 'accept' });
        }
    }
    respond(id: string, owner: string, input: any) {
        const s = this.get(id, owner), p = s.pending.find(p => String(p.id) === String(input.id));
        if (!p) throw new Error('Request expired or already answered');
        let result: any;
        if (p.method === 'item/tool/requestUserInput') {
            const answers: any = {};
            for (const q of p.params.questions || []) {
                const answer = input.answers?.[q.id];
                if (typeof answer !== 'string' || answer.length > 10000) throw new Error('Answer required');
                answers[q.id] = { answers: [answer] };
            }
            result = { answers };
        } else if (p.method === 'item/permissions/requestApproval') {
            if (typeof input.decision !== 'string' || !['accept','decline','cancel'].includes(input.decision)) throw Error('Invalid permission decision');
            result = { permissions: input.decision === 'accept' ? p.params.permissions : {}, scope: 'turn' };
        } else {
            result = { decision: approvalDecision(s.backend, p, input.decision) };
        }
        const gate = this.turnApprovals.get(s.id);
        if (gate && p.id === 'turn:' + gate.requestId) {
            if (result.decision !== 'accept') { this.cancelTurnApproval(s); return this.view(s); }
            // Consume the authorization synchronously before any provider I/O.
            this.turnApprovals.delete(s.id); s.pending = s.pending.filter(x => x !== p); s.status = 'starting'; this.emit(s);
            void gate.execute().catch(() => { /* executeTurn publishes a definite error or uncertain receipt. */ });
            return this.view(s);
        }
        this.forSession(s).respond(p.id, result); s.pending = s.pending.filter(x => x !== p); s.status = s.pending.length ? 'waiting' : 'running'; this.emit(s); return this.view(s);
    }
    subscribe(id: string, owner: string, listener: (event: any) => void) {
        const s = this.get(id, owner);
        let set = this.listeners.get(id); if (!set) this.listeners.set(id, set = new Set());
        if (set.size >= 8) throw new Error('Too many session viewers');
        set.add(listener); listener({ cursor: s.cursor, session: this.view(s) });
        return () => { set!.delete(listener); if (!set!.size) this.listeners.delete(id); };
    }
    private find(params: any, backend: string) { return [...this.sessions.values()].find(s => s.backend === backend && s.threadId === (params.threadId || params.thread?.id)); }
    private request(message: any, backend: string) {
        const s = this.find(message.params || {}, backend);
        if (!s || s.pending.length >= 32 || !RESPONDABLE.has(message.method)) {
            // Unknown interactive requests cannot hang or silently gain privileges.
            this.adapterFor(backend).respond(message.id, message.method === 'item/tool/call' ? { success: false, contentItems: [] } : { decision: 'decline' }); return;
        }
        const explicitApproval = !!s.approvalMode;
        if (s.backend !== 'codex' && usesToolApproval(s.approvalMode)) {
            const decision = toolApprovalDecision(s.approvalMode!, message);
            // Ask/Plan restrictions still take precedence over automatic approval.
            if (decision && !(decision === 'accept' && s.mode !== 'craft' && message.params?.approvalKind !== 'read')) {
                this.forSession(s).respond(message.id, message.method === 'item/permissions/requestApproval'
                    ? { permissions: decision === 'accept' ? message.params?.permissions || {} : {}, scope: 'turn' }
                    : { decision });
                return;
            }
        }
        const readOnly = s.backend === 'codex' && explicitApproval && (s.approvalMode === 'read-only' || s.mode !== 'craft');
        if (readOnly && message.method !== 'item/tool/requestUserInput') {
            this.forSession(s).respond(message.id, message.method === 'item/permissions/requestApproval'
                ? { permissions: {}, scope: 'turn' }
                : { decision: message.method === 'item/commandExecution/requestApproval' && message.params?.readOnly === true && !message.params?.requiresUserDecision ? 'accept' : 'decline' });
            return;
        }
        if ((!explicitApproval && this.autoApproval.has(s.id) || explicitApproval && s.approvalMode === 'never' && s.mode === 'craft') && canAutoApprove(message)) {
            this.forSession(s).respond(message.id, message.method === 'item/permissions/requestApproval'
                ? { permissions: message.params?.permissions || {}, scope: 'turn' }
                : { decision: 'accept' });
            return;
        }
        // AIChat sessions default to Full access across all adapters. ACP and
        // Claude can still request tool approval despite approvalPolicy=never.
        // Actual questions remain interactive; unknown requests stay rejected.
        if (!explicitApproval && agentMode(s.mode) === 'craft' && canAutoApprove(message)) {
            this.forSession(s).respond(message.id, message.method === 'item/permissions/requestApproval'
                ? { permissions: message.params?.permissions || {}, scope: 'turn' }
                : { decision: 'accept' });
            return;
        }
        if (s.mode === 'plan' && message.method !== 'item/tool/requestUserInput') {
            this.forSession(s).respond(message.id, message.method === 'item/permissions/requestApproval'
                ? { permissions: {}, scope: 'turn' } : { decision: message.params?.readOnly === true && !message.params?.requiresUserDecision ? 'accept' : 'decline' });
            return;
        }
        s.pending.push(bounded(message)); s.status = 'waiting'; this.emit(s);
    }
    private notification(message: any, backend: string) {
        if (['account/updated', 'account/login/completed'].includes(message.method)) { this.clearCapabilities(backend); this.adapterFor(backend).refreshCapabilities?.(); }
        if (message.method === 'model/updated') this.clearCapabilities(backend, true);
        const p = message.params || {}, s = this.find(p, backend); if (!s) return;
        if (s.retrying && (message.method === 'turn/started' || message.method === 'item/started' || message.method === 'item/completed' || isItemDelta(message.method))) {
            s.retrying = false; s.error = '';
        }
        if (message.method === 'turn/started') {
            s.turnId = p.turn?.id; s.status = 'running';
            const last = Object.values(s.submissions).at(-1);
            if (last && ['starting', 'unknown'].includes(last.state)) { last.state = 'accepted'; last.turnId = s.turnId; }
        }
        if (message.method === 'turn/completed') { s.status = p.turn?.status || 'completed'; s.pending = []; s.retrying = false; s.error = p.turn?.error?.message || ''; }
        if (message.method === 'error') { s.retrying = !!p.willRetry; s.status = p.willRetry ? (s.pending.length ? 'waiting' : 'running') : 'error'; s.error = p.error?.message || 'Codex error'; }
        if (message.method === 'serverRequest/resolved') s.pending = s.pending.filter(x => String(x.id) !== String(p.requestId));
        if (message.method === 'item/started' || message.method === 'item/completed') {
            const item = bounded(visibleItem(p.item)); if (item?.id) {
                const index = s.items.findIndex(i => i.id === item.id);
                if (index < 0) s.items.push(item); else s.items[index] = mergeStreamItem(s.items[index], item);
                s.items = s.items.slice(-2000);
            }
        }
        if (isItemDelta(message.method) || message.method === 'item/reasoning/summaryPartAdded') {
            applyItemDelta(s.items, message.method, p);
            s.items = s.items.slice(-2000);
        }
        this.emit(s, isItemDelta(message.method));
    }
    close() {
        this.autoApproval.clear();
        this.toolBridge.close();
        this.closing = true;
        this.capabilities.clear();
        for (const s of this.sessions.values()) { if (ACTIVE.has(s.status)) s.status = 'interrupted'; s.pending = []; }
        if (this.sessions.size) this.save();
        for (const timer of this.flushTimers.values()) clearTimeout(timer);
        this.flushTimers.clear();
        for (const listeners of this.listeners.values()) for (const listener of listeners) listener({ closed: true });
        this.turnApprovals.clear();
        this.listeners.clear(); for (const adapter of Object.values(this.adapters)) adapter.close();
    }
}
