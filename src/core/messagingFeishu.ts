import * as fs from 'node:fs';
import * as path from 'node:path';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { Incoming, splitReply, automatedSender, automatedText, dingTalkMessageId } from './messagingPolicy';
import { cliSearchDirs, globalModuleDirs, cliChildEnv } from './cliPaths';

export const FEISHU_MESSAGE_SCOPES = 'contact:user.basic_profile:readonly offline_access search:message im:chat:read im:message:readonly im:message.group_msg:get_as_user im:message.p2p_msg:get_as_user im:message.send_as_user';
export function resolveLark(): string {
    const binary = process.platform === 'win32' ? 'lark-cli.exe' : 'lark-cli';
    const dirs = (process.env.PATH || '').split(path.delimiter).filter(Boolean);
    const candidates = [process.env.KEEPWORK_LARK_PATH || '',
        ...[...dirs, ...cliSearchDirs()].map(dir => path.join(dir, binary)),
        ...globalModuleDirs().map(dir => path.join(dir, 'node_modules/@larksuite/cli/bin', binary))];
    const found = candidates.find(file => path.isAbsolute(file) && fs.existsSync(file) && fs.statSync(file).isFile());
    if (!found) throw Error('Lark CLI unavailable; install @larksuite/cli');
    return found;
}
// Never return raw CLI diagnostics: they can include account or credential data.
export function lark(args: string[], cwd: string, signal?: AbortSignal): Promise<any> {
    return new Promise((resolve, reject) => {
        const child = spawn(resolveLark(), args, {cwd, shell:false, windowsHide:true, stdio:'pipe', signal, env:cliChildEnv()});
        let output = '', diagnostics = '', settled = false;
        const finish = (error?: Error, value?: any) => { if (settled) return; settled=true; clearTimeout(timer); error ? reject(error) : resolve(value); };
        const timer = setTimeout(() => {child.kill(); finish(Error('Feishu CLI timed out'));}, 45000);
        child.stdin.end(); child.stdout.setEncoding('utf8'); child.stderr.setEncoding('utf8');
        child.stdout.on('data', chunk => {output+=chunk;if(output.length>4_000_000){child.kill();finish(Error('Feishu response too large'));}});
        child.stderr.on('data', chunk => {diagnostics=(diagnostics+chunk).slice(-8000);});
        child.on('error', () => finish(Error(signal?.aborted ? 'Cancelled' : 'Lark CLI unavailable')));
        child.on('close', code => {
            let value: any; try {value=JSON.parse(output);} catch { /* classified below */ }
            if (!code && value && value.ok!==false && !value.error && (!value.code || value.code===0)) return finish(undefined,value);
            for(const raw of [output,diagnostics]){
                let failure:any;
                try { failure=JSON.parse(raw); } catch { continue; }
                if(failure?.ok===false && String(failure.error?.code)==='230027')
                    return finish(Object.assign(Error('Feishu permission denied (230027)'),{notSent:true}));
            }
            const errorText=output+' '+diagnostics;
            finish(Error(/scope|permission|9999167[29]|forbidden/i.test(errorText) ? 'Feishu permission denied; authorize personal messaging scopes: '+FEISHU_MESSAGE_SCOPES : /token|auth login|unauthorized|未登录/i.test(errorText) ? 'Feishu login required' : 'Feishu CLI request failed'));
        });
    });
}
export async function feishuIdentity(root: string, profile?: string, call = lark) {
    const value=await call(['auth','status','--json','--verify',...(profile?['--profile',profile.split(':')[0]]:[])],root);
    const user=value.identities?.user;
    if(user?.status!=='ready'||user.available!==true||user.verified!==true||!user.openId||!value.appId)throw Error('Feishu login required');
    const id=value.appId+':'+user.openId;
    if(profile&&id!==profile)throw Error('Feishu identity does not match configured profile');
    return {id,self:String(user.openId)};
}
export function feishuIncoming(row: any, chat: any, self: string): Incoming | null {
    const sender=row.sender?.id||row.sender?.open_id;
    const numeric=Number(row.create_time);const time=Number.isFinite(numeric)?numeric:Date.parse(row.create_time);
    if(row.deleted||!row.message_id||!sender||!Number.isFinite(time)||!time||!['text','post'].includes(row.msg_type||row.message_type)||typeof row.content!=='string')return null;
    if(automatedSender(row))return null;
    let content=row.content;
    try {const parsed=JSON.parse(content);if(typeof parsed.text==='string')content=parsed.text;} catch { /* shortcuts render plain text */ }
    const mentionedSelf=!!self && Array.isArray(row.mentions) && row.mentions.some((m:any)=>(typeof m.id==='string'?m.id:m.id?.open_id)===self);
    return {id:row.message_id,conversation:chat.chat_id,sender,text:content,time:time<1e12?time*1000:time,automated:automatedText(content),
        mentionedSelf, thread:typeof row.thread_id === 'string' ? row.thread_id : undefined,
        kind:chat.chat_mode==='p2p'?'direct':mentionedSelf?'mention':'group'};
}
export type FeishuMedia = {feishuType?:string;feishuImageKeys?:string[];feishuLink?:string};
type FeishuRow = Incoming & FeishuMedia & {direction:string;senderName?:string;chatName?:string;messagePosition?:number};

// Render the CLI's structured message placeholders for the inbox only. Never
// use card content, file names or resource keys as a live reply trigger.
function feishuInboxRow(row:any,chat:string,mode:string,self:string):FeishuRow|null {
    const label=(name:unknown,id:string)=>typeof name==='string' && name.trim()!==id && !/[\x00-\x1f]/.test(name)
        ? name.trim().slice(0,128)||undefined : undefined;
    const kind=String(row.msg_type||row.message_type||'unknown');
    const keys:string[]=[];
    let text:string=typeof row.content==='string'?row.content:'';
    if(kind==='image'||kind==='post'){
        if(kind==='image'){
            let key=text.trim();
            try {key=JSON.parse(text)?.image_key;} catch { /* rendered CLI marker */ }
            if(typeof key==='string' && /^img_[\w-]{1,500}$/.test(key))keys.push(key);
        }
        text=text.replace(/\[(?:image|图片):\s*(img_[\w-]{1,500})\]|!\[[^\]\n]*\]\((img_[\w-]{1,500})\)|<(?:img|image)\b[^>]*\b(?:key|image_key)="(img_[\w-]{1,500})"[^>]*>/gi,
            (_,a,b,c)=>{if(keys.length<4)keys.push(a||b||c);return '[图片]';});
        if(kind==='image')text='[图片]';
    }else if(kind==='interactive'){
        const card=/^\s*<card(?:\s+title="([^"]*)")?[^>]*>([\s\S]*)<\/card>\s*$/i.exec(text);
        if(card)text=((card[1]||'')+'\n\n'+card[2].trim()).trim();
        if(!text)text='[消息卡片]';
    }else if(['video','media','folder','file'].includes(kind)){
        let name=/\b(?:file_name|name)="([^"]+)"/.exec(text)?.[1]||'';
        try {name=JSON.parse(text)?.file_name||name;} catch { /* rendered CLI content */ }
        text=(kind==='file'?'[文件] ':kind==='folder'?'[文件夹] ':'[视频] ')+(/https?:\/\//.test(text)?text:name);
    }else if(kind!=='text'&&!/https?:\/\//.test(text)){
        const labels=new Map([['sticker','[表情]'],['audio','[语音]'],['merge_forward','[合并转发]'],['share_user','[个人名片]'],['share_chat','[群名片]']]);
        text=labels.get(kind)||'[其他消息]';
    }
    const normalized={...row,sender_type:undefined,senderType:undefined,sender:{id:row.sender?.id||row.sender?.open_id},msg_type:'text',content:text.trim()};
    const item=feishuIncoming(normalized,{chat_id:chat,chat_mode:mode},self);
    if(!item)return null;
    if(!dingTalkMessageId(item.id)||!dingTalkMessageId(item.sender)||item.sender.startsWith('-'))throw Error('飞书消息标识无效');
    const position=Number(row.message_position);
    const result:FeishuRow={...item,text:item.text.slice(0,16000),direction:item.sender===self?'out':'in',
        senderName:item.sender===self?undefined:label(row.sender?.name||row.sender?.localized_name,item.sender),
        chatName:label(row.chat_name,chat),messagePosition:Number.isSafeInteger(position)&&position>=0?position:undefined};
    if(kind!=='text'){
        result.feishuType=kind.slice(0,48);
        if(keys.length)result.feishuImageKeys=keys;
        if(typeof row.message_app_link==='string' && row.message_app_link.length<=2048)try {
            const link=new URL(row.message_app_link);
            if(['https://applink.feishu.cn','https://applink.larksuite.com'].includes(link.origin)
                && !link.username&&!link.password&&link.pathname==='/client/chat/open'&&link.searchParams.get('openChatId')===chat)
                result.feishuLink=link.href;
        }catch { /* no trusted original link */ }
    }
    return result;
}

// History only produces rows for the inbox. It never calls the event handler
// or touches the personal poller's cursor, even for a recent @mention.
export async function readFeishuHistory(root:string, profile:string, check:()=>void,
    focus?:{conversation:string;direct:boolean;older?:{time:number;cursor:string}}, call=lark, file?:string) {
    const invalid=()=>Error('飞书历史消息不完整或会话不匹配，请刷新后重试');
    const chatId=(id:unknown):id is string=>typeof id==='string' && /^oc_[a-zA-Z0-9_-]{1,253}$/.test(id);
    if (focus && !chatId(focus.conversation)) throw invalid();
    check();
    const {self}=await feishuIdentity(root,profile,call);
    const now=Math.floor(Date.now()/1000)*1000;
    // Same private, independent checkpoint as Rust. Do not advance before
    // the inbox write completes. Overlap covers delayed search indexing.
    const day=86400000, overlap=600000;
    let state:{since:number;pending?:{start:number;end:number;cursor:string;visited:string[]}}={since:now-day+overlap};
    if(file) {
        try {state=JSON.parse(fs.readFileSync(file,'utf8'));}
        catch(error:any){if(error.code!=='ENOENT')throw invalid();}
        if(!Number.isSafeInteger(state?.since)||state.since<=0)throw invalid();
    }
    const start=Math.max(1,state.since-overlap);
    const window=state.pending||{start,end:Math.min(now,start+day),cursor:'0',visited:[]};
    if(!Number.isSafeInteger(window.start)||!Number.isSafeInteger(window.end)||window.start<=0||window.end>now||
        window.end<=window.start||window.end-window.start>day||typeof window.cursor!=='string'||!window.cursor||
        window.cursor.length>16384||window.cursor.startsWith('-')||!Array.isArray(window.visited)||window.visited.length>10000)throw invalid();
    const iso=(time:number)=>new Date(time).toISOString().replace(/\.\d{3}Z$/, '+00:00');
    const rows:FeishuRow[]=[];
    let more=false, nextOlder:string|undefined;
    const selector=focus ? ['+chat-messages-list','--chat-id',focus.conversation,'--order','desc']
        : ['+messages-search','--start',iso(window.start),'--end',iso(window.end)];
    if(focus?.older)selector.push(...(focus.older.cursor?['--page-token',focus.older.cursor]:['--end',iso(focus.older.time+60000)]));
    for (let page=0;page<3;page++) {
        const cursor=window.cursor==='0'?'':window.cursor;
        check();
        const result=await call(['im',...selector,'--page-size','50','--no-reactions','--as','user',
            '--profile',profile.split(':')[0],'--format','json',...(cursor?['--page-token',cursor]:[])],root);
        const data=result?.data||result;
        if (!Array.isArray(data?.messages) || data.messages.length>50 ||
            [result,data].some(v=>v.partial || v.ok===false || v.error) ||
            (focus && data.chat_id!==undefined && data.chat_id!==focus.conversation)) throw invalid();
        for (const row of data.messages) {
            const chat=row?.chat_id===undefined ? focus?.conversation : row.chat_id;
            const mode=focus?(focus.direct?'p2p':'group'):row?.chat_type;
            if (!row || !chatId(chat) || !['group','p2p'].includes(mode) || (focus && chat!==focus.conversation) ||
                (row.chat_type!==undefined && row.chat_type!==mode)) throw invalid();
            const item=feishuInboxRow(row,chat,mode,self);
            if (!item) continue;
            if (!focus && (item.time<window.start || item.time>window.end)) continue;
            rows.push(item);
        }
        if (data.truncated===true || (data.has_more!=null && typeof data.has_more!=='boolean')) throw invalid();
        if(focus){
            const token=data.page_token;
            if(data.has_more && (typeof token!=='string'||!token||token.length>16384||token.startsWith('-')||token.includes('\0')||token===focus.older?.cursor))throw invalid();
            nextOlder=data.has_more?token:'';
            break;
        }
        more=data.has_more===true;
        if (!more) break;
        const next=data.page_token;
        if (typeof next!=='string'||!next||next.startsWith('-')||next.length>16384||next===window.cursor||window.visited.includes(next)) throw invalid();
        window.visited.push(window.cursor);
        window.cursor=next;
    }
    check();
    await feishuIdentity(root,profile,call);
    check();
    state=more ? {since:state.since,pending:window} : {since:window.end};
    return {rows,nextOlder,partial:more||state.since<now-60000,since:state.since,commit() {
        if(!file)return;
        check();
        fs.writeFileSync(file+'.tmp',JSON.stringify(state),{mode:0o600});
        fs.renameSync(file+'.tmp',file);
    }};
}

// One sweep at a time; bounded pages fail visibly instead of advancing past unread data.
export async function pollFeishu(root:string, profile:string, file:string, onMessage:(message:Incoming)=>void|Promise<void>, onError:(error:Error)=>void, onPoll:(time:number)=>void, call=lark, interval=600000, signal?:AbortSignal,onDisplay?:(rows:FeishuRow[])=>void) {
    const controller=new AbortController(); let timer:NodeJS.Timeout|undefined;
    const abort=()=>{controller.abort();clearTimeout(timer);};
    if(signal?.aborted)throw Error('Cancelled');
    signal?.addEventListener('abort',abort,{once:true});
    // Search the last 11 minutes (10-minute interval plus overlap) across conversations. Never enumerate the account's chats.
    // One search page per tick bounds work even for very large accounts.
    let checkpoint:{since:number;window?:{start:number;end:number;token:string}}={since:Date.now()};
    try{const saved=JSON.parse(fs.readFileSync(file,'utf8'));if(Number.isFinite(saved.since))checkpoint={since:saved.since,window:saved.window};}catch{/* first connection */}
    const save=()=>{fs.writeFileSync(file+'.tmp',JSON.stringify(checkpoint),{mode:0o600});fs.renameSync(file+'.tmp',file);};
    save();
    const sweep=async()=>{
        const identity=await feishuIdentity(root,profile,(args,cwd)=>call(args,cwd,controller.signal));
        if(controller.signal.aborted)throw Error('Cancelled');
        const end=Date.now();
        const window=checkpoint.window||{start:Math.max(checkpoint.since,end-660000),end,token:''};
        checkpoint.window=window;save();
        const result=await call(['im','+messages-search','--start',new Date(window.start).toISOString().replace(/\.\d{3}Z$/, '+00:00'),'--end',new Date(window.end).toISOString().replace(/\.\d{3}Z$/, '+00:00'),
            '--page-size','50','--no-reactions','--as','user','--profile',profile.split(':')[0],'--format','json',
            ...(window.token?['--page-token',window.token]:[])],root,controller.signal);
        if(controller.signal.aborted)throw Error('Cancelled');
        const data=result.data||result;
        if(!Array.isArray(data.messages))throw Error('Unexpected Feishu search response');
        if(data.has_more&&(!data.page_token||data.page_token===window.token))throw Error('Feishu pagination incomplete');
        const display:FeishuRow[]=[];
        for(const row of data.messages){
            if(!row.chat_id||!['p2p','group'].includes(row.chat_type))continue;
            if(onDisplay && (row.msg_type!=='text'||automatedSender(row))){
                const item=feishuInboxRow(row,row.chat_id,row.chat_type,identity.self);
                if(item&&item.time>=window.start&&item.time<=window.end)display.push(item);
            }
            const message=feishuIncoming(row,{chat_id:row.chat_id,chat_mode:row.chat_type},identity.self);
            if(message&&message.time>=window.start&&message.time<=window.end)await onMessage(message);
        }
        if(controller.signal.aborted)throw Error('Cancelled');
        if(display.length)onDisplay?.(display);
        // Continue dense windows next tick; never burst through all their pages.
        if(data.has_more)window.token=data.page_token;else delete checkpoint.window;
        save();onPoll(end);
    };
    const schedule=()=>{if(controller.signal.aborted)return;timer=setTimeout(()=>{void sweep().then(schedule).catch(error=>{if(!controller.signal.aborted)onError(error);});},interval);timer.unref();};
    try{await sweep();schedule();}catch(error){controller.abort();throw error;}
    return ()=>{abort();signal?.removeEventListener('abort',abort);};
}
// Read only the active conversation, never other chats. Bounds are explicit in the model prompt.
export async function feishuConversation(root: string, profile: string, target: Incoming, signal?: AbortSignal, call = lark): Promise<Incoming[]> {
    const identity = await feishuIdentity(root, profile, (args, cwd) => call(args, cwd, signal));
    const read = async (selector: string[]) => {
        const result = await call(['im', ...selector, '--order', 'desc', '--page-size', '50', '--no-reactions', '--as', 'user', '--profile', profile.split(':')[0], '--format', 'json'], root, signal);
        const data = result.data || result;
        if (!Array.isArray(data.messages)) throw Error('Unexpected Feishu conversation response');
        return data.messages;
    };
    // CLI timestamps may have minute precision. Positions are local to a page's
    // conversation or thread. Older CLIs only provide the requested desc order.
    const chronological = (rows: any[]) => {
        const page: {message:Incoming; position:number}[] = [];
        const unpositioned = new Set<number>();
        for (const row of rows.slice().reverse()) {
            if (row.chat_id && row.chat_id !== target.conversation) continue;
            // Include bot/AI messages and media placeholders as context, never as reply triggers.
            const message = feishuIncoming({...row, sender_type:undefined, senderType:undefined, sender:{id:row.sender?.id || row.sender?.open_id},
                msg_type:'text', content:typeof row.content === 'string' ? row.content : '[非文本消息]'},
                {chat_id:target.conversation, chat_mode:target.kind === 'direct' ? 'p2p' : 'group'}, identity.self);
            if (!message) continue;
            message.automated = automatedSender(row) || message.automated;
            const position = /^\d+$/.test(String(row.message_position)) ? Number(row.message_position) : NaN;
            if (!Number.isSafeInteger(position)) unpositioned.add(message.time);
            page.push({message,position});
        }
        return page.sort((a,b) => a.message.time - b.message.time ||
            (unpositioned.has(a.message.time) ? 0 : a.position - b.position)).map(entry=>entry.message);
    };
    const chat = chronological(await read(['+chat-messages-list', '--chat-id', target.conversation]));
    const thread = target.thread || chat.find(row => row.id === target.id)?.thread;
    const pages = [chat];
    if (thread) pages.push(chronological(await read(['+threads-messages-list', '--thread', thread])));
    // Anchor each page at the target. An unanchored same-minute row cannot be
    // proved earlier, so keep it after the target for the human takeover check.
    const messages = new Map<string, Incoming>();
    const before = new Set<string>();
    for (const page of pages) {
        const index = page.findIndex(row => row.id === target.id);
        for (const [i,row] of page.entries()) {
            if (messages.has(row.id)) continue;
            messages.set(row.id,row);
            if (i < index) before.add(row.id);
        }
    }
    if (signal?.aborted) throw Error('Cancelled');
    const relativeOrder = (row: Incoming) => row.id === target.id ? 0 : before.has(row.id) ? -1 : 1;
    return [...messages.values()].sort((a,b) => a.time-b.time || relativeOrder(a)-relativeOrder(b));
}
export { conversationContext as feishuContext } from './messagingPolicy';

async function chatInfo(root:string,profile:string,group:string,call:typeof lark,signal?:AbortSignal) {
    const result=await call(['im','chats','get','--chat-id',group,'--as','user','--profile',profile.split(':')[0],'--format','json'],root,signal);
    const data=result.data||result;
    if(result.ok===false || result.error || (data.chat_id!==undefined && data.chat_id!==group) || data.chat_mode==='p2p')
        throw Error('Group information unavailable');
    return data;
}

export class FeishuDelivery {
    constructor(private root:string,private profile:string,private beforeSend?:()=>Promise<void>,private call=lark){}
    async create(_message:Incoming){return '';}
    async update(_card:string,_text:string,_status:number){}
    async send(message:Incoming,id:string,text:string){
        try {await feishuIdentity(this.root,this.profile,this.call);}
        catch(error){throw Object.assign(Error((error as Error).message),{notSent:true});}
        const marker=text.match(/^【[^【】\r\n]{1,80}\s*·\s*AI】/)?.[0] || '';
        const parts=marker?splitReply(text.slice(marker.length),6000-Buffer.byteLength(marker)).map(part=>marker+part):splitReply(text);
        let remoteMessageId:string|undefined;
        for(const [index,part] of parts.entries()){
            await this.beforeSend?.();
            const receipt=await this.call(['im','+messages-reply','--as','user','--profile',this.profile.split(':')[0],'--message-id',message.id,'--text',part,'--idempotency-key',createHash('sha256').update(id+':'+index).digest('hex').slice(0,48),'--format','json'],this.root)
                .catch(async error=>{
                    // Identity already verified above. A generic permissions error is
                    // insufficient evidence that the destination is an external group.
                    const external = error?.notSent===true && error.message==='Feishu permission denied (230027)'
                        && message.kind!=='direct' && message.conversation.startsWith('oc_')
                        && await chatInfo(this.root,this.profile,message.conversation,this.call,AbortSignal.timeout(4000))
                            .then(chat=>chat.external===true,()=>false);
                    const failure=index>0?Error('部分消息已发送，请核对飞书原会话。'):error;
                    if(external)failure.feishuExternalDenied=true;
                    throw failure;
                });
            const key=receipt?.data?.message_id;
            if(receipt?.identity!=='user'||receipt.ok!==true||receipt.dry_run||!dingTalkMessageId(key)||!key.startsWith('om_')||key===message.id)
                throw Error('未收到有效的飞书发送回执，请先核对原会话。');
            if(parts.length===1)remoteMessageId=key;
        }
        return remoteMessageId;
    }
}

/** One bounded page of joined/visible groups, using the verified personal identity. */
export async function feishuGroups(root:string, profile:string, query:string, call=lark) {
    if(query.length>64)throw Error('飞书群名搜索最多 64 个字符');
    await feishuIdentity(root,profile,call);
    const result=await call(['im',...(query?['+chat-search','--query',query,'--disable-search-by-user','--search-types','private,external,public_joined','--chat-modes','group']:['+chat-list','--types','group']),
        '--page-size','50','--as','user','--profile',profile.split(':')[0],'--format','json'],root);
    const data=result.data||result;
    if(!Array.isArray(data.chats))throw Error('Unexpected Feishu group response');
    return data.chats.filter((g:any)=>typeof g.chat_id==='string'&&g.chat_status!=='dissolved'&&g.chat_mode!=='p2p')
        .slice(0,50).map((g:any)=>({id:g.chat_id,name:String(g.name||g.chat_id)}));
}

export async function feishuNickname(root:string, profile:string, group:string, call=lark) {
    await feishuIdentity(root,profile,call);
    const flags=['--as','user','--profile',profile.split(':')[0],'--format','json'];
    const result=await call(['im','chat.nickname','get','--chat-id',group,...flags],root);
    const data=result.data||result;
    if(typeof data.nickname!=='string')throw Error('无法确认飞书当前群昵称，未修改');
    if(data.nickname)return {nickname:data.nickname,name:''};
    const me=await call(['contact','+get-user',...flags],root),profileData=me.data||me,user=profileData.user||profileData;
    return {nickname:data.nickname,name:typeof user.name==='string'?user.name:''};
}
export async function setFeishuNickname(root:string, profile:string, group:string, nickname:string, call=lark) {
    await feishuIdentity(root,profile,call);
    return call(['im','chat.nickname',nickname?'update':'delete','--chat-id',group,...(nickname?['--data',JSON.stringify({nickname})]:[]),
        '--as','user','--profile',profile.split(':')[0],'--format','json'],root);
}

export async function feishuGroupName(root:string,profile:string,group:string,call=lark) {
    await feishuIdentity(root,profile,call);
    const data=await chatInfo(root,profile,group,call);
    if(typeof data.name!=='string'||!data.name.trim())throw Error('Group name unavailable');
    return data.name.trim().slice(0,256);
}

export async function feishuSenderName(root:string,profile:string,message:Incoming,call=lark) {
    await feishuIdentity(root,profile,call);
    const result=await call(['contact','+search-user','--user-ids',message.sender,'--as','user','--profile',profile.split(':')[0],'--format','json'],root);
    const user=(result.data||result).users?.find((row:any)=>row.open_id===message.sender);
    const name=user?.localized_name;
    return typeof name==='string'&&name.trim()!==message.sender?name.trim().slice(0,256):'';
}
