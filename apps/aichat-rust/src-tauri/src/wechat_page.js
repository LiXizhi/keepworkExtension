// Shared main-frame sign-in detector, run in the desktop's isolated world.
(()=>{
    if(!['https://web.wechat.com','https://web2.wechat.com','https://wx.qq.com','https://wx2.qq.com'].includes(location.origin))return;
    const visible=node=>{
        const r=node.getBoundingClientRect();
        if(r.width<2 || r.height<2 || r.bottom<=0 || r.right<=0 || r.top>=innerHeight || r.left>=innerWidth)return false;
        if(getComputedStyle(node).visibility!=='visible')return false;
        for(let n=node;n;n=n.parentElement)if(getComputedStyle(n).opacity==='0')return false;
        return true;
    };
    const has=selector=>Array.from(document.querySelectorAll(selector)).some(visible);
    function state(){
        if(has('.login_box .qrcode img,.login_box canvas,.login_box .tip,.login_box .avatar'))return 'offline';
        if(has('.header .nickname .display_name,.header .nickname [ng-bind-html="account.NickName" i],.panel .header .avatar img')
            && has('.chat_list,.panel .tab,.chat_bd.scroll-content'))return 'online';
        // Include visible notices, e.g. login errors. Hidden templates and
        // tracking pixels should not mask an empty page.
        if(has('button,input,canvas,video,iframe') ||
            [...document.images].some(img=>img.naturalWidth>8 && img.width>8 && visible(img)))return 'offline';
        const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
        while(walker.nextNode()){
            const node=walker.currentNode;
            if(node.textContent.trim() && visible(node.parentElement))return 'offline';
        }
        return 'blank';
    }
    globalThis.kwPageState=()=>document.body?state():'blank';
    // WebView2 asks for one status at a time. Only WebKit has the event sink.
    if(!window.webkit?.messageHandlers?.kwChatPage)return;
    let last,timer;
    function update(){
        timer=null;
        const next=globalThis.kwPageState();
        if(next===last)return;
        last=next;
        window.webkit.messageHandlers.kwChatPage.postMessage(next);
    }
    function schedule(){
        if(!timer)timer=setTimeout(update,200);
    }
    new MutationObserver(records=>{
        // Changes inside message bubbles and the editor don't affect sign-in.
        if(records.some(r=>!r.target.closest?.('.message,#editArea,.chat_item')))schedule();
    }).observe(document.documentElement,{subtree:true,childList:true,attributes:true,attributeFilter:['class','hidden','style']});
    window.addEventListener('load',e=>{if(last!=='online' || e.target===document)schedule();},true);
    window.addEventListener('pageshow',()=>{last=null;schedule();});
    window.addEventListener('resize',schedule);
    document.addEventListener('visibilitychange',schedule);
    schedule();
})();
