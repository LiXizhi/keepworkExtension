import * as fs from 'node:fs';
import { dws } from './messagingDingtalk';
import { Incoming, automatedSender, automatedText, dingTalkMessageId, dingtalkMessageTime } from './messagingPolicy';

// The event status endpoint on some DWS versions omits the personal open ID.
// Resolve the authenticated stable user ID; never infer identity from a name.
export async function dingtalkHistorySelf(root:string, profile:string, call=dws):Promise<string> {
    const userId=profile.split(':')[1];
    const args=['chat','+search-msg','--senders',userId,'--limit','1','--no-reactions','--profile',profile,'--format','json'];
    let value=await call(args,root);
    const senders=value?.resolvedFilters?.senders;
    // A newly opened DWS profile can return an empty resolution once. Never
    // retry explicit denials, ambiguous matches, or conflicting identities.
    if (value && !value.error && !value.partial && value.success!==false && value.ok!==false &&
        (senders==null || (Array.isArray(senders) && !senders.length))) {
        await new Promise(resolve=>setTimeout(resolve,300));
        value=await call(args,root);
    }
    const matches=value?.resolvedFilters?.senders;
    const row=Array.isArray(matches)&&matches.length===1?matches[0]:null;
    if(value?.error||value?.partial||value?.success===false||value?.ok===false||row?.status!=='resolved'||row.profile!==profile||row.selected?.userId!==userId||
        typeof row.selected?.openDingTalkId!=='string'||!row.selected.openDingTalkId)
        throw Error('无法核实本人钉钉身份，暂不自动补答');
    return row.selected.openDingTalkId;
}

const DAY = 86400000;
const OVERLAP = 10 * 60000;
export interface DingTalkSyncState { since: number; pending?: { start: number; end: number; cursor: string; visited?: string[] } }
export interface RecoveredMessage extends Incoming { direction: string }

function belongsToCorp(value:any,corp:string) {
    return [value?.corpId,value?.corp_id].every(id=>id==null || id==='' || id===corp);
}

/** Direct events without a conversation ID use the peer's open ID as their local key. */
export async function dingTalkPeerConversation(root:string,profile:string,peer:string,call=dws) {
    if (!dingTalkMessageId(peer) || peer.startsWith('-')) throw Error('无法确认钉钉单聊对象');
    const response=await call(['chat','+conversation-info','--open-dingtalk-id',peer,'--profile',profile,'-f','json'],root);
    const data=response?.result ?? response?.data ?? response;
    const info=data?.conversationInfo;
    if (info?.singleChat!==true || !dingTalkMessageId(info.openConversationId) || info.openConversationId.startsWith('-') ||
        [response,data,info].some(v=>v.success===false || v.error || v.partial || !belongsToCorp(v,profile.split(':')[0])))
        throw Error('无法确认钉钉单聊会话');
    return info.openConversationId;
}

/** One latest page for an already scoped conversation, independent of account backfill. */
export async function latestDingTalkPage(root:string, profile:string, conversation:string, direct:boolean,
    peerKey:boolean, check:()=>void, call=dws, older?:{time:number;cursor:string}) {
    const flags=['--profile',profile,'--format','json'];
    const status=await call(['event','status',...flags],root);
    check();
    const identity=status?.identity;
    if (!identity?.corp_id || !identity.user_id || identity.corp_id+':'+identity.user_id!==profile ||
        status.error || status.success===false) throw Error('DWS identity does not match configured profile');
    const self=identity.open_dingtalk_id || await dingtalkHistorySelf(root,profile,call);
    if (!dingTalkMessageId(self)) throw Error('无法核实本人钉钉身份');
    check();
    const remote=peerKey ? await dingTalkPeerConversation(root,profile,conversation,call) : conversation;
    check();
    const range=older ? ['--time',older.cursor||wallTime(older.time)] : ['--order','desc'];
    const value=await call(['chat','+chat-messages','--group',remote,'--limit','50',...range,'--no-reactions',...flags],root);
    check();
    if (value?.contractVersion!=='im.message-list.v1' || !Array.isArray(value.messages) || value.messages.length>50 ||
        value.error || value.success===false || value.ok===false || value.partial || value.failedCount || value.failures?.length ||
        !belongsToCorp(value,identity.corp_id) ||
        (value.complete!==true && value.hasMore!==true)) throw Error('钉钉会话消息读取不完整');
    const rows: (RecoveredMessage & {remoteConversationId?:string})[]=[];
    for (const row of value.messages) {
        const time=dingtalkMessageTime(row?.createTime);
        if (!dingTalkMessageId(row?.messageId) || !dingTalkMessageId(row.senderId) || !Number.isFinite(time) || time<=0 ||
            row.conversationId!==remote || !belongsToCorp(row,identity.corp_id))
            throw Error('钉钉会话消息身份或时间不匹配');
        const text=typeof row.text==='string' && row.text.trim() ? row.text.slice(0,16000) : '[非文本消息]';
        const outgoing=row.senderId===self || row.senderId===identity.user_id;
        if (peerKey && !outgoing && row.senderId!==conversation) throw Error('钉钉单聊对象不匹配');
        rows.push({id:row.messageId, conversation, sender:row.senderId, time, text,
            ...(peerKey ? {remoteConversationId:remote} : {}), kind:direct?'direct':'group', direction:outgoing?'out':'in',
            automated:automatedSender(row)||automatedText(text)||text==='[非文本消息]'});
    }
    // hasMore alone refers to older pages, not to gaps in the latest window.
    const cursor=value.nextPage?.time;
    const nextOlder=value.hasMore ? (typeof cursor==='string'&&Number.isFinite(Date.parse(cursor))?cursor:undefined) : value.truncated?undefined:'';
    if(older && nextOlder && nextOlder===older.cursor)throw Error('钉钉分页位置未前进');
    return {rows,partial:value.truncated===true,self,nextOlder};
}
// DWS list-all uses China-local wall times, independent of the daemon's timezone.
function wallTime(time: number) { return new Date(time + 8 * 3600000).toISOString().slice(0,19).replace('T',' '); }
export function historyPage(value: any, self: string, userId: string, corp?: string): { messages: RecoveredMessage[]; next: string } {
    const result = value?.result;
    if (value?.success !== true || !result || !Array.isArray(result.conversationMessagesList) || typeof result.hasMore !== 'boolean' || value.partial || value.failures?.length)
        throw Error('钉钉历史消息读取不完整，保留补收位置');
    const messages: RecoveredMessage[] = [];
    for (const chat of result.conversationMessagesList) {
        if (typeof chat.singleChat !== 'boolean' || !Array.isArray(chat.messages)) throw Error('钉钉历史会话格式无法识别');
        for (const row of chat.messages) {
            if (corp && [chat.corpId,chat.corp_id,row.corpId,row.corp_id].some(id => id != null && id !== '' && id !== corp)) continue;
            const conversation = row.openConversationId || chat.openConversationId;
            const time = dingtalkMessageTime(row.createTime);
            if (!row.openMessageId || !conversation || !row.senderOpenDingTalkId || !Number.isFinite(time) || time <= 0)
                throw Error('钉钉历史消息缺少身份或时间，保留补收位置');
            const text = typeof row.content === 'string' && row.content.trim() ? row.content : '[非文本消息]';
            messages.push({id:String(row.openMessageId), conversation:String(conversation), sender:String(row.senderOpenDingTalkId), time,
                text:text.slice(0,16000), kind:chat.singleChat?'direct':'group',
                direction:(self && row.senderOpenDingTalkId===self) || row.sender===userId || row.senderOpenDingTalkId===userId ? 'out':'in',
                automated:/^(robot|bot|app)$/i.test(row.sendType||'') || text==='[非文本消息]' || automatedText(text)});
        }
    }
    const next = result.hasMore ? String(result.nextCursor || '') : '';
    if (result.hasMore && (!next || next==='0')) throw Error('钉钉历史消息分页游标缺失');
    return {messages, next};
}

/** One bounded page per step. Inbox must commit before the cursor can advance. */
export class DingTalkHistorySync {
    state: DingTalkSyncState;
    constructor(private file: string, seed: number, private profile: string, private root: string, private self: string,
        private store: (rows: RecoveredMessage[]) => Promise<void>, private call = dws) {
        try {
            this.state = JSON.parse(fs.readFileSync(file,'utf8'));
            const p = this.state.pending;
            if (!Number.isFinite(this.state.since) || this.state.since <= 0 || (p && (!Number.isFinite(p.start) || !Number.isFinite(p.end) || p.end<=p.start || typeof p.cursor!=='string')))
                throw Error('Invalid checkpoint');
        } catch (error: any) {
            if (error.code !== 'ENOENT') throw Error('钉钉补收记录无法读取，未跳过历史消息');
            this.state = {since:Math.max(1,Math.floor(seed/1000)*1000)};
            this.save();
        }
    }
    private save() { fs.writeFileSync(this.file+'.tmp',JSON.stringify(this.state),{mode:0o600});fs.renameSync(this.file+'.tmp',this.file); }
    async step(now: number, active: () => boolean): Promise<boolean> {
        if (!active()) return false;
        if (!this.state.pending) {
            const start = Math.max(1,this.state.since-OVERLAP), end = Math.min(Math.floor(now/1000)*1000,start+DAY);
            if (end<=this.state.since) return false;
            this.state.pending = {start,end,cursor:'0'}; this.save();
        }
        const p = this.state.pending;
        const value = await this.call(['chat','message','list-all','--start',wallTime(p.start),'--end',wallTime(p.end),
            '--cursor',p.cursor,'--limit','100','--profile',this.profile,'--format','json'],this.root);
        if (!active()) return false;
        const [corp,user] = this.profile.split(':');
        const page = historyPage(value,this.self,user,corp);
        if (page.next && (page.next===p.cursor || p.visited?.includes(page.next))) throw Error('钉钉历史消息分页没有前进');
        await this.store(page.messages.filter(m=>m.time>=p.start && m.time<=p.end));
        if (!active()) return false;
        if (page.next) this.state.pending = {...p,cursor:page.next,visited:[...(p.visited||[]),p.cursor]};
        else this.state = {since:p.end};
        this.save();
        return !!page.next || p.end < Math.floor(now/1000)*1000;
    }
}
