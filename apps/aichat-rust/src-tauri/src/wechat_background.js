// Fixed client-world script. Only touch the rendered chat list and editor.
if (!['https://web.wechat.com','https://web2.wechat.com','https://wx.qq.com','https://wx2.qq.com'].includes(location.origin)) return 'blocked';
const single = selector => {
    const nodes=[...document.querySelectorAll(selector)].filter(n=>n.getClientRects().length && getComputedStyle(n).visibility==='visible');
    return nodes.length===1 ? nodes[0] : null;
};
const accountNode=()=>single('.header .nickname .display_name') || single('.header .nickname [ng-bind-html="account.NickName" i]');
const account=()=>accountNode()?.innerText.trim();
const list=()=>single('.chat_list.scroll-content') || single('.chat_list');
const chats=()=>[...(list()?.querySelectorAll('.chat_item')||[])];
const active=()=>single('.chat_list .chat_item.active');
const name=row=>row?.querySelector('.nickname')?.innerText.trim()||'';
const preview=row=>row?.querySelector('.msg')?.innerText.trim()||'';
const unread=row=>[...row.querySelectorAll('[class*="web_wechat_reddot"],.unread,.badge')].find(n=>n.getClientRects().length);
const unique=row=>!!name(row) && row.isConnected && chats().filter(n=>name(n)===name(row)).length===1;
const body=()=>single('.chat_bd.scroll-content');
const rows=()=>[...(body()?.querySelectorAll('.message')||[])];
const tail=()=>rows().at(-1);
const title=()=>single('.box_hd .title_name')?.innerText.trim().replace(/\s*[（(]\d+[)）]$/,'').trim();
const selected=row=>active()===row && unique(row) && (title()===name(row) || single('.box_hd .title_name')?.innerText.trim()===name(row));
const editor=()=>single('#editArea[contenteditable=true], .box_ft [contenteditable=true]');
const empty=node=>!!node?.isContentEditable && !node.textContent && !node.querySelector('img,video,audio,[contenteditable=false]');
const msgKey=node=>node?.getAttribute('data-msgid')||node?.id||'';
const incoming=node=>node?.querySelector('.bubble.left .plain')?.innerText.trim() && !node.classList.contains('me') && !node.querySelector('.bubble.right');
const fingerprint=node=>JSON.stringify([msgKey(node),node?.querySelector('.nickname')?.innerText,node?.querySelector('.plain')?.innerText]);
const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms));
// Shared across commands in this document's isolated world. Never queue a
// click across a user interaction, cancellation, dialog or changed selection.
const clickInterval=3000, replyInterval=15000;
const blocked=()=>[...document.querySelectorAll('[role=dialog],.dialog,.weui-dialog,.login,.qrcode,.verify,.captcha')].some(n=>n.getClientRects().length);
const pause=async(check,send=false)=>{
    const until=Math.max(globalThis.kwNextClick||0,send?globalThis.kwNextReply||0:0);
    while(performance.now()<until){
        if(!check() || blocked())return false;
        await delay(Math.min(200,until-performance.now()));
    }
    return check() && !blocked();
};
const click=node=>{
    globalThis.kwNextClick=performance.now()+clickInterval;
    node.click();
};
if(blocked())return 'paused';
// Copy only a small thumbnail of an already rendered avatar. Never expose
// the page's image URL, which may include account/session parameters.
function contact(row){
    if(!row || !selected(row) || !account() || name(row).length>64)return 'ambiguous';
    let avatar='';
    const image=row.querySelector('.avatar img,img.avatar');
    if(image?.complete && image.naturalWidth){
        try{
            const canvas=document.createElement('canvas');
            canvas.width=canvas.height=72;
            canvas.getContext('2d').drawImage(image,0,0,72,72);
            avatar=canvas.toDataURL('image/jpeg',0.8);
        }catch{}
    }
    return 'contact:'+JSON.stringify({name:name(row),avatar});
}
if(op==='current-chat')return contact(active());
if(op==='test' && (recipient!=='文件传输助手' || text!=='AIChat 微信收发测试'))return 'wrong';
if(['read-all','send-to','test','open-chat'].includes(op)){
    const opening=op==='open-chat', sending=op==='send-to'||op==='test', owner=accountNode(), user=account(), container=list(), before=active();
    if(!user || !container || globalThis.kwBackground || globalThis.kwManual)return 'closed';
    const targets=chats().filter(row=>op==='read-all' || name(row)===recipient).map(row=>[row,name(row)]);
    if(!targets.length || (sending || opening) && targets.length!==1 || sending && (!text.trim() || text.length>2000))return 'ambiguous';
    if(editor() && !empty(editor()))return 'draft';
    const token=globalThis.kwManual={};
    const valid=()=>!blocked() && globalThis.kwManual===token && user===account() && owner===accountNode() && container===list();
    const interrupt=e=>{if(e.isTrusted)delete globalThis.kwManual;};
    const events=['pointerdown','keydown','wheel'];
    for(const event of events)document.addEventListener(event,interrupt,true);
    let current=before, output='', count=0;
    const deadline=Date.now()+60000;
    try{
        for(const [row,label] of targets.slice(0,15)){
            if(!valid() || active()!==current)return 'changed';
            if(Date.now()>deadline || output.length>=100000)break;
            if(!unique(row) || name(row)!==label)continue;
            if(editor() && !empty(editor()))return 'draft';
            const previous=tail(), switching=row!==current;
            if(switching && !await pause(()=>valid() && active()===current && unique(row) &&
                name(row)===label && (!editor() || empty(editor()))))return 'changed';
            current=row;
            if(opening || op==='test')row.scrollIntoView({block:'nearest'});
            if(switching)click(row);
            const ready=()=>valid() && selected(row) && name(row)===label && body() && (!switching || !previous || !body().contains(previous));
            for(let i=0;i<12 && valid();i++){
                await delay(100);
                if(ready() && (opening || editor() && (sending || tail())))break;
            }
            await delay(120);
            if(opening)return ready()?contact(row):'changed';
            if(!ready() || !empty(editor())){if(sending)return 'changed';continue;}
            if(sending){
                const draft=editor(),button=single('.box_ft .btn_send');
                if(!button || !/^(发送|Send)$/i.test(button.innerText.trim()))return 'unsupported';
                return await sendText(draft,button,()=>ready() && editor()===draft && single('.box_ft .btn_send')===button,ready);
            }
            const latest=tail()?.querySelector('.plain')?.innerText.trim().replace(/\s+/gu,'').slice(0,24);
            if(!latest || !preview(row).replace(/\s+/gu,'').includes(latest))continue;
            const lines=rows().flatMap(node=>{
                const plain=node.querySelector('.bubble.left .plain,.bubble.right .plain')?.innerText.trim();
                return plain?[(incoming(node)?node.querySelector('.nickname')?.innerText.trim()||label:'我')+'：'+plain]:[];
            });
            if(lines.length){
                output+='【'+label+'】\n'+lines.join('\n')+'\n\n';
                count++;
            }
        }
        return 'preview:'+count+' / '+targets.length+' 个会话（仅已加载文字）\n'+output.slice(0,100000)+(output.length>100000?'\n…已截断':'');
    }finally{
        if(!opening && op!=='test' && before && current!==before && await pause(()=>valid() && selected(current) && unique(before) && empty(editor())))click(before);
        for(const event of events)document.removeEventListener(event,interrupt,true);
        if(globalThis.kwManual===token)delete globalThis.kwManual;
    }
}
if(op==='allowlist'){
    if(typeof allowlist==='undefined' || !Array.isArray(allowlist) || !allowlist.length || allowlist.length>20)return 'ambiguous';
    if(!account() || !list())return 'closed';
    globalThis.kwBackground?.dispose();
    // Pin approved names to the exact rows present at consent. A replacement
    // row (even with the same name) needs a new authorization.
    const approved=new Map();
    for(const label of allowlist){
        const row=chats().find(item=>name(item)===label);
        if(!unique(row) || approved.has(row))return 'ambiguous';
        approved.set(row,label);
    }
    const allowed=row=>approved.has(row) && name(row)===approved.get(row) && unique(row);
    const state={allowed,account:account(),accountNode:accountNode(),list:list(),sent:0,known:new Map(),pending:new Map(),seen:new Set(),interaction:0};
    globalThis.kwBackground=state;
    const interrupt=e=>{if(e.isTrusted)state.interaction++;};
    const events=['pointerdown','keydown','wheel'];
    for(const event of events)document.addEventListener(event,interrupt,true);
    state.dispose=()=>{
        for(const event of events)document.removeEventListener(event,interrupt,true);
        state.observer?.disconnect();
        clearTimeout(state.timer);
        state.wake?.();
        window.removeEventListener('pagehide',state.dispose);
        if(globalThis.kwBackground===state)delete globalThis.kwBackground;
    };
    window.addEventListener('pagehide',state.dispose,{once:true});
    state.scan=(initial=false)=>{
        if(blocked()){state.dispose();return;}
        if(state.list!==list() || state.accountNode!==accountNode() || state.account!==account()){state.dispose();return;}
        const current=active(), last=allowed(current)?tail():null;
        for(const row of approved.keys()){
            if(!allowed(row)){state.dispose();return;}
            const badge=unread(row), summary=preview(row);
            const mark=JSON.stringify([summary,badge?.innerText||'',!!badge]);
            const prior=state.known.get(row);
            const open=row===current && selected(row);
            const appended=open && prior?.open && last!==prior.tail && last && (!prior.tail || body()?.contains(prior.tail));
            const changed=prior && prior.name===name(row) && prior.mark!==mark;
            const newUnread=badge && (changed || !prior);
            if(!initial && (newUnread || appended && incoming(last) || open && changed && summary!==prior.summary && incoming(last))){
                if(name(row) && (!open || incoming(last)))state.pending.set(row,{name:name(row),summary});
            }
            state.known.set(row,{mark,summary,name:name(row),open,tail:open?last:null});
        }
        for(const row of state.known.keys())if(!row.isConnected){
            state.known.delete(row);
            state.pending.delete(row);
        }
    };
    state.scan(true);
    // Coalesce DOM updates so chat rows and message bubbles can settle together.
    state.observer=new MutationObserver(()=>{
        if(!state.timer)state.timer=setTimeout(()=>{
            state.timer=null;
            if(globalThis.kwBackground!==state)return;
            state.scan();
            if(state.pending.size && (!editor() || empty(editor())))state.wake?.();
        },120);
    });
    state.observer.observe(document.body,{subtree:true,childList:true,characterData:true,attributes:true,attributeFilter:['class']});
    return 'watching';
}
const state=globalThis.kwBackground;
const live=()=>!blocked() && !!state && state===globalThis.kwBackground && state.list===list() && state.accountNode===accountNode() && state.account===account();
if(!live())return 'closed';
if(state.sent>=5)return 'limit';
if(state.busy)return 'changed';
state.scan();
if(!live())return 'changed';
if(op==='background-skip'){
    if(!ticket || state.job?.ticket!==ticket)return 'changed';
    delete state.job;
    return 'skipped';
}
// One outstanding request sleeps until the observer finds work. A message
// queued during generation is consumed immediately on the next wait.
if(op==='background-wait'){
    if(state.job || state.wake)return 'changed';
    if(!state.pending.size || (editor() && !empty(editor()))){
        await new Promise(resolve=>{state.wake=resolve;});
        delete state.wake;
        if(!live())return 'closed';
        state.scan();
        if(!live())return 'closed';
    }
}
const delivering=op==='background-deliver';
if(delivering && (!ticket || state.job?.ticket!==ticket || !text.trim() || text.length>2000))return 'changed';
if(!delivering && (!['background-next','background-wait'].includes(op) || state.job))return 'changed';
const row=delivering?state.job.row:state.pending.keys().next().value;
if(!row)return 'idle';
const job=delivering?state.job:state.pending.get(row);
const before=active(), interaction=state.interaction;
const valid=()=>live() && state.allowed(row) && interaction===state.interaction && name(row)===job.name && selected(row);
if(delivering)delete state.job;
if(!state.allowed(row) || name(row)!==job.name){
    state.pending.delete(row);
    return 'skipped';
}
if(editor() && !empty(editor()))return delivering?'skipped':'idle';
state.busy=true;
try{
    if(before!==row){
        if(!await pause(()=>live() && interaction===state.interaction && active()===before && state.allowed(row) &&
            name(row)===job.name && (!editor() || empty(editor()))))return 'changed';
        click(row);
        for(let i=0;i<12 && live();i++){
            await delay(90);
            if(valid() && tail() && empty(editor()))break;
        }
        await delay(120);
    }
    if(!valid())return live()?'skipped':'closed';
    const last=tail(), content=fingerprint(last);
    const draft=editor(), button=single('.box_ft .btn_send');
    if(!empty(draft) || !button || !/^(发送|Send)$/i.test(button.innerText.trim()))return 'skipped';
    if(!delivering){
        // Never answer historical rows, outgoing echoes, image-only posts or ambiguous targets.
        state.pending.delete(row);
        if(!incoming(last))return 'skipped';
        // A row title can update before its transcript. Do not expose the
        // previous conversation to the model during that transition.
        const compact=s=>s.replace(/\s+/gu,'').slice(0,24);
        const latest=compact(last.querySelector('.bubble.left .plain').innerText);
        const summary=preview(row).replace(/\s+/gu,'');
        if(!latest || !summary.includes(latest))return 'skipped';
        const key=msgKey(last)?name(row)+'/'+msgKey(last):last;
        if(state.seen.has(key))return 'idle';
        state.seen.add(key);
        if(state.seen.size>2048)state.seen.delete(state.seen.values().next().value);
        const messages=rows().slice(-8).flatMap(node=>{
            const plain=node.querySelector('.bubble.left .plain,.bubble.right .plain')?.innerText.trim().slice(0,900);
            return plain?[{text:plain,direction:incoming(node)?'in':'out',senderName:node.querySelector('.nickname')?.innerText.trim().slice(0,60)}]:[];
        });
        state.job={ticket:crypto.randomUUID(),row,name:name(row),content};
        return 'messages:'+JSON.stringify({ticket:state.job.ticket,messages});
    }
    if(!incoming(last) || content!==job.content){
        if(incoming(last))state.pending.set(row,{name:name(row),summary:preview(row)});
        return 'newer';
    }
    const matches=()=>valid() && tail()===last && fingerprint(last)===content && draft===editor() && button===single('.box_ft .btn_send');
    const result=await sendText(draft,button,matches,valid);
    if(result==='echo' && ++state.sent>=5)return 'limit';
    return result;
} finally {
    if(!delivering && state.pending.get(row)===job)state.pending.delete(row);
    if(before && before!==row && await pause(()=>valid() && state.allowed(before) && empty(editor())))click(before);
    state.busy=false;
}

async function sendText(draft,button,matches,valid){
    if(!await pause(()=>matches() && empty(draft),true))return 'changed';
    draft.focus();
    if(!matches() || !empty(draft) || document.activeElement!==draft)return 'skipped';
    const range=document.createRange();
    range.selectNodeContents(draft);
    range.collapse(true);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    document.execCommand('insertText',false,text);
    await delay(120);
    if(!matches() || draft.innerText.trim()!==text.trim() || button.matches('.disabled,[aria-disabled=true]'))return 'inspect';
    const old=new Set(rows());
    if(blocked())return 'inspect';
    globalThis.kwNextReply=performance.now()+replyInterval;
    click(button);
    for(let i=0;i<20;i++){
        await delay(200);
        if(!valid())return 'unknown';
        if(empty(draft) && rows().some(n=>!old.has(n) && n.querySelector('.bubble.right .plain')?.innerText.trim()===text.trim()))return 'echo';
    }
    return 'unknown';
}
