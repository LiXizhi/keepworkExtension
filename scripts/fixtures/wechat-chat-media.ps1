$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing,UIAutomationClient,UIAutomationTypes,WindowsBase
Add-Type -ReferencedAssemblies System.Drawing.dll -TypeDefinition @'
using System.Drawing;
public static class WxWindow {
    public static int clicks=0, captures=0;
    public static int GetForegroundWindow(){return 8;}
    public static int InputTick(){return 100;}
    public static string[] frames;
    public static int samples=0;
    public static string HistoryImagePreview(int h,int l,int t,int r,int b,string side){
        return t==140 && frames!=null ? frames[samples++ % frames.Length] : "jpeg";
    }
    public static string BubbleDirection(int h,int l,int t,int r,int b){return t<140?"incoming":"outgoing";}
    public static string[] HistoryBubbleSlots(int h,int[] slots,string[] photos) {
        string[] sides=new string[photos.Length];
        for(int i=0;i<sides.Length;i++){
            sides[i]=slots[i*4+1]<140?"incoming":"outgoing";
            photos[i]="png-"+sides[i];
        }
        return sides;
    }
    public static string ImagePreview(int h,int l,int t,int r,int b,string side,out Rectangle target) {
        captures++;
        target=new Rectangle(l+64,t+4,100,60);
        return "jpeg";
    }
    public static int ClickVerifiedClient(int h,int pid,int x,int y) {
        if(h!=8 || pid!=7 || x!=124 || y!=54)return -1;
        clicks++;
        return 1;
    }
}
'@
# NATIVE_MEDIA_FUNCTIONS
function Get-WxPage {
    # The actual directory UIA provider has no usable page in the tray.
    if (!$script:awake) { throw 'chat-foreground' }
    return @{rows=$script:visible}
}
function Read-WxDirectory {throw 'must not navigate'}
function Assert-WxSelected($packet) {
    if ($packet.recipient -cne 'fixture' -or $packet.rowKey -cne $script:selected) {throw 'chat-target'}
}
function Assert-WxHistoryList($packet,$list) {Assert-WxSelected $packet}
function Assert-WechatKeyboardIdle {}
function Enter-SendWindow { $script:awake=$true }
function Get-SendRoot {return 'root'}
function Find-ChatTranscript {return $fixtureList}
function Resolve-Grant {return 8}
function Property-Is {return 'mock'}
function Get-ChatBubbles($list,$processId) {
    if ($case -eq 'seek' -and !$script:located) { return }
    $offset=if ($case -eq 'moved' -and [WxWindow]::captures) {5} else {0}
    $row=@{id='first';isImage=$true;rect=[Windows.Rect]::new(10,(20+$offset),300,80)}
    $row
    if ($case -eq 'duplicate') {$row}
}
$packet=@{action='read-chat';window=@{pid=7;chatReadVersion=1;imagePreview=$true};recipient='fixture';rowKey='row';includeImagePreviews=$true;includeChatMedia=$true}
$list=[pscustomobject]@{Current=@{BoundingRectangle=[Windows.Rect]::new(0,0,400,270)}}
$list | Add-Member ScriptMethod FindAll {
    foreach ($y in 20,80,140,200) {
        $item=[pscustomobject]@{id=$y;Current=@{ProcessId=7;ClassName='mmui::ChatTextItemView';Name='sample';
            AutomationId='chat_bubble_item_view';BoundingRectangle=[Windows.Rect]::new(10,$y,300,60)}}
        $item | Add-Member ScriptMethod GetRuntimeId {return $this.id}
        if ($y -eq 80) {$item.Current.ClassName='mmui::ChatImageItemView'}
        if ($y -eq 200 -and $script:video) {
            $item.Current.ClassName='mmui::ChatBubbleReferItemView'
            $item.Current.Name='视频 0:20'
        }
        if ($y -eq 140 -and [WxWindow]::frames) {
            $item.Current.ClassName='mmui::ChatBubbleReferItemView'
            $item.Current.Name=if ($script:namedSticker) { '动画表情 [示例]' } else { '动画表情' }
            $script:sticker=$item
        }
        $item
    }
}
$fixtureList=$list
$script:selected='row'
$script:visible=@(@{name='fixture';key=$script:selected})
$script:awake=$true
$page=Get-WxHistoryPage $packet $list
$result=@{messages=@($page.rows | ForEach-Object {$_.message})}
Add-WxChatAvatars $result $true
if ($result.avatarPreviews.Count -ne 2 -or $result.messages[0].avatarIndex -ne 1 -or $result.messages[1].avatarIndex -ne 1 -or
    $result.messages[2].avatarIndex -ne 0 -or $result.avatarPreviews[0] -cne 'png-outgoing' -or
    ($result | ConvertTo-Json -Depth 6) -match 'avatarPng') {throw 'bad avatar table'}
if ($result.messages[1].imagePreview) {throw 'visible-only packet should not expand scope'}
$packet.includeHistoryMedia=$true; $packet.includeHistory=$true; $packet.window.history=$true
$photo=(Get-WxHistoryPage $packet $list).rows[1].message
if ($photo.imagePreview -cne 'jpeg' -or $photo.imageKey -cne (Get-WechatNoticeKey 'image-preview' 'incoming' 'jpeg')) {throw 'missing history thumbnail'}
$script:video=$true
$movie=(Get-WxHistoryPage $packet $list -sampleStickers).rows[3].message
if ($movie.text -cne '[视频]' -or $movie.videoDuration -cne '0:20' -or $movie.direction -cne 'outgoing' -or
    $movie.imagePreview -cne 'jpeg' -or $movie.ContainsKey('imageKey')) {throw 'invalid video poster'}
$packet.action='peek-chat'
$peekVideo=Read-WxOpenChat $packet
if ($peekVideo.messages[3].imagePreview -cne 'jpeg' -or $peekVideo.stickerView) {throw 'invalid video refresh'}
$packet.window.imagePreview=$false
$hiddenVideo=(Get-WxHistoryPage $packet $list).rows[3].message
if ($hiddenVideo.videoDuration -cne '0:20' -or $hiddenVideo.imagePreview) {throw 'video grant'}
$packet.window.imagePreview=$true
$script:video=$false
function New-StickerFrame($color) {
    $bitmap=[Drawing.Bitmap]::new(132,132)
    $g=[Drawing.Graphics]::FromImage($bitmap)
    $bytes=[IO.MemoryStream]::new()
    try {
        $g.Clear($color)
        $bitmap.Save($bytes,[Drawing.Imaging.ImageFormat]::Jpeg)
        return 'data:image/jpeg;base64,'+[Convert]::ToBase64String($bytes.ToArray())
    } finally { $bytes.Dispose(); $g.Dispose(); $bitmap.Dispose() }
}
[WxWindow]::frames=@((New-StickerFrame 'Red'),(New-StickerFrame 'Blue'))
$packet.action='peek-chat'
$peek=Read-WxOpenChat $packet
$motion=$peek.messages[2]
if ($peek.stickerView.Length -ne 44) {throw 'missing viewport hint'}
$packet.previousStickerView=$peek.stickerView
$before=[WxWindow]::samples
$again=Read-WxOpenChat $packet
if ($again.messages[2].text -cne '[动画表情]' -or [WxWindow]::samples -ne $before+1) {throw 'repeated GIF capture'}
# A named sticker at the newest edge uses a different label in the list.
# It must still yield an animated preview, even after an unnamed sticker.
$script:namedSticker=$true
$list.Current.BoundingRectangle=[Windows.Rect]::new(0,0,400,200)
$script:visible[0].preview='[动画表情] 示例'
$script:visible[0].time='10:05'
$packet.includeLatestPage=$true
$named=Read-WxOpenChat $packet
if (!$named.latestVerified -or $named.latestTime -cne '10:05' -or $named.messages.Count -ne 3 -or
    $named.messages[-1].text -cne '[动画表情]' -or $named.messages[-1].imagePreview -cnotmatch '^data:image/gif;base64,R0lGODlh') {
    throw 'named sticker refresh lost the latest GIF or session time'
}
$packet.previousStickerView=$named.stickerView
$before=[WxWindow]::samples
$again=Read-WxOpenChat $packet
if (!$again.latestVerified -or [WxWindow]::samples -ne $before+1) {throw 'named sticker sampled twice'}
$script:namedSticker=$false
$list.Current.BoundingRectangle=[Windows.Rect]::new(0,0,400,270)
if ($motion.text -cne '[动画表情]' -or $motion.direction -ne 'outgoing' -or $motion.ContainsKey('imageKey') -or
    $motion.imagePreview -cnotmatch '^data:image/gif;base64,R0lGODlh' -or $motion.imagePreview.Length -gt 98304) {throw 'invalid animated preview'}
$bytes=[IO.MemoryStream]::new([Convert]::FromBase64String($motion.imagePreview.Split(',')[1]))
$gif=[Drawing.Image]::FromStream($bytes)
try {
    $time=[Drawing.Imaging.FrameDimension]::Time
    if ($gif.GetFrameCount($time) -lt 2 -or $gif.GetPropertyItem(0x5100).Value[0] -lt 2 -or
        $gif.GetPixel(10,10).R -lt 220) {throw 'missing first frame or delay'}
    [void]$gif.SelectActiveFrame($time,1)
    if ($gif.GetPixel(10,10).B -lt 220) {throw 'missing second frame'}
} finally { $gif.Dispose(); $bytes.Dispose() }
if (ConvertTo-WxStickerGif ([WxWindow]::frames) 10 100) {throw 'exceeded GIF budget'}
$red=[WxWindow]::frames[0]; $blue=[WxWindow]::frames[1]
if (ConvertTo-WxStickerGif @($red,$red,$red) 10 64000) {throw 'still converted to animation'}
$held=ConvertTo-WxStickerGif @($red,$red,$red,$blue) 12 64000
$bytes=[IO.MemoryStream]::new([Convert]::FromBase64String($held.Split(',')[1]))
$gif=[Drawing.Image]::FromStream($bytes)
try {
    if ($gif.GetFrameCount($time) -ne 2 -or $gif.GetPropertyItem(0x5100).Value[0] -ne 36) {
        throw 'repeated frames must keep their combined display time'
    }
} finally { $gif.Dispose(); $bytes.Dispose() }
$packet.action='read-chat'
$still=(Get-WxHistoryPage $packet $list).rows[2].message
if (!$still.imagePreview.StartsWith('data:image/jpeg;') -or $still.ContainsKey('imageKey')) {throw 'sticker in older history'}
$old=[WxWindow]::samples
$packet.window.imagePreview=$false
$hidden=(Get-WxHistoryPage $packet $list -sampleStickers).rows[2].message
if ($hidden.text -cne '[动画表情]' -or $hidden.imagePreview -or [WxWindow]::samples -ne $old) {throw 'unauthorized sticker'}
$packet.window.imagePreview=$true
$script:sticker.Current.Name='Other card'
$record=@{item=$script:sticker;id='140';rect=$script:sticker.Current.BoundingRectangle;value=$still}
try { Add-WxStickerMotion $packet $list 8 @($record) $true 64000; throw 'stale sticker' }
catch { if ($_.Exception.Message -ne 'chat-changed') {throw} }
if ([WxWindow]::samples -ne $old) {throw 'sampled a recycled row'}
[WxWindow]::frames=$null
$packet.includeChatMedia=$false
if ((Get-WxHistoryPage $packet $list).rows[0].message.avatarPng) {throw 'unexpected avatar'}
$packet.action='open-image'
foreach ($case in 'duplicate','moved','denied','background','different','switched','valid') {
    [WxWindow]::captures=0
    $script:awake=$false
    $packet.background=$case -eq 'background'
    $packet.recipient=if ($case -eq 'switched') {'another'} else {'fixture'}
    $packet.window.imagePreview=$case -ne 'denied'
    $packet.imageKey=Get-WechatNoticeKey 'image-preview' 'incoming' 'jpeg'
    if ($case -eq 'different') {$packet.imageKey=Get-WechatNoticeKey 'image-preview' 'incoming' 'other'}
    try {
        $value=Open-WxChatImage $packet
        if ($case -ne 'valid' -or !$value.requested) {throw "unexpected success: $case"}
    } catch {
        if ($case -eq 'valid' -or $_.Exception.Message -notin 'chat-image','chat-permission','chat-target') {throw}
    }
    if ($case -in 'denied','background' -and $script:awake) {throw 'woke without a permitted click'}
    if ($case -eq 'valid' -and !$script:awake) {throw 'did not restore minimized window'}
}
if ([WxWindow]::clicks -ne 1) {throw 'bad click count'}
function New-WxHistoryGuard {
    $inputGuard=[pscustomobject]@{}
    $inputGuard | Add-Member ScriptMethod Changed {return $false}
    return @{input=$inputGuard}
}
function Move-WxHistoryPage($packet,$list,$page,[int]$direction,$guard) {
    if ($direction -gt 0) {return $page}
    $script:located=$true
    return @{rows=$page.rows;area=$page.area;mark='older'}
}
function Get-WxHistoryOverlap {return 2}
$case='seek';$script:located=$false
try {Open-WxChatImage $packet;throw 'seek without a grant'} catch {if ($_.Exception.Message -ne 'chat-image') {throw}}
if ($script:located) {throw 'unexpected scroll'}
$packet.seekImage=$true
$opened=Open-WxChatImage $packet
if (!$opened.requested -or ! $script:located -or [WxWindow]::clicks -ne 2) {throw 'history seek did not open one image'}

# Simulate Qt assigning fresh runtime IDs while keeping the five provider IDs.
# Use the real history-read entry point and row matcher. Only a read can
# resolve a recycled cell. Opening an image must use that exact new row.
function Restore-WxReadWindow { $script:awake=$true }
function Get-ChatRecipient { return 'fixture' }
function Test-RecipientTitle { return $true }
function Read-WxHistory($packet,$list,$initial) {
    $initial.messages=@($photo)
    return $initial
}
$case='recycled'
$script:visible=@()
$context=@()
foreach ($i in 1..5) {
    $digest='#'+([string]$i)*64
    $name=if ($i -eq 3) {'fixture'} else {"neighbor-$i"}
    $context+="1.$i$digest"
    $script:visible+=@{name=$name;key="2.$i$digest"}
}
$script:selected=$script:visible[2].key
$read=@{action='read-chat';recipient='fixture';window=$packet.window;rowKey=$context[2];rowContext=$context
    includeHistory=$true;includeHistoryMedia=$true;includeImagePreviews=$true;includeChatMedia=$true}
$verified=Read-ChatWindow $read
if (!$verified.verified -or $verified.verifiedRowKey -cne $script:selected) {throw 'missing verified runtime key'}
$packet.imageKey=$verified.messages[0].imageKey
$packet.rowKey=$context[2]
$packet.rowContext=$context
try {Open-WxChatImage $packet;throw 're-resolved an old key when opening'} catch {if ($_.Exception.Message -ne 'chat-target') {throw}}
$packet.rowKey=$verified.verifiedRowKey
$opened=Open-WxChatImage $packet
if (!$opened.requested -or [WxWindow]::clicks -ne 3) { throw 'verified runtime key did not open exactly one image' }
$script:selected=$script:visible[1].key
try {Open-WxChatImage $packet;throw 'opened image after switching rows'} catch {if ($_.Exception.Message -ne 'chat-target') {throw}}
if ([WxWindow]::clicks -ne 3) {throw 'unexpected click after switch'}
$script:selected=$script:visible[2].key
$read.includeHistoryMedia=$false
$read.includeImagePreviews=$false
$read.includeChatMedia=$false
if ((Read-ChatWindow $read).ContainsKey('verifiedRowKey')) {throw 'unexpected runtime key on text-only read'}

# Switching is opt-in for a single signed history photo. An old chat can
# still render the same picture briefly after the new title appears.
$script:navigations=0
$script:selected=$script:visible[1].key
$script:expected=$verified.verifiedRowKey
function Test-RecipientTitle {return $script:selected -ceq $script:expected}
function Open-SendRecipient($grant,$recipient,$key) {
    if ($recipient -cne 'fixture' -or $key -cne $script:expected) {throw 'wrong navigation'}
    $script:navigations++
    $script:selected=$key
    $script:oldFrames=2
}
function Get-ChatBubbles {
    $id='previous'
    if ($script:selected -ceq $script:expected) {
        if ($script:oldFrames -gt 0) {$script:oldFrames--} else {$id='current'}
    }
    @{id=$id;isImage=$true;rect=[Windows.Rect]::new(10,20,300,80)}
}
$packet.Remove('includeChatMedia')
$packet.Remove('includeImagePreviews')
$packet.Remove('includeHistoryMedia')
try {Open-WxChatImage $packet; throw 'legacy navigation'} catch {if ($_.Exception.Message -ne 'chat-target') {throw}}
$packet.switchConversation=$true
$packet.seekImage=$false
try {Open-WxChatImage $packet; throw 'visible-only navigation'} catch {if ($_.Exception.Message -ne 'chat-target') {throw}}
$packet.seekImage=$true
$packet.rowKey=$context[2]
try {Open-WxChatImage $packet; throw 'recycled key'} catch {if ($_.Exception.Message -ne 'chat-target') {throw}}
$packet.rowKey=$script:expected
if ($script:navigations -or [WxWindow]::clicks -ne 3) {throw 'unauthorized navigation'}
$opened=Open-WxChatImage $packet
if (!$opened.requested -or $script:navigations -ne 1 -or [WxWindow]::clicks -ne 4 -or $script:oldFrames) {throw 'wrong chat image'}
'media pass'
