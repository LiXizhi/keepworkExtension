'use strict';

const MAX_COMPACT_BYTES = 60 * 1024;
const MAX_LIVE_SUMMARY_BYTES = 1024;
const MAX_MESSAGES = 24;
const MAX_TEXT_CHARS = 1800;
const MAX_TOOL_PREVIEW_CHARS = 360;
const MAX_PENDING_DETAIL_CHARS = 600;

const BACKEND_LABELS = Object.freeze({
    codex: 'Codex',
    gemini: 'Antigravity',
    claude: 'Claude Code',
    deepseek: 'DeepSeek',
    qwen: 'Qwen Code',
    kimi: 'Kimi CLI',
    cursor: 'Cursor',
    opencode: 'OpenCode',
    trae: 'Trae',
    copilot: 'Copilot',
    workbuddy: 'WorkBuddy',
    codebuddy: 'CodeBuddy',
});

const ROLE_NAMES = Object.freeze({
    gpt: '小龙女',
    gemini: '哈基米',
    claude: '圣女果',
    deepseek: '大肥鱼',
    qwen: '千金金',
    kimi: '小狐狸',
    glm: '嘎拉吗',
    minimax: '小田螺',
    grok: '大小姐',
});

const SAFE_ACTION_HEADLINES = Object.freeze({
    testing: '正在运行测试',
    review: '正在检查代码',
    deployment: '正在构建部署',
    writing: '正在编写文档',
    editing: '正在润色文稿',
    research: '正在检索资料',
    coding: '正在编写与执行',
    debugging: '正在排查与调试',
    'version-control': '正在处理版本控制',
    profiling: '正在性能分析',
    'database-query': '正在查询数据库',
    design: '正在调整界面设计',
    'interface-prototype': '正在构建交互原型',
    slides: '正在制作演示文稿',
    spreadsheet: '正在处理表格数据',
    localization: '正在处理多语言配置',
    'api-documentation': '正在编写接口文档',
    video: '正在处理视频素材',
    'audio-mixing': '正在处理音频素材',
    retouching: '正在处理图像资源',
    analysis: '正在数据分析',
    scheduling: '正在安排日程',
    email: '正在处理邮件',
    summarizing: '正在整理摘要',
});

function backendDisplayName(backendId) {
    const key = String(backendId || '').trim();
    return BACKEND_LABELS[key] || key || 'Agent';
}

function roleDisplayName(roleId, roleRoutes) {
    const key = String(roleId || '').trim();
    if (roleRoutes && roleRoutes[key] && roleRoutes[key].name) {
        return String(roleRoutes[key].name);
    }
    return ROLE_NAMES[key] || (key ? key : 'AI 桌宠');
}

function truncate(value, limit) {
    const str = String(value == null ? '' : value);
    if (str.length <= limit) return { text: str, truncated: false };
    return { text: str.slice(0, Math.max(0, limit - 1)) + '…', truncated: true };
}

function extractUserText(item) {
    if (typeof item.text === 'string' && item.text.trim()) {
        return item.text;
    }
    if (Array.isArray(item.content)) {
        const parts = [];
        for (const part of item.content) {
            if (typeof part === 'string') parts.push(part);
            else if (part && typeof part.text === 'string') parts.push(part.text);
        }
        return parts.join('\n');
    }
    return '';
}

function extractAssistantText(item) {
    if (typeof item.text === 'string') return item.text;
    if (Array.isArray(item.content)) {
        return item.content
            .map((part) => (typeof part === 'string' ? part : (part && typeof part.text === 'string' ? part.text : '')))
            .filter(Boolean)
            .join('\n');
    }
    return '';
}

function toolPaths(item) {
    const paths = [];
    const changes = item && item.changes;
    if (Array.isArray(changes)) {
        for (const entry of changes) {
            if (typeof entry === 'string') paths.push(entry);
            else if (entry && typeof entry.path === 'string') paths.push(entry.path);
            else if (entry && typeof entry.uri === 'string') paths.push(entry.uri);
        }
    }
    return paths;
}

function inferToolAction(item) {
    if (!item || typeof item !== 'object') return null;
    const type = String(item.type || '');
    if (type === 'commandExecution') {
        const cmd = String(item.command || item.tool || '');
        if (/\b(test|pytest|vitest|jest|mocha|cargo\s+test|gradle.*check|npm\s+test|node\s+--test)\b/i.test(cmd)) {
            return { action: 'testing', pose: 'working', summary: truncate(`正在测试: ${cmd}`, 72).text };
        }
        if (/\b(git\s+diff|review|lint|eslint|clippy|checkstyle)\b/i.test(cmd)) {
            return { action: 'review', pose: 'working', summary: truncate(`正在检查: ${cmd}`, 72).text };
        }
        if (/\bgit\s+(status|commit|push|pull|fetch|branch|checkout|switch|merge|rebase|log|cherry-pick|stash)\b/i.test(cmd)) {
            return { action: 'version-control', pose: 'working', summary: truncate(`正在版本控制: ${cmd}`, 72).text };
        }
        if (/\b(lldb|gdb|strace|debug|breakpoint|stacktrace)\b/i.test(cmd)) {
            return { action: 'debugging', pose: 'working', summary: truncate(`正在调试: ${cmd}`, 72).text };
        }
        if (/\b(bench|perf|hyperfine|flamegraph|profile|pprof)\b/i.test(cmd)) {
            return { action: 'profiling', pose: 'working', summary: truncate(`正在性能分析: ${cmd}`, 72).text };
        }
        if (/\b(deploy|release|publish|assemble|build|docker|kubectl|helm)\b/i.test(cmd)) {
            return { action: 'deployment', pose: 'working', summary: truncate(`正在构建: ${cmd}`, 72).text };
        }
        if (/\b(sqlite3|psql|mysql|mongosh|prisma|drizzle)\b/i.test(cmd)) {
            return { action: 'database-query', pose: 'working', summary: truncate(`正在查询数据: ${cmd}`, 72).text };
        }
        if (/\b(ffmpeg|ffprobe)\b/i.test(cmd)) {
            return { action: 'video', pose: 'working', summary: truncate(`正在处理音视频: ${cmd}`, 72).text };
        }
        if (/\b(cwebp|img2webp|webpmux|magick|convert|sips)\b/i.test(cmd)) {
            return { action: 'retouching', pose: 'working', summary: truncate(`正在处理图像: ${cmd}`, 72).text };
        }
        if (/\b(rg|grep|find|fd|ls|cat|head|tail|curl|wget)\b/i.test(cmd)) {
            return { action: 'research', pose: 'working', summary: truncate(`正在检索: ${cmd}`, 72).text };
        }
        return { action: 'coding', pose: 'working', summary: truncate(`正在运行: ${cmd || '命令'}`, 72).text };
    }
    if (type === 'fileChange') {
        const paths = toolPaths(item);
        const label = paths.length > 0 ? paths[0] : '文件';
        let action = 'coding';
        if (paths.length > 0) {
            if (paths.every((p) => /\.(md|txt|rst|doc|docx)$/i.test(p))) {
                action = paths.some((p) => /(api|openapi|swagger|schema)/i.test(p)) ? 'api-documentation' : 'writing';
            } else if (paths.some((p) => /\.(test|spec)\.[a-z0-9]+$|__tests__|\/tests?\//i.test(p))) {
                action = 'testing';
            } else if (paths.some((p) => /\.(css|scss|less|svg|fig)$/i.test(p))) {
                action = 'design';
            } else if (paths.some((p) => /\.(html|jsx|tsx|vue|svelte)$/i.test(p))) {
                action = 'interface-prototype';
            } else if (paths.some((p) => /\.(sql|prisma)$/i.test(p) || /migrations?\//i.test(p))) {
                action = 'database-query';
            } else if (paths.some((p) => /\.(csv|tsv|xlsx|xls)$/i.test(p))) {
                action = 'spreadsheet';
            } else if (paths.some((p) => /\.(ppt|pptx)$/i.test(p))) {
                action = 'slides';
            } else if (paths.some((p) => /(strings\.xml|locales?|i18n)/i.test(p))) {
                action = 'localization';
            } else if (paths.some((p) => /(Dockerfile|\.github\/workflows|deploy|gradle)/i.test(p))) {
                action = 'deployment';
            }
        }
        return {
            action,
            pose: 'working',
            summary: truncate(`正在修改: ${label}`, 72).text,
        };
    }
    if (type === 'mcpToolCall') {
        const name = String(item.tool || item.name || '');
        if (/^(mac_apps|mac_ui|computer_use|take_screenshot)$/i.test(name)) {
            return { action: 'interface-prototype', pose: 'working', summary: truncate(`正在操控 Mac: ${name}`, 72).text };
        }
        if (/sql|db|database|query/i.test(name)) {
            return { action: 'database-query', pose: 'working', summary: truncate(`正在查询: ${name}`, 72).text };
        }
        if (/translat|i18n|local/i.test(name)) {
            return { action: 'localization', pose: 'working', summary: truncate(`正在本地化: ${name}`, 72).text };
        }
        if (/slide|ppt|deck/i.test(name)) {
            return { action: 'slides', pose: 'working', summary: truncate(`正在处理演示稿: ${name}`, 72).text };
        }
        if (/sheet|excel|csv|table/i.test(name)) {
            return { action: 'spreadsheet', pose: 'working', summary: truncate(`正在处理表格: ${name}`, 72).text };
        }
        if (/calendar|schedule|agenda/i.test(name)) {
            return { action: 'scheduling', pose: 'working', summary: truncate(`正在安排日程: ${name}`, 72).text };
        }
        if (/mail|email/i.test(name)) {
            return { action: 'email', pose: 'working', summary: truncate(`正在处理邮件: ${name}`, 72).text };
        }
        if (/design|figma|image|draw/i.test(name)) {
            return { action: 'design', pose: 'working', summary: truncate(`正在设计: ${name}`, 72).text };
        }
        if (/summar/i.test(name)) {
            return { action: 'summarizing', pose: 'working', summary: truncate(`正在汇总: ${name}`, 72).text };
        }
        if (/analy|stat|chart|metric/i.test(name)) {
            return { action: 'analysis', pose: 'working', summary: truncate(`正在分析: ${name}`, 72).text };
        }
        if (/read|grep|search|list|find|fetch|web|browse|inspect/i.test(name)) {
            return { action: 'research', pose: 'working', summary: truncate(`正在检索: ${name}`, 72).text };
        }
        if (/write|edit|patch|create/i.test(name)) {
            return { action: 'writing', pose: 'working', summary: truncate(`正在写入: ${name}`, 72).text };
        }
        return { action: 'coding', pose: 'working', summary: truncate(`正在调用: ${name || '工具'}`, 72).text };
    }
    return null;
}

function progressState(raw) {
    if (!raw || !['normal', 'delayed', 'recovering', 'partial'].includes(raw.state)) return null;
    return {
        state: raw.state,
        ...(raw.reason === 'EVENT_BACKLOG' ? { reason: raw.reason } : {}),
        recoverable: raw.recoverable === true,
    };
}

function inferWorkHint(status, items, errorText, progressSync, hasPending = false) {
    const hint = (pose, summary, action = '') => ({ action, pose, summary });
    switch (status) {
        case 'completed': return hint('happy', '任务已完成');
        case 'idle': return hint('idle', '待命中');
        case 'interrupted':
            if (/Native CLI event limit exceeded/i.test(errorText)) {
                return hint('error', '电脑端处理进度消息时发生过载，任务已中断');
            }
            if (/Native CLI (exited|disconnected|output closed)/i.test(errorText)) {
                return hint('error', '电脑端执行进程已退出，任务中断');
            }
            return hint('error', '任务已中断');
        case 'failed':
        case 'error': return hint('error', '执行出现异常');
        case 'uncertain': return hint('error', '任务状态待确认，请重新同步');
    }
    // Preserve the current action as context for existing clients. The pose
    // and banner always reflect approval/sync state before a running command.
    let tool = null;
    for (let i = Array.isArray(items) ? items.length - 1 : -1; i >= 0; i -= 1) {
        const item = items[i];
        if (item && (item.status === 'inProgress' || item.status === 'running')) {
            tool = inferToolAction(item);
            if (tool) break;
        }
    }
    if (status === 'waiting' || hasPending) return hint('waiting_approval', '等待你的审批', tool?.action);
    if (progressSync?.state === 'delayed') return hint('thinking', '任务运行中，进度同步稍慢');
    if (progressSync?.state === 'recovering') return hint('thinking', '正在同步最新执行结果');
    if (progressSync?.state === 'partial') return hint('thinking', '任务继续执行，部分输出待同步');
    return tool || (isActiveStatus(status) ? hint('thinking', '正在思考处理…') : hint('idle', ''));
}

function compactPendingItem(raw) {
    if (!raw || typeof raw !== 'object') return null;
    const id = String(raw.id || '').trim();
    if (!id) return null;
    const method = String(raw.method || '');
    const params = raw.params && typeof raw.params === 'object' ? raw.params : raw;

    let title = '需要你的确认';
    if (method === 'item/commandExecution/requestApproval') title = '允许执行终端命令？';
    else if (method === 'item/fileChange/requestApproval') title = '允许修改工作区文件？';
    else if (method === 'item/permissions/requestApproval') title = '允许授予工具权限？';
    else if (method === 'item/tool/requestUserInput') title = '需要你补充信息';

    const detailParts = [];
    if (typeof params.command === 'string' && params.command.trim()) {
        detailParts.push(params.command.trim());
    }
    if (typeof params.reason === 'string' && params.reason.trim() && params.reason.trim() !== params.command) {
        detailParts.push(params.reason.trim());
    }
    if (typeof params.description === 'string' && params.description.trim()) {
        detailParts.push(params.description.trim());
    }
    if (params.toolCall && typeof params.toolCall.title === 'string' && !detailParts.length) {
        detailParts.push(params.toolCall.title.trim());
    }
    if (Array.isArray(params.changes) && params.changes.length) {
        const files = params.changes
            .map((c) => (typeof c === 'string' ? c : (c && (c.path || c.uri) ? String(c.path || c.uri) : '')))
            .filter(Boolean)
            .slice(0, 6);
        if (files.length) detailParts.push(files.join(', '));
    }

    const decisions = method === 'item/tool/requestUserInput'
        ? []
        : (Array.isArray(params.availableDecisions) && params.availableDecisions.length
            ? params.availableDecisions.map((d) => String(d))
            : ['accept', 'decline', 'cancel']);

    const questions = [];
    if (method === 'item/tool/requestUserInput' && Array.isArray(params.questions)) {
        for (const q of params.questions.slice(0, 6)) {
            if (!q || typeof q !== 'object') continue;
            const promptText = truncate(q.question || q.prompt || q.header || '', 240).text;
            const headerText = truncate(q.header || '', 80).text;
            questions.push({
                id: String(q.id || q.key || questions.length),
                ...(headerText ? { header: headerText } : {}),
                prompt: promptText,
                question: promptText,
                options: Array.isArray(q.options)
                    ? q.options.slice(0, 6).map((opt) => (typeof opt === 'string' ? opt : String(opt.label || opt.value || '')))
                    : [],
            });
        }
    }

    return {
        id,
        method,
        title,
        detail: truncate(detailParts.join('\n') || method || '操作审批', MAX_PENDING_DETAIL_CHARS).text,
        decisions,
        questions,
    };
}

function compactMessageItem(item, sessionStatus, hasLaterOutput) {
    if (!item || typeof item !== 'object') return null;
    const type = String(item.type || '');
    const id = String(item.id || '');

    if (type === 'userMessage') {
        const raw = extractUserText(item).trim();
        if (!raw) return null;
        const cut = truncate(raw, MAX_TEXT_CHARS);
        return { id, role: 'user', type, text: cut.text, truncated: cut.truncated || !!item.truncated,
            final: item.final !== false && !item.interrupted && (!item.status || item.status === 'completed') };
    }
    if (type === 'agentMessage') {
        const raw = extractAssistantText(item).trim();
        if (!raw) return null;
        const cut = truncate(raw, MAX_TEXT_CHARS);
        // Partial replies and intermediate narration remain visible in history
        // but never become input to the voice model as completed answers.
        const final = !hasLaterOutput && ['completed', 'idle'].includes(sessionStatus)
            && !item.interrupted && item.final !== false && (!item.status || item.status === 'completed')
            && (!item.phase || item.phase === 'final_answer');
        return { id, role: 'assistant', type, text: cut.text, truncated: cut.truncated || !!item.truncated, final };
    }
    if (type === 'commandExecution' || type === 'fileChange' || type === 'mcpToolCall') {
        let title = String(item.command || item.tool || item.name || type);
        if (type === 'fileChange') {
            const paths = toolPaths(item);
            title = paths.length ? `修改 ${paths.slice(0, 3).join(', ')}` : '修改文件';
        }
        const previewRaw = item.aggregatedOutput
            || (typeof item.output === 'string' ? item.output : '')
            || (item.result && typeof item.result === 'string' ? item.result : '');
        let status = String(item.status || 'unknown');
        if ((!isActiveStatus(sessionStatus) && (status === 'inProgress' || status === 'running'))
            || (sessionStatus === 'interrupted' && status === 'failed' && item.exitCode === -1)) {
            status = 'unknown';
        }
        const cutTitle = truncate(title, 140);
        const cutPreview = truncate(String(previewRaw || '').trim(), MAX_TOOL_PREVIEW_CHARS);
        return {
            id,
            role: 'tool',
            type,
            title: cutTitle.text,
            status,
            preview: cutPreview.text,
            truncated: cutPreview.truncated,
        };
    }
    return null;
}

function inferRoleFromConversationId(conversationId) {
    const match = /^mobile-([a-z0-9]+)-/.exec(String(conversationId || ''));
    return match ? match[1] : '';
}

function compactSession(raw, meta = {}) {
    if (!raw || typeof raw !== 'object') return null;
    const items = Array.isArray(raw.items) ? raw.items : [];
    const status = String(raw.status || 'idle');
    const error = truncate(raw.error || '', 400).text;
    const progressSync = progressState(raw.progressSync);
    const pending = (isActiveStatus(status) || status === 'uncertain') && Array.isArray(raw.pending)
        ? raw.pending.map(compactPendingItem).filter(Boolean).slice(0, 8)
        : [];

    // Work backwards to avoid re-rendering every old tool for each progress frame.
    const recent = [];
    let currentTurn = true;
    let hasLaterOutput = false;
    for (let i = items.length - 1; i >= 0 && recent.length < MAX_MESSAGES; i--) {
        const item = items[i];
        const compacted = compactMessageItem(item, currentTurn ? status : 'idle', hasLaterOutput);
        if (compacted?.role === 'assistant' && (progressSync?.state === 'partial' || raw.externalBusy)) {
            compacted.final = false;
        }
        if (compacted) recent.push(compacted);
        if (item?.type === 'userMessage') {
            currentTurn = false;
            hasLaterOutput = false;
        } else if (compacted || item?.type === 'agentMessage') {
            hasLaterOutput = true;
        }
    }
    recent.reverse();

    const out = {
        ...compactSessionSummary(raw, meta),
        model: raw.model ? String(raw.model) : null,
        mode: String(raw.mode || 'craft'),
        cursor: Number(raw.cursor || 0),
        error,
        workHint: inferWorkHint(status, items, error, progressSync, pending.length > 0),
        ...(progressSync ? { progressSync } : {}),
        ...(typeof raw.lastSubmission?.requestId === 'string'
                && (!raw.lastSubmission.id || raw.lastSubmission.id === raw.lastSubmission.requestId) ? {
            lastSubmission: {
                requestId: raw.lastSubmission.requestId.slice(0, 256),
                state: String(raw.lastSubmission.state || 'unknown').slice(0, 32),
                ...(raw.lastSubmission.turnId ? { turnId: String(raw.lastSubmission.turnId).slice(0, 256) } : {}),
            },
        } : {}),
        pending,
        messages: recent,
    };

    // Enforce hard 60 KiB compact frame ceiling by dropping oldest messages first.
    while (out.messages.length > 1 && Buffer.byteLength(JSON.stringify(out), 'utf8') > MAX_COMPACT_BYTES) {
        out.messages.shift();
    }
    // Keep approval IDs/options intact. Offer a smaller page rather than
    // truncating a decision or silently auto-accepting a partial question.
    while (out.pending.length > 1 && Buffer.byteLength(JSON.stringify(out), 'utf8') > MAX_COMPACT_BYTES) {
        out.pending.pop();
    }
    if (Buffer.byteLength(JSON.stringify(out), 'utf8') > MAX_COMPACT_BYTES) {
        out.pending = [];
        out.workHint = { action: '', pose: 'waiting_approval', summary: '请求内容较长，请在电脑端确认' };
    }
    return out;
}

function compactSessionSummary(raw, meta = {}) {
    if (!raw || typeof raw !== 'object') return null;
    return {
        id: String(raw.id || ''),
        conversationId: String(raw.conversationId || ''),
        roleId: String(meta.roleId || inferRoleFromConversationId(raw.conversationId) || ''),
        backend: String(raw.backend || 'codex'),
        workspaceId: String(meta.workspaceId || ''),
        workspaceName: String(meta.workspaceName || (Array.isArray(raw.rootNames) && raw.rootNames[0]) || ''),
        title: truncate(raw.title || '', 120).text,
        accountId: String(raw.accountId || meta.accountId || 'default'),
        approvalMode: raw.approvalMode ? String(raw.approvalMode) : null,
        busy: !!(raw.busy || raw.externalBusy),
        archived: !!raw.archived,
        status: String(raw.status || 'idle'),
        updatedAt: Number(raw.updatedAt || 0),
    };
}

function inferRemotePhase(status, pendingCount) {
    if (Number(pendingCount) > 0 || status === 'waiting') return 'waitingApproval';
    if (status === 'starting' || status === 'running') return 'running';
    if (status === 'completed') return 'completed';
    if (status === 'error' || status === 'failed' || status === 'uncertain') return 'error';
    return 'idle';
}

function safeLiveHeadline(phase, action, status, pending) {
    if (phase === 'waitingApproval') {
        const first = Array.isArray(pending) && pending[0] ? compactPendingItem(pending[0]) : null;
        return truncate(first && first.title ? first.title : '等待你的审批', 40).text;
    }
    if (phase === 'running') {
        return SAFE_ACTION_HEADLINES[action] || '正在思考处理…';
    }
    if (phase === 'completed') return '任务已完成';
    if (phase === 'error') return '执行出现异常';
    if (status === 'interrupted') return '任务已中断';
    return '待命中';
}

function isActiveStatus(status) {
    return status === 'starting' || status === 'running' || status === 'waiting';
}

/**
 * Produces a privacy-safe, <= 1 KiB LiveSummary for iOS Dynamic Island / Lock Screen
 * and cross-device status sync. Never includes transcripts, commands, paths, or tokens.
 */
function compactLiveSummary(entries, options = {}) {
    const now = Number(options.now || Date.now());
    const hostName = truncate(options.hostName || '', 48).text;
    const daemonOnline = Boolean(options.daemonOnline);
    const roleRoutes = options.roleRoutes || null;
    const macPendingList = Array.isArray(options.macPendingApprovals) ? options.macPendingApprovals : [];
    const pendingMacApprovals = Math.min(99, macPendingList.length);

    if (!daemonOnline) {
        return {
            protocolVersion: 1,
            hostName,
            daemonOnline: false,
            updatedAt: now,
            activeSessionCount: 0,
            pendingApprovalTotal: 0,
            pendingAgentApprovals: 0,
            pendingMacApprovals: 0,
            focus: null,
        };
    }

    const candidates = [];
    let activeSessionCount = 0;
    let pendingAgentApprovals = 0;

    for (const entry of Array.isArray(entries) ? entries : []) {
        const raw = entry && entry.session ? entry.session : entry;
        const meta = entry && entry.meta ? entry.meta : {};
        if (!raw || typeof raw !== 'object' || !raw.id) continue;

        const status = String(raw.status || 'idle');
        const pendingRaw = (isActiveStatus(status) || status === 'uncertain') && Array.isArray(raw.pending) ? raw.pending : [];
        const pendingCount = pendingRaw.length;
        if (isActiveStatus(status) || pendingCount > 0) activeSessionCount += 1;
        pendingAgentApprovals += pendingCount;

        const items = Array.isArray(raw.items) ? raw.items : [];
        const sync = progressState(raw.progressSync);
        const hint = inferWorkHint(status, items, '', sync, pendingCount > 0);
        const phase = inferRemotePhase(status, pendingCount);
        const roleId = String(meta.roleId || raw.roleId || inferRoleFromConversationId(raw.conversationId) || 'gpt');
        const backend = String(raw.backend || 'codex');
        const workspaceId = String(meta.workspaceId || raw.workspaceId || '').slice(0, 48);
        const workspaceName = truncate(
            meta.workspaceName || raw.workspaceName || (Array.isArray(raw.rootNames) && raw.rootNames[0]) || '',
            32
        ).text;
        const updatedAt = Number(raw.updatedAt || meta.updatedAt || now);
        const startedAt = Number(meta.turnStartedAt || updatedAt || now);
        const priority = pendingCount > 0 ? 3 : (isActiveStatus(status) ? 2 : 1);

        candidates.push({
            priority,
            updatedAt,
            cursor: Number(raw.cursor || 0),
            focus: {
                sessionId: String(raw.id).slice(0, 80),
                roleId: roleId.slice(0, 24),
                roleName: truncate(roleDisplayName(roleId, roleRoutes), 24).text,
                backend: backend.slice(0, 24),
                backendLabel: truncate(backendDisplayName(backend), 24).text,
                workspaceId,
                workspaceName,
                phase,
                status: status.slice(0, 24),
                action: String(hint.action || '').slice(0, 24),
                headline: phase === 'running' && sync && sync.state !== 'normal'
                    ? '正在同步任务进度'
                    : safeLiveHeadline(phase, hint.action, status, pendingRaw),
                pendingCount: Math.min(9, pendingCount),
                inputMode: meta.lastInputMode === 'voice' ? 'voice' : 'text',
                startedAt,
                updatedAt,
            },
        });
    }

    candidates.sort((a, b) => {
        if (b.priority !== a.priority) return b.priority - a.priority;
        if (b.updatedAt !== a.updatedAt) return b.updatedAt - a.updatedAt;
        return b.cursor - a.cursor;
    });

    let focus = candidates.length ? candidates[0].focus : null;
    if (pendingMacApprovals > 0) {
        if (!focus || (focus.phase !== 'waitingApproval' && focus.phase !== 'running')) {
            const macHeadline = 'Mac 高敏操作待确认';
            focus = {
                sessionId: '',
                roleId: 'gpt',
                roleName: truncate(roleDisplayName('gpt', roleRoutes), 24).text,
                backend: 'mac_control',
                backendLabel: 'Mac 操控',
                workspaceId: '',
                workspaceName: '',
                phase: 'waitingApproval',
                status: 'waiting',
                action: 'mac_approval',
                headline: macHeadline,
                pendingCount: Math.min(9, pendingMacApprovals),
                inputMode: 'voice',
                startedAt: now,
                updatedAt: now,
            };
        } else {
            focus = {
                ...focus,
                phase: 'waitingApproval',
                pendingCount: Math.min(9, focus.pendingCount + pendingMacApprovals),
            };
        }
    }

    const boundedAgent = Math.min(99, pendingAgentApprovals);
    const pendingApprovalTotal = Math.min(99, boundedAgent + pendingMacApprovals);

    const summary = {
        protocolVersion: 1,
        hostName,
        daemonOnline: true,
        updatedAt: now,
        activeSessionCount,
        pendingApprovalTotal,
        pendingAgentApprovals: boundedAgent,
        pendingMacApprovals,
        focus,
    };

    if (Buffer.byteLength(JSON.stringify(summary), 'utf8') > MAX_LIVE_SUMMARY_BYTES && summary.focus) {
        summary.focus.headline = truncate(summary.focus.headline, 24).text;
        summary.focus.workspaceName = truncate(summary.focus.workspaceName, 20).text;
    }
    return summary;
}

function liveSummaryDigest(summary) {
    if (!summary || typeof summary !== 'object') return '';
    const f = summary.focus;
    return JSON.stringify({
        daemonOnline: Boolean(summary.daemonOnline),
        activeSessionCount: Number(summary.activeSessionCount || 0),
        pendingApprovalTotal: Number(summary.pendingApprovalTotal || 0),
        pendingAgentApprovals: Number(summary.pendingAgentApprovals || 0),
        pendingMacApprovals: Number(summary.pendingMacApprovals || 0),
        focus: f ? {
            sessionId: f.sessionId,
            roleId: f.roleId,
            backend: f.backend,
            workspaceId: f.workspaceId,
            phase: f.phase,
            status: f.status,
            action: f.action,
            headline: f.headline,
            pendingCount: f.pendingCount,
            inputMode: f.inputMode,
            startedAt: f.startedAt,
        } : null,
    });
}

module.exports = {
    MAX_COMPACT_BYTES,
    MAX_LIVE_SUMMARY_BYTES,
    MAX_MESSAGES,
    truncate,
    backendDisplayName,
    roleDisplayName,
    inferWorkHint,
    inferRemotePhase,
    compactPendingItem,
    compactSession,
    compactSessionSummary,
    compactLiveSummary,
    liveSummaryDigest,
};
