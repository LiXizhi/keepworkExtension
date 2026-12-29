import * as fs from 'node:fs';
import { imageReceiptIds } from './messagingImage';
import * as path from 'node:path';
import { createHash } from 'node:crypto';
import { spawn, ChildProcessWithoutNullStreams } from 'node:child_process';
import { Incoming, MessageConfig, splitReply, automatedSender, automatedText, dingtalkMessageTime, dingTalkEventQuote, dingTalkMessageId } from './messagingPolicy';
import { cliSearchDirs, globalModuleDirs, cliChildEnv } from './cliPaths';

export function resolveDws(): string {
    const dirs = (process.env.PATH || process.env.Path || '').split(path.delimiter).filter(Boolean);
    const binary = process.platform === 'win32' ? 'dws.exe' : 'dws';
    const binDirs = [...dirs, ...cliSearchDirs()];
    const candidates = [process.env.KEEPWORK_DWS_PATH || '', ...binDirs.map(d => path.join(d, binary)),
        ...globalModuleDirs().map(d => path.join(d, 'node_modules/dingtalk-workspace-cli/vendor', binary))];
    for (const file of candidates) if (path.isAbsolute(file) && fs.existsSync(file) && fs.statSync(file).isFile()) return file;
    throw new Error('DWS CLI unavailable; install dingtalk-workspace-cli or set KEEPWORK_DWS_PATH to its native executable');
}
export class DwsError extends Error { constructor(public uncertain: boolean, public detail?: any, reason = '') { super((uncertain ? 'DWS result unknown; not retried' : 'DWS rejected the operation') + (reason ? ` (${reason})` : '')); } }
export const AI_TAG_UNSUPPORTED = '当前钉钉 CLI 不支持关闭 AI 发送标记，请更新钉钉 CLI';
export class UnsupportedAiTag extends DwsError {}
class UnsupportedReplySyntax extends DwsError {}
class ReplyLookupBusy extends DwsError {}
function retryableLookupLimit(output: string, diagnostics: string): boolean {
    if (output.trim() && diagnostics.trim()) return false;
    let value;
    try { value = JSON.parse(output.trim() || diagnostics.trim()); } catch { return false; }
    const error = value?.error, details = error?.details ?? {}, lookup = 'list_messages_by_ids';
    if (error?.category !== 'api' || error.retryable !== true || !['430104',430104].includes(error.server_error_code) ||
        (error.tool !== lookup && details.tool !== lookup)) return false;
    for (const row of [value, error, details]) {
        if (!row || typeof row !== 'object' || Array.isArray(row) || row.success === true ||
            ['result','data','openTaskId','messageId','openMessageId','sendStatus','deliveryStatus','dispatched','executed'].some(key=>key in row)) return false;
        if (row !== value && (('tool' in row && row.tool !== lookup) || 'next_retry_at' in row ||
            ('retry_after_seconds' in row && (!Number.isInteger(row.retry_after_seconds) || row.retry_after_seconds < 0 || row.retry_after_seconds > 3)))) return false;
    }
    return true;
}
// Only a CLI parser rejection proves the reply was not dispatched. In
// particular, an API error or timeout may follow a successful write.
function unsupportedReplySyntax(output: string): boolean {
    return parserRejected(output, text => /^(?:Error:\s*)?(?:unknown command ["'](?:\+messages-reply|message)["'] for ["']dws chat["']|unknown command ["']reply["'] for ["']dws chat message["']|unknown flag: --(?:wait-delivery|message-id|ref-msg-id|ref-sender|uuid))\s*$/i.test(text));
}
function parserRejected(output: string, matches: (message: string) => boolean): boolean {
    let text = output.trim();
    try {
        const value = JSON.parse(text), error = value?.error;
        if (!error || (error.category && error.category !== 'validation') || 'result' in value ||
            'data' in value || 'deliveryStatus' in value || 'sendStatus' in value ||
            'messageId' in value || 'openMessageId' in value || 'openTaskId' in value) return false;
        text = error.message || '';
    } catch { /* older CLIs emit a single-line Cobra error */ }
    return typeof text === 'string' && matches(text);
}
// DWS writes structured failures to stderr, sometimes after lifecycle messages.
// Return fixed setup reasons only. CLI output can contain credentials and URLs.
function dwsSetupFailure(diagnostics: string): string | undefined {
    let detail;
    try { detail = JSON.parse(diagnostics.slice(diagnostics.lastIndexOf('\n{') + 1)).error; } catch { /* older DWS emits text */ }
    const reason = detail?.reason;
    const message = String(detail?.message ?? diagnostics);
    if (detail?.category === 'permission' || reason === 'permission_denied' || /permission.denied|forbidden|insufficient.scope|\b403\b/i.test(message)) return 'DingTalk permission denied';
    if (detail?.category === 'auth' || reason === 'auth_refresh_failed' || /invalid.?grant|token.*expired|expired.*token|unauthorized|auth login|未登录|请.*登录|load access token: organization .* not found|\b401\b/i.test(message)) return 'DingTalk login required';
    if (/unknown.{0,30}(event|rule)|unsupported event|not supported on windows|invalid.{0,10}event/i.test(message)) return 'DWS CLI update required for message subscriptions';
    if (detail?.retryable === false) return 'DWS setup requires attention';
    return undefined;
}
export function dws(args: string[], cwd: string, timeoutMs = 45000): Promise<any> {
    return new Promise((resolve, reject) => {
        let child: ChildProcessWithoutNullStreams;
        try { child = spawn(resolveDws(), args, { cwd, shell: false, windowsHide: true, stdio: 'pipe', env: cliChildEnv() }); } catch(e) { reject(e); return; }
        let output = '', diagnostics = '', settled = false;
        const finish = (error?: Error, value?: any) => { if (settled) return; settled = true; clearTimeout(timer); error ? reject(error) : resolve(value); };
        const timer = setTimeout(() => { child.stdin.end(); finish(new DwsError(true)); }, timeoutMs);
        child.stdout.setEncoding('utf8'); child.stdout.on('data', s => { output += s; if (output.length > 2_000_000) { child.stdin.end(); finish(new DwsError(true)); } });
        child.stderr.setEncoding('utf8'); child.stderr.on('data', s => { diagnostics = (diagnostics + s).slice(-4000); });
        child.on('error', () => finish(new DwsError(false)));
        child.on('close', code => {
            const reply = args[0] === 'chat' && (args[1] === '+messages-reply' || (args[1] === 'message' && args[2] === 'reply'));
            if (reply && code != null && (code !== 0 || !output.trim()) && retryableLookupLimit(output, diagnostics))
                return finish(new ReplyLookupBusy(false, undefined, '钉钉查询引用原消息时限流，未发送'));
            if (reply && code != null && (code !== 0 || output.trimStart().startsWith('{')) &&
                (unsupportedReplySyntax(output) || (!output.trim() && unsupportedReplySyntax(diagnostics))))
                return finish(new UnsupportedReplySyntax(false));
            if (code != null && args[0] === 'chat' && args[1] === '+messages-send' && args.at(-1) === '--ai-tag=false' &&
                parserRejected(output.trim() || diagnostics, message => /^(?:Error: )?unknown flag: --ai-tag(?:\r?\n|$)/.test(message.trim())))
                return finish(new UnsupportedAiTag(false));
            const setupRead = (args[0] === 'event' && args[1] === 'status') || (args[0] === 'profile' && args[1] === 'list');
            if (setupRead && code !== 0) {
                const reason = dwsSetupFailure(diagnostics) || dwsSetupFailure(output);
                if (reason) return finish(new DwsError(false, undefined, reason));
            }
            try {
                const result = JSON.parse(output);
                if (code || result.error) return finish(new DwsError(false, result.error));
                // DWS versions expose the same event-bus identity in camel or
                // snake case. Reject contradictory identities before using it.
                const identity = result.identity;
                if (setupRead && args[0] === 'event' && identity && typeof identity === 'object') {
                    for (const [key, alias] of [['corp_id','corpId'],['user_id','userId'],['open_dingtalk_id','openDingTalkId']]) {
                        if (identity[alias] == null) continue;
                        if (identity[key] != null && identity[key] !== identity[alias])
                            return finish(new DwsError(false, undefined, 'DWS identity does not match configured profile'));
                        identity[key] = identity[alias];
                    }
                }
                finish(undefined, result);
            } catch {
            // Never surface raw stderr: URLs and diagnostics can contain credentials.
            const reason = /proxy/i.test(diagnostics) && /connection|connect|dial/i.test(diagnostics)
                ? 'proxy connection failed; check daemon proxy settings'
                : `exit ${code}, invalid JSON, ${output.length} characters`;
            finish(new DwsError(true, undefined, reason));
        } });
    });
}
// Explicit interactive authorization only; output may contain credentials and is discarded.
export function loginDws(root: string, profile?: string): Promise<void> {
    return new Promise((resolve, reject) => {
        const child = spawn(resolveDws(), ['auth', 'login', ...(profile ? ['--profile', profile] : [])], {cwd:root,shell:false,windowsHide:true,stdio:'pipe',env:cliChildEnv()});
        child.stdout.resume(); child.stderr.resume();
        const timer = setTimeout(() => { child.kill(); reject(new Error('DingTalk authorization timed out; retry authorization')); }, 180000);
        child.on('error', () => { clearTimeout(timer); reject(new Error('DingTalk authorization could not start')); });
        child.on('close', code => { clearTimeout(timer); code === 0 ? resolve() : reject(new Error('DingTalk authorization was cancelled or failed')); });
    });
}
export function listenerArgs(config: MessageConfig & { allGroups?: boolean }): string[][] {
    return [['user_im_message_receive_at', 'user_im_message_receive_o2o_all'],
        ...(config.allGroups ? [['user_im_message_receive_group_all']] : config.groups.map(group => ['user_im_message_receive_group', '--group', group]))]
        .map(keys => ['event', 'consume', ...keys, '--flatten', '-f', 'ndjson']);
}
export async function listenDws(root: string, profile: string, config: MessageConfig, onEvent: (event: any) => void, onExit: () => void) {
    const children: ChildProcessWithoutNullStreams[] = [];
    let stopping = false;
    const stop = () => { stopping = true; for (const child of children) child.stdin.end(); };
    try {
        for (const args of listenerArgs(config)) {
            await new Promise<void>((resolve, reject) => {
                const child = spawn(resolveDws(), [...args, '--profile', profile], { cwd: root, shell: false, windowsHide: true, stdio: 'pipe', env: cliChildEnv() }); children.push(child);
                let ready = false, output = '', diagnostics = '';
                const timer = setTimeout(() => { reject(new Error('DWS listener not ready')); stop(); }, 45000);
                child.stdout.setEncoding('utf8'); child.stderr.setEncoding('utf8');
                child.stdout.on('data', chunk => {
                    output += chunk; if (output.length > 1_000_000) { stop(); onExit(); return; }
                    let end; while ((end = output.indexOf('\n')) >= 0) { const line = output.slice(0, end); output = output.slice(end + 1); if (ready && !stopping && line.trim()) { try { onEvent(JSON.parse(line)); } catch { /* invalid event is never executed */ } } }
                });
                child.stderr.on('data', chunk => {
                    diagnostics += chunk;
                    if (!ready && diagnostics.includes('[event] ready')) { ready = true; clearTimeout(timer); resolve(); }
                    diagnostics = diagnostics.slice(-8192);
                });
                const failed = (reason: string) => {
                    clearTimeout(timer);
                    if (!ready) reject(new Error(reason));
                    else if (!stopping) { stop(); onExit(); }
                };
                child.on('error', () => failed('DWS listener could not start'));
                child.on('close', () => failed(dwsSetupFailure(diagnostics) || 'DWS listener exited before ready'));
            });
        }
        return stop;
    } catch(e) { stop(); throw e; }
}
function historyQuote(row: any, conversation: string): Incoming['quoted'] {
    const ref = row?.quotedMessage;
    if (!ref || row.conversationId !== conversation || (ref.conversationId && ref.conversationId !== conversation) ||
        ref.messageId === row.messageId || ![ref.messageId,ref.senderId,ref.text].every(v => typeof v === 'string' && v.trim() && v !== 'null')) return;
    return {id:ref.messageId, sender:ref.senderId, text:ref.text.slice(0, 16000)};
}

// Only the native, direct quote is evidence. Forwarded messages, thread IDs,
// display names, and AI markers in the text cannot establish authorship.
export async function dingtalkQuote(root: string, profile: string, self: string, event: any, call = dws): Promise<Incoming['quoted']> {
    const ref = event?.quoted_message;
    const group = event?.conversation_id;
    if (!ref || typeof ref !== 'object' || Array.isArray(ref) || !self || !dingTalkMessageId(group) || !dingTalkMessageId(event.message_id) ||
        (event.corp_id && event.corp_id !== profile.split(':')[0]) || (ref.corp_id && ref.corp_id !== profile.split(':')[0]) ||
        (ref.conversation_id && ref.conversation_id !== group) || (ref.sender_open_dingtalk_id && ref.sender_open_dingtalk_id !== self) ||
        (ref.message_id && !dingTalkMessageId(ref.message_id)) || ref.message_id === event.message_id) return;
    const complete = dingTalkEventQuote(event,profile);
    if (complete) return complete;
    // Partial references must agree with the authenticated incoming message.
    // Never follow a caller-supplied parent ID into an unrelated conversation.
    const identity = await nicknameIdentity(root, profile, call);
    if (identity.open_dingtalk_id && identity.open_dingtalk_id !== self) return;
    const result = await call(['chat','+messages-mget','--msg-ids',event.message_id,'--no-reactions','--no-threads','--profile',profile,'-f','json'],root);
    if (result.contractVersion !== 'im.message-list.v1' || result.partial || result.failedCount || result.failures?.length ||
        result.complete === false || result.messagesComplete === false || !Array.isArray(result.messages) || result.messages.length !== 1) return;
    const row = result.messages[0], original = historyQuote(row, group);
    if (!original || row.messageId !== event.message_id || row.senderId !== event.sender_open_dingtalk_id || row.text !== event.content ||
        original.sender !== self || (ref.message_id && ref.message_id !== original.id) || (ref.content && ref.content !== original.text)) return;
    return original;
}

// On-demand context reads complement the event listener; they never enqueue replies.
export async function dingtalkConversation(root: string, profile: string, target: Incoming, signal?: AbortSignal, call = dws, self = ''): Promise<Incoming[]> {
    const check = () => { if(signal?.aborted)throw Error('Cancelled'); };
    check();
    const status = await call(['event','status','--profile',profile,'--format','json'],root);
    // event status may omit open_dingtalk_id; corp/user IDs establish the profile.
    const identity = status.identity;
    if(!identity?.corp_id || !identity.user_id || `${identity.corp_id}:${identity.user_id}`!==profile)throw Error('DWS identity does not match configured profile');
    if (target.quoted && identity.open_dingtalk_id && self && identity.open_dingtalk_id !== self) throw Error('DWS identity changed during reply');
    const read = async (selector: string[]) => {
        check();
        const result = await call(['chat',...selector,'--limit','50','--order','desc','--no-reactions','--profile',profile,'--format','json'],root);
        check();
        // A bounded single page may have older pages; failed/ambiguous reads are not usable context.
        if(result.contractVersion!=='im.message-list.v1' || !Array.isArray(result.messages) || result.partial || result.failedCount || result.failures?.length ||
            (result.complete===false && result.hasMore!==true))throw Error('钉钉会话上下文读取不完整');
        return result.messages;
    };
    // DWS defaults the end of the read to this computer's clock. A new event
    // and subsequent human replies can have a later DingTalk server timestamp.
    const end = new Date(Math.max(Date.now(), target.time || 0) + 60_000).toISOString().replace(/\.\d{3}Z$/, 'Z');
    const rows = await read(['+chat-messages',...(target.kind==='direct' ? ['--open-dingtalk-id',target.sender] : ['--group',target.conversation]),'--end',end]);
    const thread=target.thread || rows.find((row:any)=>row.messageId===target.id)?.threadId;
    const conversation=rows.find((row:any)=>row.messageId===target.id)?.conversationId;
    if (target.kind !== 'direct' && conversation && conversation !== target.conversation) throw Error('钉钉群聊与原消息不匹配');
    if(thread)rows.push(...await read(['+thread-replies','--group',conversation || target.conversation,'--thread-id',thread]));
    const messages=new Map<string,Incoming>();
    for(const row of rows) {
        const time=dingtalkMessageTime(row.createTime);
        if(typeof row.messageId!=='string' || typeof row.senderId!=='string' || !Number.isFinite(time) || time<=0)throw Error('钉钉消息缺少身份或时间');
        if(conversation && row.conversationId && row.conversationId!==conversation)throw Error('钉钉会话上下文不匹配');
        const text=typeof row.text==='string'?row.text:'[非文本消息]';
        const sender=row.senderId===identity.user_id?(identity.open_dingtalk_id||self||row.senderId):row.senderId;
        if (target.kind !== 'direct' && row.messageId === target.id && (row.conversationId !== target.conversation || sender !== target.sender))
            throw Error('钉钉群消息身份不匹配');
        messages.set(row.messageId,{id:row.messageId,conversation:target.conversation,
            sender, quoted:target.kind === 'direct' ? undefined : historyQuote(row, target.conversation),
            time,text,kind:target.kind,thread:row.threadId || undefined,
            automated:automatedSender(row)||automatedText(text)});
    }
    return [...messages.values()].sort((a,b)=>a.time-b.time || a.id.localeCompare(b.id));
}

type ReplyDelivery = 'sent' | 'unknown' | { task: string };
function replyDelivery(result: any, target: Incoming, key: string, expectedTask?: string): ReplyDelivery {
    let task = expectedTask, delivered = false, pending = false;
    const envelopes = [{receipt: result, depth: 0}];
    while (envelopes.length) {
        const {receipt, depth} = envelopes.pop()!;
        if (depth > 6 || !receipt || typeof receipt !== 'object' || Array.isArray(receipt)) return 'unknown';
        for (const child of [receipt.result, receipt.data]) {
            if (child != null) envelopes.push({receipt:child, depth:depth + 1});
        }
        const ref = receipt.referencedMessage;
        if (receipt.success === false || receipt.error != null || (receipt.conversationId && receipt.conversationId !== target.conversation) ||
            (receipt.openConversationId && receipt.openConversationId !== target.conversation) ||
            (ref?.messageId && ref.messageId !== target.id) || (ref?.senderId && ref.senderId !== target.sender) ||
            (receipt.uuid && receipt.uuid !== key) || (receipt.idempotencyKey && receipt.idempotencyKey !== key)) return 'unknown';
        if (receipt.openTaskId != null) {
            if (!dingTalkMessageId(receipt.openTaskId) || (task && task !== receipt.openTaskId)) return 'unknown';
            task = receipt.openTaskId;
        }
        for (const name of ['sendStatus','deliveryStatus']) {
            if (!(name in receipt)) continue;
            if (typeof receipt[name] !== 'string') return 'unknown';
            const status = receipt[name].toUpperCase();
            if (['SUCCESS','DELIVERED','SENT'].includes(status)) delivered = true;
            else if (['PENDING','QUEUED','PROCESSING','SENDING'].includes(status)) pending = true;
            else return 'unknown';
        }
    }
    if (delivered && !pending) return 'sent';
    return !delivered && task && (!expectedTask || pending) ? {task} : 'unknown';
}

async function confirmReply(root:string, profile:string, result:any, target:Incoming, key:string) {
    let state = replyDelivery(result, target, key);
    // After a write, only query that same task. Never interpret a failed poll as permission to send again.
    for (let attempt = 0; attempt < 4 && typeof state === 'object'; attempt++) {
        if (attempt) await new Promise(resolve => setTimeout(resolve, 800));
        const receipt = await dws(['chat','message','query-send-status','--open-task-id',state.task,
            '--profile',profile,'--format','json','--timeout','4'], root, 5000).catch(() => undefined);
        state = replyDelivery(receipt, target, key, state.task);
    }
    if (state !== 'sent') throw new DwsError(true);
}

function bizId(value: any): string {
    if (!value || typeof value !== 'object') return '';
    if (typeof value.bizId === 'string') return value.bizId;
    for (const v of Object.values(value)) { const found = bizId(v); if (found) return found; }
    return '';
}
export class DingTalkDelivery {
    constructor(private root: string, private profile: string, private beforeSend?:()=>Promise<void>) {}
    async create(message: Incoming): Promise<string> {
        await this.beforeSend?.();
        try {
            const result = await dws(['chat', '+messages-send-card', ...(message.kind === 'direct' ? ['--receiver-open-dingtalk-id', message.sender] : ['--group', message.conversation]), '--profile', this.profile, '-f', 'json', '--yes'], this.root);
            const id = bizId(result); if (!id) throw new DwsError(true); return id;
        } catch(error) { if (error instanceof DwsError && !error.uncertain) return ''; throw error; }
    }
    async update(card: string, text: string, status: number) {
        await this.beforeSend?.();
        return dws(['chat', '+messages-update-card', '--biz-id', card, '--content', text, '--flow-status', String(status), '--profile', this.profile, '-f', 'json', '--yes'], this.root);
    }
    async send(message: Incoming, id: string, text: string, autoReply = true, recheck?:()=>Promise<boolean>, aiTag = true) {
        const marker = text.match(/^【[^【】\r\n]{1,80}\s*·\s*AI】/)?.[0] || '【AI 代答】';
        const parts = text.startsWith(marker)
            ? splitReply(text.slice(marker.length), 6000 - Buffer.byteLength(marker)).map(part => marker + part)
            : splitReply(text);
        let nativeReply = autoReply && message.kind !== 'direct';
        for (const [index, part] of parts.entries()) {
            const key = `${id}-${index}`;
            const options = ['--idempotency-key', key, '--profile', this.profile, '-f', 'json', '--yes'];
            await this.beforeSend?.();
            if (nativeReply) {
                try {
                    // DWS can still look up this source before dispatch, even with explicit IDs.
                    const dispatch = () => dws(['chat','message','reply','--group',message.conversation,
                        '--ref-msg-id',message.id,'--ref-sender',message.sender,'--content',part,
                        '--uuid',key,'--profile',this.profile,'-f','json','--yes'], this.root).catch(async error => {
                        if (!(error instanceof UnsupportedReplySyntax)) throw error;
                        await this.beforeSend?.();
                        return dws(['chat','+messages-reply','--as','user','--group',message.conversation,
                            '--message-id',message.id,'--ref-sender',message.sender,'--content',part,'--wait-delivery',...options], this.root);
                    });
                    const result = await dispatch().catch(async error => {
                        if (!(error instanceof ReplyLookupBusy) || index !== 0 || !recheck) throw error;
                        await new Promise(resolve => setTimeout(resolve, 3000));
                        await this.beforeSend?.();
                        if (!await recheck()) throw new DwsError(false, undefined, '聊天已更新，取消过时回复');
                        await this.beforeSend?.();
                        return dispatch();
                    });
                    await confirmReply(this.root, this.profile, result, message, key);
                    continue;
                } catch (error) {
                    if (!(error instanceof UnsupportedReplySyntax)) throw error;
                    nativeReply = false;
                    await this.beforeSend?.();
                }
            }
            const receipt=await dws(['chat', '+messages-send', '--as', 'user', ...(message.kind === 'direct' ? ['--open-dingtalk-id', message.sender] : ['--group', message.conversation]), '--text', part, ...options, ...(aiTag ? [] : ['--ai-tag=false'])], this.root).catch(error => {
                if (index > 0 && error instanceof UnsupportedAiTag) throw new DwsError(true);
                throw error;
            });
            if(parts.length===1)return imageReceiptIds(receipt,message.conversation,false,0,message.kind==='direct'&&message.sender===message.conversation);
        }
    }
}

async function nicknameIdentity(root:string, profile:string, call=dws) {
    const status=await call(['event','status','--profile',profile,'-f','json'],root);
    const identity=status.identity;
    if(!identity?.corp_id || !identity.user_id || `${identity.corp_id}:${identity.user_id}`!==profile)throw Error('DWS identity does not match configured profile');
    return identity;
}
export async function dingtalkNickname(root:string, profile:string, group:string, call=dws) {
    await nicknameIdentity(root,profile,call);
    const result=await call(['chat','group','user-settings','query','--groups',group,'--profile',profile,'-f','json'],root);
    const found:any[]=[];
    const visit=(value:any)=>{
        if(!value||typeof value!=='object')return;
        if((value.openConversationId||value.conversationId||value.cid)===group && Object.prototype.hasOwnProperty.call(value,'groupNick'))found.push(value);
        else for(const child of Object.values(value))visit(child);
    };
    visit(result);
    if(found.length!==1 || (found[0].groupNick!==null&&typeof found[0].groupNick!=='string'))throw Error('无法确认钉钉当前群昵称，未修改');
    const nickname=found[0].groupNick||'';
    if(nickname)return {nickname,name:''};
    const me=await call(['contact','+me','--profile',profile,'-f','json'],root);
    const data=me.data||me,user=data.user||data;
    return {nickname,name:typeof user.name==='string'?user.name:''};
}
export async function setDingtalkNickname(root:string, profile:string, group:string, nickname:string, call=dws) {
    await nicknameIdentity(root,profile,call);
    return call(['chat','group','update-nick','--conversation-id',group,...(nickname?['--nick',nickname]:[]),'--profile',profile,'-f','json','--yes'],root);
}

export async function dingtalkGroupName(root:string,profile:string,group:string,call=dws) {
    await nicknameIdentity(root,profile,call);
    const result=await call(['chat','+conversation-info','--group',group,'--profile',profile,'-f','json'],root);
    const names:string[]=[];
    const visit=(value:any,depth=0)=>{
        if(!value||typeof value!=='object'||depth>5)return;
        const id=value.openConversationId||value.open_conversation_id||value.conversationId||value.conversation_id;
        if(id&&id!==group)return;
        const name=value.title||value.name||value.conversationName;
        if(typeof name==='string'&&name.trim())names.push(name.trim().slice(0,256));
        else for(const key of ['data','result','conversation','conversationInfo'])visit(value[key],depth+1);
    };
    visit(result);if(names.length!==1)throw Error('Group name unavailable');return names[0];
}

/** Resolve message open IDs using personal conversation or group-member metadata. */
export async function dingtalkSenderName(root:string,profile:string,message:Incoming,call=dws) {
    const status=await call(['event','status','--profile',profile,'-f','json'],root);
    const identity=status.identity;
    if(!identity?.corp_id||!identity.user_id||`${identity.corp_id}:${identity.user_id}`!==profile)throw Error('DWS identity does not match configured profile');
    if(message.kind==='direct'){
        const result=await call(['chat','+conversation-info','--open-dingtalk-id',message.sender,'--profile',profile,'-f','json'],root);
        const data=result.result||result.data||result,conversation=data.conversationInfo;
        // Only the single-chat title for this exact sender can supply their display name.
        const name=conversation?.singleChat===true?conversation.title:'';
        return typeof name==='string'&&name.trim()!==message.sender?name.trim().slice(0,256):'';
    }
    const result=await call(['chat','+chat-members-get','--id',message.conversation,'--users',message.sender,'--profile',profile,'-f','json'],root);
    const data=result.result||result.data||result;
    const rows=Array.isArray(data)?data:data.members||data.list||[];
    const member=rows.find((row:any)=>row.openDingtalkId===message.sender);
    const name=member?.memberEmpName||member?.nick||member?.memberNick||member?.groupNick||member?.memberGroupNick;
    return typeof name==='string'&&name.trim()!==message.sender?name.trim().slice(0,256):'';
}

export type DingTalkContact = { id: string; name: string; title: string; userId: string };
const CONTACT_ID = /^[A-Za-z0-9_-]{8,128}$/;
export function parseDingTalkContacts(value: any): DingTalkContact[] {
    if (!value || typeof value !== 'object' || value.success === false || value.error) throw Error('联系人搜索失败');
    const rows = Array.isArray(value.result) ? value.result : Array.isArray(value.users) ? value.users : null;
    if (!rows) throw Error('联系人搜索结果无法识别');
    const contacts: DingTalkContact[] = [], seen = new Set<string>();
    for (const row of rows) {
        const id = String(row?.openDingTalkId || row?.openDingtalkId || '');
        const name = String(row?.name || row?.nick || '').trim();
        if (!CONTACT_ID.test(id) || !name || name.length > 80 || /[\x00-\x1f]/.test(name)) continue;
        if (seen.has(id)) continue;
        seen.add(id);
        contacts.push({ id, name, title: String(row?.title || '').trim().slice(0, 80), userId: String(row?.userId || '').trim().slice(0, 64) });
        if (contacts.length >= 20) break;
    }
    return contacts;
}
export function contactSendKey(profile: string, contactId: string, text: string, requestId: string) {
    return 'dm-' + createHash('sha256').update(JSON.stringify([profile, contactId, text, requestId])).digest('hex').slice(0, 40);
}
export type ContactSendReceipt = { state: 'sent' | 'unknown' | 'failed'; retried: boolean; error?: string };
const contactDeliveries = new Map<string, ContactSendReceipt & { taskId?: string }>();
function nestedString(value: any, key: string, depth = 0): string {
    if (depth > 6 || !value || typeof value !== 'object') return '';
    if (typeof value[key] === 'string' && value[key].trim()) return value[key].trim();
    return nestedString(value.result, key, depth + 1) || nestedString(value.data, key, depth + 1);
}
function sendState(value: any): 'sent' | 'failed' | 'pending' | 'unknown' {
    const status = nestedString(value, 'sendStatus').toUpperCase();
    if (status === 'SUCCESS') return 'sent';
    if (['FAILED', 'FAILURE', 'REJECTED', 'CANCELLED', 'CANCELED'].includes(status)) return 'failed';
    if (['PENDING', 'SENDING', 'QUEUED', 'PROCESSING'].includes(status)) return 'pending';
    return 'unknown';
}
/** Owner-initiated DM. A repeated key rechecks the first receipt and never sends again. */
export async function deliverDingTalkContact(input: { root: string; profile: string; contactId: string; text: string; requestId: string }, call = dws, sleep = (ms: number) => new Promise(resolve => setTimeout(resolve, ms))): Promise<ContactSendReceipt> {
    const { root, profile, contactId, requestId } = input;
    const text = input.text.trim();
    if (!path.isAbsolute(root)) throw Error('Local second-brain directory required');
    if (!/^[^\s,:]+:[^\s,:]+$/.test(profile)) throw Error('Select a stable corpId:userId profile');
    if (!CONTACT_ID.test(contactId)) throw Error('请先搜索并确认联系人');
    if (!/^[\w-]{1,160}$/.test(requestId) || !text || text.length > 4000 || /[\x00-\x08\x0b\x0c\x0e-\x1f]/.test(text)) throw Error('单聊内容或请求编号无效');
    const key = contactSendKey(profile, contactId, text, requestId);
    const previous = contactDeliveries.get(key);
    if (previous?.state === 'sent' || previous?.state === 'failed') return { state: previous.state, retried: true, error: previous.error };
    const status = await call(['event', 'status', '--profile', profile, '--format', 'json'], root);
    const identity = status?.identity;
    if (!identity?.corp_id || !identity.user_id || `${identity.corp_id}:${identity.user_id}` !== profile) throw Error('DWS identity does not match configured profile');
    let taskId = previous?.taskId || '';
    if (!taskId) {
        const sent = await call(['chat', '+messages-send', '--as', 'user', '--open-dingtalk-id', contactId, '--text', text, '--idempotency-key', key, '--profile', profile, '-f', 'json', '--yes'], root);
        taskId = nestedString(sent, 'openTaskId');
        contactDeliveries.set(key, { state: 'unknown', retried: false, taskId, error: '发送结果未知，请在钉钉核实，勿重复发送' });
        if (!taskId) return { state: 'unknown', retried: false, error: '发送结果未知，请在钉钉核实，勿重复发送' };
    }
    let outcome: ContactSendReceipt = { state: 'unknown', retried: !!previous, error: '发送结果未知，请在钉钉核实，勿重复发送' };
    for (let attempt = 0; attempt < 4; attempt++) {
        const value = await call(['chat', 'message', 'query-send-status', '--open-task-id', taskId, '--profile', profile, '--format', 'json', '--timeout', '4'], root);
        const state = sendState(value);
        if (state === 'sent') outcome = { state, retried: !!previous };
        else if (state === 'failed') outcome = { state, retried: !!previous, error: '钉钉拒绝发送，请检查登录与权限后更换请求编号重试' };
        else outcome = { state: 'unknown', retried: !!previous, error: '发送结果未知，请在钉钉核实，勿重复发送' };
        contactDeliveries.set(key, { ...outcome, taskId });
        if (state === 'sent' || state === 'failed') return outcome;
        if (attempt < 3) await sleep(800);
    }
    return outcome;
}
