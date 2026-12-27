import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { dws } from './messagingDingtalk';
import { dingTalkPeerConversation } from './messagingDingtalkSync';
import { dingTalkMessageId, Incoming } from './messagingPolicy';
import { rasterType, maxTaskImageBytes, replyImageCapability } from './messagingImage';

function resources(text: string): string[] {
    return Array.from(text.matchAll(/\[图片(?:消息)?\]\(mediaId=(@[^\s()]{1,512})\)/g), m => m[1]);
}

function invalid(): never {
    throw Error('钉钉未返回可验证的原图，请在钉钉中查看');
}

// DWS owns filenames. Accept only ordinary files in the private output directory,
// never a path supplied by the caller or extracted from message text.
function readRaster(cwd: string, local: unknown, size: unknown) {
    if (typeof local !== 'string' || !/^images[\\/][^\\/\x00-\x1f:]+$/.test(local)) invalid();
    const dir = path.join(cwd, 'images');
    const file = path.resolve(cwd, local);
    if (path.dirname(file) !== dir || !fs.lstatSync(dir).isDirectory()) invalid();
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.nlink !== 1 || stat.size !== size ||
        stat.size > replyImageCapability.maxBytes || path.dirname(fs.realpathSync(file)) !== dir) invalid();
    const bytes = fs.readFileSync(file);
    const mimeType = rasterType(bytes);
    if (!mimeType || bytes.length !== size) invalid();
    return {mimeType, data:bytes.toString('base64')};
}

/** The caller has already resolved this exact row in the persona's scoped inbox. */
export async function downloadInboxImages(profile: string, row: Incoming, check: () => void, peerKey: boolean) {
    const ids = resources(row.text);
    if (!ids.length || ids.length > 4 || !dingTalkMessageId(row.id) || row.id.startsWith('-')) invalid();
    const cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-inbox-')));
    const flags = ['--profile',profile,'-f','json'];
    try {
        check();
        const status = await dws(['event','status',...flags],cwd);
        const user = status?.identity;
        if (!user?.corp_id || !user.user_id || user.corp_id + ':' + user.user_id !== profile || status.success === false)
            throw Error('无法确认钉钉账号，请检查登录后重试');
        check();
        const conversation = peerKey ? await dingTalkPeerConversation(cwd,profile,row.conversation) : row.conversation;
        check();
        const result = await dws(['chat','+messages-mget','--msg-ids',row.id,'--no-reactions',
            '--download-resources','--output-dir','images',...flags],cwd);
        check();
        const message = result?.messages?.[0], ledger = result?.resourceDownloads;
        if (result?.complete !== true || result.success === false || result.hasMore || result.partial ||
            result.failedCount || result.failures?.length || !Array.isArray(result.messages) || result.messages.length !== 1 ||
            message?.messageId !== row.id || message.conversationId !== conversation || message.senderId !== row.sender ||
            [message.corp_id, message.corpId].some(corp => corp != null && corp !== user.corp_id) ||
            !['picture','image','richtext','photo'].includes(String(message.messageType || message.msgType).toLowerCase()) ||
            !Array.isArray(message.resourceRefs) || ledger?.ok !== true || ledger.partial || ledger.failedCount || ledger.failures?.length ||
            !Array.isArray(ledger.downloads) || ledger.downloads.length !== new Set(ids).size) invalid();
        let total = 0;
        const images = ids.map(id => {
            if (!message.resourceRefs.some((ref:any) => ref?.type === 'mediaId' && ref.resourceId === id)) invalid();
            const entry = ledger.downloads.find((d:any) => d?.resourceType === 'mediaId' && d.resourceId === id && d.messageId === row.id);
            if (!entry || !Number.isSafeInteger(entry.sizeBytes) || (total += entry.sizeBytes) > maxTaskImageBytes) invalid();
            try { return readRaster(cwd, entry.localPath, entry.sizeBytes); }
            catch { return invalid(); }
        });
        return {messageId:row.id, images};
    } finally {
        await fs.promises.rm(cwd, {recursive:true, force:true, maxRetries:3}).catch(() => {});
    }
}
