import * as fs from 'node:fs';
import * as path from 'node:path';
import * as os from 'node:os';
import { createHash, randomBytes } from 'node:crypto';
import { spawn } from 'node:child_process';
import { Browser, chromium, errors, Page } from 'playwright-core';
import { windowsWechat, WechatWindowAdapter, WechatWindowIdentity, WechatWindowSnapshot, WechatChatSnapshot } from './wechatWindow';

const HOUR = 60 * 60_000;
const hosts = new Set(['wx.qq.com', 'wx2.qq.com', 'web.wechat.com', 'web2.wechat.com']);
const accountSelector = '.header .nickname .display_name, .header .nickname [ng-bind-html="account.NickName" i]';
const qrSelector = '.qrcode img.img';
type LoginPage = { status: string; name?: string; qr?: string };
type Preview = { name: string; preview: string; time: string; pinned: boolean };
const asciiLower = (name:string) => name.replace(/[A-Z]/g, c=>c.toLowerCase());
type Binding = { owner: string; id: string; enabled: boolean; next: number; last?: number;
    profileId?: string; account?: string; status: string; rows: Preview[] };

// Only direct commands with both a recipient and literal message enter this route.
export function wechatSendCommand(input:string){
    const command=input.trim().replace(/^(?:请(?:你)?|帮我)\s*/, '');
    const chinese=/^(?:给|向)\s*微信(?:上(?:的)?)?\s*(.{1,100}?)\s*(?:发送|发)([\s\S]*)$/u.exec(command);
    const match=chinese
        || /^\/微信[ \t]*([^：:\r\n]{1,100}?)[：:]\s*([\s\S]+)$/u.exec(command)
        || /^send\s+(.{1,100}?)\s+(?:on|via)\s+wechat\s*:\s*([\s\S]+)$/i.exec(command);
    if(!match)return;
    const recipient=match[1].trim(),body=(chinese?match[2].replace(/^(?:一条消息|一条|条消息|条|个消息|个|消息)?[：:\s]*/u,''):match[2]).trim();
    if(!recipient || !body)return;
    return {recipient,body};
}

export async function firstScreen(page: Page, openName?:string, send=false): Promise<Preview[]> {
    return page.locator('.chat_list.scroll-content:visible').evaluate((list, {openName,send}) => {
        const bounds = list.getBoundingClientRect();
        // A list moved by another client is no longer the first screen.
        if (list.scrollTop > 1) throw Error('请将微信会话列表返回顶部');
        const rows = Array.from(list.querySelectorAll('.chat_item')).filter(el => {
            const r = el.getBoundingClientRect();
            return r.width > 0 && r.height > 0 && r.top >= Math.max(0,bounds.top)-1 &&
                r.bottom <= Math.min(innerHeight,bounds.bottom)+1 && r.left < innerWidth && r.right > 0;
        });
        const pinned = rows.filter(el => el.classList.contains('top'));
        const selected=pinned.length ? pinned : rows.slice(0,5);
        if(openName!==undefined){
            const matches=(send?rows:selected).filter(el=>el.querySelector<HTMLElement>('.nickname')?.innerText.trim()===openName);
            if(matches.length!==1)throw Error('会话列表已变化或存在重名，请返回并重新选择');
            (matches[0] as HTMLElement).click();
        }
        return selected.map(el => {
            const value = (selector:string) => (el.querySelector<HTMLElement>(selector)?.innerText || '').trim().slice(0,500);
            return {name:value('.nickname'),preview:value('.msg'),time:value('.ext .attr'),pinned:el.classList.contains('top')};
        }).filter(row => row.name);
    }, {openName,send}, {timeout:5000});
}

const root = path.join(process.env.LOCALAPPDATA || path.join(os.homedir(),'.local','share'),'WechatWebGroups');

async function readLoginPage(page:Page, includeQr:boolean):Promise<LoginPage> {
    // Keep observing the same page through the phone confirmation and the provider redirect.
    const state = await page.waitForFunction(({accountSelector,qrSelector,includeQr}) => {
        const visible = (el:Element) => {
            const rect = el.getBoundingClientRect();
            return rect.width > 0 && rect.height > 0 && getComputedStyle(el).visibility !== 'hidden';
        };
        const find = (selector:string) => Array.from(document.querySelectorAll<HTMLElement>(selector)).find(visible);
        if (location.pathname === '/cgi-bin/mmwebwx-bin/webwxnewloginpage') {
            const ret = document.querySelector('error > ret')?.textContent?.trim();
            const notice = find('.msg')?.innerText.trim();
            if (ret === '1203' || (notice && /不支持.{0,8}网页版微信|暂.{0,4}无法.{0,8}网页版微信|web wechat.{0,30}(?:unavailable|not supported)/i.test(notice)))
                return {status:'微信暂不支持此账号登录网页版，请使用微信客户端'};
            if ((ret && ret !== '0') || (notice && /拒绝|失败|限制|异常|无法|暂不支持|禁止|denied|failed|blocked/i.test(notice)))
                return {status:'微信未允许本次网页登录，请查看手机提示后重试'};
        }
        const name = find(accountSelector)?.innerText.trim();
        if (name) return {status:'已连接',name};
        const qrPanel = find('.qrcode');
        if (qrPanel && /二维码.{0,8}(?:失效|过期)|QR code.{0,16}expired/i.test(qrPanel.innerText))
            return {status:'二维码已过期'};
        if (find('.login_box .avatar')) return {status:'等待手机确认'};
        const img = find(qrSelector) as HTMLImageElement | undefined;
        if (qrPanel && (!includeQr || (img && img.naturalWidth > 100))) return {status:'等待扫码'};
        return false;
    }, {accountSelector,qrSelector,includeQr}, {timeout:includeQr ? 8000 : 2000}).then(handle => handle.jsonValue()).catch(error => {
        if (error instanceof errors.TimeoutError) return {status:'正在登录'};
        throw error;
    });
    if (!state || state.status !== '等待扫码' || !includeQr) return state || {status:'正在登录'};
    try {
        const png = await page.locator(qrSelector).filter({visible:true}).first().screenshot({timeout:2000});
        return {...state,qr:'data:image/png;base64,' + png.toString('base64')};
    } catch (error) {
        // Scanning can remove the image between observation and capture.
        if (error instanceof errors.TimeoutError) return readLoginPage(page,false);
        throw error;
    }
}

async function attach(profile:string): Promise<Browser | undefined> {
    try {
        const [port, endpoint] = fs.readFileSync(path.join(profile,'DevToolsActivePort'),'utf8').trim().split(/\r?\n/);
        if (!/^\d+$/.test(port) || !/^\/devtools\/browser\/[\w-]+$/.test(endpoint)) return;
        return await chromium.connectOverCDP('ws://127.0.0.1:'+port+endpoint,{timeout:2000});
    } catch { return; }
}

export async function withWechatTab<T>(work:(p:Page)=>Promise<T>, profileId?:string):Promise<T> {
    if(profileId && !/^[a-f0-9]{32}$/.test(profileId))throw Error('微信浏览器配置无效');
    const profile=path.join(root,profileId ? 'persona-'+profileId : 'chrome-profile');
    let browser = await attach(profile);
    if (!browser) {
        const exe = [process.env.CHROME_PATH, ...['ProgramFiles','ProgramFiles(x86)','LOCALAPPDATA'].map(key=>
            path.join(process.env[key] || '', 'Google/Chrome/Application/chrome.exe')),
            '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome','/usr/bin/google-chrome'].find(file=>file && fs.existsSync(file));
        if(!exe)throw Error('请安装 Google Chrome 或设置 CHROME_PATH');
        const child = spawn(exe,['--headless','--user-data-dir='+profile,'--remote-debugging-address=127.0.0.1',
            '--remote-debugging-port=0','--no-first-run','--disable-notifications','--mute-audio','about:blank'],
            {windowsHide:true,detached:true,stdio:'ignore'});
        let failed = false;
        child.once('error',()=>{failed=true;}); child.unref();
        for (let attempt=0; attempt<50 && !failed && !browser; attempt++) {
            await new Promise(resolve=>setTimeout(resolve,200));
            browser=await attach(profile);
        }
        if (!browser) throw Error('无法打开专用无头 Chrome，请检查 Chrome 安装及配置目录');
    }
    try {
        const context=browser.contexts()[0];
        const allowed=(p:Page)=>{const u=new URL(p.url());return u.protocol==='https:' && hosts.has(u.hostname);};
        let page=context.pages().find(allowed);
        if (!page) {
            page=context.pages().find(p=>p.url()==='about:blank') || await context.newPage();
            await page.goto('https://wx.qq.com/',{waitUntil:'domcontentloaded',timeout:15000});
        }
        if (!allowed(page)) throw Error('微信网页地址异常');
        return await work(page);
    } finally { await browser.close(); } // CDP attachments disconnect; Chrome stays running.
}

// Only the interactive Windows desktop can approve unlinking another owner's persona.
function confirmLocalUnbind(personaId:string):Promise<boolean>{
    const script = [
        "$ErrorActionPreference='Stop'",
        "$name=[Console]::In.ReadToEnd()",
        "$dialog=New-Object -ComObject WScript.Shell",
        "$answer=$dialog.Popup(('当前分身 '+$name+' 请求解除这台电脑的微信绑定。原分身将停止读取微信。是否解除？'),90,'Keepwork · 解除本机微信绑定',292)",
        "if($answer -eq 6){exit 0}else{exit 1}",
    ].join(';');
    const command=Buffer.from(script,'utf16le').toString('base64');
    const shell=path.join(process.env.SystemRoot || 'C:/Windows','System32/WindowsPowerShell/v1.0/powershell.exe');
    return new Promise((resolve,reject)=>{
        const proc=spawn(shell,['-NoProfile','-NonInteractive','-EncodedCommand',command],{
            windowsHide:true,timeout:100_000,stdio:['pipe','ignore','ignore'],
        });
        proc.once('error',reject);
        proc.stdin.on('error',reject);
        proc.once('close',status=>resolve(status===0));
        proc.stdin.end(personaId);
    });
}

export class PersonaWechat {
    private binding?:Binding;
    // A native window grant belongs to this process and never becomes a browser login.
    private scan?:AbortController;
    private receipts=new Map<string,{state:string;error?:string}>();
    private desktop?:{directoryId:string;directory?:import('./wechatWindow').WechatDirectory;owner:string;id:string;window:WechatWindowIdentity;state:WechatWindowSnapshot;checked:number;recentRecipient?:string};
    private checkingWindow?:{owner:string;id:string};
    private sessionSend?:AbortController;
    private readingChat?:AbortController;
    private busy=false;
    private file:string;
    private pairing:string;
    private awaitingLocalApproval=false;
    constructor(home:string, private change:(owner:string)=>void, private withTab=withWechatTab,
        private approveUnbind:((personaId:string)=>Promise<boolean>)|undefined=process.platform==='win32' ? confirmLocalUnbind : undefined,
        private windows:WechatWindowAdapter|null|undefined=windowsWechat) {
        this.file=path.join(home,'wechat-binding.json');
        this.pairing=path.join(home,'wechat-pairing.txt');
        if(fs.existsSync(this.file)) this.binding=JSON.parse(fs.readFileSync(this.file,'utf8'));
    }
    trayStatus() {
        if(this.desktop)return this.desktop.state.status==='已连接' ? 'verified' : 'attention';
        const binding = this.binding;
        if (!binding) return 'unbound';
        if (['等待扫码','等待手机确认','正在登录'].includes(binding.status)) return 'qr';
        if (binding.status === '已连接') return binding.enabled ? 'monitoring' : 'verified';
        if (binding.status === '已绑定' || binding.status === '未绑定') return 'idle';
        return 'attention';
    }
    view(owner:string,id:string) {
        const b=this.binding;
        const binding=this.desktop ?? b;
        const web={qrConnectVersion:1,conversationViewVersion:1,manualCheckVersion:1,machine:os.hostname()};
        if(binding && (binding.owner!==owner || binding.id!==id))
            return {...web,enabled:false,status:'本机微信已绑定其他分身',localUnbindVersion:this.approveUnbind ? 1 : undefined};
        const windowsConnectVersion=this.windows && !b?.account && !b?.enabled ? 1 : undefined;
        const windowsDirectoryVersion=windowsConnectVersion && this.windows?.directory ? 1 : undefined;
        const windowsSendGrantVersion=windowsConnectVersion && this.windows?.send && this.windows.sendGrantVersion===1 ? 1 : undefined;
        const windowsChatReadVersion=windowsConnectVersion && this.windows?.readChat && this.windows.chatReadVersion===1 ? 1 : undefined;
        const windowsImagePreviewVersion=windowsDirectoryVersion && windowsChatReadVersion && this.windows?.imagePreviewVersion===1 ? 1 : undefined;
        const windowsHistoryVersion=windowsDirectoryVersion && windowsChatReadVersion && this.windows?.historyVersion===2 ? 2 : undefined;
        if(this.desktop){
            const {state,checked,window}=this.desktop;
            return {machine:web.machine,enabled:false,connectionMode:'windows',windowsConnectVersion,windowsSendGrantVersion,windowsChatReadVersion,
                windowsDirectoryVersion,windowsImagePreviewVersion,windowsHistoryVersion,
                windowsHistoryGranted:windowsHistoryVersion && window.history===true && window.chatReadVersion===1 && !state.expired ? true : undefined,
                windowsImagePreviewGranted:windowsImagePreviewVersion && window.imagePreview===true && window.chatReadVersion===1 && !state.expired ? true : undefined,
                directoryId:!state.expired ? this.desktop.directoryId : undefined,
                directoryRows:!state.expired ? this.desktop.directory?.rows??state.rows : undefined,
                directoryNotice:this.desktop.directory?.notice,
                directoryComplete:this.desktop.directory?.complete===true && this.desktop.directory?.restored===true,
                windowsChatReadGranted:windowsChatReadVersion && window.chatReadVersion===1 && !state.expired ? true : undefined,
                windowsSendMode:windowsSendGrantVersion && !state.expired ? window.sendMode ?? 'confirm' : undefined,
                windowsSendVersion:this.windows?.send && state.status==='已连接' && !state.expired ? 1 : undefined,
                status:state.status,rows:!state.expired && (state.status==='已连接' || state.status==='仅可预览会话') ? state.rows : undefined,windowsNotice:state.notice,last:state.rows ? checked : undefined};
        }
        if(!b)return {...web,windowsConnectVersion,windowsSendGrantVersion,windowsChatReadVersion,windowsDirectoryVersion,windowsImagePreviewVersion,windowsHistoryVersion,enabled:false,status:'未绑定'};
        const {owner:_,id:__,profileId:___,...state}=b;
        return {...web,...state,windowsConnectVersion,windowsSendGrantVersion,windowsChatReadVersion,windowsDirectoryVersion,windowsImagePreviewVersion,windowsHistoryVersion};
    }
    private save() {
        if(!this.binding)return;
        fs.writeFileSync(this.file+'.tmp',JSON.stringify(this.binding),{mode:0o600});
        fs.renameSync(this.file+'.tmp',this.file);
        this.change(this.binding.owner);
    }
    remove(owner:string,id:string) {
        if(this.checkingWindow?.owner===owner && this.checkingWindow.id===id)this.checkingWindow=undefined;
        if(this.desktop?.owner===owner && this.desktop.id===id){
            this.desktop=undefined;
            this.sessionSend?.abort();
            this.readingChat?.abort();
        }
        if(this.binding?.owner!==owner || this.binding.id!==id)return;
        fs.rmSync(this.file,{force:true});
        this.binding=undefined;
    }
    tick(now:number) {
        if(this.binding?.enabled && this.binding.next<=now && !this.busy)
            void this.request(this.binding.owner,this.binding.id,'poll').catch(()=>{});
    }
    recentRecipient(owner:string,id:string) {
        const desktop=this.desktop;
        return desktop?.owner===owner && desktop.id===id && desktop.state.status==='已连接' && !desktop.state.expired
            ? desktop.recentRecipient : undefined;
    }
    clearRecentRecipient(owner:string,id:string) {
        if(this.desktop?.owner===owner && this.desktop.id===id)delete this.desktop.recentRecipient;
    }
    async readChat(owner:string,id:string,recipient:string,signal:AbortSignal):Promise<WechatChatSnapshot> {
        signal.throwIfAborted();
        const selected=this.desktop, adapter=this.windows;
        if(!selected || selected.owner!==owner || selected.id!==id)throw Error('请先在该分身的微信面板连接 Windows 微信');
        if(selected.state.expired || selected.state.status!=='已连接')throw Error('请先在微信面板检查所选窗口');
        if(!adapter?.readChat || adapter.chatReadVersion!==1 || selected.window.chatReadVersion!==1)
            throw Error('请重新选择 Windows 微信窗口并勾选「允许读取指定会话的可见消息」');
        if(!recipient.trim() || recipient.length>100)throw Error('请提供微信会话的名称');
        if(this.busy)throw Error('微信正在处理其他请求，请稍后重试');
        const controller=new AbortController();
        this.readingChat=controller;
        this.busy=true;
        try {
            const combined=AbortSignal.any([controller.signal,signal]);
            const receipt=await adapter.readChat(selected.window,recipient,combined);
            combined.throwIfAborted();
            if(this.desktop===selected && receipt.verified)selected.recentRecipient=receipt.recipient;
            return receipt;
        } finally {this.readingChat=undefined;this.busy=false;}
    }
    async send(owner:string,id:string,recipient:string,text:string,signal:AbortSignal,sendGrantVersion?:number){
        signal.throwIfAborted();
        const desktop=this.desktop;
        if(desktop){
            if(desktop.owner!==owner || desktop.id!==id)throw Error('请在该分身的微信面板连接账号');
            if(!this.windows?.send)throw Error('当前本机助手仅支持手动读取 Windows 微信窗口');
            if(desktop.state.expired || desktop.state.status!=='已连接')throw Error('请先在微信面板确认已连接所选窗口');
            if(!recipient.trim() || !text.trim())throw Error('请提供完整的微信会话名称和消息正文');
            if(this.busy)throw Error('微信正在处理其他请求，请稍后重试');
            const fullName=asciiLower(recipient);
            const matches=desktop.state.rows?.filter(row=>asciiLower(row.name)===fullName) ?? [];
            // An unlisted contact can still be the open chat. The native helper
            // verifies the full name against the selected window before sending.
            const target=matches.length===1 ? matches[0].name : recipient;
            // Old clients promise a confirmation for every message, even if another tab granted session sends.
            const window=desktop.window.sendMode==='session' && sendGrantVersion!==1
                ? {...desktop.window,sendMode:'confirm' as const} : desktop.window;
            const sessionSend=window.sendMode==='session' ? new AbortController() : undefined;
            this.sessionSend=sessionSend;
            this.busy=true;
            try{
                const sendSignal=sessionSend ? AbortSignal.any([signal,sessionSend.signal]) : signal;
                const receipt=await this.windows.send(window,target,text,sendSignal);
                const lead='微信「', tail='」中已核实本次发出的消息：'+text;
                if(this.desktop===desktop && receipt.startsWith(lead) && receipt.endsWith(tail)){
                    const verified=receipt.slice(lead.length,-tail.length);
                    if(verified && verified.length<=200)desktop.recentRecipient=verified;
                }
                return receipt;
            }finally{this.sessionSend=undefined;this.busy=false;}
        }
        const b=this.binding;
        if(!b || b.owner!==owner || b.id!==id || !b.account)throw Error('请在该分身的微信面板连接账号');
        if(this.busy)throw Error('微信正在处理其他请求，请稍后重试');
        this.busy=true;
        try{
            return await this.withTab(async page=>{
                const account=page.locator(accountSelector).filter({visible:true}).first();
                if((await account.textContent({timeout:4000}).catch(()=>''))?.trim()!==b.account)throw Error('微信登录已失效或账号已切换，请检查微信面板');
                signal.throwIfAborted();
                await firstScreen(page,recipient,true);
                const header=page.locator('.box_hd .title_name:visible');
                await page.waitForFunction(name=>Array.from(document.querySelectorAll<HTMLElement>('.box_hd .title_name'))
                    .some(el=>el.offsetWidth && (el.innerText.trim()===name || el.innerText.trim().replace(/\s*[（(]\d+[)）]$/,'').trim()===name)),recipient,{timeout:4000});
                const editor=page.locator('[contenteditable=true]:visible');
                if((await editor.innerText()).trim())throw Error('微信输入框中已有草稿，未发送');
                const matches=page.locator('.chat_bd.scroll-content:visible .bubble.right').filter({hasText:new RegExp('^'+text.replace(/[.*+?^${}()|[\]\\]/g,'\\$&')+'$')});
                const before=await matches.count();
                signal.throwIfAborted();
                await editor.fill(text,{timeout:4000});
                const sendButton=page.getByRole('link',{name:/^(Send|发送)$/});
                await sendButton.waitFor({timeout:4000});
                const target=(await header.innerText()).trim();
                if((target!==recipient && target.replace(/\s*[（(]\d+[)）]$/,'').trim()!==recipient) || (await account.innerText()).trim()!==b.account || (await editor.innerText()).trim()!==text)
                    throw Error('微信发送目标或正文已变化，未发送');
                signal.throwIfAborted();
                try{
                    await sendButton.click({timeout:4000});
                    const bubble=matches.nth(before);
                    await bubble.waitFor({timeout:5000});
                    if((await header.innerText()).trim()!==target)throw Error('会话已切换');
                    const row=bubble.locator('xpath=ancestor::*[contains(concat(" ",normalize-space(@class)," ")," message ")][1]');
                    if(await row.locator('.ico_fail:visible,.web_wechat_message_fail:visible').count())throw Error('失败');
                }catch{throw Error('微信未能确认发送结果，请查看会话后再决定是否重发');}
                return '微信「'+recipient+'」中已出现本次发出的消息：'+text;
            },b.profileId);
        }finally{this.busy=false;}
    }
    private mergeVisible(directory:import('./wechatWindow').WechatDirectory, visible:NonNullable<WechatWindowSnapshot['rows']>) {
        const rows=directory.rows.slice();
        let complete=directory.complete;
        for(const row of visible){
            if(!row.key)continue;
            const index=rows.findIndex(r=>r.key===row.key);
            if(index<0 || rows[index].name!==row.name)complete=false;
            if(index<0)rows.push(row);
            else rows[index]=row;
        }
        return {...directory,rows,complete};
    }
    async directoryRequest(owner:string,id:string,input:Record<string,unknown>) {
        const b=this.desktop,adapter=this.windows;
        if(!adapter?.directory||!b||b.owner!==owner||b.id!==id||b.state.expired||b.state.status!=='已连接'||input.directoryId!==b.directoryId)
            throw Error('微信授权已更改，请重新检查连接');
        if(input.action==='directory-stop'){this.scan?.abort();return {stopped:true};}
        if(this.busy)throw Error('微信正在处理其他请求，请稍后重试');
        const controller=new AbortController();
        if(input.action==='directory-sync'){
            if(input.confirmed!==true)throw Error('请先确认滚动微信列表');
            this.busy=true;this.scan=this.readingChat=controller;
            try{
                const page=await adapter.directory(b.window,controller.signal);
                controller.signal.throwIfAborted();
                if(this.desktop!==b)throw Error('微信授权已更改，请重新检查连接');
                if(!page.rows?.length)throw Error((page.notice?.trim()||'微信列表没有可验证的会话。')+'已保留上次结果。');
                if(page.rows.some(r=>!r.name?.trim()||!r.key)||new Set(page.rows.map(r=>r.key)).size!==page.rows.length)
                    throw Error('微信会话名称或标识缺失，或标识重复。已保留上次结果。');
                b.directory=(!page.complete||!page.restored) && b.directory
                    ? {...page,rows:this.mergeVisible(b.directory,page.rows).rows} : page;
                b.checked=Date.now();
                return this.view(owner,id);
            }finally{this.busy=false;this.scan=this.readingChat=undefined;}
        }
        const rows=b.directory?.rows??b.state.rows??[];
        const target=rows.find(r=>r.key && r.key===input.rowKey && r.name===input.recipient);
        if(!target?.key||rows.filter(r=>r.name===target.name||r.key===target.key).length!==1)
            throw Error('无法唯一确认微信会话，请刷新后重新选择');
        if(input.action==='directory-read'){
            if(!adapter.readChat||adapter.chatReadVersion!==1||b.window.chatReadVersion!==1)throw Error('请重新授权读取微信正文');
            this.busy=true;this.readingChat=controller;
            try{
                const images=adapter.imagePreviewVersion===1 && b.window.imagePreview===true && input.imagePreviewVersion===1;
                const history=adapter.historyVersion===2 && b.window.history===true && input.historyVersion===2;
                const index=rows.indexOf(target);
                const context=b.directory?.complete && b.directory.restored
                    ? [-2,-1,0,1,2].map(delta=>rows[index+delta]?.key??'') : undefined;
                const snap=await adapter.readChat(b.window,target.name,controller.signal,target.key,images,context,history);
                if(this.desktop!==b||!snap.verified||snap.recipient!==target.name)throw Error('无法确认微信会话');
                if(history!==!!snap.history || (history && (snap.history?.version!==2 || snap.history.maxMessages!==100 || snap.messages.length>100)))
                    throw Error('无法确认微信历史消息范围，请重新连接');
                return snap;
            } finally {this.busy=false;this.readingChat=undefined;}
        }
        const {text,requestId}=input;
        if(input.action!=='directory-send'||!adapter.send||typeof text!=='string'||!text.trim()||text.length>12000||
            typeof requestId!=='string'||!/^[-a-f0-9]{36}$/i.test(requestId))throw Error('无效的微信发送请求');
        if(this.receipts.has(requestId))return this.receipts.get(requestId);
        this.busy=true;
        this.readingChat=this.sessionSend=controller;
        this.receipts.set(requestId,{state:'unknown'});
        try{
            const receipt=await adapter.send(b.window,target.name,text,controller.signal,target.key);
            if(this.desktop===b&&receipt==='微信「'+target.name+'」中已核实本次发出的消息：'+text){
                this.receipts.set(requestId,{state:'sent'});
                const next=rows.filter(row=>row!==target);
                const pos=target.pinned?0:next.findIndex(row=>!row.pinned);
                next.splice(pos<0?next.length:pos,0,{...target,preview:Array.from(text).slice(0,160).join(''),time:new Date().toTimeString().slice(0,5)});
                b.directory={complete:false,restored:true,...b.directory,rows:next};
            }
        }catch(error){
            if(error instanceof Error && /未发送|未点击发送|取消本条|无法精确确认/.test(error.message))this.receipts.set(requestId,{state:'failed',error:error.message});
        }finally{this.busy=false;this.readingChat=this.sessionSend=undefined;}
        return this.receipts.get(requestId);
    }
    private async windowsRequest(owner:string,id:string,select:boolean,sendGrantVersion?:number,chatReadVersion?:number,directoryVersion?:number,imagePreviewVersion?:number,historyVersion?:number) {
        const adapter=this.windows;
        const current=this.desktop;
        if(!adapter || this.view(owner,id).windowsConnectVersion!==1 || (!select && !current))
            throw Error('当前分身不能访问此 Windows 微信窗口');
        if(!select && current?.state.expired)return this.view(owner,id);
        const operation={owner,id};
        this.checkingWindow=operation;
        this.busy=true;
        try{
            let window:WechatWindowIdentity;
            if(select){
                const offerSessionSend=sendGrantVersion===1 && adapter.sendGrantVersion===1 && !!adapter.send;
                const offerChatRead=chatReadVersion===1 && adapter.chatReadVersion===1 && !!adapter.readChat;
                const images=offerChatRead && imagePreviewVersion===1 && adapter.imagePreviewVersion===1;
                const history=offerChatRead && directoryVersion===1 && historyVersion===2 && adapter.historyVersion===2;
                window=await adapter.select(id,offerSessionSend,offerChatRead,images,history);
                if(!history && window.history) { window={...window}; delete window.history; }
                if(!images && window.imagePreview) { window={...window}; delete window.imagePreview; }
                if(!offerSessionSend && window.sendMode==='session')window={...window,sendMode:'confirm'};
                if(!offerChatRead && window.chatReadVersion!==undefined){window={...window};delete window.chatReadVersion;}
            }else window=current!.window;
            if(this.checkingWindow!==operation)throw Error('分身已更改，请重新连接');
            let state:WechatWindowSnapshot;
            try{state=await adapter.read(window,directoryVersion===1);}
            catch{state={status:'暂时无法读取所选 Windows 微信窗口，请打开微信主窗口后重新检查'};}
            if(this.checkingWindow!==operation)throw Error('分身已更改，请重新连接');
            if(this.binding){
                // Only an unverified, disabled QR binding can have reached the native picker.
                fs.rmSync(this.file,{force:true});
                this.binding=undefined;
            }
            if(state.status==='仅可预览会话')window={...window,sendMode:'confirm',chatReadVersion:undefined};
            if(state.expired && window.sendMode==='session')window={...window,sendMode:'confirm'};
            if(select)this.receipts.clear();
            let directory=!select&&!state.expired?current?.directory:undefined;
            if(directory&&directoryVersion===1&&state.rows)directory=this.mergeVisible(directory,state.rows);
            this.desktop={owner,id,window,state,directory,directoryId:select?randomBytes(16).toString('hex'):current!.directoryId,checked:Date.now(),recentRecipient:!select && !state.expired ? current?.recentRecipient : undefined};
            this.change(owner);
            return this.view(owner,id);
        }finally{this.busy=false;this.checkingWindow=undefined;}
    }
    async request(owner:string,id:string,action:string,code?:string,conversation?:string,includeQr=false,sendGrantVersion?:number,chatReadVersion?:number,directoryVersion?:number,imagePreviewVersion?:number,historyVersion?:number) {
        if(action==='unbind' && this.readingChat && this.desktop?.owner===owner && this.desktop.id===id){
            this.remove(owner,id);this.change(owner);return this.view(owner,id);
        }
        if(action==='revoke-windows-send'){
            const desktop=this.desktop;
            if(!desktop || desktop.id!==id || desktop.owner!==owner || this.windows?.sendGrantVersion!==1)
                throw Error('当前分身没有可管理的 Windows 微信发送授权');
            // A read or re-selection already in progress cannot restore a withdrawn grant.
            this.checkingWindow=undefined;
            this.desktop={...desktop,window:{...desktop.window,sendMode:'confirm'}};
            this.sessionSend?.abort();
            this.change(owner);
            return this.view(owner,id);
        }
        if(this.busy)throw Error('微信正在读取，请稍后再试');
        if(action==='request-local-unbind'){
            const binding=this.desktop ?? this.binding;
            if(!this.approveUnbind || !binding || (binding.owner===owner && binding.id===id))throw Error('当前绑定无法通过本机确认解除，请刷新状态');
            if(this.awaitingLocalApproval)throw Error('本机已有解绑确认窗口，请先处理');
            this.awaitingLocalApproval=true;
            try{
                if(!await this.approveUnbind(id))throw Error('本机未确认解绑，原绑定已保留');
                if((this.desktop ?? this.binding)!==binding || this.busy)throw Error('微信正在使用或绑定已变化，请刷新后重试');
                this.remove(binding.owner,binding.id);
                this.change(binding.owner);
                if(owner!==binding.owner)this.change(owner);
                return this.view(owner,id);
            }finally{this.awaitingLocalApproval=false;}
        }
        if(action==='connect-windows' || action==='check-windows')return this.windowsRequest(owner,id,action==='connect-windows',sendGrantVersion,chatReadVersion,directoryVersion,imagePreviewVersion,historyVersion);
        if(this.desktop){
            if(this.desktop.owner!==owner || this.desktop.id!==id)throw Error('当前分身未绑定本机微信');
            if(action==='unbind'){
                this.remove(owner,id);this.change(owner);
            }else if(action!=='login-status' && action!=='stop')throw Error('Windows 微信窗口仅支持手动检查和断开连接');
            return this.view(owner,id);
        }
        // A fresh QR pairs a new browser profile. Access to the existing signed-in profile still requires local pairing.
        const fresh=!this.binding && action==='connect';
        if(!this.binding && ['start','check','qr'].includes(action)){
            if(!fs.existsSync(this.pairing))fs.writeFileSync(this.pairing,randomBytes(16).toString('hex'),{mode:0o600,flag:'wx'});
            if(!code || code.trim()!==fs.readFileSync(this.pairing,'utf8').trim())
                throw Error('首次绑定请填写本机配对码，文件位于 '+this.pairing);
            this.binding={owner,id,enabled:false,next:0,status:'已绑定',rows:[]};
            this.save();
            fs.rmSync(this.pairing,{force:true});
        }
        const b:Binding|undefined=fresh ? {owner,id,profileId:createHash('sha256').update(JSON.stringify([owner,id])).digest('hex').slice(0,32),enabled:false,next:0,status:'未绑定',rows:[]} : this.binding;
        if(action==='connect')action='qr';
        if(!b || b.owner!==owner || b.id!==id)throw Error('当前分身未绑定本机微信');
        if(action==='unbind' && !b.enabled){this.remove(owner,id);this.change(owner);return this.view(owner,id);}
        if(action==='stop'){b.enabled=false;this.save();return this.view(owner,id);}
        if(action==='start' && b.enabled)return this.view(owner,id);
        const previous=JSON.stringify(b);
        if(action==='start')b.enabled=true;
        else if(!['qr','poll','confirm','check','login-status','conversation'].includes(action) || (action==='poll' && !b.enabled))throw Error('微信操作不可用');
        const scheduled=action==='poll' || action==='start';
        if(action==='conversation' && (!conversation || !b.rows.some(row=>row.name===conversation)))
            throw Error('请选择当前列表中的微信会话');
        let opened:{name:string;image:string}|undefined;
        this.busy=true;
        try {
            const qr=await this.withTab(async page=>{
                const account=page.locator(accountSelector).filter({visible:true}).first();
                // An expired session may show a kick-off notice instead of the QR panel.
                if(action==='qr' && !(await account.count())) {
                    await page.goto('https://wx.qq.com/',{waitUntil:'domcontentloaded',timeout:15000});
                }
                const login=await readLoginPage(page,action==='qr' || action==='check' || (action==='login-status' && includeQr));
                if(!login.name){b.status=login.status;return login.qr;}
                const name=login.name;
                if(b.account && b.account!==name)throw Error('微信账号与绑定账号不一致');
                const verifying=action==='login-status' || action==='confirm';
                if(action==='qr' || (verifying && !await page.locator('.chat_list.scroll-content:visible').count())){
                    b.status='已连接';b.account=name;return;
                }
                if(action==='conversation' && conversation){
                    await firstScreen(page,conversation);
                    const title=page.locator('.box_hd .title_name:visible');
                    const matchesTitle=(value:string)=>value.trim()===conversation || value.trim().replace(/\s*[（(]\d+[)）]$/,'').trim()===conversation;
                    await page.waitForFunction(name=>Array.from(document.querySelectorAll<HTMLElement>('.box_hd .title_name'))
                        .some(el=>el.offsetWidth && (el.innerText.trim()===name || el.innerText.trim().replace(/\s*[（(]\d+[)）]$/,'').trim()===name)),conversation,{timeout:4000});
                    const body=page.locator('.chat_bd.scroll-content:visible');
                    await body.waitFor({timeout:4000});
                    const clip=await body.evaluate(el=>{
                        const r=el.getBoundingClientRect(),x=Math.max(0,r.left),y=Math.max(0,r.top);
                        return {x:x+scrollX,y:y+scrollY,width:Math.min(innerWidth,r.right)-x,height:Math.min(innerHeight,r.bottom)-y};
                    });
                    const shot=await page.screenshot({clip,type:'jpeg',quality:82,timeout:4000});
                    if(!matchesTitle(await title.innerText()) || !await account.isVisible())throw Error('微信会话已切换，请重新打开');
                    opened={name:conversation,image:'data:image/jpeg;base64,'+shot.toString('base64')};
                    return;
                }
                const rows=await firstScreen(page);
                b.rows=rows;b.account=name;b.last=Date.now();b.status='已连接';
            },b.profileId);
            if(fresh){
                if(!qr && !b.account)throw Error(['正在登录','等待扫码'].includes(b.status) ? '未取得微信登录二维码，请重试' : b.status);
                this.binding=b;
            }
            if(scheduled)b.next=Date.now()+HOUR;
            return {...this.view(owner,id),qr,conversation:opened};
        } catch(error){
            if(scheduled)b.next=Date.now()+HOUR;
            if(error instanceof errors.TimeoutError || (error as Error).message.startsWith('page.goto:'))
                error=Error('微信网页暂时未响应，请稍后重新检查');
            if(action!=='conversation')b.status=(error as Error).message.split('\n')[0].slice(0,180);
            throw error;
        } finally {
            this.busy=false;
            if(this.binding===b && (fresh || JSON.stringify(b)!==previous))this.save();
        }
    }
}
