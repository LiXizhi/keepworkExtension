const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const ts = require('typescript');

require.extensions['.ts'] = (mod, file) => mod._compile(ts.transpileModule(fs.readFileSync(file, 'utf8'), {
    compilerOptions: {module:ts.ModuleKind.CommonJS, target:ts.ScriptTarget.ES2022, esModuleInterop:true},
}).outputText, file);
const {PersonaWechat} = require('../src/core/personaWechat.ts');

const firstWindow = {hwnd:'2033', pid:1234, started:'1'};
const replacementWindow = {hwnd:'2033', pid:1234, started:'2'};
const sampleRows = [{name:'Fixture contact', preview:'Fixture preview', time:'12:30', pinned:false}];

test('Windows directory uses grant-scoped row IDs, explicit sync and idempotent sends',async t=>{
    const home=fs.mkdtempSync(path.join(os.tmpdir(),'wechat-directory-'));
    t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
    let sends=0,reads=0,scan;
    const rows=[{...sampleRows[0],key:'8.1'}];
    const instance=new PersonaWechat(home,()=>{},undefined,undefined,{
        sendGrantVersion:1,chatReadVersion:1,
        select:async()=>({...firstWindow,chatReadVersion:1}),
        read:async()=>({status:'已连接',rows}),
        directory:async()=>scan??({rows:[...rows,{...rows[0],key:'8.2',name:'Group'}],complete:true,restored:true}),
        readChat:async(w,recipient,sig,key,images,context)=>{
            reads++;assert.equal(key,'8.2');
            assert.deepEqual(context,reads===1?['','8.1','8.2','','']:undefined);
            return {verified:true,recipient,messages:[{text:'Hello'}]};
        },
        send:async(w,name,value,sig,key)=>{
            sends++;assert.equal(key,'8.2');
            return '微信「'+name+'」中已核实本次发出的消息：'+value;
        }
    });
    const state=await instance.request('owner','me','connect-windows',undefined,undefined,false,1,1,1);
    const ask=(action,extra={})=>instance.directoryRequest('owner','me',{action:'directory-'+action,directoryId:state.directoryId,...extra});
    assert.equal(state.windowsDirectoryVersion,1);
    await assert.rejects(ask('sync'),/确认/);
    const next=await ask('sync',{confirmed:true});
    assert.equal(next.directoryRows.length,2);
    const target={rowKey:'8.2',recipient:'Group'};
    await ask('read',{...target,rowContext:['forged']});
    scan={rows:[],complete:false,restored:false,notice:'检测到键鼠操作。'};
    await assert.rejects(ask('sync',{confirmed:true}),/键鼠操作。已保留上次结果/);
    scan={rows:[rows[0],rows[0]],complete:true,restored:true};
    await assert.rejects(ask('sync',{confirmed:true}),/标识重复/);
    scan={rows,complete:false,restored:false,notice:'中途停止'};
    const partial=await ask('sync',{confirmed:true});
    assert.equal(partial.directoryComplete,false);
    assert.equal(partial.directoryNotice,'中途停止');
    assert.deepEqual(partial.directoryRows,next.directoryRows);
    await assert.rejects(ask('read',{...target,rowKey:'8.1'}));
    await assert.rejects(ask('read',{...target,directoryId:'expired'}));
    assert.equal((await ask('read',target)).messages[0].text,'Hello');
    assert.equal(reads,2);
    const msg={...target,requestId:require('node:crypto').randomUUID(),text:'Reply'};
    for(let i=0;i<2;i++)assert.equal((await ask('send',msg)).state,'sent');
    assert.equal(sends,1);
    const checked=await instance.request('owner','me','check-windows',undefined,undefined,false,1,1,1);
    assert.equal(checked.directoryRows.length,2);
    assert.equal(checked.directoryRows.find(row=>row.key==='8.2').preview,'Reply');
    await instance.request('owner','me','unbind');
    await assert.rejects(ask('read',target));
});

test('Windows history requires a directory, read consent, an offered grant and an explicit read', async t=>{
    const home=fs.mkdtempSync(path.join(os.tmpdir(),'wechat-history-'));
    t.after(()=>fs.rmSync(home,{recursive:true,force:true}));
    for(const [directory,offer,grant,request] of [[0,2,true,2],[1,1,true,2],[1,2,false,2],[1,2,true,1],[1,2,true,2]]) {
        const allowed=directory===1 && offer===2;
        let count=100;
        const instance=new PersonaWechat(home,()=>{},undefined,undefined,{
            chatReadVersion:1,historyVersion:2,
            select:async(id,send,read,images,history)=>{
                assert.equal(history,allowed);
                return {...firstWindow,chatReadVersion:1,history:grant};
            },
            read:async()=>({status:'已连接',rows:[{...sampleRows[0],key:'8.1'}]}),
            directory:async()=>{throw Error('unexpected sync')},
            readChat:async(w,recipient,sig,key,images,context,history)=>{
                assert.equal(history,allowed && grant && request===2);
                if(history)return {verified:true,recipient,messages:Array(count).fill({text:'重复'}),
                    history:{version:2,maxMessages:100,visibleCount:3,screens:17,restored:true,reason:'limit'}};
                return {verified:true,recipient,messages:[]};
            }
        });
        const state=await instance.request('owner','me','connect-windows',undefined,undefined,false,1,1,directory,undefined,offer);
        assert.equal(state.windowsHistoryVersion,2);
        assert.equal(state.windowsHistoryGranted===true,allowed && grant);
        const read=()=>instance.directoryRequest('owner','me',{action:'directory-read',directoryId:state.directoryId,
            rowKey:'8.1',recipient:sampleRows[0].name,historyVersion:request});
        const snapshot=await read();
        if(allowed && grant && request===2){
            assert.equal(snapshot.messages.length,100);
            count=101;
            await assert.rejects(read(),/历史消息范围/);
        }
        await instance.request('owner','me','unbind');
    }
});

test('Windows directory requires the selected row id as well as the title',{skip:process.platform!=='win32'},()=>{
    const {wechatWindowScript:source}=require('../src/core/wechatWindowScript.ts');
    const script=source.slice(source.indexOf('function Get-WxRowKey('),source.indexOf('function Get-WxPage('))+
        source.slice(source.indexOf('function Find-WxTargetRow('),source.indexOf('function Read-WxDirectory('))+
        source.slice(source.indexOf('function Get-WxOpenRow('),source.indexOf('function Read-WxOpenChat('))+
        source.slice(source.indexOf('function Assert-WxSelected('),source.indexOf('function Assert-WxTarget('));
    const fixture=`
        $ErrorActionPreference='Stop'
        Add-Type -AssemblyName UIAutomationClient
        function Get-SendRoot($grant){return 1}
        function Test-RecipientTitle($root,$processId,$name){return $true}
        function Read-Row($item){return @{name='Test';preview='Latest'}}
        function Get-WxPage($grant){return @{rows=@($script:visible)}}
        function Find-SessionList($root){return $script:list}
        $script:row=[pscustomobject]@{Current=@{ProcessId=7;IsOffscreen=$false}}
        $script:row | Add-Member ScriptMethod GetRuntimeId {return @(4,2)}
        $script:row | Add-Member ScriptMethod TryGetCurrentPattern {
            param($pattern,[ref]$selection)
            $selection.Value=@{Current=@{IsSelected=$script:selected}}
            return $true
        }
        $script:list=[pscustomobject]@{Current=@{ProcessId=7}}
        $script:list | Add-Member ScriptMethod FindAll {return @($script:row)}
        ${script}
        $packet=@{window=@{pid=7};rowKey='4.2';recipient='Test'}
        $script:selected=$true
        Assert-WxSelected $packet
        $script:selected=$false
        try {Assert-WxSelected $packet;throw 'unselected row accepted'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        $script:selected=$true
        $packet.rowKey='4.3'
        try {Assert-WxSelected $packet;throw 'wrong id accepted'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        $script:row.Current.ClassName='mmui::ChatSessionCell'
        $script:row.Current.AutomationId='session_item_Test'
        $packet.rowKey=Get-WxRowKey $script:row
        Assert-WxSelected $packet
        $target=@{key=$packet.rowKey;name=$packet.recipient}
        $script:visible=@{name='Other';key='4.3'}
        $result=Get-WxOpenRow $packet $target
        if($result.key -cne $packet.rowKey -or $result.preview -cne 'Latest'){throw 'selected cell outside list lost'}
        $script:visible=@{name='Test';key=$target.key;cut=$true}
        if((Get-WxOpenRow $packet $target).preview -cne 'Latest'){throw 'partially clipped selection lost'}
        $script:visible=@{name='Test';key='4.3'}
        try {Get-WxOpenRow $packet $target;throw 'same name accepted'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        $script:visible=@{name='Other';key='4.3'}
        $script:selected=$false
        try {Get-WxOpenRow $packet $target;throw 'unselected fallback'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        $script:selected=$true
        $script:row.Current.IsOffscreen=$true
        try {Get-WxOpenRow $packet $target;throw 'offscreen fallback'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        $script:row.Current.IsOffscreen=$false
        $script:row.Current.AutomationId='session_item_Next'
        try {Get-WxOpenRow $packet $target;throw 'recycled fallback'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        try {Assert-WxSelected $packet;throw 'recycled cell accepted'}catch{if($_.Exception.Message -ne 'chat-target'){throw}}
        'ok'
    `;
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const out=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture,windowsHide:true,encoding:'utf8',timeout:15000});
    assert.equal(out.trim(),'ok');
});

test('history scroll ignores other apps and pointer motion, stops on takeover and checks suspicious scrolls',
    {skip:process.platform!=='win32'},()=>{
    const {wechatWindowScript:source}=require('../src/core/wechatWindowScript.ts');
    const guard=source.match(/^  public sealed class TranscriptInput \{.*?^  \}/ms)?.[0];
    assert.ok(guard);
    const move=source.slice(source.indexOf('function New-WxHistoryGuard('),source.indexOf('function Assert-WxHistoryList('))
        +source.slice(source.indexOf('function Move-WxHistoryPage('),source.indexOf('function Get-WxHistoryOverlap('));
    const script=`
$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System;
using System.Threading;
public static class WxWindow {
    struct Point { public int X, Y; }
    public static int front=3, hit=3, x=10, down=0, wheels=0;
    public static bool iconic, switchAway;
    public static uint tick=1;
    static uint InputTick() {return tick;}
    static IntPtr GetForegroundWindow(){
        var h=(IntPtr)front;
        if (switchAway) {front=9; switchAway=false;}
        return h;
    }
    static bool GetPhysicalCursorPos(out Point cursor) {cursor=new Point{X=x,Y=1};return true;}
    static bool IsWindowVisible(IntPtr h) {return h==(IntPtr)3;}
    static bool IsIconic(IntPtr h) {return iconic;}
    static IntPtr WindowFromPhysicalPoint(Point p) {return (IntPtr)hit;}
    static IntPtr GetAncestor(IntPtr h,int id) {return h;}
    static short GetAsyncKeyState(int key) {
        if (key!=1 && key!=2 && key!=4) throw new Exception("unexpected key query");
        return down==key?short.MinValue:(short)0;
    }
    public static bool WheelList(IntPtr h,int x,int y,int units) {
        if (h!=(IntPtr)3 || units!=-120) throw new Exception("wrong wheel target");
        wheels++; return true;
    }
${guard}
}
'@
${move}
function Resolve-Grant($grant) {return [IntPtr]3}
function Assert-WxHistoryList($packet,$list) {}
function Start-Sleep($Milliseconds) {}
function Get-WxHistoryPage($packet,$list) {
    return @{mark=$script:mark;handle=[IntPtr]3;area=$area}
}
$area=@{Left=20;Top=30;Width=500;Height=440}
$list=@{Current=@{BoundingRectangle=$area}}
$packet=@{window=@{pid=7}}
$page=@{mark='base';handle=[IntPtr]3;area=$area}
$guard=New-WxHistoryGuard $packet $list
[WxWindow]::tick++; [WxWindow]::x++
if ($guard.input.Changed()) { throw 'pointer motion stopped a foreground read' }
[WxWindow]::tick++; [WxWindow]::switchAway=$true
if ($guard.input.Changed()) { throw 'focus transition interrupted read' }
$script:mark='base'
$null=Move-WxHistoryPage $packet $list $page -1 $guard
if ($guard.input.VerifyPosition -or [WxWindow]::wheels -ne 1) { throw 'transition did not settle' }
[WxWindow]::hit=9; [WxWindow]::tick++
if ($guard.input.Changed()) { throw 'typing in another app stopped read' }
[WxWindow]::hit=3
if ($guard.input.Changed() -or $guard.input.VerifyPosition) { throw 'stale input on hover' }
[WxWindow]::tick++; [WxWindow]::x++
if ($guard.input.Changed()) { throw 'crossing the chat stopped read' }
[WxWindow]::tick++
$script:mark='base'
$null=Move-WxHistoryPage $packet $list $page -1 $guard
if ([WxWindow]::wheels -ne 2) { throw 'did not continue behind another app' }
[WxWindow]::tick++
$script:mark='moved-by-user'
try { $null=Move-WxHistoryPage $packet $list $page -1 $guard; throw 'moved an unverified viewport' }
catch { if ($_.Exception.Message -ne 'scan-user') { throw } }
if ([WxWindow]::wheels -ne 2) { throw 'ignored user scroll' }
foreach ($case in 'click','refocus','keyboard','minimize') {
    [WxWindow]::iconic=$false;[WxWindow]::down=0
    [WxWindow]::front=if ($case -eq 'keyboard') {3} else {9}
    $guard=New-WxHistoryGuard $packet $list
    [WxWindow]::tick++
    switch ($case) {
        'click' { [WxWindow]::down=1; [WxWindow]::x++ }
        'refocus' { [WxWindow]::front=3 }
        'minimize' { [WxWindow]::iconic=$true }
    }
    if (!$guard.input.Changed()) { throw "missed $case" }
    [WxWindow]::down=0; [WxWindow]::iconic=$false; [WxWindow]::front=9
    if (!$guard.input.Changed()) { throw "resumed after $case" }
}
'ok'
`;
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const result=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:script,encoding:'utf8',windowsHide:true,timeout:20000});
    assert.equal(result.trim(),'ok');
});

test('Windows directory scans overlapping screens without opening chats and restores a middle viewport',{skip:process.platform!=='win32'},()=>{
    const {wechatWindowScript:source}=require('../src/core/wechatWindowScript.ts');
    const script=source.slice(source.indexOf('function Get-WxPageOffset('),source.indexOf('function Assert-WxTarget('));
    const fixture=`
        $ErrorActionPreference='Stop'
        class WxWindow {
            static [uint32] InputTick(){return 0}
            static [bool] $interrupted
            static [IntPtr] GetForegroundWindow(){return [IntPtr]1}
            static [bool] UserChanged([uint32]$value,[IntPtr]$handle){return [WxWindow]::interrupted}
        }
        function Resolve-Grant($grant){ return 1 }
        function Get-WxPage($grant){
            $rows=@(0..3|ForEach-Object{ $i=$_+$script:pos; @{name="Chat$i";key="3.$i";cut=$false;top=30*$_} })
            if($script:shuffled -and $script:pos -eq 2){$rows[1].key='3.8'}
            return @{rows=$rows;percent=-1;mark="page$script:pos";handle=[IntPtr]1}
        }
        function Move-WxPage($grant,$page,[int]$direction,$guard){
            if($script:interrupt -and $script:pos -eq 2 -and $direction -lt 0){
                [WxWindow]::interrupted=$true
                throw 'scan-user'
            }
            if ($script:pos -eq 8 -and $direction -lt 0 -and $script:missRestore) {
                $script:missRestore=$false
                return Get-WxPage $grant
            }
            if(!$script:blocked){$script:pos=[Math]::Max(0,[Math]::Min(8,($script:pos+$script:step*$direction)))}
            Get-WxPage $grant
        }
        ${script}
        $script:step=2
        $script:pos=4
        $script:interrupt=$true
        $partial=Read-WxDirectory @{} $null
        if($partial.complete -or $partial.restored -or $script:pos -ne 2 -or $partial.notice -notmatch '操作' -or
           ($partial.rows.key -join ',') -ne '3.2,3.3,3.4,3.5,3.6,3.7'){throw "Lost rows on interruption: $($partial|ConvertTo-Json -Compress -Depth 3)"}
        [WxWindow]::interrupted=$false
        $script:interrupt=$false
        $script:pos=4
        $result=Read-WxDirectory @{} $null
        if(!$result.complete -or !$result.restored -or $script:pos -ne 4 -or $result.rows.Count -ne 12){throw "Unexpected scan: $($result|ConvertTo-Json -Compress -Depth 3)"}
        $script:missRestore=$true
        $retried=Read-WxDirectory @{unified=$true} $null
        if(!$retried.complete -or !$retried.restored -or $retried.rows.Count -ne 12 -or !$retried.notice){ throw 'Missing bounded rescan' }
        $script:pos=4
        $script:blocked=$true
        if((Read-WxDirectory @{} $null).complete){throw 'Blocked window was reported as complete'}
        $script:blocked=$false
        $script:shuffled=$true
        if((Read-WxDirectory @{} $null).complete){throw 'Reordered rows were reported as complete'}
        $script:shuffled=$false
        $script:pos=3
        $partial=Read-WxDirectory @{} $null
        if($partial.complete -or $partial.restored -or $script:pos -ne 2 -or $partial.rows.Count -ne 12){throw 'Overshot initial position'}
        $script:step=4
        $script:pos=0
        $partial=Read-WxDirectory @{} $null
        if($partial.complete -or $partial.rows.Count -ne 4 -or $partial.notice -notmatch '跳行'){throw 'Unverified gap'}
        $script:step=2
        $target=Read-WxDirectory @{} @{key='3.11';name='Chat11'}
        if($target.name -ne 'Chat11' -or $script:pos -ne 8){throw 'Target was not located'}
        'ok'
    `;
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const out=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture,windowsHide:true,encoding:'utf8',timeout:15000});
    assert.equal(out.trim(),'ok');
});

test('Windows directory sorts Qt cells, keeps recycled IDs distinct and restores a clipped viewport',{skip:process.platform!=='win32'},()=>{
    const {wechatWindowScript:source}=require('../src/core/wechatWindowScript.ts');
    const scan=source.slice(source.indexOf('function Read-Row('),source.indexOf('function Restore-WxReadWindow('))
        .replace('[Windows.Automation.AutomationElement]::FromHandle($handle)','$script:list');
    const read=source.match(/^function Read-Window\(.*?^\}/ms)[0]
        .replace('[Windows.Automation.AutomationElement]::FromHandle($handle)','$script:list');
    const fixture=`
        $ErrorActionPreference='Stop'
        Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
        class WxWindow {
            static [int] $position=143
            static [int] $generation
            static [bool] $singleOnly
            static [bool] $blocked
            static [bool] $takeover
            static [int] $largeIgnored
            static [int] $singleSteps
            static [int] $avatarCalls
            static [bool] $capture
            static [string] ClassName([IntPtr]$h){return 'fixture'}
            static [string[]] SessionAvatarSlots([IntPtr]$h,[int[]]$slots){
                [WxWindow]::avatarCalls++
                if([WxWindow]::capture){return @('fixture-avatar') * ($slots.Length/4)}
                throw 'optional avatar capture failed'
            }
            static [bool] IsWindowVisible([IntPtr]$h){return $true}
            static [bool] IsIconic([IntPtr]$h){return $false}
            static [IntPtr] GetForegroundWindow(){if([WxWindow]::singleOnly){return [IntPtr]9};return [IntPtr]7}
            static [uint32] InputTick(){return 0}
            static [bool] UserChanged([uint32]$tick,[IntPtr]$h){return [WxWindow]::takeover -and [WxWindow]::largeIgnored -gt 0}
            static [bool] WheelList([IntPtr]$h,[int]$x,[int]$y,[int]$units){
                if($h -ne [IntPtr]7){throw 'wrong window'}
                if([WxWindow]::singleOnly -and [Math]::Abs($units) -gt 120){[WxWindow]::largeIgnored++;return $true}
                if([Math]::Abs($units) -eq 120){[WxWindow]::singleSteps++}
                if([WxWindow]::blocked){return $true}
                if([WxWindow]::position -eq 3475 -and $units -lt 0){[WxWindow]::generation=1}
                [WxWindow]::position=[Math]::Max(0,[Math]::Min(3475,[int]([WxWindow]::position+$units/2)))
                return $true
            }
        }
        function Resolve-Grant($grant){return [IntPtr]7}
        function Find-SessionList($root){return $root}
        function Start-Sleep($Milliseconds){}
        $script:list=[pscustomobject]@{Current=@{ProcessId=12;ClassName='mmui::XTableView';BoundingRectangle=[Windows.Rect]::new(0,0,240,555)}}
        $script:list | Add-Member ScriptMethod TryGetCurrentPattern {return $false}
        $script:list | Add-Member ScriptMethod FindAll {
            foreach($index in 61..0){
                $y=$index*65-[WxWindow]::position
                if($y -gt 555 -or $y -lt -65){continue}
                $title=if($index -eq 51){'Chat2'}else{"Chat$index"}
                $item=[pscustomobject]@{slot=($index%10);Current=@{ProcessId=12;ClassName='mmui::ChatSessionCell'
                    Name=$title;AutomationId='session_item_'+$title;IsOffscreen=$false
                    BoundingRectangle=[Windows.Rect]::new(0,$y,240,65)}}
                $item | Add-Member ScriptMethod GetRuntimeId {return @(4,[WxWindow]::generation,$this.slot)}
                $item
            }
        }
        ${scan}
        $grant=@{pid=12}
        $result=Read-WxDirectory $grant $null
        if(!$result.complete -or !$result.restored -or [WxWindow]::position -ne 143){throw "Incomplete scan: $($result.notice)"}
        if($result.rows.Count -ne 62 -or @($result.rows.key|Sort-Object -Unique).Count -ne 62){throw 'lost recycled cells'}
        if($result.rows[0].name -ne 'Chat0' -or $result.rows[61].name -ne 'Chat61'){throw 'wrong order'}
        if(@($result.rows|Where-Object {$_.name -eq 'Chat2'}).Count -ne 2){throw 'merged duplicate names'}
        if($result.rows[2].key -cne (Get-WxPage $grant).rows[0].key){throw 'stale restored row key'}
        function Request-Row([int]$n){
            $keys=@(-2..2 | ForEach-Object { $i=$n+$_; if($i -ge 0 -and $i -lt 62){$result.rows[$i].key}else{''} })
            return @{action='read-chat';window=$grant;recipient=$result.rows[$n].name;rowKey=$result.rows[$n].key;rowContext=$keys}
        }
        foreach($n in 12,17,48,61,0){
            $packet=Request-Row $n
            Assert-WxTarget $packet $true
            $current=@((Get-WxPage $grant).rows | Where-Object {$_.name -ceq $packet.recipient})
            if($current.Count -ne 1 -or $current[0].cut -or $packet.rowKey -cne $current[0].key){throw 'stale or clipped locator'}
        }
        [WxWindow]::position=910
        $packet=Request-Row 17
        Assert-WxTarget $packet $true
        if($packet.rowKey -ceq $result.rows[17].key){throw 'visible recycled row not pinned'}
        foreach($case in 'forged','moved','missing','send','resume','wrong-name'){
            $packet=Request-Row 17
            switch($case){
                'forged' { $packet.rowKey=$result.rows[18].key }
                'moved' { $packet.rowContext[1]=$result.rows[12].key }
                'missing' { $packet.Remove('rowContext') }
                'send' { $packet.action='send' }
                'resume' { $packet.action='verify-row' }
                'wrong-name' { $packet.recipient='Chat18' }
            }
            try {Assert-WxTarget $packet $true; throw "unsafe rebind: $case"}catch{if($_.Exception.Message -notin 'chat-target','chat-row-changed'){throw}}
        }
        # Qt acknowledges a large background wheel event, but leaves the viewport unchanged.
        [WxWindow]::position=143
        [WxWindow]::singleOnly=$true
        [WxWindow]::singleSteps=0
        $request=@{action='directory'}
        $retry=Read-WxDirectory $grant $null
        if(!$retry.complete -or !$retry.restored -or $retry.rows.Count -ne 62 -or [WxWindow]::position -ne 143 -or
           [WxWindow]::largeIgnored -ne 1 -or [WxWindow]::singleSteps -lt 10){throw "stalled wheel: $($retry.notice)"}
        [WxWindow]::position=0
        [WxWindow]::blocked=$true
        [WxWindow]::singleSteps=0
        $stuck=Read-WxDirectory $grant $null
        if($stuck.complete -or [WxWindow]::singleSteps -ne 2){throw 'unresponsive list must stop after one probe per direction'}
        [WxWindow]::singleSteps=0
        [WxWindow]::largeIgnored=0
        [WxWindow]::takeover=$true
        $stopped=Read-WxDirectory $grant $null
        if($stopped.complete -or [WxWindow]::singleSteps -ne 0 -or [WxWindow]::largeIgnored -ne 1){throw 'retried after takeover'}
        [WxWindow]::takeover=$false
        [WxWindow]::blocked=$false
        [WxWindow]::singleOnly=$false
        $request.includeDirectoryAvatars=$true
        $withPhotos=Read-WxDirectory @{pid=12;chatReadVersion=1;imagePreview=$true} $null
        if(!$withPhotos.complete -or !$withPhotos.restored -or $withPhotos.rows.Count -ne 62 -or
           [WxWindow]::avatarCalls -ne 1){throw 'optional avatar capture blocked UIA scrolling'}
        ${read}
        [WxWindow]::position=0
        [WxWindow]::avatarCalls=0
        $request=@{action='read';visibleOnly=$true;includeDirectoryAvatars=$true}
        $grant=@{pid=12;unified=$true;chatReadVersion=1;imagePreview=$false}
        $plain=Read-Window $grant $true
        if([WxWindow]::avatarCalls -or $plain.rows[0].avatarPreview){throw 'avatar capture without consent'}
        $grant.imagePreview=$true
        $failed=Read-Window $grant $true
        if($failed.status -ne '已连接' -or $failed.rows[0].avatarPreview){throw 'avatar failure blocked connection'}
        [WxWindow]::capture=$true
        $visible=Read-Window $grant $true
        if([WxWindow]::avatarCalls -ne 2 -or [WxWindow]::position -ne 0 -or $visible.rows.Count -ne 8 -or
           @($visible.rows | Where-Object {$_.avatarPreview -eq 'fixture-avatar'}).Count -ne 8){
            throw 'expected eight visible avatars without scrolling'
        }
        $request.uiaOnly=$true
        $diagnostic=Read-Window $grant $true
        if([WxWindow]::avatarCalls -ne 2 -or $diagnostic.rows[0].avatarPreview){throw 'capture during UIA diagnosis'}
        'ok'
    `;
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const out=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture,windowsHide:true,encoding:'utf8',timeout:15000});
    assert.equal(out.trim(),'ok');
});

test('hidden WeChat notifications only attribute complete names from a balloon caption', {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const start = wechatWindowScript.indexOf('function Get-WechatNoticeKey(');
    const end = wechatWindowScript.indexOf('function Get-HoverNotices(', start);
    assert.ok(start >= 0 && end > start);
    const fixture = wechatWindowScript.slice(start, end) + `
        $ErrorActionPreference='Stop'
        $result=@(
            Get-BalloonNotice '群聊：工具群' '[有人@我] 测试正文' '100'
            Get-BalloonNotice '群聊：工作群' '小陈: 午饭见' '105'
            Get-BalloonNotice '群聊：工具群' '小陈: 内容截断…' '100'
            Get-BalloonNotice '群聊：工具…' '测试正文' '100'
            Get-BalloonNotice '联系人：小陈' '群聊：另一个群' '101'
            Get-BalloonNotice '新消息' '联系人：小陈' '102'
            Get-BalloonNotice '微信' '群聊：工具群' '103'
            Get-BalloonNotice '设置' '来自非通知窗' '104'
            Get-BalloonNotice '群聊：工具群' '[有人@我] 测试正文' '100'
        )
        ConvertTo-Json -Compress -InputObject $result
    `;
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const shell = path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const output = require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-Command',bootstrap],
        {input:fixture, encoding:'utf8', timeout:15000, windowsHide:true});
    const notices = JSON.parse(output);
    assert.deepEqual(notices.map(n => [n.conversation,n.kind,n.mention]), [
        ['工具群','group','self'], ['工作群','group','unknown'], ['工具群','group','unknown'], ['','unknown','unknown'],
        ['小陈','private','unknown'], ['','unknown','unknown'], ['工具群','group','self'],
    ]);
    assert.equal(notices[0].key,notices[6].key);
    assert.equal(notices[1].previewHash, '/Nhu18IT+8T+y9Lp2XfzFTrLWUO7PcSwD/Zt3j0OOcM=');
    assert.equal(notices[2].previewHash, undefined);
    assert.notEqual(notices[0].key,notices[2].key);
    assert.doesNotMatch(output,/测试正文|午饭见|另一个群|非通知窗/);
});

function windowsFixture(t, previousBinding) {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'wechat-windows-'));
    t.after(() => fs.rmSync(home, {recursive:true, force:true}));
    const file = path.join(home, 'wechat-binding.json');
    if (previousBinding) fs.writeFileSync(file, JSON.stringify(previousBinding));
    const prompts = [], reads = [];
    let webAccess = 0;
    const adapter = {
        window:firstWindow,
        consent:true,
        result:{status:'已连接', rows:sampleRows},
        async select(persona) {
            prompts.push(persona);
            if (!this.consent) throw Error('已取消授权');
            return this.window;
        },
        async read(selected) {
            reads.push(selected);
            if (selected.started !== this.window.started) return {status:'微信窗口已关闭，请重新选择', expired:true};
            if (this.result instanceof Error) throw this.result;
            return this.result;
        },
    };
    const start = (windows = adapter) => new PersonaWechat(home, () => {}, async () => {
        webAccess++;
        assert.fail('a desktop binding must not open a browser');
    }, undefined, windows);
    const service = start();
    const request = action => service.request('alice', 'agent', action);
    return {home, file, start, service, request, adapter, prompts, reads, webAccess:() => webAccess};
}

test('local visual fallback rejects blank and collapsed panes and bounds preview rows', {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    // Exercise the shipped crop and row parser without a desktop, OCR pack or real chats.
    const fixture = wechatWindowScript.slice(0,wechatWindowScript.lastIndexOf('\ntry {')) + `
        $image=[Drawing.Bitmap]::new(480,405)
        $g=[Drawing.Graphics]::FromImage($image)
        $g.Clear([Drawing.Color]::White)
        if ([WxWindow]::CropSessions($image)) { throw 'blank' }
        $g.FillRectangle([Drawing.Brushes]::Gray,0,0,60,405)
        $g.FillRectangle([Drawing.Brushes]::LightGray,60,32,240,373)
        $g.FillRectangle([Drawing.Brushes]::White,73,43,178,26)
        if ([WxWindow]::CropSessions($image)) { throw 'missing avatars' }
        foreach($i in 0..4){ $g.FillRectangle([Drawing.Brushes]::Blue,72,(94+65*$i),36,36) }
        $crop=[WxWindow]::CropSessions($image)
        if (!$crop -or $crop.Width -ne 537 -or $crop.Height -ne 975) { throw 'wrong crop' }
        $crop.Dispose()
        $g.FillRectangle([Drawing.Brushes]::White,202,32,278,373)
        if ([WxWindow]::CropSessions($image)) { throw 'collapsed' }
        $g.Dispose(); $image.Dispose()
        function Word($x,$y,$s){ @{BoundingRect=@{X=$x;Y=$y;Width=35;Height=32};Text=$s} }
        $words=@(
            Word 440 46 '12:30'
            Word 40 46 '陈'
            Word 3 46 '小'
            Word 3 115 '摘要'
            Word 3 246 'Second'
            Word 3 505 'orphan'
            Word 3 1020 'sixth'
        )
        ConvertTo-Json -Compress -InputObject @(Convert-SessionWords $words)
    `;
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const output = require('node:child_process').execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',bootstrap],
        {input:fixture, encoding:'utf8', timeout:15000, windowsHide:true});
    assert.deepEqual(JSON.parse(output), [
        {name:'小陈',preview:'摘要',time:'12:30',pinned:false},
        {name:'Second',preview:'',time:'',pinned:false},
    ]);
});

test('target draft validates the avatar, highlight, heading and empty editor before one paste', {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const target=wechatWindowScript.match(/^function Set-TargetDraft\(.*?^\}/ms)[0].replaceAll('[WxWindow]','[FakeDraft]');
    const submit=wechatWindowScript.match(/^function Submit-TargetText\(.*?^\}/ms)[0].replaceAll('[WxWindow]','[FakeDraft]');
    const fixture=wechatWindowScript.slice(0,wechatWindowScript.lastIndexOf('\ntry {'))+`
        $img=[Drawing.Bitmap]::new(900,600)
        $g=[Drawing.Graphics]::FromImage($img)
        $g.Clear([Drawing.Color]::White)
        $g.FillRectangle([Drawing.Brushes]::Gray,0,0,60,405)
        $g.FillRectangle([Drawing.Brushes]::LightGray,60,32,240,373)
        $g.FillRectangle([Drawing.Brushes]::White,73,43,178,26)
        $g.FillRectangle([Drawing.Brushes]::SeaGreen,60,145,240,65)
        $g.FillRectangle([Drawing.Brushes]::Blue,72,94,36,36)
        $g.FillRectangle([Drawing.Brushes]::Red,72,159,36,36)
        $g.FillRectangle([Drawing.Brushes]::LightGray,308,448,580,2)
        $g.FillRectangle([Drawing.Brushes]::LightGray,308,448,2,135)
        $g.FillRectangle([Drawing.Brushes]::LightGray,886,448,2,135)
        $g.FillRectangle([Drawing.Brushes]::Gainsboro,830,555,48,25)
        $g.FillRectangle([Drawing.Brushes]::Gray,842,563,20,8)
        $g.FillRectangle([Drawing.Brushes]::Gray,320,563,100,8)
        $key=[WxWindow]::Avatar($img,1)
        $frame=[WxWindow]::InspectDraft($img,$key,$false)
        if (!$frame.Selected -or !$frame.Empty -or $frame.RowY -ne 177 -or $frame.EditorY -ne 522) {throw 'geometry'}
        $chat=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(250,250,250))
        $green=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(160,250,157))
        $g.FillRectangle($chat,301,80,599,366)
        $g.FillRectangle([Drawing.Brushes]::Blue,320,326,36,36)
        $g.FillRectangle([Drawing.Brushes]::White,366,326,121,36)
        $g.FillRectangle([Drawing.Brushes]::Black,392,338,38,9)
        $g.FillRectangle([Drawing.Brushes]::Red,840,398,36,36)
        $g.FillRectangle($green,760,398,70,36)
        $g.FillRectangle([Drawing.Brushes]::Black,775,411,32,10)
        $read=[WxWindow]::InspectDraft($img,$key,$false,$true)
        if(!$read.AtTail -or $read.Bubbles.Count -ne 2 -or $read.Bubbles[0].Direction -ne 'in' -or $read.Bubbles[1].Direction -ne 'out'){throw 'visual bubbles'}
        foreach($b in $read.Bubbles){$b.Image.Dispose()}
        $g.FillRectangle([Drawing.Brushes]::Black,390,335,20,12)
        if([WxWindow]::InspectDraft($img,$key,$false).ChatStamp -ceq $read.ChatStamp){throw 'changed transcript'}
        $green.Dispose();$chat.Dispose()
        # A short title on a wide window used to be lost in a long blank strip.
        $g.FillRectangle([Drawing.Brushes]::Black,316,47,84,13)
        $titleFrame=[WxWindow]::InspectDraft($img,$key,$true)
        $title=$titleFrame.Title
        if (!$title -or $title.Width -lt 252 -or $title.Width -gt 300 -or $title.Height -ne 93) {throw 'wide heading'}
        $title.Dispose()
        # Never strip additional non-blank suffixes when tightening the crop.
        $g.FillRectangle([Drawing.Brushes]::Black,427,49,12,11)
        $suffix=[WxWindow]::InspectDraft($img,$key,$true)
        if ($suffix.Title.Width -lt 369 -or $suffix.Heading -ceq $titleFrame.Heading) {throw 'heading suffix'}
        $suffix.Title.Dispose()
        $g.FillRectangle([Drawing.Brushes]::LightGray,323,463,115,12)
        if (![WxWindow]::InspectDraft($img,$key,$false).Empty) {throw 'voice hint with disabled send'}
        $g.FillRectangle([Drawing.Brushes]::Black,320,465,7,15)
        if ([WxWindow]::InspectDraft($img,$key,$false).Empty) {throw 'overwriting draft'}
        $g.FillRectangle([Drawing.Brushes]::SeaGreen,830,555,48,25)
        $g.FillRectangle([Drawing.Brushes]::White,842,563,20,8)
        $active=[WxWindow]::InspectDraft($img,$key,$false)
        if (!$active.SendReady -or $active.Empty -or $active.SendX -ne 852 -or $active.SendY -ne 566) {throw 'send geometry'}
        $g.FillRectangle([Drawing.Brushes]::Red,72,94,36,36)
        if ([WxWindow]::InspectDraft($img,$key,$false)) {throw 'duplicate avatar'}
        $g.Dispose(); $img.Dispose()
        Add-Type -TypeDefinition @'
public static class FakeDraft {
  public static int count,pastes,clicks;
  public static bool ready;
  public static bool ReadBackDraft(int h,int pid,int s,string body,string key,object frame){
    return ready && scenario!="wrongBody" && body=="draft";
  }
  public static int ClickDraftSend(int h,int pid,int s,string key,object frame){
    clicks++;
    if(scenario=="unknown")return 0;
    ready=false;return 1;
  }
  public static string scenario;
  public static int GetForegroundWindow(){return 1;}
  public static int LastInteraction(){return 2;}
  public static bool FocusDraft(int h,int pid,int s,int x,int y){
    count++; return count==1 ? x==90 && y==177 : x==600 && y==522;
  }
  public static object DraftLayout(int h,int pid,string key,bool title){
    return new {Selected=count>0,RowY=177,Empty=!ready && scenario!="occupied",SendReady=ready,VerifiedAt=3,EditorX=600,EditorY=522,
      Title=1,Heading=scenario=="changed" && !title ? "changed" : "normal"};
  }
  public static bool PasteDraft(int h,int pid,int serial,string body,string anchor,object frame){
    pastes++;ready=true;return count==2 && body=="draft" && anchor=="avatar";
  }
}
'@
        function Enter-SendWindow {}
        function Resolve-Grant {1}
        function Read-VisualSessions {
            $row=@{name='chat';draftAnchor='avatar'}
            if($case -eq 'stale'){$row.draftAnchor='different'}
            $rows=@($row)
            if($case -eq 'duplicate'){$rows+=$row}
            @{rows=$rows}
        }
        function Test-DraftHeading { $case -ne 'wrongTitle' }
        ${target}
        ${submit}
        foreach($case in 'wrongTitle','stale','duplicate','changed','occupied','valid'){
            [FakeDraft]::count=0;[FakeDraft]::scenario=$case
            $packet=@{window=@{pid=3;targetDraftVersion=1};recipient='chat';text='draft';draftAnchor='avatar'}
            try {$result=Set-TargetDraft $packet}
            catch { if($case -eq 'valid' -or $_.Exception.Message -notin 'draft-target','draft-busy'){throw}; continue }
            if($case -ne 'valid' -or $result.state -ne 'paste-requested'){throw $case}
        }
        if([FakeDraft]::clicks -ne 0 -or [FakeDraft]::pastes -ne 1){throw 'draft clicked send'}
        $packet.action='submit-target-text'
        foreach($case in 'wrongBody','existing','unknown','empty'){
            [FakeDraft]::scenario=$case;[FakeDraft]::ready=$case -ne 'empty'
            [FakeDraft]::count=0;[FakeDraft]::clicks=0;[FakeDraft]::pastes=0
            try { $result=Submit-TargetText $packet }
            catch { if($case -eq 'wrongBody' -and $_.Exception.Message -eq 'send-draft' -and ![FakeDraft]::clicks){continue}; throw }
            if($case -eq 'wrongBody' -or [FakeDraft]::clicks -ne 1 -or [FakeDraft]::pastes -ne [int]($case -eq 'empty')){throw $case}
            if($result.state -ne $(if($case -eq 'unknown'){'unknown'}else{'submitted'})){throw $case}
        }
        [FakeDraft]::clicks
    `;
    const bootstrap='[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const output=require('node:child_process').execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-STA','-Command',bootstrap],
        {input:fixture,encoding:'utf8',timeout:18000,windowsHide:true});
    assert.equal(output.trim(),'1');
});

test('draft palette requires confirmation and emits only one paste chord, never Enter', {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const start=wechatWindowScript.indexOf('  public sealed class DraftPalette');
    const end=wechatWindowScript.indexOf('\n  }',start);
    assert.ok(start>0 && end>start);
    // Exercise the shipped WinForms handlers. Replace all desktop, input and
    // clipboard boundaries so this test cannot paste into the user's session.
    const palette=wechatWindowScript.slice(start,end)
        .replace(/    static bool Ready\([\s\S]*?    public static string Run/, `
    public static int Mode, Chords;
    static bool Ready(IntPtr h,int pid) { return Mode!=3; }
    static bool Down(int key) { return false; }
    static bool InChat(IntPtr h,int pid,Point screen) { return Mode!=2; }
    public static bool Quiet() { return true; }
    static string ClipboardBody;
    static uint Check(uint n,Input[] keys,int size) {
      if(n!=4 || keys[0].data.key.vk!=17 || keys[1].data.key.vk!=86 ||
         keys[2].data.key.vk!=86 || keys[3].data.key.vk!=17 ||
         keys[0].data.key.flags!=0 || keys[1].data.key.flags!=0 ||
         keys[2].data.key.flags!=2 || keys[3].data.key.flags!=2) throw new Exception("unsafe chord");
      Chords++; return n;
    }
    public static string Run`)
        .replace('form.Show();', `
        arm(Mode!=0);
        var click=typeof(System.Windows.Forms.Control).GetMethod("OnMouseClick",System.Reflection.BindingFlags.Instance|System.Reflection.BindingFlags.NonPublic);
        click.Invoke(paste,new object[]{new System.Windows.Forms.MouseEventArgs(System.Windows.Forms.MouseButtons.Left,1,1,1,0)});`)
        .replaceAll('SendInput(', 'Check(')
        .replace('System.Windows.Forms.Clipboard.SetText(body,System.Windows.Forms.TextDataFormat.UnicodeText);','ClipboardBody=body;')
        .replace('System.Windows.Forms.Clipboard.GetText()', 'ClipboardBody');
    assert.doesNotMatch(palette,/SendInput\(|System\.Windows\.Forms\.Clipboard|form\.Show\(/);
    const fixture=wechatWindowScript.slice(0,wechatWindowScript.lastIndexOf('\ntry {'))
        .replace(wechatWindowScript.slice(start,end),palette) + `
        $handle=[WxWindow]::GetForegroundWindow()
        if(!$handle){$handle=[WxWindow]::FindWindow('Shell_TrayWnd',[IntPtr]::Zero)}
        foreach($mode in 0,2,3,1){
            [WxWindow+DraftPalette]::Mode=$mode
            $result=[WxWindow+DraftPalette]::Run($handle,0,"多行" + [char]10 + "草稿")
            if($mode -eq 1 -and $result -ne 'paste-requested'){throw 'missing paste'}
            if($mode -ne 1 -and $result -ne 'canceled'){throw 'unsafe paste'}
        }
        [WxWindow+DraftPalette]::Chords
    `;
    const bootstrap='[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const output=require('node:child_process').execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-STA','-Command',bootstrap],
        {input:fixture,encoding:'utf8',timeout:15000,windowsHide:true});
    assert.equal(output.trim(),'1');
});

test('visual session previews are owner-only and never authorize a chat operation', async t => {
    const f = windowsFixture(t);
    f.adapter.send = f.adapter.readChat = async () => assert.fail('preview used for input');
    f.adapter.sendGrantVersion = f.adapter.chatReadVersion = 1;
    f.adapter.window = {...firstWindow, sendMode:'session', chatReadVersion:1};
    f.adapter.result = {status:'仅可预览会话', rows:sampleRows, notice:'本机文字识别'};
    const result = await f.service.request('alice','agent','connect-windows',undefined,undefined,false,1,1);
    assert.deepEqual(result.rows, sampleRows);
    assert.equal(result.windowsSendVersion, undefined);
    assert.equal(result.windowsChatReadGranted, undefined);
    assert.equal(f.service.view('bob','agent').rows, undefined);
    await assert.rejects(f.service.send('alice','agent','Fixture contact','test',new AbortController().signal,1), /检查|确认|预览/);
    f.adapter.result = {status:'已连接',rows:sampleRows};
    assert.equal((await f.request('check-windows')).windowsSendMode,'confirm');
});

test('declining desktop consent preserves a pending web QR; acceptance binds only the selected window', async t => {
    const web = {owner:'alice', id:'agent', enabled:false, next:0, status:'等待扫码', rows:[], profileId:'a'.repeat(32)};
    const f = windowsFixture(t, web);
    assert.equal(f.service.view('alice','agent').windowsConnectVersion, 1);
    f.adapter.consent = false;
    await assert.rejects(f.request('connect-windows'));
    assert.deepEqual(JSON.parse(fs.readFileSync(f.file,'utf8')), web);
    assert.equal(f.reads.length, 0);
    f.adapter.consent = true;
    const result = await f.request('connect-windows');
    assert.equal(result.connectionMode, 'windows');
    assert.equal(result.status, '已连接');
    assert.equal(result.enabled, false);
    assert.equal(result.qr, undefined);
    assert.deepEqual(f.reads, [firstWindow]);
    assert.equal(f.prompts.length, 2);
    assert.equal(f.webAccess(), 0);
    const legacy = fs.existsSync(f.file) && JSON.parse(fs.readFileSync(f.file,'utf8'));
    assert.ok(!legacy || legacy.owner !== 'alice' || legacy.id !== 'agent',
        'older helpers must not mistake a desktop connection for a permitted browser profile');

    for (const [owner, id] of [['bob','agent'], ['alice','other']]) {
        const other = f.service.view(owner, id);
        assert.equal(other.status, '本机微信已绑定其他分身');
        assert.equal(other.rows, undefined);
        assert.equal(other.account, undefined);
        assert.notEqual(other.windowsConnectVersion, 1);
        for (const action of ['connect-windows','check-windows','unbind'])
            await assert.rejects(f.service.request(owner, id, action));
    }
    assert.equal(f.prompts.length, 2);
    assert.equal(f.reads.length, 1);
});

test('a verified web account or enabled web monitor cannot be replaced by a window selection', async t => {
    for (const state of [{status:'已连接', account:'Web fixture', enabled:false}, {status:'等待扫码', enabled:true}]) {
        const web = {owner:'alice', id:'agent', rows:[], next:0, ...state};
        const f = windowsFixture(t, web);
        assert.notEqual(f.service.view('alice','agent').windowsConnectVersion, 1);
        await assert.rejects(f.request('connect-windows'));
        assert.deepEqual(JSON.parse(fs.readFileSync(f.file,'utf8')), web);
        assert.equal(f.prompts.length, 0);
        assert.equal(f.reads.length, 0);
    }
});

test('a pending local window choice cannot prompt twice or bind another persona', async t => {
    const f = windowsFixture(t);
    let approve;
    const choice = new Promise(resolve => { approve = resolve; });
    f.adapter.select = persona => {
        f.prompts.push(persona);
        return choice;
    };
    const requests = Promise.allSettled([f.request('connect-windows'), f.request('connect-windows'),
        f.service.request('bob','other','connect-windows')]);
    assert.equal(f.reads.length, 0);
    approve(firstWindow);
    assert.deepEqual((await requests).map(result => result.status), ['fulfilled','rejected','rejected']);
    assert.equal(f.prompts.length, 1);
    assert.equal(f.service.view('alice','agent').status, '已连接');
    assert.equal(f.service.view('bob','other').status, '本机微信已绑定其他分身');
});

test('a selected login screen stays unverified; read errors and replaced windows do not claim a connection', async t => {
    const f = windowsFixture(t);
    f.adapter.result = {status:'等待在 Windows 微信登录'};
    const pending = await f.request('connect-windows');
    assert.notEqual(pending.status, '已连接');
    assert.equal(pending.enabled, false);
    f.adapter.result = {status:'已连接', rows:sampleRows};
    const verified = await f.request('check-windows');
    assert.equal(verified.status, '已连接');
    assert.equal(f.prompts.length, 1);
    f.adapter.result = Error('窗口暂时不可用');
    await f.request('check-windows').catch(() => {});
    assert.notEqual(f.service.view('alice','agent').status, '已连接');
    f.adapter.result = {status:'已连接', rows:sampleRows};
    f.adapter.window = replacementWindow;
    const unavailable = await f.request('check-windows').catch(() => f.service.view('alice','agent'));
    assert.notEqual(unavailable.status, '已连接');
    assert.ok(f.reads.every(w => w.started === firstWindow.started));
    const afterExpiry = f.reads.length;
    f.adapter.window = firstWindow; // Even a reused identity must not revive a revoked grant.
    const revoked = await f.request('check-windows').catch(() => f.service.view('alice','agent'));
    assert.notEqual(revoked.status, '已连接');
    assert.equal(f.reads.length, afterExpiry);
    f.adapter.window = replacementWindow;
    const reselected = await f.request('connect-windows');
    assert.equal(reselected.status, '已连接');
    assert.deepEqual(f.reads.at(-1), replacementWindow);
    assert.equal(f.prompts.length, 2);
});

test('a read-only desktop adapter is never used by the scheduler, web login checks or sending; restart needs a new selection', async t => {
    const f = windowsFixture(t);
    assert.equal((await f.request('connect-windows')).windowsSendVersion, undefined);
    const reads = f.reads.length;
    f.service.tick(Infinity);
    for (const action of ['login-status','start','poll','conversation']) {
        await f.request(action).catch(() => {});
    }
    await assert.rejects(f.service.send('alice','agent','Fixture contact','do not send',new AbortController().signal));
    assert.equal(f.reads.length, reads);
    assert.equal(f.webAccess(), 0);

    const restarted = f.start();
    assert.notEqual(restarted.view('alice','agent').status, '已连接');
    assert.deepEqual(restarted.view('alice','agent').rows || [], []);
    await restarted.request('alice','agent','check-windows').catch(() => {});
    assert.equal(f.reads.length, reads);
    assert.equal(f.prompts.length, 1);
    const current = await restarted.request('alice','agent','connect-windows');
    assert.equal(current.status, '已连接');
    const beforeUnbind = f.reads.length;
    const unbound = await restarted.request('alice','agent','unbind');
    assert.equal(unbound.status, '未绑定');
    assert.equal(f.reads.length, beforeUnbind);
    assert.equal(f.webAccess(), 0);
});

test('only a connected owner can start one native send with the exact grant and abort signal', async t => {
    const f = windowsFixture(t);
    const attempts = [];
    let complete;
    f.adapter.send = (window, recipient, text, signal) => new Promise((resolve, reject) => {
        attempts.push({window, recipient, text, signal});
        complete = resolve;
        signal.addEventListener('abort', () => reject(Error('发送结果未知')), {once:true});
    });
    const controller = new AbortController();
    const send = (owner = 'alice', id = 'agent', signal = controller.signal) =>
        f.service.send(owner, id, 'Fixture contact', 'message\nline 2', signal);
    assert.equal(f.service.view('alice','agent').windowsSendVersion, undefined);
    assert.equal((await f.request('connect-windows')).windowsSendVersion, 1);
    assert.equal(f.service.view('bob','agent').windowsSendVersion, undefined);
    await assert.rejects(send('bob'));
    await assert.rejects(send('alice','other'));
    await assert.rejects(send('alice','agent',AbortSignal.abort()));
    assert.equal(attempts.length, 0);
    const pending = send();
    await assert.rejects(send(), /稍后/);
    await assert.rejects(f.request('check-windows'), /稍后/);
    controller.abort();
    await assert.rejects(pending, /未知/);
    assert.deepEqual(attempts, [{window:firstWindow, recipient:'Fixture contact', text:'message\nline 2', signal:controller.signal}]);
    const next = send('alice','agent', new AbortController().signal);
    assert.equal(attempts.length, 2);
    complete('verified outgoing message');
    assert.equal(await next, 'verified outgoing message');

    f.adapter.result = {status:'请重新选择窗口', expired:true};
    assert.equal((await f.request('check-windows')).windowsSendVersion, undefined);
    await assert.rejects(send('alice','agent',new AbortController().signal));
    assert.equal(attempts.length, 2);
    assert.equal(f.webAccess(), 0);
});

function sessionGrantFixture(t) {
    const f = windowsFixture(t);
    const offers = [], modes = [];
    f.adapter.sendGrantVersion = 1;
    f.adapter.select = async (_persona, offered) => {
        offers.push(offered);
        return {...f.adapter.window, sendMode:'session'};
    };
    f.adapter.send = async (window, recipient, text) => {
        modes.push(window.sendMode || 'confirm');
        return 'fixture receipt for ' + recipient + ' ' + text;
    };
    const connect = version => f.service.request('alice','agent','connect-windows',undefined,undefined,false,version);
    const send = (text, owner = 'alice', id = 'agent') => f.service.send(owner,id,'Fixture contact',text,new AbortController().signal,1);
    return {...f, offers, modes, connect, send};
}

test('Windows sending resolves unique cached names and delegates duplicates to native selection', async t=>{
    const f=windowsFixture(t),targets=[];
    f.adapter.send=async(_window,recipient)=>{
        targets.push(recipient);
        if(!['SZ-测试','Éva'].includes(recipient))throw Error('no exact native target');
        return 'verified';
    };
    f.adapter.result={status:'已连接',rows:[{...sampleRows[0],name:'SZ-测试'}, {...sampleRows[0],name:'Éva'}]};
    await f.request('connect-windows');
    const send=name=>f.service.send('alice','agent',name,'fixture',new AbortController().signal);
    await send('sz-测试');
    await assert.rejects(send('测试'),/no exact native target/);
    await assert.rejects(send('éva'),/no exact native target/);
    assert.deepEqual(targets,['SZ-测试','测试','éva']);
    for(const duplicate of ['sz-测试','SZ-测试']){
        f.adapter.result={status:'已连接',rows:[{...sampleRows[0],name:'SZ-测试'},{...sampleRows[0],name:duplicate}]};
        await f.request('check-windows');
        await send('sz-测试').catch(error=>assert.match(error.message,/no exact native target/));
        assert.equal(targets.at(-1),'sz-测试');
    }
    assert.equal(targets.length,5);
});

test('read-chat requires separate native consent and the original persona and window', async t=>{
    const f=windowsFixture(t);
    const offers=[],calls=[];
    f.adapter.chatReadVersion=1;
    f.adapter.select=async(_id,_send,read)=>{offers.push(read);return {...firstWindow,chatReadVersion:1};};
    f.adapter.readChat=async(window,name,signal)=>{
        signal.throwIfAborted();calls.push([window.started,name]);
        return {verified:true,recipient:'测试',messages:[{text:'可见气泡'}]};
    };
    const connect=version=>f.service.request('alice','agent','connect-windows',undefined,undefined,false,undefined,version);
    const read=(owner,id)=>f.service.readChat(owner,id,'测试',new AbortController().signal);
    for(const version of [undefined,'1',2]){
        assert.notEqual((await connect(version)).windowsChatReadGranted,true);
        await assert.rejects(read('alice','agent'),/授权|允许/);
    }
    assert.equal((await connect(1)).windowsChatReadGranted,true);
    assert.deepEqual(offers,[false,false,false,true]);
    await assert.rejects(read('bob','agent'));await assert.rejects(read('alice','different'));
    const result=await read('alice','agent');assert.equal(result.messages[0].text,'可见气泡');
    assert.deepEqual(calls,[['1','测试']]);
    f.adapter.readChat=async(_win,_name,signal)=>new Promise((_r,reject)=>signal.addEventListener('abort',()=>reject(Error('cancelled'))));
    const reading=read('alice','agent');
    assert.equal((await f.request('unbind')).status,'未绑定');
    await assert.rejects(reading);await assert.rejects(read('alice','agent'));
});

test('desktop send mode defaults to confirmation without an exact negotiated picker version', async t => {
    const f = sessionGrantFixture(t);
    assert.equal(f.service.view('alice','agent').windowsSendGrantVersion, 1);
    // Even a session field returned by the selection adapter is ineffective on these legacy requests.
    for (const version of [undefined,'1',true,2]) {
        const view = await f.connect(version);
        assert.equal(f.offers.at(-1), false);
        assert.equal(view.windowsSendMode, 'confirm');
        await f.send('hello');
        assert.equal(f.modes.at(-1), 'confirm');
    }
    delete f.adapter.sendGrantVersion;
    const old = await f.connect(1);
    assert.notEqual(old.windowsSendGrantVersion, 1);
    assert.equal(f.offers.at(-1), false);
    await f.send('legacy adapter');
    assert.equal(f.modes.at(-1), 'confirm');
});

test('session sending is limited to the chosen owner and window and ends on revoke, expiry or restart', async t => {
    const f = sessionGrantFixture(t);
    assert.equal((await f.connect(1)).windowsSendMode, 'session');
    assert.deepEqual(f.offers, [true]);
    await f.send('one');
    await f.send('two');
    for (const version of [undefined,'1',2]) {
        await f.service.send('alice','agent','Fixture contact','legacy composer',new AbortController().signal,version);
        assert.equal(f.modes.at(-1), 'confirm');
    }
    assert.equal(f.service.view('alice','agent').windowsSendMode, 'session');
    for (const [owner,id] of [['bob','agent'],['alice','other']]) {
        assert.equal(f.service.view(owner,id).windowsSendMode, undefined);
        await assert.rejects(f.send('do not send',owner,id));
        await assert.rejects(f.service.request(owner,id,'revoke-windows-send'));
    }
    f.service.tick(Infinity);
    await assert.rejects(f.request('poll'));
    assert.deepEqual(f.modes, ['session','session','confirm','confirm','confirm']);
    assert.equal((await f.request('revoke-windows-send')).windowsSendMode, 'confirm');
    f.adapter.result = {status:'已连接',rows:sampleRows,sendMode:'session',windowsSendMode:'session'};
    assert.equal((await f.request('check-windows')).windowsSendMode, 'confirm');
    await f.send('three');
    assert.equal(f.modes.at(-1), 'confirm');

    await f.connect(1);
    f.adapter.window = replacementWindow;
    const expired = await f.request('check-windows');
    assert.notEqual(expired.windowsSendMode, 'session');
    await assert.rejects(f.send('expired'));
    const restarted = f.start();
    assert.notEqual(restarted.view('alice','agent').windowsSendMode, 'session');
    await assert.rejects(restarted.send('alice','agent','Fixture contact','not authorized',new AbortController().signal));
    assert.deepEqual(f.modes, ['session','session','confirm','confirm','confirm','confirm']);
});

test('revocation aborts an ongoing session send and a late window check or selection cannot restore it', async t => {
    const f = sessionGrantFixture(t);
    await f.connect(1);
    let sends = 0;
    f.adapter.send = (_window, _recipient, _text, signal) => new Promise((_, reject) => {
        sends++;
        signal.addEventListener('abort', () => reject(Error('发送结果未知')), {once:true});
    });
    const pending = f.send('in flight');
    await f.request('revoke-windows-send');
    await assert.rejects(pending, /未知/);
    assert.equal(sends, 1);
    for (const action of ['check-windows','connect-windows']) {
        const read = f.adapter.read;
        await f.connect(1);
        let started, finish;
        const entered = new Promise(resolve => { started = resolve; });
        f.adapter.read = () => new Promise(resolve => { finish = resolve; started(); });
        const checking = action === 'check-windows' ? f.request(action) : f.connect(1);
        await entered;
        await f.request('revoke-windows-send');
        finish({status:'已连接',rows:sampleRows});
        await checking.catch(() => {});
        assert.equal(f.service.view('alice','agent').windowsSendMode, 'confirm');
        f.adapter.read = read;
    }
    assert.equal(sends, 1);
});

test('native send accepts only a matching verified receipt and never retries an uncertain dispatch',
    {skip:process.platform !== 'win32'}, async t => {
    const {windowsWechat} = require('../src/core/wechatWindow.ts');
    const controller = new AbortController();
    const recipient = 'Fixture contact', text = "line one\n'quoted' line two";
    const verified = {verified:true, recipient, text};
    let reply, failure;
    const requests = [];
    t.mock.method(require('node:child_process'), 'execFile', (_exe, args, options, callback) => ({
        stdin:{
            on() {},
            end(input) {
                const {request} = JSON.parse(input);
                requests.push(request);
                assert.deepEqual(request, {action:'send',window:firstWindow,recipient,text});
                assert.equal(options.signal, controller.signal);
                assert.ok(options.timeout >= 110000 && options.timeout <= 150000);
                assert.ok(!args.some(arg => arg.includes(text)));
                callback(failure, reply);
            },
        },
    }));
    const send = () => windowsWechat.send(firstWindow, recipient, text, controller.signal);
    reply = JSON.stringify({ok:false, error:'已取消本条发送'});
    await assert.rejects(send(), /取消/);
    for (const value of [undefined, 'legacy success', {...verified, verified:false}, {...verified, recipient:'Other'}, {...verified,text:'different'}]) {
        reply = JSON.stringify({ok:true,value});
        await assert.rejects(send(), /无法确认.*查看会话/);
    }
    reply = 'incomplete';
    await assert.rejects(send(), /无法确认.*查看会话/);
    failure = Object.assign(Error('child deadline'), {killed:true});
    await assert.rejects(send(), /无法确认.*查看会话/);
    failure = undefined;
    reply = JSON.stringify({ok:true,value:verified});
    assert.ok((await send()).includes(text));
    controller.abort();
    await assert.rejects(send(), {name:'AbortError'});
    assert.equal(requests.length, 9);
});

test('native picker receipts carry a session grant only after explicit negotiation and exact native opt-in',
    {skip:process.platform !== 'win32'}, async t => {
    const {windowsWechat} = require('../src/core/wechatWindow.ts');
    const offers = [];
    let returnedMode = 'session';
    t.mock.method(require('node:child_process'), 'execFile', (_exe, _args, _options, callback) => ({
        stdin:{on() {},end(input) {
            const {request} = JSON.parse(input);
            offers.push(request.offerSessionSend);
            callback(null, JSON.stringify({ok:true,value:{...firstWindow,sendMode:returnedMode}}));
        }},
    }));
    assert.equal(windowsWechat.sendGrantVersion, 1);
    for (const [offer, expected] of [[undefined,undefined],['true',undefined],[1,undefined],[true,'session']]) {
        assert.equal((await windowsWechat.select('fixture',offer)).sendMode, expected);
    }
    returnedMode = 'SESSION';
    assert.equal((await windowsWechat.select('fixture',true)).sendMode, 'confirm');
    returnedMode = undefined;
    assert.equal((await windowsWechat.select('fixture',true)).sendMode, 'confirm');
    assert.deepEqual(offers, [undefined,undefined,undefined,true,true,true]);
});

test('native chat receipts require an offered and granted read permission and a matching conversation',
    {skip:process.platform !== 'win32'}, async t => {
    const {windowsWechat} = require('../src/core/wechatWindow.ts');
    let response = {...firstWindow,chatReadVersion:1};
    const seen = [];
    t.mock.method(require('node:child_process'),'execFile', (_exe,_args,_options,callback) => ({
        stdin:{on() {},end(input) {
            seen.push(JSON.parse(input).request);
            callback(null,JSON.stringify({ok:true,value:response}));
        }},
    }));
    for (const offer of [false,1,'true']) {
        assert.equal((await windowsWechat.select('fixture',false,offer)).chatReadVersion,undefined);
        assert.equal(seen.at(-1).offerChatRead,undefined);
    }
    response = {...firstWindow,chatReadVersion:'1'};
    assert.equal((await windowsWechat.select('fixture',false,true)).chatReadVersion,undefined);
    response = {...firstWindow,chatReadVersion:1};
    const grant = await windowsWechat.select('fixture',false,true);
    assert.equal(grant.chatReadVersion,1);
    assert.equal(seen.at(-1).offerChatRead,true);
    const before = seen.length;
    await assert.rejects(windowsWechat.readChat(firstWindow,'定邦'),/勾选/);
    assert.equal(seen.length,before);
    const good = {verified:true,recipient:'叶定邦',messages:[{text:'收到'}]};
    for (response of [{...good,verified:false},{...good,recipient:'无关联系人'}, {...good,messages:[{text:1}]}]) {
        await assert.rejects(windowsWechat.readChat(grant,'定邦'),/无法确认/);
    }
    response = good;
    assert.deepEqual(await windowsWechat.readChat(grant,'定邦'),good);
    assert.deepEqual(seen.at(-1),{action:'read-chat',window:grant,recipient:'定邦'});
    response = {...firstWindow,chatReadVersion:1,imagePreview:true};
    assert.equal((await windowsWechat.select('fixture',false,true)).imagePreview,undefined);
    const imageGrant=await windowsWechat.select('fixture',false,true,true);
    assert.equal(seen.at(-1).offerImagePreview,true);
    assert.equal(imageGrant.imagePreview,true);
    response=good;
    await windowsWechat.readChat(imageGrant,'叶定邦',undefined,undefined,true);
    assert.equal(seen.at(-1).includeImagePreviews,undefined);
    await windowsWechat.readChat(imageGrant,'叶定邦',undefined,'sample',true);
    assert.equal(seen.at(-1).includeImagePreviews,true);
    response = {...firstWindow,chatReadVersion:1,history:true};
    assert.equal((await windowsWechat.select('fixture',false,true)).history,undefined);
    const recent=await windowsWechat.select('fixture',false,true,false,true);
    assert.equal(seen.at(-1).offerHistory,true);
    assert.equal(recent.history,true);
    response=good;
    for(const [window,key,request] of [[grant,'key',true],[recent,undefined,true],[recent,'key',false],[recent,'key',true]]) {
        await windowsWechat.readChat(window,'叶定邦',undefined,key,false,undefined,request);
        assert.equal(seen.at(-1).includeHistory,window.history && key && request || undefined);
    }
});

test('keyboard activity defers WeChat before activation or dispatch, never after button-down',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const guard = wechatWindowScript.match(/^public static class WxTyping .*?^\}/ms)[0];
    const dispatch = wechatWindowScript.slice(wechatWindowScript.lastIndexOf('\ntry {'));
    const functions = ['Assert-WechatKeyboardIdle', 'Invoke-WindowChat', 'Send-WindowMessage', 'Start-GroupQuote']
        .map(name => wechatWindowScript.match(new RegExp('^function ' + name + '\\(.*?^\\}', 'ms'))[0])
        .join('\n').replaceAll('[Windows.Automation.Automation]::Compare', '[WxWindow]::Compare');
    // Real named event and dispatch, synthetic window and composer. No Win32 input.
    const fixture = `
$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System.Threading;
${guard}
'@
class WxWindow {
    static [IntPtr] GetForegroundWindow() { return [IntPtr]3 }
    static [bool] IsWindowVisible([IntPtr]$h) { return $true }
    static [bool] IsIconic([IntPtr]$h) { return $false }
    static [bool] Compare([object]$a,[object]$b) { return $true }
}
${functions}
function Resolve-Grant { [IntPtr]3 }
function Get-SendRoot {}
function Test-RecipientTitle { $true }
function Enter-SendWindow { $script:activated=$true }
function Get-SendView { @{editor=@{};send=@{Current=@{IsEnabled=$true}}} }
function Get-SendEditorText { $script:draft }
function Get-QuotePreview {}
function Open-QuoteMenu {
    [WxTyping]::ManualReview=$true
    [void]$event.Set()
}
function Start-Sleep {}
function Get-MessageEvidence {
    if ($case -eq 'before-write') { [void]$event.Set() }
    if ($script:sent) { return @{matching=@('new');lastId='new'} }
    return @{matching=@()}
}
function Set-SendEditorText($editor,$message) {
    $script:draft=$message
    if ($case -eq 'after-write') { [void]$event.Set() }
}
function Click-SendElement {
    $script:sent=$true; $script:draft=''
    [void]$event.Set()
}
$rows=foreach ($case in 'before-wake','before-write','quote','after-write','after-send','missing') {
    [WxTyping]::Deferred=$false
    [WxTyping]::ManualReview=$false
    [WxTyping]::Signal=$null
    $script:draft=''; $script:sent=$false; $script:activated=$false
    $name='Local\\Keepwork.Wechat.Typing.'+[Guid]::NewGuid()
    $event=[Threading.EventWaitHandle]::new(($case -eq 'before-wake'),'ManualReset',$name)
    $request=@{action='send';typingEvent=$name;window=@{sendMode='session';chatReadVersion=1}
        recipient='Fixture';stayInChat=$true;background=$true;text='reply'}
    if ($case -eq 'missing') { $event.Dispose() }
    if ($case -eq 'before-wake') { $request.action='wake-window' }
    if ($case -eq 'quote') {
        $request.text='@Alice reply'
        $request.quote=@{sender='Alice';question='question';body='reply';transcriptId=@(1);bubbleId=@(2)}
    }
    try { $result=& { ${dispatch} } | ConvertFrom-Json } finally { $event.Dispose() }
    @{name=$case;result=$result;sent=$script:sent;draft=$script:draft;activated=$script:activated}
}
ConvertTo-Json -InputObject @($rows) -Depth 5 -Compress
`;
    const shell = path.join(process.env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    const output = require('node:child_process').execFileSync(shell, ['-NoProfile', '-NonInteractive', '-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture, encoding:'utf8', timeout:15000, windowsHide:true});
    const rows = JSON.parse(output);
    assert.equal(rows.length, 6);
    for (const {name, result, sent, draft, activated} of rows) {
        assert.equal(result.ok, true, name);
        assert.equal(activated, !['before-wake', 'missing'].includes(name), name);
        assert.equal(sent, name === 'after-send', name);
        assert.equal(draft, name === 'after-write' ? 'reply' : '', name);
        if (sent) assert.equal(result.value.verified, true);
        else assert.deepEqual(result.value, {typingDeferred:true, notSent:true,
            ...(['quote', 'after-write', 'missing'].includes(name) ? {manualReview:true} : {})}, name);
    }
});

test('Qt send clicks only the verified button once and requires a new matching message',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowSend} = require('../src/core/wechatWindowSend.ts');
    // Keep the actual recipient, draft, hit-test and receipt checks. Replace the OS lookup and clock.
    const names = ['Assert-WechatKeyboardIdle','Test-RecipientTitle','Get-MessageEvidence','Click-SendElement','Send-WindowMessage',
        'Get-QuoteTarget','Get-NativeQuoteSender','Test-QuoteLabel','Start-GroupQuote','Confirm-GroupQuote'];
    const selected = names.map(name => {
        const definition = wechatWindowSend.match(new RegExp('^function ' + name + '\\([\\s\\S]*?^\\}', 'm'));
        assert.ok(definition, name);
        return definition[0];
    }).join('\n')
        .replaceAll('[Windows.Automation.AutomationElement]::FromPoint', '[FixtureUia]::FromPoint')
        .replaceAll('[Windows.Automation.TreeWalker]::RawViewWalker', '[FixtureUia]::walker')
        .replaceAll('[Windows.Automation.Automation]::Compare', '[FixtureUia]::Compare')
        .replaceAll('[DateTime]::UtcNow', '[FixtureUia]::now');
    const fixture = fs.readFileSync(path.join(__dirname, 'fixtures/wechat-qt-send.ps1'), 'utf8');
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const shell = path.join(process.env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    const {execFileSync} = require('node:child_process');
    const rows = JSON.parse(execFileSync(shell, ['-NoProfile','-NonInteractive','-STA','-Command',bootstrap],
        {input:fixture.replace('# NATIVE_TEST_FUNCTIONS', () => selected), encoding:'utf8', timeout:15000, windowsHide:true}));
    const cases = Object.fromEntries(rows.map(row => [row.name,row]));
    for (const row of rows) {
        assert.equal(row.confirmations, /^(session-|quote-|ambiguous)/.test(row.name) ? 0 : 1, row.name);
        assert.equal(row.invokes, 0, row.name);
    }
    for (const name of ['button','same-draft','explicit-confirm','invalid-mode','forged-packet','tray-delay']) {
        const row = cases[name];
        assert.equal(row.verified, true, row.error || name);
        assert.equal(row.recipient, 'Fixture contact');
        assert.equal(row.text, 'same literal');
        assert.equal(row.messages, 2, 'the matching original alone cannot confirm dispatch');
        assert.equal(row.clicks, 1);
        assert.equal(row.attempts, 1);
        assert.equal(row.writes, name === 'same-draft' ? 0 : 1);
    }
    for (const name of ['lost-click-ack','offscreen-tail','separator-tail','transient-view','hidden-button']) {
        const row = cases[name];
        assert.equal(row.verified, true, name + ' ' + row.error);
        assert.equal(row.recipient, 'Fixture contact');
        assert.equal(row.text, 'same literal');
        assert.equal(row.draft, '');
        assert.equal(row.writes, 1, name);
        assert.equal(row.clicks, 1, name);
        assert.equal(row.attempts, 1, name);
    }
    assert.equal(cases.alias.recipient, 'Full Fixture contact');
    assert.equal(cases['search-contact'].recipient, 'Full Fixture contact');
    assert.equal(cases['search-contact'].clicks, 1);
    assert.equal(cases.alias.clicks, 1);
    assert.equal(cases.ambiguous.error, 'chat-ambiguous');
    assert.equal(cases.ambiguous.clicks, 0);
    const twice = cases['session-double'];
    assert.equal(twice.verified, true, twice.error);
    assert.equal(twice.clicks, 2);
    assert.equal(twice.messages, 3);
    for (const [name, error] of Object.entries({'wrong-draft':'send-draft',overlay:'send-hit',
        'session-overlay':'send-hit','nested-action':'send-hit','wrong-title':'send-target',
        'replaced-button':'send-review','win32-blocked':'send-hit'})) {
        const row = cases[name];
        assert.equal(row.verified, false, name);
        assert.equal(row.error, error, name);
        assert.equal(row.clicks, 0, name);
        assert.equal(row.attempts, name === 'win32-blocked' ? 1 : 0, name);
    }
    assert.equal(cases['wrong-draft'].draft, 'same literal ');
    const quotedCases = ['quote-ok','quote-summary','quote-space','quote-native-receipt','quote-followup','quote-followup-trim'];
    for (const name of [...quotedCases,'quote-unsupported','quote-noop','quote-followup-fallback']) {
        const row = cases[name];
        const native = quotedCases.includes(name);
        assert.equal(row.verified, true, name + ' ' + row.error);
        assert.equal(row.text, native ? '[avatar] answer' : '@Alice [avatar] answer');
        assert.deepEqual(row.quoted, native ? [7] : null);
        assert.equal(row.quotedSender, null);
        assert.equal(row.clicks, 1);
    }
    for (const suffix of ['ok','cn','compact','known','reference']) {
        const row = cases['quote-required-' + suffix];
        assert.equal(row.verified, true, suffix + ' ' + row.error);
        assert.deepEqual(row.quoted, [6]);
        assert.equal(row.quotedSender, suffix === 'cn' ? '小陈' : 'Alice');
        assert.equal(row.text, '[avatar] answer');
        assert.equal(row.clicks, 1);
    }
    for (const suffix of ['wrong-sender','unsupported','noop','inner-colon','invalid','empty','truncated',
        'drift','preview-change','target-change','duplicate','offscreen','wrong-tail','wrong-transcript','wrong-body','wrong-id','changed-reference']) {
        const row = cases['quote-required-' + suffix];
        assert.match(row.error, /^send-(review|invalid)$/, suffix);
        assert.equal(row.attempts, 0, suffix);
        if (!['drift','preview-change','target-change'].includes(suffix)) assert.equal(row.writes, 0, suffix);
    }
    assert.equal(cases['quote-required-wrong-receipt'].error, 'send-unverified');
    assert.equal(cases['quote-required-wrong-receipt'].attempts, 1);
    for (const name of ['quote-same-text','quote-recalled','quote-switch','quote-wrong-sender',
        'quote-insert','quote-lost','quote-existing','quote-draft','quote-followup-changed','quote-followup-trim-inner','quote-followup-old-preview']) {
        assert.equal(cases[name].clicks, 0, name);
        assert.match(cases[name].error, /^send-(review|draft|target)$/, name);
    }
    assert.equal(cases['quote-draft'].draft, 'user text');
    assert.equal(cases['quote-existing'].writes, 0);
    assert.equal(cases['quote-followup-old-preview'].writes, 0);
    assert.equal(cases['quote-followup-changed'].writes, 1);
    for (const name of ['quote-unknown','quote-no-receipt','quote-bad-receipt','quote-followup-bad-author','quote-followup-bad-text']) {
        assert.equal(cases[name].error, 'send-unverified', name);
        assert.equal(cases[name].attempts, 1, name);
    }
    assert.equal(cases['wrong-draft'].writes, 0);
    for (const name of ['unknown-after-down','no-new-message','recycled-id','failed-tail','pending-tail',
        'editor-not-cleared','chat-changed','list-changed','different-tail']) {
        const row = cases[name];
        assert.equal(row.verified, false, name);
        assert.equal(row.error, 'send-unverified', name);
        assert.equal(row.clicks, 1, name);
        assert.equal(row.attempts, 1, name);
    }
});

test('history direction samples an obscured client and leaves ambiguous avatars unassigned',
    {skip:process.platform!=='win32'},()=>{
    const {wechatWindowScript:source}=require('../src/core/wechatWindowScript.ts');
    const start=source.indexOf('Add-Type -AssemblyName System.Windows.Forms');
    const end=source.indexOf('[void][WxWindow]::SetProcessDPIAware()');
    assert.ok(start>=0 && end>start);
    const fixture=fs.readFileSync(path.join(__dirname,'fixtures/wechat-avatar-slots.ps1'),'utf8');
    // WindowFromPhysicalPoint can still hit an offscreen WinForms window.
    // Force the covered path without capturing anything from the user's desktop.
    const covered=source.slice(start,end).replace(/static bool SlotVisible\([^)]*\) \{[\s\S]*?\n  \}/,
        'static bool SlotVisible(IntPtr main,int x,int y,int width,int height) { return false; }');
    assert.notEqual(covered,source.slice(start,end));
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const run=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-STA','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture.replace('# NATIVE_AVATAR_FUNCTIONS',()=>covered),windowsHide:true,encoding:'utf8',timeout:20000});
    assert.equal(run.trim(),'synthetic client pass');
});

test('WeChat preview crop excludes group labels, rejects clipped or unaligned rows and bounds HiDPI thumbnails',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript}=require('../src/core/wechatWindowScript.ts');
    const crop=wechatWindowScript.match(/^  public static Rectangle PreviewBounds\(.*?^  public static string CropPreview\(.*?^  \}/ms)?.[0];
    assert.ok(crop);
    const script=`
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing.dll -TypeDefinition @'
using System;
using System.Drawing;
public static class PreviewFixture {
${crop}
}
'@
foreach($mode in 'incoming','outgoing','clipped','wrong-side','empty','hidpi') {
    $out=$mode -in 'outgoing','hidpi'
    $scale=if($mode -eq 'hidpi'){2}else{1}
    $bitmap=[Drawing.Bitmap]::new((320*$scale),(170*$scale))
    $g=[Drawing.Graphics]::FromImage($bitmap)
    try {
        $g.ScaleTransform($scale,$scale)
        $g.Clear($(if($out){[Drawing.Color]::Black}else{[Drawing.Color]::White}))
        if($mode -ne 'empty'){
            $x=if($mode -eq 'clipped'){0}elseif($out -or $mode -eq 'wrong-side'){112}else{8}
            $g.FillRectangle([Drawing.Brushes]::Red,$x,5,72,15)
            $g.FillRectangle([Drawing.Brushes]::RoyalBlue,$x,30,200,125)
        }
    } finally { $g.Dispose() }
    try {
        $bounds=[PreviewFixture]::PreviewBounds($bitmap,$out,(96*$scale))
        $url=if(!$bounds.IsEmpty){[PreviewFixture]::CropPreview($bitmap,$bounds)}
        if ($url -and ($bounds.Y -ne 30*$scale -or $bounds.X -ne $x*$scale)) { throw 'wrong click bounds' }
    } finally { $bitmap.Dispose() }
    if(!$url) { "$mode none"; continue }
    $stream=[IO.MemoryStream]::new([Convert]::FromBase64String($url.Split(',')[1]))
    $image=[Drawing.Bitmap]::FromStream($stream)
    try { "$mode $($image.Width)x$($image.Height)" } finally { $image.Dispose(); $stream.Dispose() }
}`;
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const {execFileSync}=require('node:child_process');
    const result=execFileSync(shell,['-NoProfile','-NonInteractive','-EncodedCommand',Buffer.from(script,'utf16le').toString('base64')],
        {encoding:'utf8',timeout:15000,windowsHide:true});
    assert.deepEqual(result.trim().split(/\r?\n/),['incoming 200x125','outgoing 200x125','clipped none',
        'wrong-side none','empty none','hidpi 320x200']);
});

test('chat media deduplicates verified avatars and opens only an unchanged unique image in the selected conversation',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript}=require('../src/core/wechatWindowScript.ts');
    const names=['Get-WechatNoticeKey','Test-WxSticker','Get-WxVideoDuration','Get-WxHistoryPage','Add-WxChatAvatars','Find-WxChatImage','Seek-WxChatImage','Open-WxChatImage',
        'Get-WxOpenRow','Read-WxOpenChat','Add-WxStickerMotion','Test-WxStickerSlot','ConvertTo-WxStickerGif',
        'Find-WxTargetRow','Assert-WxTarget','Read-ChatWindow'];
    const functions=names.map(name=>{
        const start=wechatWindowScript.indexOf('function '+name+'(');
        const end=wechatWindowScript.indexOf('\n}',start);
        assert.ok(start>=0 && end>start,name);
        return wechatWindowScript.slice(start,end+2);
    }).join('\n').replaceAll('[Windows.Automation.Automation]::Compare','[object]::ReferenceEquals');
    const fixture=fs.readFileSync(path.join(__dirname,'fixtures/wechat-chat-media.ps1'),'utf8');
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const result=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-STA','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture.replace('# NATIVE_MEDIA_FUNCTIONS',()=>functions),windowsHide:true,encoding:'utf8',timeout:15000});
    assert.equal(result.trim(),'media pass');
});

test('image fetch verifies fresh viewers, keeps verified copies and stops on user takeover',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript}=require('../src/core/wechatWindowScript.ts');
    const functions=['Get-WechatNoticeKey','Find-WxChatImage','Seek-WxChatImage','Open-WxChatImage',
        'Assert-WxImageBatch','Read-WxOpenedCopy','Get-WxImageCopies'].map(name=>{
        const start=wechatWindowScript.indexOf('function '+name+'(');
        const end=wechatWindowScript.indexOf('\n}',start);
        assert.ok(start>=0 && end>start,name);
        return wechatWindowScript.slice(start,end+2);
    }).join('\n');
    const fixture=fs.readFileSync(path.join(__dirname,'fixtures/wechat-image-copies.ps1'),'utf8');
    const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const result=require('node:child_process').execFileSync(shell,['-NoProfile','-NonInteractive','-Command',
        '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))'],
        {input:fixture.replace('# NATIVE_FETCH_FUNCTIONS',()=>functions),windowsHide:true,encoding:'utf8',timeout:15000});
    assert.equal(result.trim(),'copies pass');
});

test('native chat read requires separate consent and returns stable visible text and image markers from a single matching chat',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const functions = ['Read-Row','Get-ChatRecipient','Find-ChatTranscript','Test-WxSticker','Get-WxVideoDuration','Get-ChatBubbles','Read-ChatWindow','Add-ChatImagePreviews',
        'Find-WxTargetRow','Assert-WxTarget','Invoke-WindowChat','Restore-WxReadWindow','Assert-WechatKeyboardIdle','Enter-SendWindow','Open-WechatTrayWindow'];
    const selected = functions.map(name => {
        const match = wechatWindowScript.match(new RegExp('^function ' + name + '\\([\\s\\S]*?^\\}', 'm'));
        assert.ok(match, name);
        return match[0];
    }).join('\n').replaceAll('[Windows.Automation.Automation]::Compare', '[FixtureUia]::Compare')
        .replaceAll('[Environment]::OSVersion.Version.Build','19045')
        .replaceAll('[DateTime]::UtcNow','[FixtureUia]::now');
    const fixture = fs.readFileSync(path.join(__dirname,'fixtures/wechat-qt-read-chat.ps1'),'utf8');
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const shell = path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
    const {execFileSync} = require('node:child_process');
    const output = execFileSync(shell,['-NoProfile','-NonInteractive','-STA','-Command',bootstrap],
        {input:fixture.replace('# NATIVE_TEST_FUNCTIONS', () => selected), encoding:'utf8',timeout:15000,windowsHide:true});
    const cases = Object.fromEntries(JSON.parse(output).map(row => [row.case,row]));
    for (const name of ['exact','suffix','exact-preferred']) {
        assert.deepEqual(cases[name].value, {verified:true,recipient:'叶定邦',truncated:false,messages:[{text:'第一条'},{text:'第二条'},{text:'[图片]'}]},
            JSON.stringify(cases[name]));
    }
    assert.doesNotMatch(output, /Unrelated private text|off-screen|wrong PID|quote metadata/);
    const sticker={text:'[动画表情]',direction:'incoming'};
    assert.deepEqual(cases['sticker-ok'].value?.messages,[{text:'动画表情'},
        {...sticker,imagePreview:'data:image/jpeg;base64,/9j/fixture'}]);
    assert.deepEqual(cases['sticker-denied'].value?.messages,[{text:'动画表情'},sticker]);
    assert.equal(cases['sticker-denied'].captures,0);
    assert.equal(cases['sticker-recycled'].error,'chat-changed');
    const video={text:'[视频]',direction:'incoming',videoDuration:'0:20'};
    assert.deepEqual(cases['video-ok'].value?.messages,[{text:'视频 0:20'},
        {...video,imagePreview:'data:image/jpeg;base64,/9j/fixture'}]);
    assert.deepEqual(cases['video-denied'].value?.messages,[{text:'视频 0:20'},video]);
    assert.equal(cases['video-denied'].captures,0);
    assert.equal(cases['video-recycled'].error,'chat-changed');
    assert.deepEqual(cases.directions.value?.messages,[
        {text:'第一条',direction:'outgoing'}, {text:'第二条',direction:'incoming'}, {text:'[图片]'}
    ],JSON.stringify(cases.directions));
    assert.equal(cases.directions.switches,0);
    assert.equal(cases['history-focus'].value.history.front,9,'restore focus before a history read');
    assert.equal(cases['history-covered'].value.history.covered,true,'do not uncover a background chat');
    assert.equal(cases['history-covered'].value.messages[0].direction,undefined);
    assert.equal(cases['history-covered'].captures,0);
    assert.equal(cases['history-takeover'].foreground,3,'never take focus away from the user');
    const preview=cases['image-ok'];
    assert.equal(preview.captures,1,JSON.stringify(preview));
    assert.deepEqual(preview.value.messages,[
        {text:'[图片]',direction:'outgoing'},
        {text:'[图片]',direction:'incoming',imagePreview:'data:image/jpeg;base64,/9j/fixture'}
    ]);
    for(const name of ['image-denied','image-legacy','image-tool','image-unknown']){
        assert.equal(cases[name].captures,0,name);
        assert.equal(cases[name].value.messages[1].imagePreview,undefined);
    }
    assert.equal(cases['image-out'].value.messages[1].imagePreview,undefined);
    assert.equal(cases['image-moved'].error,'chat-changed');
    assert.equal(cases['image-moved'].value,null);
    assert.equal(cases['image-limit'].captures,6);
    for (const name of ['minimized','tray']) {
        const row=cases[name];
        assert.equal(row.error,null,JSON.stringify(row));
        assert.equal(row.wakes,1);
        assert.equal(row.foreground,9);
        assert.ok(row.pages>0);
        assert.deepEqual(row.value.messages,cases.directions.value.messages);
    }
    assert.equal(cases.directory.wakes,1);
    assert.equal(cases.directory.value.rows[0].key,'sample');
    assert.equal(cases['hidden-no-grant'].wakes,0);
    for(const [name,error] of Object.entries({'hidden-no-grant':'chat-permission','blocked-tray':'window-in-tray',
            'stale-key':'chat-target',replaced:'gone'})) {
        assert.equal(cases[name].error,error,name);
        assert.equal(cases[name].reads,0,name);
        assert.equal(cases[name].value,null,name);
    }
    assert.equal(cases.suffix.switches,1);
    assert.equal(cases.exact.switches,0);
    for (const name of ['no-grant','string-grant','bool-grant','forged-grant']) {
        assert.equal(cases[name].error, 'chat-permission');
        assert.equal(cases[name].lookups, 0);
    }
    for (const name of ['ambiguous','duplicate-exact']) {
        assert.equal(cases[name].error,'chat-ambiguous');
        assert.equal(cases[name].switches,0);
    }
    for (const name of ['one-letter','wrong-id']) assert.equal(cases[name].error,'chat-target');
    for (const name of ['stale-rows','changed-title']) {
        assert.equal(cases[name].error,'chat-changed');
        assert.equal(cases[name].value,null);
    }
    assert.equal(cases['no-list'].error,'chat-list');
    assert.deepEqual(cases.empty.value.messages,[]);
    assert.deepEqual(cases.long.value.messages,[{text:12000}]);
    assert.equal(cases.long.value.truncated,true);
});

test('unavailable desktop support does not advertise a connection or fall back to the web', async t => {
    const f = windowsFixture(t);
    const unsupported = f.start(null);
    assert.notEqual(unsupported.view('alice','agent').windowsConnectVersion, 1);
    await assert.rejects(unsupported.request('alice','agent','connect-windows'));
    assert.equal(unsupported.view('alice','agent').status, '未绑定');
    assert.equal(f.webAccess(), 0);
});

test('native Windows helper rejects a nonexistent window before accessing UI Automation', {skip:process.platform !== 'win32'}, async () => {
    const {windowsWechat} = require('../src/core/wechatWindow.ts');
    // A null handle on this Node process never belongs to WeChat.
    const result = await windowsWechat.read({hwnd:'0', pid:process.pid, started:'0'});
    assert.match(result.status, /窗口已关闭或更换/);
    assert.equal(result.expired, true);
    assert.equal(result.rows, undefined);
});

test('a native picker deadline is reported separately from cancellation and permits a fresh attempt',
    {skip:process.platform !== 'win32'}, async t => {
    const {windowsWechat} = require('../src/core/wechatWindow.ts');
    const f = windowsFixture(t);
    const service = f.start(windowsWechat);
    const actions = [];
    let attempts = 0;
    t.mock.method(require('node:child_process'), 'execFile', (_exe, _args, options, callback) => ({
        stdin: {
            on() {},
            end(input) {
                const {request} = JSON.parse(input);
                actions.push(request.action);
                if (request.action === 'select') {
                    attempts++;
                    assert.ok(options.timeout > 0);
                    if (attempts === 1) {
                        callback(Object.assign(Error('child deadline'), {killed:true, signal:'SIGTERM'}), '');
                        return;
                    }
                    if (attempts === 2) {
                        callback(null, JSON.stringify({ok:false, error:'已取消本机微信窗口授权'}));
                        return;
                    }
                    callback(null, JSON.stringify({ok:true, value:firstWindow}));
                    return;
                }
                assert.equal(request.action, 'read');
                callback(null, JSON.stringify({ok:true, value:{status:'已连接', rows:[]}}));
            },
        },
    }));
    const connect = () => service.request('alice','agent','connect-windows');
    await assert.rejects(connect(), /超时/);
    assert.equal(service.view('alice','agent').status, '未绑定');
    await assert.rejects(connect(), /取消/);
    assert.equal(service.view('alice','agent').status, '未绑定');
    assert.deepEqual(actions, ['select','select']);
    assert.equal((await connect()).status, '已连接');
    assert.deepEqual(actions, ['select','select','select','read']);
});

test('the classic Windows tray expands once and rechecks the hidden WeChat window and unique icon',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const restore = wechatWindowScript.match(/^function Restore-TrayCandidate\b.*?^\}/ms)?.[0];
    const open = wechatWindowScript.match(/^function Open-ClassicWechatTray\b.*?^\}/ms)?.[0];
    const classic = wechatWindowScript.match(/^  static IntPtr ShellChild\(.*?^  public static int InvokeClassicWechat\(.*?^  \}/ms)?.[0];
    assert.ok(restore && open && classic);
    // Run the actual selection and toolbar lookup against a synthetic Explorer tree.
    // No native calls or desktop controls are available to the fixture.
    assert.doesNotMatch(classic, /DllImport/);
    const probe = `
$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System;
public class Toolbar {
  public int accChildCount = 2;
  readonly int window;
  readonly bool expanded;
  int reads;
  public Toolbar(IntPtr handle) { window = handle.ToInt32(); expanded = WxWindow.expanded; }
  public string get_accName(int id) {
    string scenario = WxWindow.scenario;
    if (window == 13 && WxWindow.hasOverflow && scenario != "duplicate" &&
        !(expanded && scenario == "duplicateAfter")) return "Other";
    // Expanding the flyout moves the icon to a new index. Cached toolbar items are stale.
    if (id != (window == 21 && expanded ? 1 : 2)) return "Other";
    if (scenario == "changed" && ++reads > 1) return "Other";
    if (scenario == "partial" || (scenario == "renamed" && expanded)) return "微信助手";
    return "微信";
  }
  public int get_accRole(int id) {
    return WxWindow.scenario == (window == 14 ? "wrongArrowRole" : "wrongRole") ? 0 : 43;
  }
  public int get_accState(int id) {
    if (window == 14) return WxWindow.scenario == "disabledArrow" ? 1 : WxWindow.scenario == "offscreenArrow" ? 0x10000 : 0;
    if (window == 21 && (!expanded || WxWindow.scenario == "hiddenIcon")) return 0x8000;
    return WxWindow.scenario == "disabled" ? 1 : 0;
  }
  public void accDoDefaultAction(int id) {
    WxWindow.actions += window + ":" + id + ";";
    if (window == 14 && id == 0) WxWindow.requested = true;
  }
}
public static class WxWindow {
  // Shell (10) -> tray (11) -> pager (12) -> toolbar (13), or tray -> chevron (14).
  // The overflow window (20) and its toolbar (21) already exist when collapsed.
  public static string scenario, actions;
  public static bool hasOverflow, requested, expanded;
  public static int waits;
  public static void Wait() {
    if (requested && ++waits >= 2 && scenario != "stuck") expanded = true;
  }
  public static IntPtr[] MainHandles(int pid,bool visible) {
    if (scenario == "multiProcess") return new [] {(IntPtr)(pid-6)};
    return scenario == "multiple" || scenario.StartsWith("pair") ? new [] {(IntPtr)2,(IntPtr)1} : new [] {(IntPtr)1};
  }
  public static string ClassName(IntPtr h) { return h == (IntPtr)10 ? "Shell_TrayWnd" : "Qt51514QWindowIcon"; }
  public static bool IsWindowVisible(IntPtr h) {
    if (h == (IntPtr)1 || h == (IntPtr)2) return scenario == "visible" || (requested && scenario == "becameVisible");
    if (h == (IntPtr)14) return scenario != "hiddenArrow";
    if (h == (IntPtr)20) return expanded;
    if (h == (IntPtr)21) return expanded && scenario != "hiddenBar";
    return true;
  }
  public static string WindowText(IntPtr h) {
    if (h == (IntPtr)2 && scenario != "multiple") return "Weixin";
    if (scenario == "pairMismatch" || (scenario == "pairChanged" && requested)) return "WeChat";
    return scenario == "wrongTitle" ? "Other" : "微信";
  }
  static int WindowProcess(IntPtr h) {
    if (scenario == "foreign" && h == (IntPtr)13 || scenario == "foreignArrow" && h == (IntPtr)14 ||
        scenario == "foreignOverflow" && h == (IntPtr)20 || scenario == "newShell" && requested) return 9;
    return 8;
  }
  static int GetDlgCtrlID(IntPtr h) { return h == (IntPtr)14 && scenario != "wrongArrowId" ? 1502 : 1; }
  static IntPtr FindWindow(string cls,IntPtr title) {
    return hasOverflow && cls == "NotifyIconOverflowWindow" ? (IntPtr)20 : IntPtr.Zero;
  }
  static IntPtr FindWindowEx(IntPtr parent,IntPtr after,string cls,string title) {
    int p = parent.ToInt32();
    if (p == 11 && cls == "Button" && scenario != "missingArrow") return (IntPtr)14;
    if ((p == 10 && cls == "TrayNotifyWnd") || (p == 11 && cls == "SysPager") ||
        ((p == 12 || p == 20) && cls == "ToolbarWindow32")) return (IntPtr)(p+1);
    return IntPtr.Zero;
  }
  static int AccessibleObjectFromWindow(IntPtr bar,uint obj,ref Guid iid,out Toolbar items) {
    items = new Toolbar(bar); return obj == 0xfffffffc ? 0 : -1;
  }
  ${classic.replaceAll("Accessibility.IAccessible", "Toolbar")}
}
'@
function Get-WechatWindowProcesses { @{Id=7}; if ($case -eq 'multiProcess') { @{Id=8} } }
function Is-Official { $case -ne 'unsigned' }
function Get-Identity($proc,$handle) { @{hwnd=$handle;pid=$proc.Id;started='1'} }
function Resolve-Grant($grant) {
    if ($case -eq 'stale' -or ($case -eq 'newIdentity' -and [WxWindow]::requested)) { return }
    $grant.hwnd
}
function Get-ShellTrayRoot { @{Current=@{NativeWindowHandle=10;ProcessId=8}} }
function Assert-WechatKeyboardIdle {}
function Open-WechatTrayWindow { $script:usedUIA=$true; return $false }
function Start-Sleep([int]$Milliseconds) { [WxWindow]::Wait() }
${open}
${restore.replace('[Environment]::OSVersion.Version.Build', '$build')}
$direct='classic','modern','multiple','unsigned','stale','visible','wrongTitle','foreign','partial','changed','wrongRole','disabled'
$overflow='collapsed','expanded','stuck','duplicate','duplicateAfter','renamed','newIdentity','becameVisible',
    'pairCollapsed','pairChanged','pairMismatch','pairModern','multiProcess',
    'newShell','foreignOverflow','hiddenBar','hiddenIcon','wrongArrowId','wrongArrowRole','disabledArrow',
    'hiddenArrow','offscreenArrow','foreignArrow','missingArrow'
$cases=foreach ($case in ($direct + $overflow)) {
    $build=if ($case -in 'modern','pairModern') { 22631 } else { 19045 }
    [WxWindow]::scenario=$case; [WxWindow]::actions=''; $script:usedUIA=$false
    [WxWindow]::hasOverflow=$case -in $overflow; [WxWindow]::expanded=$case -eq 'expanded'
    [WxWindow]::requested=$false; [WxWindow]::waits=0
    $restored=Restore-TrayCandidate
    @{name=$case; restored=$restored; actions=[WxWindow]::actions; uia=$script:usedUIA}
}
ConvertTo-Json -InputObject @($cases) -Compress
`;
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const shell = path.join(process.env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    const rows = JSON.parse(require('node:child_process').execFileSync(shell, ['-NoProfile','-NonInteractive','-Command',bootstrap],
        {input:probe, encoding:'utf8', timeout:15000, windowsHide:true}));
    const success = {classic:'13:2;', expanded:'21:1;', collapsed:'14:0;21:1;', pairCollapsed:'14:0;21:1;'};
    const expandOnly = ['stuck','duplicateAfter','renamed','newIdentity','becameVisible','newShell','hiddenBar','hiddenIcon','pairChanged'];
    for (const row of rows) {
        assert.equal(row.actions, success[row.name] ?? (expandOnly.includes(row.name) ? '14:0;' : ''), row.name);
        assert.equal(row.restored, !!success[row.name], row.name);
        const ambiguous = ['multiple','pairChanged','pairMismatch','pairModern','multiProcess'];
        assert.equal(row.uia, !success[row.name] && row.name !== 'unsigned' && !ambiguous.includes(row.name), row.name);
    }
});

test('the Windows picker reveals itself, waits for WeChat without refocusing, and reports cancellation or timeout',
    {skip:process.platform !== 'win32'}, () => {
    const {wechatWindowScript} = require('../src/core/wechatWindowScript.ts');
    const picker = wechatWindowScript.match(/^function Select-Grant\(.*?^\}/ms)?.[0];
    assert.ok(picker?.includes('$form.ShowDialog()'));
    const hiddenPicker = picker.replace('$form.ShowDialog()', '(Invoke-FixtureDialog $form $timer $scanTimer)');
    assert.doesNotMatch(hiddenPicker, /\.Show(?:Dialog)?\s*\(/i);
    const dispatch = wechatWindowScript.slice(wechatWindowScript.lastIndexOf('\ntry {'));
    // Run the shipped WinForms handlers against a synthetic Win32 boundary. No user window,
    // candidate enumeration or chat control is accessible in this test.
    const probe = `
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
class WxWindow {
    static [int]$shows
    static [int]$foregroundRequests
    static [bool]$blocked
    static [bool]$flashed
    static [bool] ShowWindow([IntPtr]$handle,[int]$cmd) { [WxWindow]::shows++; return $false }
    static [bool] IsWindowVisible([IntPtr]$handle) { return ![WxWindow]::blocked -and [WxWindow]::shows -ge 2 }
    static [bool] SetForegroundWindow([IntPtr]$handle) { [WxWindow]::foregroundRequests++; return $false }
    static [bool] FlashWindow([IntPtr]$handle,[bool]$invert) { [WxWindow]::flashed=$true; return $true }
}
function Get-Candidates {
    $script:scans++
    if (!([WxWindow]::IsWindowVisible([IntPtr]::Zero))) { throw 'premature candidate scan' }
    if ($scenario -eq 'missing') { return }
    if ($scenario -in 'late','woken' -and $script:scans -lt 3) { return }
    if ($scenario -eq 'late') { @{pid=2; hwnd='1'} }
    @{pid=1; hwnd='0'}
}
function Restore-TrayCandidate { $script:wakeAttempts++; return $scenario -eq 'woken' }
function Resolve-Grant($grant) { return !$script:gone -and $grant.pid -eq 1 -and $grant.hwnd -eq '0' }
function Wait-InboxConsentIdle {
    if ($scenario -like 'grant-local-busy*') {
        $script:gone=$scenario -eq 'grant-local-busy-gone'
        throw 'scan-user'
    }
}
function Get-InboxIdentity($grant,$interactive,[bool]$localHistory) {
    if (!$interactive) { throw 'unexpected background account check' }
    $script:probed=$true
    if ($scenario -eq 'grant-local-interrupted') { throw 'scan-user' }
    $script:strict=$localHistory
    $grant.ocrAccount='wxid_fixture'; $grant.ocrInboxVersion=1; $grant.ocrAvatar='fixture'
    $grant.chatReadVersion=1; $grant.history=$true
    return $grant
}
function Invoke-FixtureDialog($form,$timer,$scanTimer) {
    $script:taskbar=$form.ShowInTaskbar
    $script:defaultButton=[string]$form.AcceptButton.DialogResult
    $form | Add-Member -MemberType ScriptMethod -Name Activate -Value { $script:activations++ } -Force
    $onTick=$timer.GetType().GetMethod('OnTick',[Reflection.BindingFlags]'Instance,NonPublic')
    $fixtureAllow=$form.Controls | Where-Object { $_ -is [Windows.Forms.Button] -and $_.DialogResult -eq 'OK' }
    $fixtureCombo=$form.Controls | Where-Object { $_ -is [Windows.Forms.ComboBox] }
    $fixtureLabel=$form.Controls | Where-Object { $_ -is [Windows.Forms.Label] } | Select-Object -First 1
    $onTick.Invoke($scanTimer,@([EventArgs]::Empty))
    if ($scenario -in 'late','missing','woken') {
        $script:waitingText=$fixtureLabel.Text
        $script:waitingForWindow=(!$form.IsDisposed -and $scanTimer.Enabled -and !$fixtureAllow.Enabled)
        for ($i=0; $i -lt 2 -and $scanTimer.Enabled; $i++) {
            $onTick.Invoke($scanTimer,@([EventArgs]::Empty))
        }
        $script:available=$fixtureCombo.Items.Count
        $script:needsSelection=(!$fixtureAllow.Enabled -and $fixtureCombo.SelectedIndex -lt 0)
        $script:preselected=($fixtureAllow.Enabled -and $fixtureCombo.SelectedIndex -eq 0 -and !$scanTimer.Enabled)
        if ($fixtureCombo.Items.Count -gt 1) { $fixtureCombo.SelectedIndex=1; $script:canApprove=$fixtureAllow.Enabled }
    }
    if ($request.offerUnified -and $request.offerTargetDraft) {
        $options=@($form.Controls | Where-Object { $_ -is [Windows.Forms.CheckBox] })
        $expected='AllowSessionSend','AllowChatRead','AllowHistory','AllowImagePreview','AllowTargetDraft','AllowOcrFallback','AllowLocalHistory'
        $script:allDefault=$options.Count -eq 7 -and @($options.Text | Sort-Object -Unique).Count -eq 7 -and
            !@(Compare-Object $expected $options.Name).Count -and !@($options | Where-Object { !$_.Checked -or !$_.Enabled }).Count
    }
    if ($scenario -in 'timeout','missing') {
        $onTick.Invoke($timer,@([EventArgs]::Empty))
    }
    if ($scenario -like 'grant-*') {
        $option=$form.Controls['AllowSessionSend']
        $chat=$form.Controls['AllowChatRead']
        $script:hasChat=$null -ne $chat
        $script:initialChat=$script:hasChat -and $chat.Checked
        $images=$form.Controls['AllowImagePreview']
        $script:hasImages=$null -ne $images
        $history=$form.Controls['AllowHistory']
        $script:hasHistory=$null -ne $history
        if ($images -and (!$images.Checked -or !$chat.Checked)) { throw 'both read options should start checked' }
        $localBox=$form.Controls['AllowLocalHistory']
        if ($scenario -like 'grant-local-*') {
            if (!$localBox -or !$localBox.Checked -or !$localBox.Enabled) { throw 'local history must start checked' }
            if ($scenario -eq 'grant-local-unchecked') { $localBox.Checked=$false }
            if ($scenario -eq 'grant-local-chat-off') { $chat.Checked=$false }
            if ($scenario -eq 'grant-local-history-off') { $history.Checked=$false }
            if ($scenario -like '*-off') {
                $fallbackBox=$form.Controls['AllowOcrFallback']
                if ($localBox.Enabled -or $localBox.Checked -or $fallbackBox.Enabled -or $fallbackBox.Checked) { throw 'dependent access still enabled' }
                if ($images.Checked -ne $chat.Checked -or $images.Enabled -ne $chat.Checked) { throw 'invalid image access' }
            }
            if ($scenario -eq 'grant-local-only') { $form.Controls['AllowOcrFallback'].Checked=$false }
        } elseif ($localBox) { throw 'unexpected local history control' }
        if ($history -and $scenario -eq 'grant-chat') { $history.Checked=$false }
        if ($images -and $scenario -eq 'grant-chat') { $images.Checked=$false }
        if ($chat -and $scenario -eq 'grant-default') { $chat.Checked=$false }
        if ($images -and !$chat.Checked -and $images.Enabled) { throw 'preview must follow chat read consent' }
        if ($history -and !$chat.Checked -and $history.Enabled) { throw 'history must follow chat read consent' }
        $script:hasOption=$null -ne $option
        $script:initiallyChecked=$script:hasOption -and $option.Checked
        if ($scenario -eq 'grant-target') {
            $target=$form.Controls['AllowTargetDraft']
            if(!$target -or $target.Checked -or $option.Checked){throw 'unexpected permission'}
            $target.Checked=$true
        }
        if ($scenario -eq 'grant-default') { $option.Checked=$false }
        return [Windows.Forms.DialogResult]::OK
    }
    return [Windows.Forms.DialogResult]::Cancel
}
${hiddenPicker}
$cases=foreach ($scenario in 'cancel','timeout','hidden','late','missing','woken','grant-legacy','grant-default','grant-session','grant-invalid','grant-chat','grant-target',
    'grant-local-unchecked','grant-local-only','grant-local-history-off','grant-local-chat-off','grant-local-ocr','grant-local-fallback','grant-local-reconnect',
    'grant-local-busy','grant-local-busy-gone','grant-local-busy-ocr','grant-local-busy-saved','grant-local-busy-legacy','grant-local-interrupted') {
    $script:gone=$false
    $request=@{action='select';persona='fixture'}
    if ($scenario -in 'grant-default','grant-session') { $request.offerSessionSend=$true }
    if ($scenario -eq 'grant-target') { $request.offerSessionSend=$true;$request.offerTargetDraft=$true }
    if ($scenario -in 'grant-default','grant-session','grant-chat') { $request.offerChatRead=$true }
    if ($scenario -in 'grant-default','grant-session','grant-invalid','grant-chat') { $request.offerImagePreview=$true }
    if ($scenario -in 'grant-default','grant-session','grant-invalid','grant-chat') { $request.offerHistory=$true }
    if ($scenario -eq 'grant-invalid') { $request.offerSessionSend='true'; $request.sendMode='session'; $request.offerChatRead='true'; $request.chatReadVersion=1 }
    if ($scenario -like 'grant-local-*' -or $scenario -in 'cancel','timeout') {
        $request.offerChatRead=$true; $request.offerHistory=$true; $request.offerLocalHistory=$true
        if ($scenario -ne 'grant-local-busy-legacy') { $request.allowVisibleOnly=$true }
        if ($scenario -in 'grant-local-reconnect','grant-local-busy-saved') { $request.savedInboxScope='fixture' }
        if ($scenario -in 'grant-local-ocr','grant-local-busy-ocr') { $request.offerOcrInbox=$true }
        else { $request.offerUnified=$true; $request.offerOcrFallback=$true; $request.offerImagePreview=$true }
        if ($scenario -in 'cancel','timeout','grant-local-fallback','grant-local-reconnect','grant-local-busy') {
            $request.offerSessionSend=$true; $request.offerTargetDraft=$true; $request.offerChatMedia=$true
        }
    }
    if ($scenario -eq 'grant-invalid') { $request.offerLocalHistory=$true }
    if ($scenario -eq 'grant-session') { $request.offerLocalHistory='true' }
    $script:probed=$false; $script:strict=$false; $script:allDefault=$false
    $script:scans=0; $script:activations=0; $script:wakeAttempts=0
    $script:canApprove=$false
    [WxWindow]::foregroundRequests=0
    [WxWindow]::shows=0; [WxWindow]::flashed=$false; [WxWindow]::blocked=$scenario -eq 'hidden'
    $packet=& { ${dispatch} } | ConvertFrom-Json
    @{name=$scenario; ok=$packet.ok; error=$packet.error; taskbar=$script:taskbar; defaultButton=$script:defaultButton;
      wakeAttempts=$script:wakeAttempts; preselected=$script:preselected;
      scans=$script:scans; flashed=[WxWindow]::flashed; shows=[WxWindow]::shows;
      activations=$script:activations; foregroundRequests=[WxWindow]::foregroundRequests;
      waitingText=$script:waitingText; waitingForWindow=$script:waitingForWindow; available=$script:available;
      needsSelection=$script:needsSelection; canApprove=$script:canApprove; hasOption=$script:hasOption;
      initiallyChecked=$script:initiallyChecked; sendMode=$packet.value.sendMode; hasChat=$script:hasChat; initialChat=$script:initialChat;
      chatVersion=$packet.value.chatReadVersion; targetVersion=$packet.value.targetDraftVersion; hasImages=$script:hasImages; images=$packet.value.imagePreview;
      hasHistory=$script:hasHistory; history=$packet.value.history; probed=$script:probed; strict=$script:strict; allDefault=$script:allDefault
      localAccess=($packet.value.localHistoryAccount -ceq 'wxid_fixture'); fallback=$packet.value.ocrFallback
      deferred=$packet.value.localHistoryDeferred
      ocr=($packet.value.ocrInboxVersion -eq 1); hasProfile=!!($packet.value.ocrAccount -or $packet.value.ocrAvatar)}
}
ConvertTo-Json -InputObject @($cases) -Compress
`;
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    const shell = path.join(process.env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    const {execFileSync} = require('node:child_process');
    const result = JSON.parse(execFileSync(shell, ['-NoProfile','-NonInteractive','-STA','-Command',bootstrap],
        {input:probe, encoding:'utf8', timeout:15000, windowsHide:true}));
    assert.match(result[0].error, /取消/);
    assert.match(result[1].error, /超时/);
    assert.match(result[2].error, /桌面.*授权窗口|授权窗口.*桌面/);
    const late = result[3];
    assert.equal(late.waitingForWindow, true, 'an empty first scan must leave the picker open and retryable');
    assert.match(late.waitingText, /微信/);
    assert.match(late.waitingText, /打开|显示|还原/);
    assert.equal(late.scans, 3);
    assert.equal(late.available, 2);
    assert.equal(late.needsSelection, true);
    assert.equal(late.canApprove, true);
    assert.match(late.error, /取消/);
    assert.equal(late.activations, 1);
    assert.equal(late.foregroundRequests, 1);
    assert.equal(late.shows, result[0].shows);
    const missing = result[4];
    assert.equal(missing.waitingForWindow, true);
    assert.equal(missing.scans, 3);
    assert.equal(missing.available, 0);
    assert.equal(missing.canApprove, false);
    assert.match(missing.error, /微信.*超时/);
    assert.match(missing.error, /任务栏|系统托盘/);
    const woken = result[5];
    assert.equal(woken.waitingForWindow, true);
    assert.match(woken.waitingText, /唤醒/);
    assert.equal(woken.scans, 3);
    assert.equal(woken.available, 1);
    assert.equal(woken.preselected, true);
    assert.equal(woken.activations, 1);
    assert.equal(woken.foregroundRequests, 1);
    assert.match(woken.error, /取消/);
    const selections = result.slice(6,11);
    assert.equal(result[11].targetVersion,1);
    assert.equal(result[11].sendMode,'confirm');
    assert.ok(selections.every(r=>!r.targetVersion));
    for (const row of selections) assert.ok(row.ok, JSON.stringify(row));
    assert.deepEqual(selections.map(row => row.hasOption), [false,true,true,false,false]);
    assert.deepEqual(selections.map(row => row.initiallyChecked), [false,true,true,false,false]);
    assert.deepEqual(selections.map(row => row.sendMode), [null,'confirm','session',null,null]);
    assert.deepEqual(selections.map(row => row.hasChat), [false,true,true,false,true]);
    assert.deepEqual(selections.map(row => row.initialChat), [false,true,true,false,true]);
    assert.deepEqual(selections.map(row => row.chatVersion), [null,null,1,null,1]);
    assert.deepEqual(selections.map(row => row.hasImages), [false,true,true,false,true]);
    assert.deepEqual(selections.map(row => row.images), [null,null,true,null,null]);
    assert.deepEqual(selections.map(row => row.hasHistory), [false,true,true,false,true]);
    assert.deepEqual(selections.map(row => row.history), [null,null,true,null,null]);
    const [busy,gone,ocr,saved,legacy,interrupted] = result.splice(19);
    assert.ok(busy.ok && busy.deferred && !busy.probed && !busy.localAccess && !busy.hasProfile && !busy.ocr);
    assert.ok(busy.history && busy.images && busy.fallback && busy.sendMode==='session' && busy.targetVersion===1);
    for (const row of [gone,ocr,saved,legacy,interrupted]) {
        assert.ok(!row.ok && !row.deferred && !row.localAccess, row.name);
        assert.equal(row.probed, row===interrupted);
        if (row!==gone) assert.match(row.error,/键鼠操作/);
    }
    const local = result.slice(12);
    for (const key of ['localAccess','probed','strict']) {
        assert.deepEqual(local.map(row => row[key]), [false,true,false,false,true,true,true], key);
        assert.ok(result.slice(0,12).every(row => !row[key]), 'legacy picker must not request offline access');
    }
    assert.deepEqual(local.map(row => row.fallback), [true,null,null,null,null,true,true]);
    for (const key of ['ocr','hasProfile']) {
        assert.deepEqual(local.map(row => row[key]), [false,false,false,false,true,false,false], key);
    }
    assert.ok(local.slice(0,5).every(row => !row.sendMode && !row.targetVersion));
    for (const row of [...result.slice(0,2), ...local.slice(-2)]) {
        assert.equal(row.allDefault, true, 'seven distinct permissions should start selected for ' + row.name);
        if (row.ok) {
            assert.equal(row.sendMode, 'session');
            assert.equal(row.targetVersion, 1);
            assert.equal(row.images, true);
            assert.equal(row.chatVersion, 1);
            assert.equal(row.history, true);
        } else {
            assert.ok(!row.probed && !row.localAccess && !row.sendMode && !row.targetVersion);
        }
    }
    for (const [index, response] of result.entries()) {
        assert.equal(response.ok, index >= 6, response.error);
        assert.equal(response.wakeAttempts, ['late','missing','woken'].includes(response.name) ? 1 : 0, response.name);
        assert.equal(response.taskbar, true);
        assert.equal(response.defaultButton, 'Cancel');
        assert.equal(response.scans > 0, index !== 2);
        assert.equal(response.flashed, index !== 2);
    }
});
