import { createHash } from 'node:crypto';
import { dingTalkMessageId } from './messagingPolicy';
import { dws } from './messagingDingtalk';
import { feishuIdentity, lark } from './messagingFeishu';

type Message = {
    conversation:string; id:string; time:number; direction:string; state?:string; kind:string;
    remoteMessageId?:string; remoteConversationId?:string; remoteEvent?:boolean; sentAs?:string;
};
type Inbox<T extends Message> = {messages:T[]; messageActions?:Record<string,string>};
type Account = {channel?:string; profile:string; root:string};

// Shared with the Rust inbox. Do not retain removed content or rely on message text.
const key=(chat:string,id:string)=>createHash('sha256').update(JSON.stringify([chat,id])).digest('hex');
const checked=(id:unknown):id is string=>dingTalkMessageId(id) && !id.startsWith('-');
const chatOf=(row:Message)=>row.remoteConversationId||row.conversation;
const invalid=()=>Error('消息不存在或状态已变化，请刷新会话。');
function nativeId(channel:string,row:Message) {
    if(row.direction!=='out'||row.sentAs==='bot'||['pending','sending','unknown','failed'].includes(row.state||''))return;
    const id=row.remoteEvent||['synced','recovered','recovery-claimed'].includes(row.state||'')?row.id:
        row.state==='sent'?row.remoteMessageId:undefined;
    if(checked(id)&&(channel==='dingtalk'||channel==='feishu'&&id.startsWith('om_')))return id;
}
export function removedMessage(box:{messageActions?:Record<string,string>},row:{conversation:string;id:string;remoteConversationId?:string}) {
    const ledger=box.messageActions;
    return !!ledger && (ledger[key(row.conversation,row.id)]==='removed'||
        !!row.remoteConversationId && ledger[key(row.remoteConversationId,row.id)]==='removed');
}
export function messageFlags(box:Inbox<Message>,channel:string,row:Message) {
    const id=nativeId(channel,row);
    if(!id)return {};
    return box.messageActions?.[key(chatOf(row),id)]?{recallUnknown:true}:{canRecall:true};
}
function accepted(channel:string,value:any,id:string) {
    if(!value||typeof value!=='object'||value.dry_run||value.dryRun)return false;
    for(const item of [value,value.result,value.data]){
        if(item===false||item?.error!=null||item?.ok===false||item?.success===false||item?.recalled===false||
            (item?.code!==undefined&&![0,'0'].includes(item.code))||
            ['state','status'].some(k=>typeof item?.[k]==='string'&&!/^(ok|success|recalled|done)$/i.test(item[k]))||
            ['messageId','message_id','openMessageId'].some(k=>item?.[k]!==undefined&&item[k]!==id))return false;
    }
    return channel==='feishu'
        ? (value.identity===undefined||value.identity==='user')&&(value.code===0||value.ok===true&&!!value.data&&typeof value.data==='object'&&!Array.isArray(value.data))
        : [value.success,value.ok,value.result,value.result?.success,value.result?.recalled,value.recalled].includes(true);
}
export async function actOnMessage<T extends Message>(input:any,account:Account,box:Inbox<T>,
    scoped:()=>T[],save:()=>void,notify:()=>void) {
    const {conversation,messageId,action,channel}=input;
    const {profile,root}=account;
    if(!checked(conversation)||!checked(messageId)||!Number.isSafeInteger(input.time)||input.confirmed!==true||
        !['delete','recall'].includes(action)||!['feishu','dingtalk'].includes(channel))throw invalid();
    function locate(){
        const matches=scoped().filter(m=>m.id===messageId&&m.conversation===conversation);
        const row=matches[0];
        if(matches.length!==1||channel!==(account.channel||'dingtalk')||profile!==account.profile||root!==account.root||
            row.time!==input.time||row.direction!==input.direction||['sending','pending'].includes(row.state||''))throw invalid();
        return row;
    }
    function commit(entries:Record<string,string>,messages:T[]){
        const old=box.messages, ledger=box.messageActions;
        box.messages=messages;
        box.messageActions={...ledger,...entries};
        try {save();} catch(e){box.messages=old;box.messageActions=ledger;throw e;}
    }
    const row=locate(), native=nativeId(channel,row), chat=chatOf(row);
    if(action==='recall'){
        if(!native||!checked(chat))throw invalid();
        const claim=key(chat,native);
        if(box.messageActions?.[claim])throw invalid();
        if(channel==='feishu')await feishuIdentity(root,profile,lark);
        else{
            const {identity}=await dws(['event','status','--profile',profile,'--format','json'],root);
            if(!identity?.corp_id||!identity.user_id||identity.corp_id+':'+identity.user_id!==profile)throw Error('钉钉账号已变化，未撤回。');
        }
        if(locate()!==row||chatOf(row)!==chat||nativeId(channel,row)!==native||box.messageActions?.[claim])throw invalid();
        // Reserve before dispatch. Never replay after a lost response or restart.
        commit({[claim]:'unknown'},box.messages);
        const result=await (channel==='feishu'
            ? lark(['im','messages','delete','--message-id',native,'--as','user','--profile',profile.split(':')[0],'--format','json','--yes'],root)
            : dws(['chat','+messages-recall','--msg-id',native,'--profile',profile,'--format','json','--yes',
                ...(row.kind==='direct'?[]:['--conversation-id',chat])],root)).catch(()=>null);
        if(!accepted(channel,result,native))return {state:'unknown',messageId};
        scoped();
    }
    const entries:Record<string,string>={[key(conversation,messageId)]:'removed'};
    if(native)entries[key(chat,native)]=entries[key(conversation,native)]='removed';
    commit(entries,box.messages.filter(m=>m!==row&&!(native&&chatOf(m)===chat&&nativeId(channel,m)===native)));
    notify();
    return {state:action==='recall'?'recalled':'deleted',messageId};
}
