import * as http from 'node:http';
import { ownerKey } from '../core/agentSessions';
import { Personas } from '../core/personas';
import { MessagingService, messagingNeedsLogin, channelConflict } from '../core/messaging';

export async function handlePersonaHttp(req:http.IncomingMessage,res:http.ServerResponse,url:URL,personas:Personas,messaging:MessagingService){
    res.setHeader('Cache-Control','no-store');
    const send=(status:number,value:any)=>{res.writeHead(status,{'Content-Type':'application/json; charset=utf-8'});res.end(JSON.stringify(value));};
    try{
        const owner=ownerKey(String(req.headers.origin||''),String(req.headers['x-agent-owner']||''));
        const parts=url.pathname.split('/').filter(Boolean),id=parts[2],action=parts[3];
        let input:any={};
        if(req.method==='POST'){
            if(!String(req.headers['content-type']).startsWith('application/json'))throw Error('JSON required');
            const task = parts.length===4 && action==='messages' && id!=='circles' && id!=='messaging-computers';
            const imageReply = parts.length===4 && (action==='reply-image' || action==='reply-rich-text');
            const limit = task ? 12*1024*1024 : imageReply ? 7*1024*1024+65536 : 131072;
            const chunks:Buffer[]=[];let size=0;
            for await(const chunk of req){
                const bytes=Buffer.isBuffer(chunk)?chunk:Buffer.from(chunk);
                size+=bytes.length;
                if(size>limit)throw Error('Request too large');
                chunks.push(bytes);
            }
            input=JSON.parse(Buffer.concat(chunks).toString('utf8')||'{}');
            if (task && size>131072) {
                const {images,...rest}=input;
                if (!Array.isArray(images) || Buffer.byteLength(JSON.stringify(rest))>131072) throw Error('Request too large');
            }
        }
        if(id==='circles'){if(req.method!=='POST'){send(405,{error:'POST required'});return;}send(200,await messaging.circleRequest(owner,input));return;}
        if(id==='messaging-computers'){if(!['GET','POST'].includes(req.method||'')){send(405,{error:'Method not allowed',code:'UNSUPPORTED_FEATURE'});return;}send(200,req.method==='GET'?messaging.coordinationView(owner):await messaging.configureCoordination(owner,input));return;}
        if(id==='events'&&req.method==='GET'){
            res.writeHead(200,{'Content-Type':'text/event-stream','X-Accel-Buffering':'no'});
            const update=()=>{if(!res.destroyed&&!res.writableEnded&&!res.write('event: changed\ndata: {}\n\n'))res.end();};
            const stop=personas.watch(owner,update,()=>res.end());const timer=setInterval(()=>{if(!res.write(': alive\n\n'))res.end();},25000);timer.unref();
            res.on('close',()=>{clearInterval(timer);stop();});update();return;
        }
        if(!id&&req.method==='GET'){send(200,{messagingVersion:1,coordinationVersion:1,agents:personas.list(owner)});return;}
        if(!id&&req.method==='POST'){
            let previous;try{previous=personas.read(owner,input.id);}catch{/* new agent */}
            personas.upsert(owner,input);
            let messagingWarning='';
            try { await messaging.routingChanged(); if(input.activateMessaging===true)await messaging.activateAgentMessaging(owner,input.id); }
            catch(error){messagingWarning=(error as Error).message;}
            const nicknamePending=input.syncGroupNicknames===true?messaging.queueAgentNicknames(owner,previous,false,input.id):false;
            send(200,{...personas.read(owner,input.id),...(messagingWarning?{messagingWarning}:{}),...(nicknamePending?{nicknamePending}:{})});return;
        }
        if(!action&&req.method==='GET'){send(200,personas.read(owner,id,Number(url.searchParams.get('before')||Infinity)));return;}
        // Resolve ownership even for channel routes.
        personas.read(owner,id);
        if(action==='wechat'){
            if(req.method==='GET'){send(200,personas.wechat.view(owner,id));return;}
            if(req.method==='POST' && ['directory-sync','directory-stop','directory-read','directory-send'].includes(input.action)){
                send(200,await personas.wechat.directoryRequest(owner,id,input));return;
            }
            if(req.method==='POST' && ['connect','connect-windows','check-windows','revoke-windows-send','start','stop','unbind','request-local-unbind','qr','confirm','check','login-status','conversation'].includes(input.action)){
                const pickerVersion=input.action==='connect-windows' && input.sendGrantVersion===1 ? 1 : undefined;
                const chatReadVersion=input.action==='connect-windows' && input.chatReadVersion===1 ? 1 : undefined;
                send(200,await personas.wechat.request(owner,id,input.action,input.code,input.conversation,input.includeQr===true,pickerVersion,chatReadVersion,input.directoryVersion,input.imagePreviewVersion,input.historyVersion));return;
            }
            send(400,{error:'Unknown WeChat operation'});return;
        }
        if(action==='messaging-options'&&req.method==='GET'){
            send(200,{version:1,nicknameVersion:1,nicknameRoutingVersion:1,roleWriteVersion:1,
                dingtalkMultiAccountVersion:1,dingtalkNewAccountDefaults:messaging.defaults(),
                channels:messaging.agentBindings(owner,id).map(b=>({binding:b.id,channel:b.channel,account:b.profile,status:b.status,error:b.error,nicknameErrors:b.nicknameErrors,listening:b.listening}))});return;
        }
        if(action==='inbox'&&req.method==='GET'){send(200,await messaging.namedInboxView(owner,id,url.searchParams.get('binding')||'',url.searchParams.get('conversation')||'',Number(url.searchParams.get('before')||Infinity)));return;}
        if(req.method!=='POST'){send(405,{error:'Method not allowed',code:'UNSUPPORTED_FEATURE'});return;}
        switch(action){
            case 'dingtalk-authorize':{
                const agent = personas.read(owner,id);
                send(200,await messaging.authorizeDingtalk(owner,id,agent.root,input.profile));
                return;
            }
            case 'inbox-refresh':send(200,await messaging.refreshInbox(owner,id,String(input.binding||'')));return;
            case 'inbox-message':send(200,await messaging.inboxMessageAction(owner,id,input));return;
            case 'inbox-older':send(200,await messaging.olderInbox(owner,id,input.binding,input.conversation,input.beforeId));return;
            case 'inbox-conversation-refresh':send(200,await messaging.refreshInboxConversation(owner,id,input.binding,input.conversation));return;
            case 'messaging-groups':send(200,{groups:await messaging.agentGroups(owner,id,String(input.binding||''),String(input.query||''))});return;
            case 'messages':send(200,personas.submit(owner,id,input));return;
            case 'clear':send(200,personas.clear(owner,id));return;
            case 'read':send(200,personas.markRead(owner,id));return;
            case 'cancel':send(200,await personas.cancel(owner,id));return;
            case 'approval-revoke':send(200,personas.revokeApproval(owner,id));return;
            case 'respond':send(200,personas.respond(owner,id,input));return;
            case 'sales':send(200,await personas.sales(owner,id,input));return;
            case 'schedules':send(200,personas.schedule(owner,id,input));return;
            case 'remove':{const previous=personas.read(owner,id);await personas.remove(owner,id);await messaging.routingChanged().catch(()=>{});messaging.queueAgentNicknames(owner,previous,true,id);send(200,{ok:true,nicknamePending:true});return;}
            case 'channel-connect':{const agent=personas.read(owner,id);try{if(input.channel && !['dingtalk','feishu'].includes(input.channel))throw Error('Unknown channel');if(input.switchFromRoot !== undefined) await messaging.switchChannel(input.channel || 'dingtalk',String(input.root||agent.root||''),String(input.switchFromRoot));send(200,await (input.channel==='feishu'?messaging.connectFeishuAgent(owner,id,String(input.root||agent.root||''),agent.prompt):messaging.connectAgent(owner,id,String(input.root||agent.root||''),agent.prompt)));}catch(error){if(!messagingNeedsLogin(error))throw error;send(200,{status:'needs-login',listening:false,needsLogin:true});}return;}
            case 'channel-login':{const agent=personas.read(owner,id);if(input.switchFromRoot !== undefined) await messaging.switchChannel('dingtalk',String(input.root||agent.root||''),String(input.switchFromRoot));send(200,await messaging.loginAgent(owner,id,String(input.root||agent.root||''),agent.prompt));return;}
            case 'bind':{const result=messaging.bindAgent(owner,id,input.binding);messaging.setAgentPrompt(owner,id,personas.read(owner,id).prompt);send(200,result);return;}
            case 'inbox':send(200,await messaging.inboxActionRequest(owner,id,input.binding,input.conversation||'',input.action,input.syncRemote));return;
            case 'reply':
            case 'reply-untagged':
                send(200,await messaging.manualReply(owner,id,input.binding,input.conversation,input.requestId,input.text,true,action!=='reply-untagged'));return;
            case 'inbox-images':send(200,await messaging.inboxImages(owner,id,input.binding,input.conversation,input.messageId));return;
            case 'reply-image':send(200,await messaging.manualImageReply(owner,id,input.binding,input.conversation,input.requestId,input.image));return;
            case 'reply-rich-text':send(200,await messaging.manualImageReply(owner,id,input.binding,input.conversation,input.requestId,input.image,{caption:input.text}));return;
            case 'channel-start':messaging.assertAgentBinding(owner,id,input.binding);await messaging.start(input.binding);send(200,{ok:true});return;
            case 'channel-stop':messaging.assertAgentBinding(owner,id,input.binding);messaging.stop(input.binding);send(200,{ok:true});return;
            default:send(404,{error:'Unknown Agent operation',code:'UNSUPPORTED_FEATURE'});
        }
    }catch(error){const conflict=channelConflict(error);const unsupported=(error as any)?.code==='UNSUPPORTED_FEATURE';send(conflict?409:unsupported?422:400,conflict||{error:(error as Error).message,...(unsupported?{code:'UNSUPPORTED_FEATURE'}:{})});}
}
