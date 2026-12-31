import { execFile } from 'node:child_process';
import * as path from 'node:path';
import { wechatWindowScript } from './wechatWindowScript';

/** A local window grant expires if the client closes or replaces its main window. */
export type WechatWindowIdentity = { hwnd: string; pid: number; started: string; sendMode?: 'confirm' | 'session'; chatReadVersion?: 1; imagePreview?: true; history?: true };
type WindowPreview = { key?:string; name: string; preview: string; time: string; pinned: boolean };
export type WechatWindowSnapshot = { status: string; notice?: string; expired?: boolean; rows?: WindowPreview[] };
export type WechatChatSnapshot = {
    verified: true; recipient: string; truncated?: boolean;
    messages: {text: string; time?: string; sender?: string; direction?: 'incoming' | 'outgoing'; imagePreview?: string; videoDuration?: string}[];
    history?: {version:2; maxMessages:100; screens:number; visibleCount:number; restored:boolean;
        unverifiedReason?:'gap'|'stationary'|'bottom'|'empty'|'scroll';
        reason:'start'|'limit'|'interrupted'|'unverified'|'timeout'|'size'};
};
export type WechatDirectory = { rows: WindowPreview[]; complete:boolean; restored:boolean; notice?:string };
export interface WechatWindowAdapter {
    directory?(window:WechatWindowIdentity,signal:AbortSignal):Promise<WechatDirectory>;
    readonly sendGrantVersion?: 1;
    readonly chatReadVersion?: 1;
    readonly imagePreviewVersion?: 1;
    readonly historyVersion?: 2;
    select(persona: string, offerSessionSend?: boolean, offerChatRead?: boolean, offerImagePreview?: boolean, offerHistory?: boolean): Promise<WechatWindowIdentity>;
    read(window: WechatWindowIdentity,directory?:boolean): Promise<WechatWindowSnapshot>;
    readChat?(window: WechatWindowIdentity, recipient: string, signal?: AbortSignal,rowKey?:string,includeImagePreviews?:boolean,rowContext?:string[],includeHistory?:boolean): Promise<WechatChatSnapshot>;
    send?(window: WechatWindowIdentity, recipient: string, text: string, signal: AbortSignal,rowKey?:string): Promise<string>;
}

type WindowRequest = {action:'select';persona:string;offerSessionSend?:true;offerChatRead?:true;offerImagePreview?:true;offerHistory?:true} | {action:'read';window:WechatWindowIdentity;directory?:boolean} |
    {action:'directory';window:WechatWindowIdentity} |
    {action:'read-chat';rowKey?:string;window:WechatWindowIdentity;recipient:string;includeImagePreviews?:true;rowContext?:string[];includeHistory?:true} |
    {action:'send';rowKey?:string;window:WechatWindowIdentity;recipient:string;text:string};
const unknownSend = '无法确认微信发送结果，请先查看会话，避免重复发送';

function run(request: WindowRequest, signal?: AbortSignal): Promise<unknown> {
    signal?.throwIfAborted();
    const exe = path.join(process.env.SystemRoot || 'C:/Windows', 'System32/WindowsPowerShell/v1.0/powershell.exe');
    // The bootstrap and script are shipped with the daemon. Request fields are JSON data only.
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);' +
        '$packet=[Console]::In.ReadToEnd()|ConvertFrom-Json;' +
        '& ([ScriptBlock]::Create($packet.script)) $packet.request';
    return new Promise((resolve, reject) => {
        const maxBuffer = request.action==='directory' ? 8*1024*1024 :
            request.action==='read-chat' && request.includeHistory ? 2*1024*1024 : 256*1024;
        const child = execFile(exe, ['-NoProfile', '-NonInteractive', '-STA', '-Command', bootstrap],
            { windowsHide: true, signal, timeout: {select:125_000, read:18_000, directory:125_000, 'read-chat':125_000, send:150_000}[request.action], maxBuffer, encoding: 'utf8' },
            (error, stdout) => {
                if (error) {
                    let reason = '无法访问本机微信窗口，请打开微信主窗口并重试';
                    if (request.action === 'send') reason = unknownSend;
                    else if (request.action === 'select' && error.killed) reason = '本机微信窗口授权超时，请重新点击连接';
                    reject(Error(reason));
                    return;
                }
                let result;
                try { result = JSON.parse(stdout); }
                catch { reject(Error(request.action === 'send' ? unknownSend : '微信窗口检查未返回结果')); return; }
                if (result?.ok === true) { resolve(result.value); return; }
                const detail = result?.ok === false && typeof result.error === 'string' && result.error;
                reject(Error(detail || (request.action === 'send' ? unknownSend : '微信窗口检查失败')));
            });
        child.stdin?.on('error', () => {}); // Early process termination is reported by execFile.
        child.stdin?.end(JSON.stringify({ script: wechatWindowScript, request }), 'utf8');
    });
}

export const windowsWechat: WechatWindowAdapter | undefined = process.platform === 'win32' ? {
    sendGrantVersion: 1,
    chatReadVersion: 1,
    imagePreviewVersion: 1,
    historyVersion: 2,
    async select(persona, offerSessionSend = false, offerChatRead = false, offerImagePreview = false, offerHistory = false) {
        const offered = offerSessionSend === true;
        const images = offerChatRead === true && offerImagePreview === true;
        const history = offerChatRead === true && offerHistory === true;
        const id = await run({ action: 'select', persona, ...(offered ? {offerSessionSend:true} : {}),
            ...(images ? {offerImagePreview:true} : {}),
            ...(history ? {offerHistory:true} : {}),
            ...(offerChatRead === true ? {offerChatRead:true} : {}) }) as WechatWindowIdentity;
        if (!id || !Number.isInteger(id.pid) || id.pid <= 0 || !/^\d{1,20}$/.test(id.hwnd) || !/^\d{1,20}$/.test(id.started))
            throw Error('微信窗口已变化，请重新选择');
        const grant: WechatWindowIdentity = {hwnd:id.hwnd, pid:id.pid, started:id.started};
        if (offered) grant.sendMode = id.sendMode === 'session' ? 'session' : 'confirm';
        if (offerChatRead === true && id.chatReadVersion === 1) grant.chatReadVersion = 1;
        if (images && grant.chatReadVersion === 1 && id.imagePreview === true) grant.imagePreview = true;
        if (history && grant.chatReadVersion === 1 && id.history === true) grant.history = true;
        return grant;
    },
    async directory(window,signal) {
        return await run({action:'directory',window},signal) as WechatDirectory;
    },
    async read(window,directory=false) {
        return await run({ action: 'read', window, directory }) as WechatWindowSnapshot;
    },
    async readChat(window, recipient, signal,rowKey,includeImagePreviews,rowContext,includeHistory) {
        if (window.chatReadVersion !== 1) throw Error('请重新连接 Windows 微信并勾选「允许读取指定会话的可见消息」');
        const images = rowKey && window.imagePreview === true && includeImagePreviews === true;
        const history = rowKey && window.history === true && includeHistory === true;
        const result = await run({action:'read-chat', window, recipient,rowKey,rowContext,
            ...(images ? {includeImagePreviews:true} : {}), ...(history ? {includeHistory:true} : {})}, signal) as WechatChatSnapshot | undefined;
        if (result?.verified !== true || typeof result.recipient !== 'string' || !recipient ||
            !(result.recipient === recipient || (Array.from(recipient).length >= 2 && result.recipient.endsWith(recipient))) ||
            !Array.isArray(result.messages) || !result.messages.every(m => m && typeof m.text === 'string' && (m.sender === undefined || typeof m.sender === 'string'))) {
            throw Error('无法确认指定会话的可见消息，请重新检查微信窗口');
        }
        return result;
    },
    async send(window, recipient, text, signal,rowKey) {
        const receipt = await run({action:'send', window, recipient, text,rowKey}, signal) as
            {verified?:boolean; recipient?:string; requestedRecipient?:string; text?:string} | undefined;
        const resolved = receipt?.recipient;
        const matches = typeof resolved === 'string' && (resolved === recipient ||
            (receipt?.requestedRecipient === recipient && Array.from(recipient).length >= 2 && resolved.includes(recipient)));
        if (receipt?.verified !== true || !matches || receipt.text !== text) throw Error(unknownSend);
        return '微信「' + resolved + '」中已核实本次发出的消息：' + text;
    },
} : undefined;
