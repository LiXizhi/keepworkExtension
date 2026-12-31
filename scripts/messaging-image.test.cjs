const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { Readable } = require('node:stream');
const Module = require('node:module');
const ts = require('typescript');

function load(relative, mocks = {}, cache = new Map()) {
    const file = path.resolve(__dirname, '../src', relative + '.ts');
    if (cache.has(file)) return cache.get(file).exports;
    const m = new Module(file, module); m.filename = file; m.paths = module.paths; cache.set(file, m);
    m.require = id => {
        if (Object.hasOwn(mocks, id)) return mocks[id];
        if (id.startsWith('.')) {
            const target = path.resolve(path.dirname(file), id);
            if (fs.existsSync(target + '.ts')) return load(path.relative(path.resolve(__dirname, '../src'), target), mocks, cache);
            if (id.endsWith('.cjs')) return require(target);
        }
        return require(id);
    };
    m._compile(ts.transpileModule(fs.readFileSync(file, 'utf8'), { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true } }).outputText, file);
    return m.exports;
}
const images = load('core/messagingImage');
const { DwsError } = load('core/messagingDingtalk');
const { defaultMessageConfig, DEFAULT_PROMPT } = load('core/messagingPolicy');
const png = Buffer.alloc(24); Buffer.from('89504e470d0a1a0a', 'hex').copy(png); png.write('IHDR', 12);
const image = (bytes = png, name = '截图.png', mimeType = 'image/png') => ({ name, mimeType, base64: bytes.toString('base64') });
const incoming = (conversation = 'group', kind = 'group', sender = 'peer') => ({ id: 'in-' + conversation, conversation, kind, sender, text: 'hello', time: Date.now() - 1, direction: 'in' });
function fixture(t, channel = 'dingtalk', fileSystem = fs) {
    const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-image-test-'))), root = path.join(dir, 'brain'), home = path.join(dir, 'state');
    fs.mkdirSync(root);
    const calls = [], taskCalls = []; let hook = () => ({ result: { openTaskId: 'task-receipt' } }), taskHook = () => ({});
    const actual = load('core/messagingDingtalk');
    const feishu = load('core/messagingFeishu');
    const { MessagingService } = load('core/messaging', {
        'node:fs': fileSystem,
        './messagingFeishu': {...feishu, lark:async(args,cwd)=>{calls.push({args,cwd});return hook(args,cwd);},
            FeishuDelivery:class extends feishu.FeishuDelivery {
                constructor(root,profile,before){super(root,profile,before,async(args,cwd)=>{calls.push({args,cwd});return hook(args,cwd);});}
            },
            readFeishuHistory:(root,profile,check,focus,_call,file)=>
            feishu.readFeishuHistory(root,profile,check,focus,async(args,cwd)=>{calls.push({args,cwd});return hook(args,cwd);},file)},
        './messagingDingtalk': { ...actual, DwsError, dws: async (args, cwd) => { if(args[2]==='query-send-status'){taskCalls.push({args,cwd});return taskHook(args,cwd);}calls.push({ args, cwd }); return hook(args, cwd); } },
        './messagingExecutor': { messagingExecutorChoice: () => ({ backend: 'copilot', model: '' }), MessagingWorkers: class { close() {} } },
        './aichatPresence': { latestAichatClient: () => null, latestAichatBrainRoot: () => root },
    });
    const create = () => {
        const service = new MessagingService(home, 8089);
        t.after(() => service.close());
        return service;
    };
    const service = create();
    const binding = service.configure({ channel, root, profile: 'real-corp:real-user', config: defaultMessageConfig(), prompt: DEFAULT_PROMPT });
    const runtime = service.get(binding.id); runtime.binding.agentOwner = 'owner'; runtime.binding.agentId = 'default-persona';
    service.box(binding.id).messages.push(incoming(), incoming('dm', 'direct', 'open-peer'), incoming('other'));
    const reply = (id = 'send-image', conversation = 'group', input = image(), owner = 'owner', agent = 'default-persona') => service.manualImageReply(owner, agent, binding.id, conversation, id, input);
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    return { dir, root, home, service, binding, runtime, calls, taskCalls, create, reply, set hook(value) { hook = value; }, set taskHook(value) { taskHook = value; } };
}

test('inbox message actions only affect confirmed scoped records and verified native IDs',async t=>{
    for(const channel of ['dingtalk','feishu']){
        const f=fixture(t,channel),binding=f.binding.id,service=f.service,box=service.box(binding);
        const row={...incoming('group'),direction:'out',state:'sent',id:'request-1',remoteMessageId:'om_sent'};
        box.messages.push(row);
        const input={binding,channel,conversation:row.conversation,direction:'out',messageId:row.id,time:row.time,confirmed:true,action:'recall'};
        const run=(extra={})=>service.inboxMessageAction('owner','default-persona',{...input,...extra});
        assert.equal(service.agentBindings('owner','default-persona')[0].inboxMessageActionsVersion,1);
        assert.equal(service.inboxView('owner','default-persona',binding,'group').messages.find(m=>m.id===row.id).canRecall,true);
        await assert.rejects(run({confirmed:false}));
        await assert.rejects(run({time:1}));
        await assert.rejects(run({messageId:box.messages[0].id,direction:'in',time:box.messages[0].time}));
        assert.equal(f.calls.length,0);
        f.hook=args=>args[0]==='event'?{identity:{corp_id:'real-corp',user_id:'real-user'}}:
            args[0]==='auth'?{appId:'real-corp',identities:{user:{openId:'real-user',verified:true,available:true,status:'ready'}}}:
            channel==='feishu'?{ok:true,data:{},identity:'user'}:{result:{success:true}};
        assert.equal((await run({remoteMessageId:'om_untrusted'})).state,'recalled');
        assert.equal(f.calls.length,2);
        assert.deepEqual(f.calls[1].args.slice(0,channel==='feishu'?5:4),channel==='feishu'?
            ['im','messages','delete','--message-id','om_sent']:['chat','+messages-recall','--msg-id','om_sent']);
        service.mergeInboxHistory(binding,[{...row,id:'om_sent',state:'synced'}]);
        assert.ok(box.messages.every(m=>m.direction==='in'));
        const local=box.messages[0];
        assert.equal((await run({action:'delete',messageId:local.id,time:local.time,direction:'in'})).state,'deleted');
        service.mergeInboxHistory(binding,[local]);
        assert.equal(box.messages.length,2);
        assert.equal(f.calls.length,2);
    }
});

test('uncertain recalls remain visible and cannot be dispatched twice',async t=>{
    const f=fixture(t),binding=f.binding.id,box=f.service.box(binding);
    const row={...incoming(),id:'native',direction:'out',state:'synced'};
    box.messages.push(row);
    const run=()=>f.service.inboxMessageAction('owner','default-persona',{binding,channel:'dingtalk',action:'recall',
        conversation:row.conversation,direction:'out',time:row.time,messageId:row.id,confirmed:true});
    f.hook=args=>args[0]==='event'?{identity:{corp_id:'real-corp',user_id:'real-user'}}:{success:true,result:{status:'pending'}};
    assert.equal((await run()).state,'unknown');
    await assert.rejects(run());
    assert.equal(f.calls.filter(c=>c.args[1]==='+messages-recall').length,1);
    assert.equal(f.service.inboxView('owner','default-persona',binding,'group').messages.find(m=>m.id===row.id).recallUnknown,true);
});

test('inbox images use scoped native DWS richText references, validate the ledger and clean private files', async t => {
    const f=fixture(t), id=f.binding.id, service=f.service;
    const message=service.box(id).messages[0];
    message.text='[图片消息](mediaId=@picture)caption';
    const read=(owner='owner',cid='group',mid=message.id) => service.inboxImages(owner,'default-persona',id,cid,mid);
    assert.equal(service.agentBindings('owner','default-persona')[0].inboxImageVersion,1);
    await assert.rejects(read('foreign'));
    await assert.rejects(read('owner','other'));
    await assert.rejects(read('owner','group','other'));
    assert.equal(f.calls.length,0);
    let mutate=()=>{}, dir;
    f.hook=(args,cwd)=>{
        assert.equal(args[args.indexOf('--profile')+1],'real-corp:real-user');
        if(args[0]==='event')return {identity:{corp_id:'real-corp',user_id:'real-user'}};
        assert.deepEqual(args.slice(0,8),['chat','+messages-mget','--msg-ids',message.id,'--no-reactions','--download-resources','--output-dir','images']);
        assert.notEqual(cwd,f.root);
        dir=cwd;
        fs.mkdirSync(path.join(cwd,'images'));
        fs.writeFileSync(path.join(cwd,'images','picture.png'),png);
        const data={complete:true,failedCount:0,messages:[{
            conversationId:'group',senderId:'peer',messageId:message.id,msgType:'richText',messageType:'richText',text:message.text,
            resourceRefs:[{resourceId:'@picture',type:'mediaId',download:{ready:true}}]
        }],resourceDownloads:{ok:true,failedCount:0,partial:false,downloads:[{
            messageId:message.id,resourceId:'@picture',resourceType:'mediaId',localPath:'images/picture.png',sizeBytes:png.length
        }]}};
        mutate(data);
        return data;
    };
    assert.deepEqual(await read(),{messageId:message.id, images:[{mimeType:'image/png',data:png.toString('base64')}]});
    assert.ok(!fs.existsSync(dir));
    assert.equal(JSON.stringify(service.box(id)).includes(png.toString('base64')),false);
    for (mutate of [
        data=>data.messages[0].conversationId='wrong',
        data=>data.messages[0].senderId='other',
        data=>data.messages[0].corpId='foreign',
        data=>data.resourceDownloads.failures=[{}],
        data=>data.messages[0].resourceRefs[0].resourceId='@wrong',
        data=>data.messages[0].messageType='text',
        data=>data.resourceDownloads.downloads[0].localPath='../picture.png',
        data=>data.resourceDownloads.downloads[0].messageId='other',
        data=>data.resourceDownloads.downloads[0].sizeBytes++,
        data=>data.complete=false,
        ()=>fs.writeFileSync(path.join(dir,'images','picture.png'),Buffer.alloc(png.length)),
        ()=>f.runtime.binding.agentOwner='other',
    ]) {
        await assert.rejects(read());
        assert.ok(!fs.existsSync(dir));
    }
});

test('manual Feishu delivery distinguishes a rejection, missing proof and a confirmed receipt',async t=>{
    const f=fixture(t,'feishu'),{service,binding}=f;
    const send=key=>service.manualReply('owner','default-persona',binding.id,'group',key,'test');
    const identity={appId:'real-corp',identities:{user:{openId:'real-user',verified:true,available:true,status:'ready'}}};
    f.hook=()=>({});
    assert.equal((await send('preflight')).state,'failed');
    f.hook=args=>{
        if(args[0]==='auth')return identity;
        throw Object.assign(Error('Feishu permission denied (230027)'),{notSent:true});
    };
    const denied=await send('denied');
    assert.equal(denied.state,'failed');assert.match(denied.error,/230027/);
    f.hook=args=>args[0]==='auth'?identity:{identity:'user',ok:true};
    assert.equal((await send('uncertain')).state,'unknown');
    f.hook=args=>args[0]==='auth'?identity:{identity:'user',ok:true,data:{message_id:'om_remote'}};
    const sent=await send('confirmed');
    assert.equal(sent.state,'sent');assert.equal(sent.remoteMessageId,'om_remote');
    const count=f.calls.length;
    assert.equal((await send('uncertain')).state,'unknown');
    assert.equal(f.calls.length,count);
});

test('Feishu checks group metadata only after explicit refusal and preserves partial delivery',async t=>{
    const f=fixture(t,'feishu'),{service,binding}=f;
    const box=service.box(binding.id);
    box.messages.push(incoming('oc_target'));
    const send=(key,text='reply')=>service.manualReply('owner','default-persona',binding.id,'oc_target',key,text,false);
    let external=false, reads=0, sent=0;
    f.hook=args=>{
        if(args[0]==='auth')return {appId:'real-corp',identities:{user:{openId:'real-user',verified:true,available:true,status:'ready'}}};
        if(args[1]==='chats'){
            reads++;
            assert.equal(args[4],'oc_target');
            return {data:{chat_id:'oc_target',external}};
        }
        if(++sent===1)return {ok:true,identity:'user',data:{message_id:'om_first'}};
        throw Object.assign(Error('Feishu permission denied (230027)'),{notSent:true});
    };
    assert.equal((await send('ok')).state,'sent');
    assert.equal(reads,0);
    assert.equal((await send('internal')).feishuExternalDenied,undefined);
    assert.deepEqual(box.paused,[]);
    external=true;
    assert.equal((await send('external')).feishuExternalDenied,true);
    assert.deepEqual(box.paused,['oc_target']);
    assert.equal(reads,2);
    sent=0;
    const partial=await send('partial','长'.repeat(5000));
    assert.equal(partial.state,'unknown');
    assert.equal(partial.feishuExternalDenied,true);
    assert.equal(sent,2);
    assert.equal(reads,3);
});

test('older inbox pages use scoped CLI cursors once and keep equal-time messages',async t=>{
    for(const channel of ['feishu','dingtalk']){
        const f=fixture(t,channel),{service,binding,runtime}=f,box=service.box(binding.id);
        const chat=channel==='feishu'?'oc_group':'cid-group',scope=['owner','default-persona',binding.id,chat];
        box.messages=[{...incoming(chat),time:5000}];
        const time=Date.now()-60000;
        let pages=0;
        f.hook=args=>{
            if(args[0]==='auth')return {appId:'real-corp',identities:{user:{openId:'real-user',verified:true,available:true,status:'ready'}}};
            if(args[0]==='event')return {identity:{corp_id:'real-corp',user_id:'real-user',open_dingtalk_id:'self'}};
            const next=pages++>0;
            if(channel==='feishu'){
                if(next)assert.equal(args[args.indexOf('--page-token')+1],'private-cursor');
                const msg=p=>({chat_id:chat,message_id:'om_'+p,create_time:time,message_position:p,sender:{id:'peer'},msg_type:'text',content:'hello'});
                return {data:{messages:next?[msg(2),msg(1)]:[msg(3),msg(2)],has_more:!next,page_token:'private-cursor'}};
            }
            if(next){
                assert.equal(args[args.indexOf('--time')+1],'2026-12-21T09:39:25.34Z');
                assert.ok(!args.includes('--order'));
            }
            const msg=p=>({conversationId:chat,messageId:'om_'+p,senderId:'peer',text:'hello',createTime:time});
            return {contractVersion:'im.message-list.v1',complete:next,hasMore:!next,nextPage:{time:'2026-12-21T09:39:25.34Z'},
                messages:next?[msg(2),msg(1)]:[msg(3),msg(2)]};
        };
        const older=()=>service.olderInbox(...scope,'om_2');
        await service.refreshInboxConversation(...scope);
        assert.deepEqual(service.inboxView(...scope).messages.map(m=>m.id),['om_2','om_3']);
        const [a,b]=await Promise.all([older(),older()]);
        assert.deepEqual(a,b);
        assert.deepEqual(a.messages.map(m=>m.id),['in-'+chat,'om_1']);
        assert.deepEqual(await older(),a);
        await assert.rejects(service.olderInbox(...scope,'nonexistent'));
        assert.equal(pages,2);
        assert.equal(runtime.queues.size,0);
    }
});

test('DingTalk delayed owner sends retain three distinct peers and remote read targets',async t=>{
    const f=fixture(t), {service,binding,runtime}=f;
    const scope=['owner','default-persona',binding.id],box=service.box(binding.id);
    box.messages=[];
    const time=Date.now()-10000;
    const chats=['cid-a','cid-b','cid-c'];
    for(const chat of chats) {
        box.messages.push({...incoming(chat,'direct','peer-'+chat),time,senderName:'name-'+chat},
            {...incoming(chat,'direct','me'),time:time+1,id:'own-'+chat,senderName:'owner'});
        box.read[chat]=time-1;
    }
    f.hook=args=>args[0]==='event'?{identity:{corp_id:'real-corp',user_id:'real-user',open_dingtalk_id:'me'}}:
        {contractVersion:'im.message-list.v1',complete:true,messages:[]};
    await service.refreshInboxConversation(...scope,chats[0]);
    const {conversations}=service.inboxView(...scope);
    assert.equal(conversations.length,3);
    for(const c of conversations) {
        assert.equal(c.last.direction,'out');
        assert.equal(c.name,'name-'+c.id);
        assert.equal(c.unread,1);
        assert.equal(box.read[c.id],time-1);
        const {messages}=service.inboxView(...scope,c.id);
        assert.equal(messages.length,2);
        assert.equal(messages.findLast(m=>m.direction==='in').sender,'peer-'+c.id);
    }
    assert.equal(runtime.queues.size,0);
    assert.equal(f.calls.length,2);
});

test('opening a scoped DingTalk conversation imports only that latest page, never triggers replies or alters account cursors',async t=>{
    const f=fixture(t), {service,binding,calls,home,runtime}=f;
    const box=service.box(binding.id), time=box.messages[0].time, read=time-5000;
    box.read.group=read;
    box.paused=['group'];
    const refresh=(conversation='group',owner='owner')=>service.refreshInboxConversation(owner,'default-persona',binding.id,conversation);
    assert.equal(service.agentBindings('owner','default-persona')[0].inboxConversationRefreshVersion,1);
    await assert.rejects(refresh('group','foreign'));
    await assert.rejects(refresh('unknown'));
    assert.deepEqual(calls,[]);
    const status={identity:{corp_id:'real-corp',user_id:'real-user',open_dingtalk_id:'self'}};
    const photo={messageId:'phone',conversationId:'group',senderId:'self',createTime:time+500,text:'[图片消息](mediaId=@picture)caption'};
    const result={contractVersion:'im.message-list.v1',complete:false,hasMore:true,partial:false,failedCount:0,stopReason:'single_page',
        messages:[photo,photo,{...photo,messageId:'in-group',senderId:'peer',text:'existing'},
        {...photo,messageId:'earlier',createTime:time-1000,senderId:'peer',text:'earlier'}]};
    f.hook=args=>{
        assert.equal(args[args.indexOf('--profile')+1],binding.profile);
        if(args[0]==='event')return status;
        assert.deepEqual(args.slice(0,4),['chat','+chat-messages','--group','group']);
        assert.equal(args[args.indexOf('--limit')+1],'50');
        assert.ok(args.includes('--no-reactions'));
        return result;
    };
    const [a,b]=await Promise.all([refresh(),refresh()]);
    assert.deepEqual(a,{status:'current',conversation:'group',imported:2});
    assert.deepEqual(a,b);
    assert.equal(calls.length,2);
    assert.equal((await refresh()).imported,0);
    assert.deepEqual(box.messages.filter(m=>m.conversation==='group').map(m=>[m.id,m.direction,m.state]),
        [['earlier','in','synced'],['in-group','in',undefined],['phone','out','synced']]);
    assert.equal(box.read.group,read);assert.deepEqual(box.paused,['group']);
    assert.equal(runtime.queues.size,0);
    assert.equal(fs.readdirSync(home).some(file=>file.endsWith('cursor.json')),false);
    const before=JSON.stringify(box);
    for (const invalid of [{...result,failedCount:1},{...result,partial:true},
        {...result,messages:[{...photo,messageId:'candidate'},{...photo,conversationId:'other'}]},
        {...result,messages:[{...photo,corpId:'foreign'}]}]) {
        f.hook=args=>args[0]==='event'?status:invalid;
        await assert.rejects(refresh());
        assert.equal(JSON.stringify(box),before);
    }
    f.hook=args=>{if(args[0]==='event')return status;runtime.binding.agentOwner='other';return result;};
    await assert.rejects(refresh());
    const feishu=fixture(t,'feishu');
    assert.equal(feishu.service.agentBindings('owner','default-persona')[0].inboxConversationRefreshVersion,undefined);
    await assert.rejects(feishu.service.refreshInboxConversation('owner','default-persona',feishu.binding.id,'group'),/不匹配/);
    assert.equal(feishu.calls.length,0);
});

test('Feishu repairs cached cards and images without sending, scopes native downloads and hides keys',async t=>{
    const f=fixture(t,'feishu'),{service,binding}=f,id=binding.id;
    const scope=['owner','default-persona',id,'oc_group'];
    const status={appId:'real-corp',identities:{user:{openId:'real-user',verified:true,available:true,status:'ready'}}};
    const row={chat_id:'oc_group',chat_type:'group',message_id:'om_pic',sender:{id:'ou_peer'},create_time:Date.now()-60000,
        content:'[Image: img_v3_test]',msg_type:'image',message_app_link:'https://applink.feishu.cn/client/chat/open?openChatId=oc_group&position=17'};
    const box=service.box(id);
    box.messages.push({...incoming('oc_group','group','ou_peer'),id:'om_pic',text:'[非文本消息]',state:'synced'});
    const card={...row,message_id:'om_card',msg_type:'interactive',content:'<card title="通知">[演示](https://example.com/a.mp4)</card>'};
    const spoof={...row,message_id:'om_text',msg_type:'text'};
    let dir;
    f.hook=(args,cwd)=>{
        if(args[0]==='auth')return status;
        if(args[1]==='+chat-messages-list')return {data:{messages:[card,row,spoof]}};
        assert.equal(args[1],'+messages-resources-download');
        assert.equal(args[args.indexOf('--file-key')+1],'img_v3_test');
        assert.equal(args[args.indexOf('--message-id')+1],'om_pic');
        dir=cwd;
        fs.writeFileSync(path.join(cwd,args[args.indexOf('--output')+1]),png);
        return {data:{size_bytes:png.length}};
    };
    assert.equal(service.agentBindings('owner','default-persona')[0].feishuImageVersion,1);
    assert.equal((await service.refreshInboxConversation(...scope)).imported,2);
    const {messages}=service.inboxView(...scope);
    const pic=messages.find(m=>m.id==='om_pic');
    assert.equal(messages.length,3);
    assert.equal(pic.text,'[图片]');assert.equal(pic.feishuImageCount,1);
    assert.equal(pic.feishuLink,row.message_app_link);
    assert.equal('feishuImageKeys' in pic,false);
    assert.equal(messages.find(m=>m.id==='om_card').text,'通知\n\n[演示](https://example.com/a.mp4)');
    assert.ok(messages.every(m=>m.state==='synced'));
    const count=f.calls.length;
    await assert.rejects(service.inboxImages(...scope,'om_text'));
    await assert.rejects(service.inboxImages(...scope.slice(0,3),'oc_other','om_pic'));
    assert.equal(f.calls.length,count);
    assert.equal((await service.inboxImages(...scope,'om_pic')).images[0].data,png.toString('base64'));
    assert.equal(fs.existsSync(dir),false);
});

test('Feishu history coalesces, resumes dense searches and stores scoped context without auto replies',async t=>{
    const f=fixture(t,'feishu'),{service,binding,runtime}=f,id=binding.id;
    const status={appId:'real-corp',identities:{user:{openId:'real-user',verified:true,available:true,status:'ready'}}};
    const time=Date.now()-60000;
    const row={chat_id:'oc_dm',chat_type:'p2p',message_id:'om_a',sender:{id:'ou_peer',name:'小林'},create_time:time,content:'hello',msg_type:'text'};
    const group={...row,chat_id:'oc_group',chat_type:'group',chat_name:'测试群',message_id:'om_group'};
    const refresh=()=>service.refreshInbox('owner','default-persona',id);
    const focus=()=>service.refreshInboxConversation('owner','default-persona',id,'oc_dm');
    let page=0;
    f.hook=args=>{
        if(args[0]==='auth')return status;
        assert.equal(args[1],'+messages-search');
        if(page)assert.equal(args.at(-1),'next'+page);
        page++;
        return {data:{messages:[row,group],has_more:page<4,page_token:'next'+page}};
    };
    const [first,same]=await Promise.all([refresh(),refresh()]);
    assert.deepEqual(first,same);assert.equal(first.status,'syncing');assert.equal(first.imported,2);assert.equal(page,3);
    assert.equal((await refresh()).status,'current');assert.equal(page,4);
    const box=service.box(id);
    assert.equal(box.messages.filter(m=>m.state==='synced').length,2);
    assert.equal(box.messages.find(m=>m.id==='om_group').chatName,'测试群');
    const out={...row,chat_id:undefined,message_id:'om_out',sender:{id:'real-user'},create_time:time+1000};
    f.hook=args=>args[0]==='auth'?status:{data:{messages:[out,row]}};
    assert.equal((await focus()).imported,1);
    assert.equal(box.messages.find(m=>m.id==='om_out').direction,'out');
    assert.equal(service.inboxView('owner','default-persona',id,'oc_dm').name,'小林');
    const before=JSON.stringify(box);
    f.hook=args=>args[0]==='auth'?status:{data:{messages:[group]}};
    await assert.rejects(focus(),/不匹配/);
    f.hook=()=>({...status,appId:'other'});
    await assert.rejects(refresh(),/identity/);
    assert.equal(JSON.stringify(box),before);
    assert.equal(runtime.queues.size,0);assert.equal(runtime.receipts.length,0);
});

test('sender-keyed direct refresh verifies the remote conversation and native outgoing image before download',async t=>{
    const f=fixture(t), {service,binding}=f;
    const box=service.box(binding.id);
    box.messages.push(incoming('peer','direct','peer'));
    const row={messageId:'native',senderId:'self',conversationId:'cid',createTime:Date.now(),messageType:'richText',
        text:'[图片消息](mediaId=@picture)',resourceRefs:[{resourceId:'@picture',type:'mediaId'}]};
    let invalid=false;
    f.hook=(args,cwd)=>{
        if(args[0]==='event')return {identity:{corp_id:'real-corp',user_id:'real-user',open_dingtalk_id:'self'}};
        if(args[1]==='+conversation-info'){
            assert.equal(args[args.indexOf('--open-dingtalk-id')+1],'peer');
            return {result:{conversationInfo:{singleChat:true,openConversationId:'cid'}}};
        }
        if(args[1]==='+chat-messages'){
            assert.equal(args[args.indexOf('--group')+1],'cid');
            return {contractVersion:'im.message-list.v1',complete:true,messages:[row]};
        }
        assert.equal(args[1],'+messages-mget');
        fs.mkdirSync(path.join(cwd,'images'));
        fs.writeFileSync(path.join(cwd,'images','picture.png'),png);
        return {complete:true,messages:[invalid?{...row,senderId:'another'}:row],
            resourceDownloads:{ok:true,downloads:[{messageId:'native',resourceId:'@picture',resourceType:'mediaId',localPath:'images/picture.png',sizeBytes:png.length}]}};
    };
    assert.equal((await service.refreshInboxConversation('owner','default-persona',binding.id,'peer')).imported,1);
    const read=()=>service.inboxImages('owner','default-persona',binding.id,'peer','native');
    assert.deepEqual((await read()).images,[{mimeType:'image/png',data:png.toString('base64')}]);
    invalid=true;
    await assert.rejects(read());
    invalid=false;
    box.messages.find(m=>m.id==='native').state='sent';
    const count=f.calls.length;
    await assert.rejects(read());
    assert.equal(f.calls.length,count);
});

test('image receipt correlation keeps task IDs separate and never merges different messages or senders', () => {
    assert.deepEqual(images.imageReceiptIds({result:{openTaskId:'task'}},'group'),{remoteTaskId:'task'});
    assert.deepEqual(images.imageReceiptIds({data:{result:{openMessageId:'remote',openConversationId:'group'}}},'group',true),{remoteMessageId:'remote'});
    for(const value of [{openTaskId:'task'},{openMessageId:'remote'},{openMessageId:'remote',openConversationId:'other'},{arbitrary:{openMessageId:'remote',openConversationId:'group'}}])assert.equal(images.imageReceiptIds(value,'group',true).remoteMessageId,undefined);
    for(const value of [{success:false,openMessageId:'remote'}, {error:{code:'rejected'},result:{openMessageId:'remote'}}, {result:{status:'pending',openMessageId:'remote'}}, {result:{state:'sending',openMessageId:'remote'}}, {status:'failed',result:{openMessageId:'remote'}}]) {
        assert.equal(images.imageSendReceipt(value),false);
        assert.deepEqual(images.imageReceiptIds(value,'group'),{});
    }
    const rows=[{id:'request',conversation:'group',direction:'out',image:{name:'image.png'},remoteMessageId:'remote'},
        {id:'remote',conversation:'group',direction:'out',text:'[文件] image.png fileId: file',state:'synced'},
        {id:'remote',conversation:'group',direction:'in',text:'other sender'},
        {id:'remote',conversation:'other',direction:'out',text:'other conversation'},
        {id:'second',conversation:'group',direction:'out',text:'[文件] image.png fileId: different-file'},
        {id:'remote',conversation:'group',direction:'out',text:'independent local request ID',state:'sent'}];
    assert.deepEqual(images.coalesceImageEchoes(rows),[rows[0],rows[2],rows[3],rows[4],rows[5]]);
    assert.deepEqual(images.imageReceiptIds({openMessageId:'top',result:{openMessageId:'nested',openConversationId:'other-cid'}},'peer',false,0,true),{remoteMessageId:'top'});
});

test('legacy direct sender-key uses the exact send task to retain its actual remote conversation alias', async t => {
    const f=fixture(t),box=f.service.box(f.binding.id);
    box.messages.push(incoming('open-peer','direct','open-peer'));
    f.taskHook=()=>({result:{openMessageId:'direct-image',openConversationId:'actual-direct-cid'}});
    const sent=await f.reply('legacy-direct','open-peer');
    assert.equal(sent.remoteMessageId,'direct-image');assert.equal(sent.remoteConversationId,'actual-direct-cid');
    box.messages.push({id:'direct-image',conversation:'actual-direct-cid',direction:'out',sender:'self',kind:'direct',time:Date.now(),text:'[文件] image.png fileId: exact-file',remoteEvent:true});
    await f.service.resolveImageTasks(f.runtime);
    assert.equal(box.messages.some(row=>row.id==='direct-image'),false);
    assert.equal(box.messages.find(row=>row.id==='legacy-direct').image.name,'截图.png');
});

test('send task resolves the exact remote message and refresh/self events preserve one image bubble across restart', async t => {
    const f=fixture(t);
    f.taskHook=()=>({result:{openMessageId:'remote-image',openConversationId:'group'}});
    const sent=await f.reply();
    assert.equal(sent.remoteTaskId,'task-receipt');assert.equal(sent.remoteMessageId,'remote-image');
    assert.equal(f.taskCalls.length,1);assert.deepEqual(f.taskCalls[0].args.slice(0,5),['chat','message','query-send-status','--open-task-id','task-receipt']);
    assert.equal(f.taskCalls[0].args[f.taskCalls[0].args.indexOf('--profile')+1],f.binding.profile);
    const time=Date.now()-5;
    f.hook=args=>args[0]==='event'?{identity:{corp_id:'real-corp',user_id:'real-user',open_dingtalk_id:'self'}}:
        {success:true,result:{hasMore:false,conversationMessagesList:[{singleChat:false,openConversationId:'group',messages:[{openMessageId:'remote-image',senderOpenDingTalkId:'self',content:'[文件] image.png fileId: same-file',createTime:time}]}]}};
    assert.equal((await f.service.refreshInbox('owner','default-persona',f.binding.id)).imported,0);
    f.runtime.binding.enabled=true;f.runtime.self='self';
    await f.service.receiveOne(f.runtime,{type:'user_im_message_receive_group_all',message_id:'remote-image',conversation_id:'group',sender_open_dingtalk_id:'self',content:'[文件] image.png fileId: same-file',create_time:time});
    const restored=f.create(),rows=restored.inboxView('owner','default-persona',f.binding.id,'group').messages;
    assert.equal(rows.filter(row=>row.image||row.id==='remote-image').length,1);
    assert.equal(rows.find(row=>row.image).id,'send-image');
    assert.equal((await restored.manualImageReply('owner','default-persona',f.binding.id,'group','send-image',image())).remoteMessageId,'remote-image');
    assert.equal(f.calls.filter(call=>call.args[1]==='+messages-send').length,1);
});

test('late task metadata collapses an already synced echo while missing or mismatched metadata preserves sent state', async t => {
    const f=fixture(t);f.taskHook=()=>({result:{openMessageId:'remote-image',openConversationId:'wrong-group'}});
    const sent=await f.reply();assert.equal(sent.state,'sent');assert.equal(sent.remoteMessageId,undefined);
    f.service.box(f.binding.id).messages.push({id:'remote-image',conversation:'group',direction:'out',sender:'self',kind:'group',time:Date.now(),text:'[文件] image.png fileId: same-file',state:'synced'});
    f.taskHook=()=>({result:{openMessageId:'remote-image',openConversationId:'group'}});
    await f.service.resolveImageTasks(f.runtime);
    assert.equal(f.service.box(f.binding.id).messages.filter(row=>row.image||row.id==='remote-image').length,1);
    assert.equal(f.service.box(f.binding.id).messages.find(row=>row.image).state,'sent');
    const restored=f.create();assert.equal(restored.inboxView('owner','default-persona',f.binding.id,'group').messages.some(row=>row.id==='remote-image'),false);
    assert.equal(f.calls.length,1,'only the original send is a mutation');
});

test('image bytes require strict base64, bounded size, safe display name and matching MIME signature', () => {
    const samples = [image(), image(Buffer.from('ffd8ffe0', 'hex'), 'photo.jpg', 'image/jpeg'), image(Buffer.concat([Buffer.from('GIF89a'), Buffer.alloc(7)]), 'a.gif', 'image/gif'), image(Buffer.concat([Buffer.from('RIFF'), Buffer.alloc(4), Buffer.from('WEBP'), Buffer.alloc(8)]), 'a.webp', 'image/webp')];
    for (const input of samples) assert.equal(images.parseReplyImage(input).metadata.mimeType, input.mimeType);
    for (const input of [null, {}, { ...image(), path: '/tmp/client-file' }, image(png, '../a.png'), image(png, 'C:\\a.png'), image(png, 'a\n.png'), image(png, 'a.png', 'text/plain'), image(png, 'a.jpg', 'image/jpeg'), { ...image(), base64: ' ' + image().base64 }, { ...image(), base64: 'AB==' }, { ...image(), base64: '!!!!' }, image(Buffer.alloc(0)), image(Buffer.alloc(5 * 1024 * 1024 + 1))]) assert.throws(() => images.parseReplyImage(input));
    const maximum = Buffer.alloc(5 * 1024 * 1024); png.copy(maximum);
    assert.equal(images.parseReplyImage(image(maximum)).metadata.size, maximum.length);
});

test('only real message/task receipts acknowledge a successful send', () => {
    for (const receipt of [{ openTaskId: 'task' }, { result: { openMessageId: 'message' } }, { data: { result: { messageId: 'message' } } }]) assert.equal(images.imageSendReceipt(receipt), true);
    for (const receipt of [{}, { success: true }, { data: { dentryId: 'file', spaceId: 'space' } }, { messageId: ' ' }, { openTaskId: 123 }, { arbitrary: { messageId: 'not-send-receipt' } }]) assert.equal(images.imageSendReceipt(receipt), false);
});

test('DingTalk inbox adds attachment capability only to the selected conversation; legacy text response is unchanged', async t => {
    const f = fixture(t), view = f.service.inboxView('owner', 'default-persona', f.binding.id, 'group');
    assert.deepEqual(view.replyImage, images.replyImageCapability);
    assert.equal('replyImage' in f.service.inboxView('owner', 'default-persona', f.binding.id), false);
    f.service.delivery = () => ({ send: async () => {} });
    const text = await f.service.manualReply('owner', 'default-persona', f.binding.id, 'group', 'text', 'unchanged');
    assert.equal(text.text, 'unchanged'); assert.equal(text.state, 'sent'); assert.equal('image' in text, false);
    const feishu = fixture(t, 'feishu');
    assert.equal('replyImage' in feishu.service.inboxView('owner', 'default-persona', feishu.binding.id, 'group'), false);
    await assert.rejects(feishu.reply(), { code: 'UNSUPPORTED_FEATURE' }); assert.equal(feishu.calls.length, 0);
    feishu.runtime.binding.channel = 'future-channel';
    assert.equal('replyImage' in feishu.service.inboxView('owner', 'default-persona', feishu.binding.id, 'group'), false);
    await assert.rejects(feishu.reply(), { code: 'UNSUPPORTED_FEATURE' }); assert.equal(feishu.calls.length, 0);
});

test('attachment uses real binding profile, safe relative temporary file, durable unknown receipt and finally cleanup', async t => {
    const f = fixture(t);
    f.hook = (args, cwd) => {
        assert.equal(cwd, f.root);
        const file = args[args.indexOf('--file') + 1];
        assert.match(file, /^\.keepwork-reply-[A-Za-z0-9]+\/image\.png$/);
        assert.equal(path.isAbsolute(file), false); assert.deepEqual(fs.readFileSync(path.join(cwd, file)), png);
        if (process.platform !== 'win32') assert.equal(fs.statSync(path.join(cwd, file)).mode & 0o777, 0o600);
        assert.deepEqual(args.slice(0, 8), ['chat', '+messages-send', '--as', 'user', '--group', 'group', '--msg-type', 'file']);
        assert.ok(args.includes('--ai-tag=false'));
        assert.equal(args[args.indexOf('--profile') + 1], 'real-corp:real-user');
        assert.equal(args[args.indexOf('--idempotency-key') + 1], 'send-image-image');
        const disk = JSON.parse(fs.readFileSync(path.join(f.home, 'inbox.json')))[f.binding.id];
        assert.equal(disk.sends['send-image'], 'unknown'); assert.equal(disk.messages.at(-1).state, 'sending');
        assert.doesNotMatch(JSON.stringify(disk), /base64|keepwork-reply-|image\.png/);
        return { result: { openTaskId: 'accepted' } };
    };
    const result = await f.reply('send-image', 'group', image(png, 'CON.png'));
    assert.equal(result.state, 'sent'); assert.equal(result.image.name, 'CON.png'); assert.equal(result.image.transport, 'file');
    assert.equal(result.image.size, png.length); assert.match(result.image.sha256, /^[a-f0-9]{64}$/);
    assert.equal(f.service.box(f.binding.id).paused.includes('group'), true);
    assert.equal(fs.readdirSync(f.root).some(name => name.startsWith('.keepwork-reply-')), false);
    const restored = f.create();
    assert.equal(restored.inboxView('owner', 'default-persona', f.binding.id, 'group').messages.at(-1).image.name, 'CON.png');
    assert.equal((await restored.manualImageReply('owner', 'default-persona', f.binding.id, 'group', 'send-image', image(png, 'CON.png'))).state, 'sent');
    assert.equal(f.calls.length, 1);
});

test('direct attachment targets the inbound open DingTalk sender and never the conversation ID', async t => {
    const f = fixture(t); const result = await f.reply('direct', 'dm');
    assert.equal(result.state, 'sent'); assert.deepEqual(f.calls[0].args.slice(4, 6), ['--open-dingtalk-id', 'open-peer']);
    assert.equal(f.calls[0].args.includes('--group'), false);
});

test('preflight rejects ownership, routing, stopped service and invalid images without reserving request IDs', async t => {
    const f = fixture(t);
    await assert.rejects(f.reply('bad', 'group', image(png, '../escape.png')));
    await assert.rejects(f.reply('bad', 'group', image(), 'stranger'));
    await assert.rejects(f.reply('bad', 'missing'));
    assert.equal(f.service.box(f.binding.id).sends?.bad, undefined);
    assert.equal((await f.reply('bad')).state, 'sent');
    f.service.close(); await assert.rejects(f.reply('closed'), /停止/);
    assert.equal(f.service.box(f.binding.id).sends.closed, undefined); assert.equal(f.calls.length, 1);
});

test('assigned empty group attachments use existing manual reply routing, removed group cannot send', async t => {
    const f = fixture(t), agent = { owner: 'owner', id: 'lily', name: 'Lily', root: f.root, prompt: 'Assistant', messaging: { version: 1, enabled: false, groups: [{ channel: 'dingtalk', account: f.binding.profile, id: 'empty', name: 'Empty' }] } };
    f.runtime.binding.peers = [{ owner: 'owner', agentId: 'lily' }]; f.service.setMessageAgents(() => [agent]);
    const result = await f.reply('assigned', 'empty', image(), 'owner', 'lily'); assert.equal(result.state, 'sent');
    assert.deepEqual(f.calls[0].args.slice(4, 6), ['--group', 'empty']);
    await assert.rejects(f.reply('foreign-group', 'group', image(), 'owner', 'lily'), /未分配/);
    agent.messaging.groups = []; await assert.rejects(f.reply('removed', 'empty', image(), 'owner', 'lily'), /未分配/);
    assert.equal(f.calls.length, 1);
});

test('concurrent replay and changed payload/conversation cannot dispatch twice; unknown survives restart and clear', async t => {
    const f = fixture(t); let finish; f.hook = () => new Promise(resolve => { finish = resolve; });
    const sending = f.reply();
    assert.equal((await f.reply()).state, 'unknown');
    await assert.rejects(f.reply('send-image', 'other'), /其他内容/);
    await assert.rejects(f.reply('send-image', 'group', image(png, 'renamed.png')), /其他内容/);
    const changed = Buffer.from(png); changed[23] = 1;
    await assert.rejects(f.reply('send-image', 'group', image(changed)), /其他内容/);
    finish({ data: { dentryId: 'only-an-upload' } }); assert.equal((await sending).state, 'unknown');
    const restored = f.create(); assert.equal((await restored.manualImageReply('owner', 'default-persona', f.binding.id, 'group', 'send-image', image())).state, 'unknown');
    restored.inboxAction('owner', 'default-persona', f.binding.id, 'group', 'clear');
    await assert.rejects(restored.manualImageReply('owner', 'default-persona', f.binding.id, 'group', 'send-image', image()), /已使用/);
    assert.equal(f.calls.length, 1);
});

test('positive rejection is failed, uncertain or missing receipts are unknown, errors never echo CLI detail', async t => {
    const f = fixture(t);
    for (const [id, response, expected] of [['reject', new DwsError(false, { token: 'SECRET' }), 'failed'], ['uncertain', new DwsError(true, { token: 'SECRET' }), 'unknown'], ['empty', {}, 'unknown'], ['upload', { data: { dentryId: 'file', spaceId: 'space' } }, 'unknown']]) {
        f.hook = () => { if (response instanceof Error) throw response; return response; };
        const result = await f.reply(id); assert.equal(result.state, expected); assert.ok(result.error);
        assert.doesNotMatch(JSON.stringify(result), /SECRET|token|base64/);
        await f.reply(id); assert.equal(f.calls.length, ['reject', 'uncertain', 'empty', 'upload'].indexOf(id) + 1);
        assert.equal(fs.readdirSync(f.root).some(name => name.startsWith('.keepwork-reply-')), false);
    }
});

test('ledger write failure cannot invoke CLI, consumes no ID and removes temporary image', async t => {
    const f = fixture(t), disk = path.join(f.home, 'inbox.json');
    fs.mkdirSync(disk); await assert.rejects(f.reply(), /无法保存发送状态/);
    assert.equal(f.calls.length, 0); assert.equal(f.service.box(f.binding.id).sends?.['send-image'], undefined);
    assert.equal(f.service.box(f.binding.id).paused.includes('group'), false);
    assert.equal(fs.readdirSync(f.root).some(name => name.startsWith('.keepwork-reply-')), false);
    fs.rmdirSync(disk); assert.equal((await f.reply()).state, 'sent');
});

test('failed fsync prevents dispatch, and failed final receipt save preserves restart-safe unknown state', async t => {
    let rejectSync = false, rejectFinalRename = false;
    const fileSystem = { ...fs,
        fsyncSync(fd) { if (rejectSync) throw Error('fixture sync failure'); return fs.fsyncSync(fd); },
        renameSync(from, to) { if (rejectFinalRename && path.basename(from).startsWith('inbox-image-')) throw Error('fixture final save failure'); return fs.renameSync(from, to); },
    };
    const f = fixture(t, 'dingtalk', fileSystem);
    rejectSync = true; await assert.rejects(f.reply(), /无法保存发送状态/);
    assert.equal(f.calls.length, 0); assert.equal(f.service.box(f.binding.id).sends?.['send-image'], undefined);
    rejectSync = false; f.hook = () => { rejectFinalRename = true; return { messageId: 'known-sent' }; };
    assert.equal((await f.reply()).state, 'sent');
    const restored = f.create();
    assert.equal((await restored.manualImageReply('owner', 'default-persona', f.binding.id, 'group', 'send-image', image())).state, 'unknown');
    assert.equal(f.calls.length, 1);
});

test('four pending attachments bound CLI concurrency; rejected fifth ID can be used after one completes', async t => {
    const f = fixture(t), finish = []; f.hook = () => new Promise(resolve => finish.push(resolve));
    const sends = Array.from({ length: 4 }, (_, index) => f.reply('parallel-' + index));
    assert.equal(f.calls.length, 4);
    await assert.rejects(f.reply('fifth'), /繁忙/); assert.equal(f.service.box(f.binding.id).sends.fifth, undefined);
    finish[0]({ openTaskId: 'first' }); await sends[0];
    const fifth = f.reply('fifth'); assert.equal(f.calls.length, 5);
    for (const resolve of finish.slice(1)) resolve({ openMessageId: 'accepted' });
    await Promise.all([...sends.slice(1), fifth]);
    assert.equal(fs.readdirSync(f.root).some(name => name.startsWith('.keepwork-reply-')), false);
});

for (const change of ['close', 'gateway', 'profile', 'owner', 'scope']) test('permission change during gateway renewal blocks attachment before ledger: ' + change, async t => {
    const f = fixture(t); let release, active = true;
    f.service.coordinationEnabled.owner = true;
    f.service.ownerCoordinators.set('owner', { canRun: () => active, snapshot: () => ({ online: true }), request: () => new Promise(resolve => { release = resolve; }) });
    const sending = f.reply();
    if (change === 'close') f.service.close();
    if (change === 'gateway') active = false;
    if (change === 'profile') f.runtime.binding.profile = 'real-corp:other';
    if (change === 'owner') f.runtime.binding.agentOwner = 'stranger';
    if (change === 'scope') { f.runtime.binding.agentId = 'agent'; }
    release({}); await assert.rejects(sending);
    assert.equal(f.calls.length, 0); assert.equal(f.service.box(f.binding.id).sends?.['send-image'], undefined);
    assert.equal(fs.readdirSync(f.root).some(name => name.startsWith('.keepwork-reply-')), false);
});

test('DingTalk rich text sends one Markdown message, escapes caption syntax, and detects a legacy CLI before dispatch', async t => {
    const f = fixture(t);
    let supportsInline = false;
    f.hook = (args, cwd) => {
        assert.notEqual(cwd, f.root);
        assert.deepEqual(fs.readdirSync(cwd), ['image.png']);
        assert.deepEqual(fs.readFileSync(path.join(cwd, 'image.png')), png);
        const markdown = args[args.indexOf('--markdown') + 1];
        assert.equal(markdown, '测试  \n&#33;&#91;文字&#93;(secret&#46;png)\n\n![图片](./image.png)');
        assert.equal(args.includes('--file') || args.includes('--text'), false);
        if (args.includes('--dry-run')) {
            assert.equal(args.includes('--yes'), false);
            return {dry_run: true, executed: false, imageCount: supportsInline ? 1 : 0};
        }
        assert.equal(args.includes('--yes'), true);
        assert.equal(args[args.indexOf('--group') + 1], 'group');
        return {result: {openMessageId: 'rich-message'}};
    };
    const caption = '测试\n![文字](secret.png)';
    const send = (text = caption) => f.service.manualImageReply('owner', 'default-persona', f.binding.id, 'group', 'rich-id', image(), {caption: text});
    await assert.rejects(send(), {code: 'UNSUPPORTED_FEATURE'});
    assert.equal(f.calls.length, 1);
    assert.equal(f.service.box(f.binding.id).paused.includes('group'), false);
    supportsInline = true;
    const row = await send();
    assert.equal(row.state, 'sent');
    assert.equal(row.text, caption);
    assert.equal(row.image.transport, 'markdown');
    assert.deepEqual(await send(), row);
    await assert.rejects(send('different caption'), /已用于其他内容/);
    assert.equal(f.calls.filter(call => call.args.includes('--yes')).length, 1);
    assert.equal(fs.readdirSync(f.root).some(name => name.startsWith('.keepwork-reply-')), false);
});

test('dedicated HTTP image and isolated task routes accept bounded large JSON; legacy route, ownership and unsupported route behavior remain bounded', async t => {
    const { handlePersonaHttp } = load('mcp/personaHttp'), calls = [];
    const personas = { read: (_owner, id) => { if (id === 'foreign') throw Error('Agent owner mismatch'); return { id }; } };
    const messaging = { manualImageReply: async (...args) => { calls.push(args); return { id: args[4], state: 'sent', image: { name: args[5].name } }; }, manualReply: async () => ({ id: 'legacy', text: 'hello', state: 'sent' }) };
    const send = async (route, body) => {
        const req = Readable.from([Buffer.from(JSON.stringify(body))]);
        req.method = 'POST'; req.headers = { origin: 'https://keepwork.com', 'x-agent-owner': 'a'.repeat(48), 'content-type': 'application/json' };
        let status, result;
        const res = { setHeader() {}, writeHead(value) { status = value; }, end(value) { result = JSON.parse(value); } };
        await handlePersonaHttp(req, res, new URL('/agents/personas' + route, 'http://127.0.0.1'), personas, messaging);
        return { status, json: async () => result };
    };
    personas.submit=(_owner,_id,input)=>({count:input.images.length});
    const large='a'.repeat(131073);
    assert.equal((await send('/agent/messages',{text:large})).status,400);
    assert.equal((await send('/agent/messages',{contextMode:'isolated',text:large,images:['x']})).status,400);
    assert.equal((await send('/agent/messages',{contextMode:'isolated',text:'see',images:[large]})).status,200);
    const maximum = Buffer.alloc(5 * 1024 * 1024); png.copy(maximum);
    const body = { binding: 'real', conversation: 'group', requestId: 'image-request', image: image(maximum) };
    let response = await send('/agent/reply-image', body); assert.equal(response.status, 200); assert.equal((await response.json()).state, 'sent'); assert.equal(calls.length, 1); assert.deepEqual(calls[0].slice(1), ['agent', 'real', 'group', 'image-request', body.image]);
    response = await send('/agent/reply', { ...body, text: 'too big for legacy' }); assert.equal(response.status, 400); assert.match((await response.json()).error, /too large/); assert.equal(calls.length, 1);
    response = await send('/agent/reply-image', { ...body, image: { ...body.image, base64: 'a'.repeat(7 * 1024 * 1024 + 65536) } }); assert.equal(response.status, 400); assert.match((await response.json()).error, /too large/); assert.equal(calls.length, 1);
    response = await send('/foreign/reply-image', { ...body, image: image() }); assert.equal(response.status, 400); await response.json(); assert.equal(calls.length, 1);
    response = await send('/agent/reply-rich-text', { ...body, text: 'caption' }); assert.equal(response.status, 200); assert.deepEqual(calls[1].slice(-1), [{caption: 'caption'}]);
    response = await send('/agent/reply-image-extra', { image: image() }); assert.equal(response.status, 404); assert.equal((await response.json()).code, 'UNSUPPORTED_FEATURE');
    response = await send('/agent/reply', { text: 'hello' }); assert.equal(response.status, 200); assert.deepEqual(await response.json(), { id: 'legacy', text: 'hello', state: 'sent' });
});
