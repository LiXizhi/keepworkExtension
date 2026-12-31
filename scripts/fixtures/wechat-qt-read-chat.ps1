# Synthetic UI Automation tree. The fixture has no user32 input or application window.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
class FixtureUia {
    static [datetime] $now
    static [bool] Compare([object]$left,[object]$right) { return $left.id -ceq $right.id }
}
class WxWindow {
    static [bool] $iconic
    static [bool] $hidden
    static [bool] IsIconic([IntPtr]$handle) { return [WxWindow]::iconic }
    static [bool] IsWindowVisible([IntPtr]$handle) { return ![WxWindow]::hidden }
    static [IntPtr] $foreground
    static [uint32] InputTick() {return 1}
    static [int] $wakes
    static [IntPtr] GetForegroundWindow() {return [WxWindow]::foreground}
    static [void] ActivateWindow([IntPtr]$handle,[IntPtr]$prior) { [WxWindow]::foreground=$handle }
    static [void] ShowWindowAsync([IntPtr]$handle,[int]$command) {
        if ([WxWindow]::iconic) {
            if ($command -ne 9 -or $handle -ne [IntPtr]3) { throw 'wrong restore' }
            [WxWindow]::wakes++
            [WxWindow]::iconic=$false
        }
    }
    static [bool] $covered
    static [int] $captures
    static [string] ImagePreview([IntPtr]$handle,[int]$left,[int]$top,[int]$right,[int]$bottom,[string]$side) {
        [WxWindow]::captures++
        if ($side -ne 'incoming' -or $top -ne 140) { return '' }
        return 'data:image/jpeg;base64,/9j/fixture'
    }
    static [string] BubbleDirection([IntPtr]$handle,[int]$left,[int]$top,[int]$right,[int]$bottom) {
        if([WxWindow]::covered){return 'covered'}
        if($top -eq 80){return 'outgoing'}
        if($top -eq 140){return 'incoming'}
        return ''
    }
}
function New-Row($title) {
    [pscustomobject]@{Current=@{Name=$title;IsOffscreen=$false;ProcessId=12;
        AutomationId='session_item_'+$title;BoundingRectangle=[Windows.Rect]::new(1,3,180,50)}}
}
function New-Bubble($id,$text) {
    $item=[pscustomobject]@{id=$id;Current=@{Name=$text;ProcessId=12;IsOffscreen=$false;ClassName='mmui::ChatTextItemView';
        AutomationId='message.chat_bubble_item_view';BoundingRectangle=[Windows.Rect]::new(280,75,100,24)}}
    $item | Add-Member ScriptMethod GetRuntimeId { @($this.id) }
    return $item
}
function Property-Is($property,$value) { return $value }
function Assert-WxSelected($packet) { if ($packet.rowKey -cne 'sample') {throw 'wrong selection'} }
function Find-SendElement($root,$property,$id,$processId) {
    if ($processId -ne 12 -or $id -ne 'chat_message_list') { throw 'unexpected access' }
    if ($case -ne 'no-list') { return $list }
}
function Resolve-Grant($grant) {
    $script:lookups++
    if ($case -eq 'replaced' -and [WxWindow]::wakes) { return }
    return [IntPtr]3
}
function Find-SessionList($root) { return $sessions }
function Get-SendRoot($grant) {
    $script:reads++
    if ($case -eq 'changed-title' -and $script:reads -eq 3) { $script:title='Unrelated' }
    return $root
}
function Test-RecipientTitle($root,$processId,$name) { return $script:title -ceq $name }
function Open-ClassicWechatTray($candidates) {
    if ($candidates.Count -ne 1 -or $candidates[0].pid -ne 12) { throw 'wrong grant' }
    [WxWindow]::wakes++
    if ($case -eq 'blocked-tray') { return $false }
    [WxWindow]::hidden=$false
    return $true
}
function Get-TrayWechatIcon {}
function Get-ShellTrayRoot {}
function Get-WxPage($grant) {
    if ($case -eq 'history-focus') { [WxWindow]::foreground=[IntPtr]3 }
    if ([WxWindow]::iconic -or [WxWindow]::hidden) { throw 'gone' }
    if ($case -eq 'tray' -and !$script:delayed) { $script:delayed=$true; throw 'chat-list' }
    $script:pages++
    return @{rows=@(@{name='叶定邦';key='sample'})}
}
function Read-WxDirectory($grant,$target) {
    if ($target) { throw 'unexpected scroll' }
    return Get-WxPage $grant
}
function Open-SendRecipient($grant,$name) {
    if ($name -cne '叶定邦') { throw 'unexpected exact selection' }
    $script:switches++; $script:title=$name
    if ($case -ne 'stale-rows') { $script:rows=$targetRows }
}
function Start-Sleep($Milliseconds) { [FixtureUia]::now=[FixtureUia]::now.AddSeconds(1) }
function Read-WxHistory($packet,$list,$result,$ids,$deadline) {
    $result.history=@{front=[int][WxWindow]::foreground;covered=[WxWindow]::covered}
    if ($case -eq 'history-takeover') {
        [WxWindow]::foreground=[IntPtr]3
        $result.history.reason='interrupted'
    }
    return $result
}

# NATIVE_TEST_FUNCTIONS

$root=[pscustomobject]@{id='window'}
$list=[pscustomobject]@{id='list';Current=@{ClassName='mmui::RecyclerListView';ControlType=[Windows.Automation.ControlType]::List;
    BoundingRectangle=[Windows.Rect]::new(250,50,450,370)}}
$list | Add-Member ScriptMethod SetFocus { [WxWindow]::covered=$false }
$list | Add-Member ScriptMethod FindAll { param($scope,$condition)
    if ($case -eq 'image-moved' -and [WxWindow]::captures) { return @() }
    if ($case -eq 'sticker-recycled' -and [WxWindow]::captures) { $script:rows[-1].Current.Name='quote metadata' }
    if ($case -eq 'video-recycled' -and [WxWindow]::captures) { $script:rows[-1].Current.Name='视频 0:21' }
    if ($scope -ne 'Children' -or $condition -ne [Windows.Automation.ControlType]::ListItem) { throw 'unexpected transcript query' }
    return $script:rows
}
$sessions=[pscustomobject]@{id='sessions';Current=@{ProcessId=12;BoundingRectangle=[Windows.Rect]::new(0,0,200,500)}}
$sessions | Add-Member ScriptMethod FindAll { param($scope,$condition); return $script:names }
$image=New-Bubble 27 ''; $image.Current.ClassName='mmui::ChatImageItemView'
$targetRows=@((New-Bubble 21 '第一条'),(New-Bubble 22 '第二条'),$image)
$hidden=New-Bubble 23 'off-screen'; $hidden.Current.IsOffscreen=$true
$clipped=New-Bubble 24 'clipped'; $clipped.Current.BoundingRectangle=[Windows.Rect]::new(280,390,100,70)
$stranger=New-Bubble 25 'wrong PID'; $stranger.Current.ProcessId=13
$nonText=New-Bubble 26 'quote metadata'; $nonText.Current.ClassName='mmui::ChatQuoteItemView'
$targetRows+=@($hidden,$clipped,$stranger,$nonText)
$out=foreach ($case in 'exact','suffix','ambiguous','duplicate-exact','exact-preferred','one-letter','stale-rows','changed-title',
        'no-list','empty','long','no-grant','string-grant','bool-grant','forged-grant','wrong-id','directions',
        'minimized','tray','blocked-tray','replaced','stale-key','hidden-no-grant','directory',
        'history-focus','history-covered','history-takeover',
        'image-ok','image-denied','image-legacy','image-tool','image-unknown','image-moved','image-out','image-limit',
        'sticker-ok','sticker-denied','sticker-recycled','video-ok','video-denied','video-recycled') {
    [WxWindow]::captures=0
    $script:reads=0; $script:lookups=0; $script:switches=0
    [WxWindow]::wakes=0; $script:pages=0; $script:delayed=$false
    [WxWindow]::foreground=[IntPtr]9
    [WxWindow]::iconic=$case -eq 'minimized'
    [WxWindow]::hidden=$case -in 'tray','blocked-tray','replaced','stale-key','hidden-no-grant','directory'
    [WxWindow]::covered=$false
    [FixtureUia]::now=[DateTime]::UtcNow
    $script:names=@((New-Row '叶定邦'),(New-Row 'Other'))
    $script:title='叶定邦'; $script:rows=$targetRows
    $packet=@{recipient='叶定邦';window=@{pid=12;chatReadVersion=1}}
    if ([WxWindow]::iconic -or [WxWindow]::hidden) {
        $packet.action='read-chat'; $packet.rowKey='sample'
        if ($case -eq 'hidden-no-grant') { $packet.window.Remove('chatReadVersion') }
        if ($case -eq 'stale-key') { $packet.rowKey='obsolete' }
        if ($case -eq 'directory') { $packet=@{action='directory';window=@{pid=12}} }
    }
    switch ($case) {
        { $_ -like 'video-*' } {
            $packet.rowKey='sample'
            $packet.window.imagePreview=$case -ne 'video-denied'
            $packet.includeImagePreviews=$true
            $plain=New-Bubble 31 '视频 0:20'
            $video=New-Bubble 32 '视频 0:20'
            $video.Current.ClassName='mmui::ChatBubbleReferItemView'
            $video.Current.BoundingRectangle=[Windows.Rect]::new(250,140,450,152)
            $script:rows=@($plain,$video)
        }
        { $_ -like 'sticker-*' } {
            $packet.rowKey='sample'
            $packet.window.imagePreview=$case -ne 'sticker-denied'
            $packet.includeImagePreviews=$true
            $plain=New-Bubble 31 '动画表情'
            $other=New-Bubble 32 'quote metadata'
            $sticker=New-Bubble 33 '动画表情'
            $other.Current.ClassName=$sticker.Current.ClassName='mmui::ChatBubbleReferItemView'
            $sticker.Current.BoundingRectangle=[Windows.Rect]::new(250,140,450,152)
            $script:rows=@($plain,$other,$sticker)
        }
        { $_ -like 'history-*' } {
            $packet.action='read-chat'
            $packet.rowKey='sample'
            $packet.window.history=$true
            $packet.includeHistory=$true
            [WxWindow]::covered=$case -eq 'history-covered'
        }
        { $_ -like 'image-*' } {
            $packet.rowKey='sample'
            $packet.window.imagePreview=$true
            $packet.includeImagePreviews=$true
            if ($case -eq 'image-denied') { $packet.window.imagePreview='true' }
            if ($case -eq 'image-legacy') { $packet.Remove('includeImagePreviews') }
            if ($case -eq 'image-tool') { $packet.Remove('rowKey') }
            $y=if ($case -eq 'image-unknown') {200} elseif ($case -eq 'image-out') {80} else {140}
            $image.Current.BoundingRectangle=[Windows.Rect]::new(250,$y,450,56)
            $plain=New-Bubble 29 '[图片]'
            $plain.Current.BoundingRectangle=[Windows.Rect]::new(250,80,450,56)
            $script:rows=@($plain,$image)
            if ($case -eq 'image-limit') { $script:rows=@($image)*8 }
        }
        'suffix' { $packet.recipient='定邦'; $script:title='Other'; $script:rows=@(New-Bubble 99 'Unrelated private text') }
        'ambiguous' { $packet.recipient='定邦'; $script:names+=New-Row '刘定邦' }
        'duplicate-exact' { $script:names+=New-Row '叶定邦' }
        'exact-preferred' { $script:names+=New-Row '小叶定邦' }
        'one-letter' { $packet.recipient='邦' }
        'stale-rows' { $script:title='Other'; $script:rows=@(New-Bubble 99 'Unrelated private text') }
        'no-grant' { $packet.window.Remove('chatReadVersion') }
        'string-grant' { $packet.window.chatReadVersion='1' }
        'bool-grant' { $packet.window.chatReadVersion=$true }
        'forged-grant' { $packet.window.Remove('chatReadVersion'); $packet.chatReadVersion=1 }
        'empty' { $script:rows=@() }
        'long' { $script:rows=@(New-Bubble 30 ('x'*18000)) }
        'wrong-id' { $packet.recipient='定邦'; $script:names[0].Current.AutomationId='session_item_Other' }
        'directions' {
            $packet.rowKey='sample'
            [WxWindow]::covered=$true
            $targetRows[0].Current.BoundingRectangle=[Windows.Rect]::new(250,80,450,56)
            $targetRows[1].Current.BoundingRectangle=[Windows.Rect]::new(250,140,450,56)
            $targetRows[2].Current.BoundingRectangle=[Windows.Rect]::new(250,200,450,56)
        }
    }
    $request=$packet
    try {
        $result=if ($packet.action) { Invoke-WindowChat $packet } else { Read-ChatWindow $packet }
        $errorText=$null
    }
    catch { $errorText=$_.Exception.Message; $result=$null }
    if ($case -eq 'long' -and $result) { $result.messages[0].text=$result.messages[0].text.Length }
    @{case=$case;value=$result;error=$errorText;captures=[WxWindow]::captures;switches=$script:switches;lookups=$script:lookups;wakes=[WxWindow]::wakes;pages=$script:pages;reads=$script:reads;foreground=[int][WxWindow]::foreground}
}
ConvertTo-Json -InputObject @($out) -Depth 6 -Compress
