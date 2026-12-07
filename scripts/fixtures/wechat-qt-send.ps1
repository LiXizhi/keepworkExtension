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
    if ($caseName -eq 'unknown-after-down') { return 0 }
    $script:draft=''
    if ($caseName -eq 'no-new-message') { return 1 }
    $id=if ($caseName -eq 'recycled-id') { 7 } else { 7+$script:clicks }
    $script:messages+=New-Message $id $packet.text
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
function Get-SendView($grant,$recipient) {
    if (!(Test-RecipientTitle $null $grant.pid $recipient)) { throw 'send-target' }
    $script:reads++
    $button=if ($caseName -eq 'replaced-button' -and $script:reads -ge 2) { $otherButton } else { $sendButton }
    return @{editor=$editor;send=$button;list=$list;processId=$grant.pid}
}
function Find-SendElement($root,$property,$value,$processId) { return $header }
function Property-Is($property,$value) { return $null }
function Get-SendEditorText($editor) { return $script:draft }
function Set-SendEditorText($editor,$text) { $script:writes++; $script:draft=$text }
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
        'explicit-confirm','invalid-mode','forged-packet','session-double','session-overlay','alias','ambiguous','tray-delay','search-contact') {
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
    @{name=$caseName;verified=$result.verified -eq $true;error=$failure;recipient=$result.recipient;text=$result.text;
      writes=$script:writes;attempts=$script:attempts;clicks=$script:clicks;invokes=$script:invokes;
      confirmations=$script:confirmations;draft=$script:draft;messages=$script:messages.Count}
}
ConvertTo-Json -InputObject @($results) -Depth 4 -Compress
