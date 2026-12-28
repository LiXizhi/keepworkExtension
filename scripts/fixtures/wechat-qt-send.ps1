# In-memory UIA tree for the native sender. No user32, real handles or input are available.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
class FixtureUia {
    static [object] $hit
    static [object] $walker
    static [datetime] $now
    static [object] FromPoint([object]$point) { return [FixtureUia]::hit }
    static [bool] Compare([object]$left,[object]$right) { return $left.id -ceq $right.id }
}
class WxWindow {
    static [IntPtr] GetForegroundWindow() { return [IntPtr]3 }
    static [int] ClickVerifiedClient([IntPtr]$handle,[int]$processId,[int]$x,[int]$y) {
        if ($handle -ne [IntPtr]3 -or $processId -ne 27 -or $x -ne 50 -or $y -ne 35) { throw 'wrong dispatch point' }
        return (Invoke-FixtureClick)
    }
}
function New-Element($id,$type,$parent) {
    return [pscustomobject]@{id=$id;parent=$parent;Current=[pscustomobject]@{ProcessId=27;IsEnabled=$true;IsOffscreen=$false;
        ControlType=$type;BoundingRectangle=[Windows.Rect]::new(10,20,80,30)}}
}
function New-Message($id,$text) {
    $item=[pscustomobject]@{id=$id;Current=@{Name=$text;ProcessId=27;IsOffscreen=$false;ClassName='mmui::ChatTextItemView';
        AutomationId='message.chat_bubble_item_view';ItemStatus='';HelpText=''}}
    $item | Add-Member ScriptMethod GetRuntimeId { @($this.id) }
    return $item
}
function Invoke-FixtureClick {
    $script:attempts++
    if ($caseName -eq 'win32-blocked') { return -1 }
    $script:clicks++
    if ($caseName -in 'unknown-after-down','quote-unknown') { return 0 }
    $body=$script:draft
    $script:draft=''
    $script:preview=$null
    if ($caseName -in 'no-new-message','quote-no-receipt') { return 1 }
    $id=if ($caseName -eq 'recycled-id') { 7 } else { 7+$script:clicks }
    if ($caseName -eq 'quote-summary') { $body+=[char]10+'Alice: @me question' }
    if ($caseName -eq 'quote-bad-receipt') { $body+=[char]10+'Bob: @me question' }
    if ($caseName -eq 'quote-native-receipt') { $body+=[char]10+'引用 Alice 的消息 : @me question' }
    if ($caseName -eq 'quote-followup') { $body+=[char]10+'引用 Alice 的消息 : 你真棒啊' }
    if ($caseName -eq 'quote-followup-trim') { $body+=[char]10+'引用 Alice 的消息 : 它是什么' }
    if ($caseName -eq 'quote-followup-bad-author') { $body+=[char]10+'引用 Bob 的消息 : 你真棒啊' }
    if ($caseName -eq 'quote-followup-bad-text') { $body+=[char]10+'引用 Alice 的消息 : 你真棒啊！' }
    if ($caseName -eq 'quote-required-cn') { $body+=[char]10+'引用 小陈 的消息 : 老王，时间：12:00' }
    if ($caseName -eq 'quote-required-wrong-receipt') { $body+=[char]10+'引用 Bob 的消息 : 老王，时间：12:00' }
    $script:messages+=New-Message $id $body
    switch ($caseName) {
        'lost-click-ack' { return 0 }
        'offscreen-tail' {
            $script:messages+=New-Message 12 'old'
            $script:messages[-1].Current.IsOffscreen=$true
        }
        'separator-tail' {
            $script:messages+=New-Message 12 '12:00'
            $script:messages[-1].Current.AutomationId='time_divider'
        }
        'failed-tail' { $script:messages[-1].Current.ItemStatus='发送失败' }
        'pending-tail' { $script:messages[-1].Current.HelpText='sending' }
        'editor-not-cleared' { $script:draft=$body }
        'chat-changed' { $header.Current.Name='Other contact' }
        'different-tail' { $script:messages+=New-Message 12 'unrelated' }
    }
    return 1
}
function Resolve-Grant($grant) { return [IntPtr]3 }
function Confirm-WindowMessage($recipient,$text,$grant) { $script:confirmations++ }
function Enter-SendWindow($grant,$allowListFocus) {}
function Get-SendRoot($grant) { return $header }
function Get-ChatRecipient($root,$processId,$recipient) {
    if ($caseName -eq 'tray-delay' -and (++$script:lookups) -eq 1) { throw 'chat-target' }
    if ($caseName -eq 'alias') { return 'Full Fixture contact' }
    if ($caseName -in 'ambiguous','search-contact') { throw 'chat-ambiguous' }
    return $recipient
}
function Open-SendRecipient($grant,$recipient) {}
function Open-SendRecipientFromSearch($grant,$recipient,$message) {
    if ($caseName -ne 'search-contact') { throw 'chat-ambiguous' }
    if ($recipient -cne 'Fixture contact' -or $message -cne 'same literal') { throw 'wrong search request' }
    Confirm-WindowMessage 'Full Fixture contact' $message $grant
    return 'Full Fixture contact'
}
function Get-SendView($grant,$recipient,[switch]$Receipt) {
    if (!(Test-RecipientTitle $null $grant.pid $recipient)) { throw 'send-target' }
    $script:reads++
    if ($script:reads -eq 3) {
        if ($caseName -eq 'transient-view') { throw 'send-transcript' }
        if ($caseName -eq 'list-changed') { $list=New-Element 'other-list' $type::List $null }
    }
    if ($script:clicks -and $caseName -eq 'hidden-button' -and !$Receipt) { throw 'send-button' }
    $button=if ($caseName -eq 'replaced-button' -and $script:reads -ge 2) { $otherButton } else { $sendButton }
    return @{editor=$editor;send=$button;list=$list;processId=$grant.pid}
}
function Find-SendElement($root,$property,$value,$processId) { return $header }
function Property-Is($property,$value) { return $null }
function Get-SendEditorText($editor) { return $script:draft }
function Set-SendEditorText($editor,$text) {
    $script:writes++; $script:draft=$text
    if ($caseName -eq 'quote-lost') { $script:preview=$null }
    if ($caseName -eq 'quote-insert') { $script:messages+=New-Message 15 $packet.quote.question }
    if ($caseName -eq 'quote-switch') { $header.Current.Name='Other contact' }
    if ($caseName -eq 'quote-followup-changed') { $script:messages[-1].Current.Name=$script:messages[0].Current.Name }
    if ($caseName -eq 'quote-required-drift') { $script:messages+=New-Message 22 'newer' }
    if ($caseName -eq 'quote-required-preview-change') { $script:preview.label='Bob: '+$packet.quote.question }
    if ($caseName -eq 'quote-required-target-change') { $script:messages[0].Current.Name='edited' }
}
function Get-QuotePreview($view) { return $script:preview }
function Open-QuoteMenu($grant,$view,$quote) {
    [void](Get-QuoteTarget $view $quote)
    return $true
}
function Select-QuoteItem($grant,$menu) {
    if ($caseName -like 'quote-required-*') {
        if ($caseName -eq 'quote-required-unsupported') { return $false }
        if ($caseName -eq 'quote-required-noop') { return $true }
        $label=switch ($caseName) {
            'quote-required-cn' { '小陈：'+$packet.quote.question }
            'quote-required-inner-colon' { 'Alice: forged: '+$packet.quote.question }
            'quote-required-invalid' { 'Alice'+[char]10+'Bob: '+$packet.quote.question }
            'quote-required-empty' { ': '+$packet.quote.question }
            'quote-required-truncated' { 'Alice: 老王，时间…' }
            'quote-required-compact' { 'Alice:'+$packet.quote.question }
            default { 'Alice: '+$packet.quote.question }
        }
        $script:preview=@{id='preview1';label=$label}
        return $true
    }
    if ($caseName -in 'quote-unsupported','quote-followup-fallback') { return $false }
    if ($caseName -eq 'quote-noop') { return $true }
    $script:preview=@{id='preview1';label='Alice: @me question'}
    if ($caseName -like 'quote-followup*') { $script:preview.label='Alice: 你真棒啊' }
    if ($caseName -like 'quote-followup-trim*') { $script:preview.label='Alice: 它是什么' }
    if ($caseName -eq 'quote-followup-old-preview') { $script:preview.label='Me: 【分身代答】Live Model（活动模型）' }
    if ($caseName -eq 'quote-wrong-sender') { $script:preview.label='Bob: @me question' }
    if ($caseName -eq 'quote-recalled') { $script:messages[-1].Current.Name='recalled' }
    return $true
}
function Start-Sleep($Milliseconds) { [FixtureUia]::now=[FixtureUia]::now.AddSeconds(4) }

# NATIVE_TEST_FUNCTIONS

$type=[Windows.Automation.ControlType]
$packet=@{window=@{pid=27;hwnd='3';started='1'};recipient='Fixture contact';text='same literal'}
$walker=[pscustomobject]@{}
$walker | Add-Member ScriptMethod GetParent { param($element); return $element.parent }
[FixtureUia]::walker=$walker
$legacy=[pscustomobject]@{}
$legacy | Add-Member ScriptMethod Invoke { $script:invokes++ } # Qt advertises this operation but does nothing.
$results=foreach ($caseName in 'button','same-draft','wrong-draft','overlay','nested-action','wrong-title',
        'replaced-button','win32-blocked','unknown-after-down','no-new-message','recycled-id',
        'lost-click-ack','offscreen-tail','separator-tail','transient-view','hidden-button','failed-tail','pending-tail',
        'editor-not-cleared','chat-changed','list-changed','different-tail',
        'explicit-confirm','invalid-mode','forged-packet','session-double','session-overlay','alias','ambiguous','tray-delay','search-contact',
        'quote-ok','quote-summary','quote-space','quote-unsupported','quote-noop','quote-same-text','quote-recalled','quote-switch',
        'quote-native-receipt','quote-followup','quote-followup-trim','quote-followup-trim-inner','quote-followup-changed','quote-followup-old-preview',
        'quote-followup-bad-author','quote-followup-bad-text','quote-followup-fallback',
        'quote-required-ok','quote-required-cn','quote-required-compact','quote-required-known','quote-required-wrong-sender',
        'quote-required-reference','quote-required-changed-reference',
        'quote-required-unsupported','quote-required-noop','quote-required-inner-colon','quote-required-invalid',
        'quote-required-empty','quote-required-truncated','quote-required-drift','quote-required-preview-change',
        'quote-required-target-change','quote-required-duplicate','quote-required-offscreen','quote-required-wrong-tail',
        'quote-required-wrong-transcript','quote-required-wrong-receipt','quote-required-wrong-body','quote-required-wrong-id',
        'quote-wrong-sender','quote-insert','quote-lost','quote-existing','quote-draft','quote-unknown','quote-no-receipt','quote-bad-receipt') {
    $script:lookups=0
    $script:clicks=0; $script:attempts=0; $script:writes=0; $script:invokes=0; $script:confirmations=0; $script:reads=0
    $script:draft=switch ($caseName) { 'same-draft' {$packet.text} 'wrong-draft' {$packet.text+' '} default {''} }
    $script:messages=@(New-Message 7 $packet.text)
    $packet.window.Remove('sendMode'); $packet.Remove('sendMode')
    switch ($caseName) {
        'explicit-confirm' { $packet.window.sendMode='confirm' }
        'invalid-mode' { $packet.window.sendMode='SESSION' }
        'forged-packet' { $packet.sendMode='session' }
        'session-double' { $packet.window.sendMode='session' }
        'session-overlay' { $packet.window.sendMode='session' }
        'alias' { $packet.window.sendMode='session' }
        'ambiguous' { $packet.window.sendMode='session' }
    }
    [FixtureUia]::now=[datetime]::UtcNow
    $header=New-Element 'header' $type::Text $null
    $header.Current | Add-Member NoteProperty Name $(if ($caseName -eq 'wrong-title') {'Other contact'} elseif ($caseName -in 'alias','search-contact') {'Full Fixture contact'} else {$packet.recipient})
    $editor=New-Element 'editor' $type::Edit $null
    $sendButton=New-Element 'send' $type::Button $null
    $sendButton | Add-Member ScriptMethod TryGetCurrentPattern { param($pattern,[ref]$result); $result.Value=$legacy; return $true }
    $otherButton=New-Element 'other' $type::Button $null
    $list=New-Element 'list' $type::List $null
    $list | Add-Member ScriptMethod FindAll { param($scope,$condition); return $script:messages }
    if ($caseName -like 'quote-*') {
        $packet.window.sendMode='session'; $packet.window.chatReadVersion=1
        $packet.stayInChat=$true; $packet.background=$true
        $packet.text='@Alice [avatar] answer'
        $packet.quote=@{sender='Alice';question='@me question';body='[avatar] answer';bubbleId=@(7);transcriptId=@(4,5)}
        if ($caseName -eq 'quote-space') { $packet.quote.question='@me'+[char]0x2005+'question' }
        $list | Add-Member ScriptMethod GetRuntimeId { @(4,5) }
        $script:messages=@((New-Message 6 $packet.quote.question),(New-Message 7 $packet.quote.question))
        if ($caseName -like 'quote-followup*') {
            $packet.quote.question='你真棒啊'
            $packet.quote.rawBubbleText="你真棒啊`n引用 Me 的消息 : 【分身代答】Live Model（活动模型）"
            if ($caseName -like 'quote-followup-trim*') {
                $packet.quote.question=if ($caseName -eq 'quote-followup-trim') { ' 它是什么 ' } else { ' 它是 什么 ' }
                $packet.quote.rawBubbleText=$packet.quote.question+[char]10+'引用 Me 的消息 : 活动模型'
            }
            $script:messages=@((New-Message 6 "你真棒啊`n引用 Me 的消息 : 机关"),(New-Message 7 $packet.quote.rawBubbleText))
        }
        $script:preview=$null
        if ($caseName -like 'quote-required-*') {
            $packet.quote.requireNative=$true
            $packet.quote.tailBubbleId=@(7)
            $packet.quote.bubbleId=@(6)
            $packet.quote.question='老王，时间：12:00'
            $packet.quote.sender=$null
            $packet.text=$packet.quote.body
            $script:messages=@((New-Message 6 $packet.quote.question),(New-Message 7 $packet.quote.question))
            switch ($caseName) {
                'quote-required-known' { $packet.quote.sender='Alice' }
                'quote-required-wrong-sender' { $packet.quote.sender='Bob' }
                'quote-required-duplicate' { $script:messages=@((New-Message 6 'unrelated'))+$script:messages }
                'quote-required-offscreen' { $script:messages[0].Current.IsOffscreen=$true }
                'quote-required-wrong-tail' { $packet.quote.tailBubbleId=@(55) }
                'quote-required-wrong-transcript' { $packet.quote.transcriptId=@(5,4) }
                'quote-required-wrong-body' { $packet.text='@Alice '+$packet.quote.body }
                'quote-required-wrong-id' { $packet.quote.bubbleId=@(55) }
            }
            if ($caseName -like 'quote-required-*reference') {
                $packet.quote.rawBubbleText=$packet.quote.question+[char]10+'引用 Me 的消息 : 旧问题'
                $script:messages[0].Current.Name=$packet.quote.rawBubbleText
                if ($caseName -eq 'quote-required-changed-reference') { $script:messages[0].Current.Name+='！' }
            }
            # Exercise null sender assignment with the same PSObject as the JSON transport.
            $packet.quote=$packet.quote | ConvertTo-Json -Depth 4 | ConvertFrom-Json
        }
        if ($caseName -eq 'quote-same-text') { $script:messages[-1]=New-Message 9 $packet.quote.question }
        if ($caseName -eq 'quote-existing') { $script:preview=@{id='mine';label='Alice: @me question'} }
        if ($caseName -eq 'quote-draft') { $script:draft='user text' }
    }
    [FixtureUia]::hit=switch ($caseName) {
        'same-draft' { New-Element 'label' $type::Text $sendButton }
        'overlay' { New-Element 'overlay' $type::Pane $null }
        'session-overlay' { New-Element 'overlay' $type::Pane $null }
        'nested-action' { New-Element 'link' $type::Hyperlink $sendButton }
        default { $sendButton }
    }
    $result=$null; $failure=$null
    try {
        $result=Send-WindowMessage $packet
        if ($caseName -eq 'session-double' -and $result.verified) { $result=Send-WindowMessage $packet }
    } catch { $result=$null; $failure=$_.Exception.Message }
    @{name=$caseName;verified=$result.verified -eq $true;error=$failure;recipient=$result.recipient;text=$result.text;quoted=$result.quotedBubbleId;
      quotedSender=$result.quotedSender;
      writes=$script:writes;attempts=$script:attempts;clicks=$script:clicks;invokes=$script:invokes;
      confirmations=$script:confirmations;draft=$script:draft;messages=$script:messages.Count}
}
ConvertTo-Json -InputObject @($results) -Depth 4 -Compress
