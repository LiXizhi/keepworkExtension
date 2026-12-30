$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
# No Win32 imports or UI Automation providers. Window transitions, clocks and
# all pixels are simulated in this process.
Add-Type -ReferencedAssemblies System.Drawing.dll -TypeDefinition @'
using System;
using System.Drawing;
public static class WxWindow {
    public static IntPtr main=(IntPtr)8, client=(IntPtr)99, front, view;
    public static int clicked, closed, renders, activated;
    public static uint tick;
    public static string mode, photo;
    public static void Reset(string scenario) {
        mode=scenario; front=client; tick=501; clicked=closed=renders=activated=0;
        view=mode=="busy" ? (IntPtr)(-1) : IntPtr.Zero;
    }
    public static uint InputTick(){return tick;}
    public static IntPtr GetForegroundWindow(){return front;}
    public static bool IsWindowVisible(IntPtr h){return h==main;}
    public static bool IsIconic(IntPtr h){return mode=="minimized";}
    public static IntPtr[] ProcessWindows(int pid){return new []{main,(IntPtr)123};}
    public static void ActivateWindow(IntPtr h,IntPtr old){
        if (front!=old || tick!=501)throw new Exception("focus after user input");
        front=h; activated++;
    }
    public static IntPtr PhotoViewer(IntPtr h,int pid){return view;}
    public static string BubbleDirection(IntPtr h,int l,int t,int r,int b){return "incoming";}
    public static string ImagePreview(IntPtr h,int l,int t,int r,int b,string side,out Rectangle target){
        target=new Rectangle(l+64,t+4,100,60);
        return mode=="duplicate" ? "preview1" : "preview"+t/100;
    }
    public static int ClickPhoto(IntPtr h,int pid,int x,int y,uint expected){
        if (front!=main || h!=main || pid!=7 || tick!=expected || view!=IntPtr.Zero || x!=124 || y%100!=34)return -1;
        clicked++; photo="preview"+(y/100);
        view=front=mode=="existing" ? (IntPtr)123 : (IntPtr)(200+clicked);
        return 1;
    }
    public static string[] OpenViewerCopy(IntPtr h,int pid,string[] previews,IntPtr expected) {
        renders++;
        if (previews.Length!=2 || previews[0]!=photo || expected!=view)throw new Exception("wrong candidate");
        if (mode=="move" && renders==2)tick++;
        if (mode=="replace" && renders==1)view=front=(IntPtr)444;
        if (mode=="switch" && renders==1)front=client;
        if (mode=="timeout")return null;
        string index=mode=="mismatch" && clicked==2 ? "1" : "0";
        string data=mode=="limit" ? new string('x',4*1024*1024) : "render-"+photo;
        if (mode=="loading" && renders==1)data="transient";
        return new[]{index,data};
    }
    public static bool CloseFetchedViewer(IntPtr h,int pid,IntPtr expected,uint serial) {
        if (view!=expected || front!=view || serial!=tick || pid!=7 || h!=main)return false;
        closed++; view=IntPtr.Zero;front=main;
        return true;
    }
}
'@
# NATIVE_FETCH_FUNCTIONS
function Start-Sleep {
    if ([WxWindow]::mode -eq 'timeout') { $batch.until=[DateTime]::UtcNow.AddSeconds(-1) }
}
function Resolve-Grant {return [WxWindow]::main}
function Assert-WechatKeyboardIdle {}
function Assert-WxTarget($packet,$locate) {if ($locate -or $packet.rowKey -cne 'row') {throw 'chat-target'}}
function Assert-WxSelected($packet) {
    if ($packet.recipient -cne 'fixture' -or $packet.rowKey -cne 'row' -or
        ([WxWindow]::mode -eq 'changed' -and [WxWindow]::renders)) {throw 'chat-target'}
}
function Assert-WxHistoryList($packet,$list) {Assert-WxSelected $packet}
function Get-SendRoot {return 'root'}
function Find-ChatTranscript {return 'list'}
function Get-ChatBubbles {
    if ([WxWindow]::mode -like 'seek*' -and !$script:located) { return }
    if ([WxWindow]::mode -eq 'seek' -and [WxWindow]::clicked -eq 1 -and $script:olderPages -lt 2) { return }
    foreach ($i in 1,2) { @{id="row$i";isImage=$true;rect=[Drawing.Rectangle]::new(10,$i*100,300,80)} }
}
function New-WxHistoryGuard {
    $check=[pscustomobject]@{ExpectedInput=$null}
    $check | Add-Member ScriptMethod Changed {return $this.ExpectedInput -ne [WxWindow]::tick}
    return @{input=$check}
}
function Get-WxHistoryPage {
    if ([WxWindow]::mode -eq 'seek-slow') {
        return @{mark='newest';area=@{Height=550};rows=@(@{kind='mmui::ChatTextItemView';top=0;message=@{}})}
    }
    if ([WxWindow]::mode -like 'seek-edge*') {
        $end=if([WxWindow]::mode -eq 'seek-edge'){130}else{390}
        return @{mark='newest';area=@{Height=550};rows=@(@{kind='mmui::ChatImageItemView';partial=@{text='[image]'};top=-100;bottom=$end})}
    }
    return @{mark='newest';area=@{Height=400};rows=@(@{kind='mmui::ChatImageItemView';message=@{}})}
}
function Move-WxHistoryPage($packet,$list,$page,[int]$direction,$guard) {
    if ($guard.input.ExpectedInput -ne 501 -or !$guard.until) {throw 'missing batch limits'}
    if ($direction -gt 0) {
        if ([WxWindow]::clicked) {throw 'replayed the chat after locating the first image'}
        return $page
    }
    $script:olderPages++
    if ([WxWindow]::mode -eq 'seek-slow') {
        if ($script:olderPages -eq 1) {
            if ($guard.repeat -ne 3) {throw 'first page must start conservatively'}
            return @{mark='middle';area=$page.area;rows=@(@{kind='mmui::ChatTextItemView';top=120;message=@{}})}
        }
        if ($guard.repeat -ne 5) {throw 'slow wheel travel was not accounted for'}
        $script:located=$true
        return @{mark='older';area=$page.area;rows=@(@{kind='mmui::ChatImageItemView';top=320;message=@{}})}
    }
    if ([WxWindow]::mode -like 'seek-edge*') {
        $script:edgeStep=$guard.repeat
        $script:located=$true
        return @{mark='older';area=$page.area;rows=@(@{kind='mmui::ChatImageItemView';message=@{}})}
    }
    if ([WxWindow]::mode -eq 'seek-input') {[WxWindow]::tick++}
    $script:located=$true
    return @{mark='older';area=$page.area;rows=$page.rows}
}
function Get-WxHistoryOverlap {return 1}
$keys=@(1,2 | ForEach-Object {Get-WechatNoticeKey 'image-preview' 'incoming' "preview$_"})
function New-Packet {
    return @{action='fetch-images';window=@{pid=7;chatReadVersion=1;imagePreview=$true};recipient='fixture';rowKey='row';imageKeys=$keys}
}
foreach ($case in 'permission','background','wrong','stale','empty','oneString','badKey','sameKey','seven','minimized') {
    [WxWindow]::Reset($case)
    $packet=New-Packet
    switch ($case) {
        'permission' { $packet.window.imagePreview=$false }
        'background' { $packet.background=$true }
        'wrong' { $packet.recipient='other' }
        'stale' { $packet.rowKey='stale' }
        'empty' { $packet.imageKeys=@() }
        'oneString' { $packet.imageKeys=$keys[0] }
        'badKey' { $packet.imageKeys=@($keys[0],'bad') }
        'sameKey' { $packet.imageKeys=@($keys[0],$keys[0]) }
        'seven' { $packet.imageKeys=@($keys[0])*7 }
    }
    try { $null=Get-WxImageCopies $packet; throw "accepted invalid $case" }
    catch { if ($_.Exception.Message -notin 'chat-permission','chat-target','chat-foreground') { throw } }
    if ([WxWindow]::activated -or [WxWindow]::clicked) {throw "touched $case"}
}
# If Keepwork lost focus during the read, only continue inside WeChat.
# Never raise a background window over an unrelated foreground app.
[WxWindow]::Reset('other-app')
$packet=New-Packet
$packet.requireWechatForeground=$true
$out=Get-WxImageCopies $packet
if ($out.reason -ne 'interrupted' -or $out.copies.Count -or [WxWindow]::activated -or [WxWindow]::clicked) {throw 'stole foreground'}
[WxWindow]::Reset('wechat-front')
[WxWindow]::front=[WxWindow]::main
$out=Get-WxImageCopies $packet
if ($out.copies.Count -ne 2 -or [WxWindow]::activated -or [WxWindow]::closed -ne 2) {throw 'missed foreground photos'}
foreach ($case in 'batch','single','loading','busy','duplicate','existing','changed','move','switch','replace','timeout','mismatch','limit','seek','seek-input','seek-edge','seek-edge-large','seek-slow') {
    [WxWindow]::Reset($case)
    $packet=New-Packet
    if ($case -like 'seek*') { $script:located=$false; $script:olderPages=0; $packet.window.history=$true }
    if ($case -eq 'single') { $packet.imageKeys=@($keys[1]) }
    $out=Get-WxImageCopies $packet
    if (!$out.verified -or $out.recipient -cne 'fixture' -or $out.copies -isnot [array]) {throw "packet $case"}
    $count=0; $clicked=1; $closed=0; $reason='unverified'
    switch ($case) {
        'busy' { $clicked=0; $reason='busy'; if ([WxWindow]::activated) {throw 'activated occupied viewer'} }
        'duplicate' { $clicked=0 }
        'changed' { $reason='changed' }
        'timeout' { $reason='timeout' }
        'seek-input' { $clicked=0; $reason='interrupted' }
        {$_ -in 'move','switch','replace'} { $reason='interrupted' }
        'mismatch' { $clicked=2; $count=$closed=1 }
        'limit' { $clicked=$closed=2; $count=1; $reason='limit' }
        {$_ -in 'batch','loading','single','seek','seek-edge','seek-edge-large','seek-slow'} {
            if ($case -eq 'seek-edge' -and $script:edgeStep -ne 2) {throw 'unnecessary single-step seek'}
            if ($case -eq 'seek-edge-large' -and $script:edgeStep -ne 1) {throw 'skipped partial image'}
            $count=$closed=$clicked=$packet.imageKeys.Count; $reason=$null
            if ([WxWindow]::front -ne [WxWindow]::client -or [WxWindow]::activated -ne 2) {throw "focus $case"}
            foreach ($i in 0..($count-1)) {
                $n=1+[array]::IndexOf($keys,$packet.imageKeys[$i])
                if ($out.copies[$i].key -cne $packet.imageKeys[$i] -or $out.copies[$i].url -cne "render-preview$n") {throw "incorrect image $case"}
            }
        }
    }
    if ($out.reason -cne $reason -or $out.copies.Count -ne $count -or [WxWindow]::clicked -ne $clicked -or [WxWindow]::closed -ne $closed) {
        throw "$case $($out.reason) copies=$($out.copies.Count) clicked=$([WxWindow]::clicked) closed=$([WxWindow]::closed)"
    }
}
'copies pass'
