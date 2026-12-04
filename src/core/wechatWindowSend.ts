// Included in the same PowerShell process as Resolve-Grant and Read-Window.
export const wechatWindowSend = String.raw`
function Confirm-WindowMessage([string]$recipient, [string]$message, $grant) {
    $form = New-Object Windows.Forms.Form -Property @{
        Text='Keepwork · 确认发送本条微信'; Width=500; Height=340; StartPosition='CenterScreen'
        TopMost=$true; ShowInTaskbar=$true; MaximizeBox=$false; MinimizeBox=$false; FormBorderStyle='FixedDialog'
    }
    $show = New-Object Windows.Forms.Timer -Property @{Interval=100}
    $timeout = New-Object Windows.Forms.Timer -Property @{Interval=110000}
    try {
        $instructions = New-Object Windows.Forms.Label -Property @{
            Left=16; Top=14; Width=452; Height=32; UseMnemonic=$false
            Text='请核对收件人和原文。确认后将发送一次，包括微信输入框中与原文完全相同的草稿。'
        }
        $name = New-Object Windows.Forms.TextBox -Property @{Left=16;Top=50;Width=452;ReadOnly=$true;Text=$recipient}
        $body = New-Object Windows.Forms.TextBox -Property @{
            Left=16;Top=87;Width=452;Height=145;ReadOnly=$true;Multiline=$true;ScrollBars='Vertical';Text=$message
        }
        $confirm = New-Object Windows.Forms.Button -Property @{Left=244;Top=250;Width=110;Height=34;Text='发送一次';DialogResult='OK'}
        $cancel = New-Object Windows.Forms.Button -Property @{Left=364;Top=250;Width=104;Height=34;Text='取消';DialogResult='Cancel'}
        $form.Controls.AddRange(@($instructions,$name,$body,$confirm,$cancel))
        $form.AcceptButton=$cancel; $form.CancelButton=$cancel
        $confirm.add_Click({
            $target=Resolve-Grant $grant
            if ($target) { [void][WxWindow]::SetForegroundWindow($target) }
        })
        $show.add_Tick({
            $show.Stop()
            [void][WxWindow]::ShowWindow($form.Handle,5)
            if (![WxWindow]::IsWindowVisible($form.Handle)) { [void][WxWindow]::ShowWindow($form.Handle,5) }
            if (![WxWindow]::IsWindowVisible($form.Handle)) { $form.Tag='hidden'; $form.Close(); return }
            $form.Activate()
            if (![WxWindow]::SetForegroundWindow($form.Handle)) { [void][WxWindow]::FlashWindow($form.Handle,$true) }
        })
        $timeout.add_Tick({$form.Tag='timeout'; $form.Close()})
        $show.Start(); $timeout.Start()
        $answer=$form.ShowDialog()
        if ($form.Tag -eq 'hidden') { throw 'hidden' }
        if ($form.Tag -eq 'timeout') { throw 'send-timeout' }
        if ($answer -ne 'OK') { throw 'send-denied' }
    } finally { $show.Dispose(); $timeout.Dispose(); $form.Dispose() }
}

function Find-SendElement($parent, $property, $value, $processId) {
    $matches=$parent.FindAll('Descendants',(Property-Is $property $value))
    $found=$null
    foreach ($element in $matches) {
        if ($element.Current.ProcessId -ne $processId -or $element.Current.IsOffscreen) { continue }
        if ($null -ne $found) { return }
        $found=$element
    }
    return $found
}

function Get-SendRoot($grant) {
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { throw 'send-target' }
    $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
    if (!$root -or $root.Current.ProcessId -ne $grant.pid) { throw 'gone' }
    return $root
}

function Enter-SendWindow($grant, [bool]$allowListFocus=$false) {
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    if (![WxWindow]::IsWindowVisible($handle)) { throw 'send-foreground' }
    if (![WxWindow]::IsIconic($handle) -and [WxWindow]::GetForegroundWindow() -eq $handle) { return }
    $showCommand=if ([WxWindow]::IsIconic($handle)) { 9 } else { 5 }
    [void][WxWindow]::ShowWindowAsync($handle,$showCommand)
    [void][WxWindow]::SetForegroundWindow($handle)
    $until=[DateTime]::UtcNow.AddSeconds(2)
    if (($allowListFocus -or ($grant.sendMode -is [string] -and $grant.sendMode -ceq 'session')) -and [WxWindow]::GetForegroundWindow() -ne $handle) {
        # No foreground confirmation form exists in this mode. Ask the verified window's own UIA provider for focus.
        try {
            $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
            if ($root.Current.ProcessId -eq $grant.pid) {
                $list=Find-SessionList $root
                if ($list -and $list.Current.ProcessId -eq $grant.pid) { $list.SetFocus() }
            }
        } catch {
            # A provider can reject a focus request. Only the foreground HWND below authorizes input.
        }
        if ([WxWindow]::GetForegroundWindow() -ne $handle) { [void][WxWindow]::FlashWindow($handle,$true) }
        $until=[DateTime]::UtcNow.AddSeconds(8)
    }
    do {
        if ([WxWindow]::GetForegroundWindow() -eq $handle -and [WxWindow]::IsWindowVisible($handle) -and ![WxWindow]::IsIconic($handle)) { return }
        Start-Sleep -Milliseconds 80
    } while ([DateTime]::UtcNow -lt $until)
    throw 'send-foreground'
}

function Click-SendElement($grant,$element) {
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    if ([WxWindow]::GetForegroundWindow() -ne $handle -or $element.Current.ProcessId -ne $grant.pid -or
        !$element.Current.IsEnabled -or $element.Current.IsOffscreen) { throw 'send-hit' }
    $rect=$element.Current.BoundingRectangle
    if ($rect.IsEmpty -or $rect.Width -lt 2 -or $rect.Height -lt 2) { throw 'send-hit' }
    $point=[Windows.Point]::new([Math]::Floor($rect.X+$rect.Width/2),[Math]::Floor($rect.Y+$rect.Height/2))
    $at=[Windows.Automation.AutomationElement]::FromPoint($point)
    $walker=[Windows.Automation.TreeWalker]::RawViewWalker
    while ($at -and $at.Current.ProcessId -eq $grant.pid -and ![Windows.Automation.Automation]::Compare($at,$element)) {
        # A button's own label is a valid target. Never activate a nested independent action.
        if ($at.Current.ControlType.ProgrammaticName -in 'ControlType.Button','ControlType.MenuItem','ControlType.Hyperlink','ControlType.CheckBox') { throw 'send-hit' }
        $at=$walker.GetParent($at)
    }
    if (!$at -or ![Windows.Automation.Automation]::Compare($at,$element) -or
        !$element.Current.BoundingRectangle.Contains($point)) { throw 'send-hit' }
    $result=[WxWindow]::ClickVerifiedClient($handle,$grant.pid,[int]$point.X,[int]$point.Y)
    if ($result -lt 0) { throw 'send-hit' }
    if ($result -eq 0) { throw 'send-unverified' }
}

function Test-RecipientTitle($root,$processId,[string]$recipient) {
    $ae=[Windows.Automation.AutomationElement]
    # Only the chat heading can attest the current recipient.
    $header=Find-SendElement $root $ae::AutomationIdProperty 'content_view.top_content_view.title_h_view.left_v_view.left_content_v_view.left_ui_.big_title_line_h_view.current_chat_name_label' $processId
    return $null -ne $header -and $header.Current.ControlType -eq [Windows.Automation.ControlType]::Text -and
        [String]::Equals($header.Current.Name,$recipient,[StringComparison]::Ordinal)
}

function Open-SendRecipient($grant,[string]$recipient) {
    $root=Get-SendRoot $grant
    if (Test-RecipientTitle $root $grant.pid $recipient) { return }
    $sessions=Find-SessionList $root
    if (!$sessions -or $sessions.Current.ProcessId -ne $grant.pid) { throw 'send-target' }
    $rows=$sessions.FindAll('Descendants',(Property-Is ([Windows.Automation.AutomationElement]::AutomationIdProperty) ('session_item_'+$recipient)))
    if ($rows.Count -ne 1) { throw 'send-target' }
    $row=$rows[0]
    if ($row.Current.IsOffscreen -or $row.Current.ProcessId -ne $grant.pid -or
        $row.Current.ControlType -ne [Windows.Automation.ControlType]::ListItem -or
        ![string]::Equals((Read-Row $row).name,$recipient,[StringComparison]::Ordinal)) { throw 'send-target' }
    try { Click-SendElement $grant $row } catch { throw 'send-target' }
    $readyBy=[DateTime]::UtcNow.AddSeconds(3)
    do {
        if (Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $recipient) { return }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $readyBy)
    throw 'send-target'
}

function Get-SendView($grant, [string]$recipient) {
    $root=Get-SendRoot $grant; $ae=[Windows.Automation.AutomationElement]
    if (!(Test-RecipientTitle $root $grant.pid $recipient)) { throw 'send-target' }
    $editor=Find-SendElement $root $ae::AutomationIdProperty 'chat_input_field' $grant.pid
    if (!$editor -or $editor.Current.ControlType -ne [Windows.Automation.ControlType]::Edit -or !$editor.Current.IsEnabled) { throw 'send-editor' }
    $sendNames=[Windows.Automation.OrCondition]::new((Property-Is $ae::NameProperty '发送'),(Property-Is $ae::NameProperty 'Send'))
    $sendCondition=[Windows.Automation.AndCondition]::new($sendNames,(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Button)))
    $buttons=@($root.FindAll('Descendants',$sendCondition) | Where-Object {$_.Current.ProcessId -eq $grant.pid -and !$_.Current.IsOffscreen})
    if ($buttons.Count -ne 1) { throw 'send-button' }
    $list=Find-SendElement $root $ae::AutomationIdProperty 'chat_message_list' $grant.pid
    if (!$list -or $list.Current.ControlType -ne [Windows.Automation.ControlType]::List -or
        $list.Current.ClassName -cne 'mmui::RecyclerListView') { throw 'send-transcript' }
    return @{editor=$editor;send=$buttons[0];list=$list;processId=$grant.pid}
}

function Get-SendEditorText($editor) {
    $value=$null
    if ($editor.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$value)) {
        return [string]$value.Current.Value
    }
    throw 'send-editor'
}

function Set-SendEditorText($editor,[string]$message) {
    $value=$null
    if (!$editor.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$value) -or $value.Current.IsReadOnly) { throw 'send-editor' }
    if (![String]::IsNullOrEmpty($value.Current.Value)) { throw 'send-draft' }
    $value.SetValue($message)
}

function Get-MessageEvidence($view,[string]$message) {
    $ae=[Windows.Automation.AutomationElement]
    $items=$view.list.FindAll('Children',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)))
    $matching=@(); $lastId=$null
    foreach ($item in $items) {
        $lastId=$null
        if ($item.Current.ProcessId -ne $view.processId -or $item.Current.IsOffscreen -or
            $item.Current.ClassName -cne 'mmui::ChatTextItemView' -or
            $item.Current.AutomationId -cnotmatch '(?:^|\.)chat_bubble_item_view$' -or
            ![string]::Equals($item.Current.Name,$message,[StringComparison]::Ordinal)) { continue }
        $id=$item.GetRuntimeId() -join '.'
        if (!$id) { continue }
        $matching+=$id
        # Patterns differ across providers. An exposed failure, retry or pending marker invalidates this receipt.
        $state=$item.Current.ItemStatus+' '+$item.Current.HelpText
        if ($state -match '失败|重试|重新发送|正在发送|未发送|\b(failed|retry|sending|pending)\b') { continue }
        $lastId=$id
    }
    return @{matching=$matching;lastId=$lastId}
}

function Send-WindowMessage($packet) {
    $recipient=$packet.recipient; $message=$packet.text; $grant=$packet.window
    if ($recipient -isnot [string] -or $message -isnot [string] -or
        [String]::IsNullOrWhiteSpace($recipient) -or [String]::IsNullOrWhiteSpace($message) -or
        $recipient.Length -gt 100 -or $message.Length -gt 12000 -or
        $recipient -match '[\p{C}]' -or $message -match '[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]') { throw 'send-invalid' }
    if (!(Resolve-Grant $grant)) { throw 'gone' }
    if ($grant.sendMode -isnot [string] -or $grant.sendMode -cne 'session') {
        Confirm-WindowMessage $recipient $message $grant
    }
    Enter-SendWindow $grant
    Open-SendRecipient $grant $recipient
    $view=Get-SendView $grant $recipient
    $draft=Get-SendEditorText $view.editor
    if ($draft.Length -ne 0 -and ![string]::Equals($draft,$message,[StringComparison]::Ordinal)) { throw 'send-draft' }
    $before=Get-MessageEvidence $view $message
    if ($draft.Length -eq 0) { Set-SendEditorText $view.editor $message }
    $checked=Get-SendView $grant $recipient
    if (![Windows.Automation.Automation]::Compare($checked.editor,$view.editor) -or
        ![Windows.Automation.Automation]::Compare($checked.list,$view.list) -or
        ![Windows.Automation.Automation]::Compare($checked.send,$view.send) -or
        ![string]::Equals((Get-SendEditorText $checked.editor),$message,[StringComparison]::Ordinal)) { throw 'send-review' }
    if (!$checked.send.Current.IsEnabled) { throw 'send-button' }
    Click-SendElement $grant $checked.send
    # After button-down, a lost receipt must never result in another click.
    try {
        $until=[DateTime]::UtcNow.AddSeconds(6)
        do {
            Start-Sleep -Milliseconds 180
            $after=Get-SendView $grant $recipient
            if (![Windows.Automation.Automation]::Compare($after.list,$checked.list)) { throw 'send-unverified' }
            $now=Get-MessageEvidence $after $message
            if ($now.matching.Count -gt $before.matching.Count -and $now.lastId -and $now.lastId -notin $before.matching -and
                (Get-SendEditorText $after.editor).Length -eq 0) {
                return @{verified=$true;recipient=$recipient;text=$message}
            }
        } while ([DateTime]::UtcNow -lt $until)
    } catch { throw 'send-unverified' }
    throw 'send-unverified'
}
`;
