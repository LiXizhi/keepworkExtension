// Fixed WKContentWorld client-world function body. No page bridge or clipboard.
if (!['https://web.wechat.com','https://web2.wechat.com','https://wx.qq.com','https://wx2.qq.com'].includes(location.origin)) return 'blocked';
const one = selector => {
    const matches = [...document.querySelectorAll(selector)].filter(node => {
        const rect = node.getBoundingClientRect(), style = getComputedStyle(node);
        return rect.width && rect.height && rect.right > 0 && rect.bottom > 0 &&
            rect.top < innerHeight && rect.left < innerWidth && style.visibility === 'visible' && style.opacity !== '0';
    });
    return matches.length === 1 ? matches[0] : null;
};
const title = one('.box_hd .title_name'), chat = one('.chat_bd.scroll-content');
const editor = one('#editArea[contenteditable=true], .box_ft [contenteditable=true]');
const send = one('.box_ft .btn_send');
const row = one('.chat_list .chat_item.active');
const name = title?.innerText.trim();
const empty = () => editor?.isContentEditable && !editor.textContent.length &&
    !editor.querySelector('img,video,audio,[contenteditable=false]');
if (op === 'probe' || op === 'discuss') {
    globalThis.kwTarget?.observer?.disconnect();
    delete globalThis.kwTarget;
    if (!name || !chat) return op==='discuss'?'closed':'';
    globalThis.kwTarget = {title,chat,editor,send,row,name};
    if(op==='probe')return name.slice(0,200);
}
const target = globalThis.kwTarget;
const same = () => target && globalThis.kwTarget === target && !document.hidden &&
    target.title === one('.box_hd .title_name') && target.chat === one('.chat_bd.scroll-content') &&
    target.name === target.title.innerText.trim() && target.row === one('.chat_list .chat_item.active');
if(op==='review-target')return same() && target.review && target.ticket===ticket ? target.name.slice(0,200) : '';
if (!same()) return 'changed';
if (op === 'read') return 'ready';
if (!['send','test','auto','compose','watch','next','deliver','discuss','review-send'].includes(op) ||
    (['send','test','auto','deliver','review-send'].includes(op) && (!text.trim() || text.length>2000)) ||
    !send || !editor || !row || target.editor!==editor || target.send!==send ||
    !/^(发送|Send)$/i.test(send.innerText.trim())) return 'unsupported';
if (op==='test' && name!=='文件传输助手') return 'wrong';
if (!empty()) return 'draft';
const sleep = ms => new Promise(resolve=>setTimeout(resolve,ms));
const current = () => same() && target.editor === one('#editArea[contenteditable=true], .box_ft [contenteditable=true]') &&
    target.send === one('.box_ft .btn_send');
// Pin only the selected row for the requested operation. Keep DOM references and
// single-use delivery tickets in the isolated WebKit world, never in page data.
const rows = () => [...chat.querySelectorAll('.message')];
const incoming = node => !!node?.querySelector('.bubble.left .plain') &&
    !node.classList.contains('me') && !node.querySelector('.bubble.right');
const key = node => node?.getAttribute('data-msgid') || node?.id || '';
const snapshot = () => {
    const history=rows().slice(-8).flatMap(node=>{
        const bubble=node.querySelector('.bubble.left .plain, .bubble.right .plain');
        const text=bubble?.innerText.trim().slice(0,900);
        return text ? [{direction:incoming(node)?'in':'out',text,
            senderName:node.querySelector('.nickname')?.innerText.trim().slice(0,60)}] : [];
    });
    if(!history.length && op!=='discuss' && op!=='compose')return 'empty';
    target.ticket=crypto.randomUUID();
    target.tail=rows().at(-1);
    target.content=target.tail?.innerText;
    return 'messages:'+JSON.stringify({messages:history,ticket:target.ticket,title:target.name.slice(0,200)});
};
if(op==='watch' || op==='compose' || op==='discuss'){
    target.review=op==='discuss';
    target.watching=op==='watch';
    target.tail=rows().at(-1);
    target.content=target.tail?.innerText;
    target.seen=new Set(rows().map(key).filter(Boolean));
    target.observer=new MutationObserver(()=>{
        if(!same() || !row.isConnected || !row.classList.contains('active')){
            target.observer.disconnect();
            if(globalThis.kwTarget===target)delete globalThis.kwTarget;
        }
    });
    target.observer.observe(row,{attributes:true,attributeFilter:['class']});
    target.observer.observe(title,{subtree:true,childList:true,characterData:true});
    return target.watching?'watching':snapshot();
}
if(op==='next'){
    if(!target.watching || target.ticket)return 'changed';
    const all=rows(), last=all.at(-1);
    if(last===target.tail)return 'idle';
    const index=all.indexOf(target.tail);
    if(target.tail && (index<0 || target.tail.innerText!==target.content))return 'changed';
    const added=all.slice(index+1);
    if(!added.length || added.some(n=>n.querySelector('.bubble.right')||n.classList.contains('me')))return 'changed';
    const duplicate=!!key(last) && target.seen.has(key(last));
    for(const node of added)if(key(node))target.seen.add(key(node));
    target.tail=last;
    target.content=last.innerText;
    if(duplicate || !incoming(last) || !last.querySelector('.bubble.left .plain').innerText.trim())return 'idle';
    return snapshot();
}
if(op==='deliver' || op==='review-send'){
    if(!!target.review!==(op==='review-send'))return 'changed';
    if(!target.ticket || target.ticket!==ticket)return 'changed';
    delete target.ticket;
    if(rows().at(-1)!==target.tail)return target.watching?'newer':'changed';
    if(target.tail?.innerText!==target.content)return 'changed';
}
if (op==='auto') {
    // Only a new text bubble appended after the current tail can trigger a reply.
    const tail = () => [...chat.querySelectorAll('.message')].at(-1);
    const previous = tail(), deadline = Date.now()+300000;
    if (!previous || !previous.querySelector('.bubble')) return 'unsupported';
    const original = [...chat.querySelectorAll('.message')];
    const oldText = previous.innerText;
    const oldId = previous.getAttribute('data-msgid');
    const known = new Set([...chat.querySelectorAll('.message')].map(n=>n.getAttribute('data-msgid')));
    for (;;) {
        await sleep(500);
        if (!current() || !empty() || !chat.contains(previous)) return 'changed';
        if (Date.now()>=deadline) return 'expired';
        const last=tail();
        if(last===previous)continue;
        const id=last?.getAttribute('data-msgid');
        const messages=[...chat.querySelectorAll('.message')];
        if(messages.length!==original.length+1 || original.some((node,i)=>messages[i]!==node) ||
           previous.innerText!==oldText || previous.getAttribute('data-msgid')!==oldId ||
           (id && known.has(id)) || !last?.querySelector('.bubble.left .plain') ||
           last.querySelector('.bubble.right') || last.classList.contains('me'))return 'changed';
        break;
    }
}
if (!current() || !empty())return 'changed';
if(performance.now()<Math.max(globalThis.kwNextClick||0,globalThis.kwNextReply||0))return 'busy';
editor.focus();
if (!current() || document.activeElement!==editor || !empty())return 'changed';
const range=document.createRange();
range.selectNodeContents(editor);
range.collapse(true);
const selection=getSelection();
selection.removeAllRanges();
selection.addRange(range);
document.execCommand('insertText',false,text);
await sleep(120);
if (!current() || editor.innerText.trim()!==text.trim() || send.matches('.disabled,[aria-disabled=true]'))return 'inspect';
const outgoing=()=>[...chat.querySelectorAll('.bubble.right .plain')].filter(n=>n.innerText.trim()===text.trim());
const before=new Set(outgoing());
if (op==='test' && title.innerText.trim()!=='文件传输助手')return 'wrong';
if((op==='deliver'||op==='review-send') && (rows().at(-1)!==target.tail || target.tail?.innerText!==target.content))return 'inspect';
globalThis.kwNextClick=performance.now()+3000;
send.click();
for(let i=0;i<20;i++){
    await sleep(200);
    if (!same())return 'unknown';
    const echo=outgoing().find(node=>!before.has(node));
    if (empty() && echo){
        if(op==='deliver'){
            target.tail=echo.closest('.message');
            if(!target.tail)return 'unknown';
            target.content=target.tail.innerText;
            if(key(target.tail))target.seen.add(key(target.tail));
        }
        return 'echo';
    }
}
return 'unknown';
