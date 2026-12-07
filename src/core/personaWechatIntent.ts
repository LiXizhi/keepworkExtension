import type { PersonaWechat } from './personaWechat';

export type WechatIntent = {action:'send'; recipient:string; text:string} | {action:'read'; recipient:string; direct?:true};
export const clarifySend = '请告诉我要发送的微信会话全名和消息原文，例如“发消息给微信联系人小林说 明天见”。';
export const clarifyRead = '请告诉我要查看哪位微信联系人的可见消息。';

function unquote(value:string) {
    const text=value.trim();
    const pairs:Record<string,string>={'“':'”','「':'」','『':'』','"':'"'};
    return pairs[text[0]]===text.at(-1) && text.length>=2 ? text.slice(1,-1) : text;
}

function named(value:string) {
    return value.length>0 && value.length<=100 && !/[\r\n，。；？！：:、]/u.test(value)
        && !/^(?:他|她|他们|她们|对方|那个人|那个联系人|某人|联系人|好友|所有人|大家)$/u.test(value);
}

// Ground tool arguments in one imperative from this owner turn. Quoted examples,
// questions about how to send, and chat history cannot authorize an operation.
export function wechatIntent(text:string):WechatIntent | string | undefined {
    const request=text.trim().replace(/^(?:请(?:你)?|帮我|麻烦(?:你)?)(?:帮我)?\s*/u,'');
    const send=/^发(?:送)?(?:一条|条|个)?(?:消息|信息)?给\s*微信(?:上(?:的)?)?(?:联系人|好友)?\s*(.{1,100}?)\s*(?:[:：]\s*|说\s*[:：]?\s*)/u.exec(request)
        || /^(?:给|向)\s*微信(?:上(?:的)?)?(?:联系人|好友)?\s*(.{1,100}?)(?:\s+(?:发送|发)|发送(?:消息|一条消息)|发消息)(?:一条消息|条消息|个消息|一条|条|个|消息)?\s*[:：]?\s*/u.exec(request);
    if(send) {
        const recipient=unquote(send[1]), body=unquote(request.slice(send[0].length));
        if(named(recipient) && body.trim() && body.length<=12000) return {action:'send',recipient,text:body};
        return clarifySend;
    }
    const bodyFirst=/^(?:把|将)\s*([\s\S]+?)\s*(?:发送给|发给)\s*微信(?:联系人|好友)?\s*(.{1,100})$/u.exec(request);
    if(bodyFirst) {
        const recipient=unquote(bodyFirst[2]), body=unquote(bodyFirst[1]);
        // With body-first syntax the quoted text distinguishes literal content
        // from requests to compose, forward or summarize an unspecified message.
        if(named(recipient) && body!==bodyFirst[1].trim() && body.trim() && body.length<=12000)
            return {action:'send',recipient,text:body};
        return clarifySend;
    }
    if (/^(?:微信\s*)?(?:文件)?传输助手\s*(?:的\s*)?(?:最近|最新)(?:消息|聊天记录)[。？?]?$/u.test(request)) {
        return {action:'read',recipient:'文件传输助手',direct:true};
    }
    const recent=/^(?:和|与|跟)[ \t]*([^\s：:，,。？！?]{1,100}?)[ \t]*(?:的[ \t]*)?(?:最近|最新)[ \t]*(?:的[ \t]*)?(?:消息|聊天记录)[。？?]?$/u.exec(request);
    if(recent) {
        const recipient=unquote(recent[1]);
        return named(recipient) ? {action:'read',recipient,direct:true} : clarifyRead;
    }
    const read=/^(?:看一下|看下|看看|查看|读取|读一下|查一下)\s*微信(?:上(?:的)?)?(?:联系人|好友)?\s*(.{1,100}?)\s*(?:(?:给我)?(?:回复|发来|发给我|发送)(?:的)?(?:消息|内容)?|(?:的)?(?:最近|最新|可见)?(?:聊天记录|聊天消息|消息|回复))[。？！!?]?\s*$/u.exec(request);
    if(read) {
        const recipient=unquote(read[1]);
        return named(recipient) ? {action:'read',recipient} : clarifyRead;
    }
    if(/^(?:发(?:送)?(?:一条|条|个)?(?:消息|信息)?给|给|向)\s*微信/u.test(request))return clarifySend;
    if(/^(?:看一下|看下|看看|查看|读取|读一下|查一下)\s*微信/u.test(request))return clarifyRead;
}

/** Exactly one OS operation may result from a turn, including provider repeats
 * and a text-only provider that never emits its tool call. */
export const wechatRoutePrompt='只分类主人当前输入，不调用工具。返回 JSON 对象，action 为 send、read、compose、chat 或 clarify。send 的 text 必须逐字摘取本轮正文。新联系人优先于当前联系人，即使请求未写微信或发送动词和正文紧连，也要识别其明确给出的新联系人。recipient 必须填写用户输入中的名字或简称原文。示例：「给叶定邦发消息，这是测试」返回 {"action":"send","recipient":"叶定邦","text":"这是测试"}；「给传输转发消息明天见」返回 {"action":"send","recipient":"传输","text":"明天见"}。当前联系人及 composeMode 由应用提供。当主人用代词指代当前联系人，或 composeMode 为 true、已有当前联系人且输入是直接对联系人说的话时，send 的 recipient 填 null，例如「告诉他明天见」和「你打算去哪里吃饭」。查询消息用 read，recipient 遵循相同规则。如果 composeMode 为 true 且已有当前联系人，默认返回 compose，程序会把整条输入原样发给当前联系人。包括问候、陈述、带标点的话和向联系人提问。例如「你好啊」和「这次是真实内容，刚刚都是机器人发的」都返回 compose。只有查聊天记录、明确指定收件人或要求提取部分正文时优先用 read 或 send；明确要求不要发、要求其他平台操作、或明确对助手下达其他任务时返回 chat。发送或读取请求缺少必要信息才返回 clarify。未进入会话撰写模式的普通聊天返回 chat。';

export function resolveWechatRoute(answer:string,text:string,recent?:string,composeMode=false):WechatIntent | 'clarify' | undefined {
    let value:unknown;
    try { value=JSON.parse(answer.trim().replace(/^```(?:json)?\s*|\s*```$/gi,'')); } catch { return; }
    if (!value || typeof value!=='object' || Array.isArray(value))return;
    const route=value as Record<string,unknown>;
    if(route.action==='compose')return composeMode && recent && text.trim() && text.length<=12000
        ? {action:'send',recipient:recent,text} : 'clarify';
    if(route.action==='clarify')return 'clarify';
    if(route.action!=='send' && route.action!=='read')return;
    const supplied=typeof route.recipient==='string' ? route.recipient.trim() : '';
    if(route.recipient!==null && (!named(supplied) || !text.includes(supplied)))return 'clarify';
    const recipient=route.recipient===null ? recent : new Set(['传输','传输助手']).has(supplied) ? '文件传输助手' : supplied;
    if(!recipient)return 'clarify';
    if(route.action==='read')return {action:'read',recipient,direct:true};
    const body=typeof route.text==='string' ? route.text : '';
    if(!body.trim() || body.length>12000 || !text.includes(body))return 'clarify';
    return {action:'send',recipient,text:body};
}

export class WechatTurn {
    readonly name: 'wechat_send_message'|'wechat_read_chat';
    private result?: Promise<string>;
    private invalidCall=false;
    get invoked() { return this.result!==undefined; }

    constructor(private intent:WechatIntent, private service:PersonaWechat,
        private owner:string, private id:string, private signal:AbortSignal, private sendVersion?:number) {
        this.name=intent.action==='send'?'wechat_send_message':'wechat_read_chat';
    }

    tool() {
        const send=this.intent.action==='send';
        const properties:Record<string,{type:string}>={recipient:{type:'string'}};
        if(send)properties.text={type:'string'};
        return {type:'function',function:{name:this.name,
            description:send?'Send the exact message from this owner turn once to its named WeChat conversation.':'Read the visible messages of the WeChat conversation named in this owner turn.',
            parameters:{type:'object',properties,required:Object.keys(properties),additionalProperties:false}}};
    }

    async invoke(name:string,args:any) {
        if(name!==this.name || args?.recipient!==this.intent.recipient ||
            (this.intent.action==='send' && args?.text!==this.intent.text)) {
            this.invalidCall=true;
            throw Error(this.intent.action==='send'?clarifySend:clarifyRead);
        }
        await this.receipt();
        // The daemon displays the verified text directly in the private chat.
        // Neither message bubbles nor a model's paraphrase are a new command.
        return {verified:true,recipient:this.intent.recipient};
    }

    receipt():Promise<string> {
        this.signal.throwIfAborted();
        if(this.result)return this.result;
        if(this.invalidCall)throw Error(this.intent.action==='send'?clarifySend:clarifyRead);
        const {recipient}=this.intent;
        if(this.intent.action==='send') {
            this.result=this.service.send(this.owner,this.id,recipient,this.intent.text,this.signal,this.sendVersion);
        } else {
            this.result=this.service.readChat(this.owner,this.id,recipient,this.signal).then(chat=>{
                if(!chat.messages.length)return '微信「'+chat.recipient+'」当前没有可读取的可见消息。';
                return '微信「'+chat.recipient+'」当前可见消息：\n'
                    +chat.messages.map(m=>(m.sender || '发送方未知')+'：'+m.text).join('\n')
                    +(chat.truncated?'\n（仅显示部分可见消息）':'');
            });
        }
        return this.result;
    }
}
