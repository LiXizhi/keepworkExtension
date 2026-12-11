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
            if ($target) { [WxWindow]::ActivateWindow($target,[WxWindow]::GetForegroundWindow()) }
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
    # Only wake-window may restore a background window. The user can minimize
    # again while a draft is being generated or between observing and opening.
    if ($request.background -eq $true -and
        (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle))) { throw 'chat-changed' }
    $foreground=[WxWindow]::GetForegroundWindow()
    if (![WxWindow]::IsWindowVisible($handle)) {
        if (!(Open-WechatTrayWindow $grant)) { throw 'window-in-tray' }
        $wakeBy=[DateTime]::UtcNow.AddSeconds(5)
        while (![WxWindow]::IsWindowVisible($handle)) {
            if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
            if ([DateTime]::UtcNow -ge $wakeBy) { throw 'window-in-tray' }
            Start-Sleep -Milliseconds 100
        }
        if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
        $foreground=[WxWindow]::GetForegroundWindow()
    } else {
        if (![WxWindow]::IsIconic($handle) -and $foreground -eq $handle) { return }
        $showCommand=if ([WxWindow]::IsIconic($handle)) { 9 } else { 5 }
        [void][WxWindow]::ShowWindowAsync($handle,$showCommand)
    }
    [WxWindow]::ActivateWindow($handle,$foreground)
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

function Invoke-WindowChat($packet) {
    $grant=$packet.window
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    $foreground=[WxWindow]::GetForegroundWindow()
    $visible=[WxWindow]::IsWindowVisible($handle)
    $minimized=[WxWindow]::IsIconic($handle)
    try {
        if ($packet.action -eq 'read-chat') { return Read-ChatWindow $packet }
        return Send-WindowMessage $packet
    } finally {
        try {
            # A background reply must stay in the chat it just verified.
            if ($packet.stayInChat -eq $true) { throw 'stay' }
            if ((Resolve-Grant $grant) -eq $handle -and [WxWindow]::GetForegroundWindow() -eq $handle) {
                if ($foreground -ne $handle -and $foreground -ne [IntPtr]::Zero) {
                    [WxWindow]::ActivateWindow($foreground,$handle)
                }
                # Do not hide or minimize WeChat after a send. The user wants a
                # restored window to stay open.
            }
        } catch {
            # Desktop cleanup must not replace a verified send receipt or read result.
        }
    }
}

function Click-SendElement($grant,$element,[bool]$searchPopup=$false) {
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    $foreground=if ($searchPopup) { [WxWindow]::SearchHasForeground($handle,$grant.pid) }
        else { [WxWindow]::GetForegroundWindow() -eq $handle }
    if (!$foreground -or $element.Current.ProcessId -ne $grant.pid -or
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
    $result=if ($searchPopup) { [WxWindow]::ClickVerifiedSearchResult($handle,$grant.pid,[int]$point.X,[int]$point.Y) }
        else { [WxWindow]::ClickVerifiedClient($handle,$grant.pid,[int]$point.X,[int]$point.Y) }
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

function Get-SearchRecipients($grant,[string]$query) {
    $ae=[Windows.Automation.AutomationElement]
    $list=Find-SendElement (Get-SendRoot $grant) $ae::AutomationIdProperty 'search_list' $grant.pid
    if (!$list -or $list.Current.ControlType -ne [Windows.Automation.ControlType]::List) { return }
    $rows=$list.FindAll('Children',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)))
    $section=''
    foreach ($row in $rows) {
        $info=$row.Current
        if ($info.ProcessId -ne $grant.pid) { continue }
        $name=$info.Name; $id=$info.AutomationId
        if (!$id) { $section=$name; continue }
        if ($info.IsOffscreen -or !$info.IsEnabled -or !$name) { continue }
        $knownContact=$section -cin '联系人','最常使用' -and $id -ceq ('search_item_'+$name)
        $fileTransfer=$section -ceq '功能' -and $query -ceq '文件传输助手' -and
            $id -ceq 'search_item_function_文件传输助手' -and $name -ceq $query
        if (!$fileTransfer -and (!$knownContact -or (!$name.Equals($query,[StringComparison]::Ordinal) -and
            ($query.Length -lt 2 -or !$name.Contains($query))))) { continue }
        $details=(@($info.HelpText,$info.ItemStatus) | Where-Object { $_ -and $_ -cne $name } | Select-Object -Unique) -join ' · '
        $label=if ($details) { $name+' · '+$details } else { $name }
        [pscustomobject]@{name=$name; label=$label; key=($id+[char]31+$label); row=$row}
    }
}

function Select-SearchRecipient($candidates,[string]$message) {
    $form=New-Object Windows.Forms.Form -Property @{
        Text='Keepwork · 确认微信收件人'; Width=540; Height=440; StartPosition='CenterScreen'
        TopMost=$true; ShowInTaskbar=$true; FormBorderStyle='FixedDialog'; MaximizeBox=$false; MinimizeBox=$false
    }
    $timeout=New-Object Windows.Forms.Timer -Property @{Interval=110000}
    try {
        $label=New-Object Windows.Forms.Label -Property @{
            Left=16;Top=16;Width=490;Height=44;Text='找到多个匹配的联系人。请选择能确认身份的一位。'
        }
        $list=New-Object Windows.Forms.ListBox -Property @{Left=16;Top=62;Width=490;Height=180;HorizontalScrollbar=$true}
        foreach ($candidate in $candidates) { [void]$list.Items.Add($candidate.label) }
        $select=New-Object Windows.Forms.Button -Property @{Left=280;Top=350;Width=108;Height=34;Text='确认发送';DialogResult='OK';Enabled=$false}
        $cancel=New-Object Windows.Forms.Button -Property @{Left=396;Top=350;Width=108;Height=34;Text='取消';DialogResult='Cancel'}
        $list.add_SelectedIndexChanged({
            $index=$list.SelectedIndex
            $select.Enabled=$index -ge 0 -and @($candidates | Where-Object key -CEQ $candidates[$index].key).Count -eq 1
            $label.Text=if ($index -ge 0 -and !$select.Enabled) {
                '微信没有提供足够信息区分同名联系人。请在微信里打开目标会话后重试。'
            } else { '找到多个匹配的联系人。请选择能确认身份的一位。' }
        })
        $body=New-Object Windows.Forms.TextBox -Property @{Left=16;Top=250;Width=490;Height=90;Multiline=$true;ReadOnly=$true;Text=$message;ScrollBars='Vertical'}
        $form.Controls.AddRange(@($label,$list,$body,$select,$cancel))
        $form.CancelButton=$cancel
        $form.add_Shown({[void][WxWindow]::ShowWindow($form.Handle,5);$form.Activate()})
        $timeout.add_Tick({$form.Tag='timeout';$form.Close()})
        $timeout.Start()
        $answer=$form.ShowDialog()
        if ($form.Tag -eq 'timeout') { throw 'send-timeout' }
        if ($answer -ne 'OK' -or $list.SelectedIndex -lt 0) { throw 'send-denied' }
        return $candidates[$list.SelectedIndex].key
    } finally { $timeout.Dispose(); $form.Dispose() }
}

function Open-SendRecipientFromSearch($grant,[string]$requested,[string]$message) {
    $query=if ($requested -ceq '传输助手') { '文件传输助手' } else { $requested }
    $ae=[Windows.Automation.AutomationElement]
    $search=Find-SendElement (Get-SendRoot $grant) $ae::NameProperty '搜索' $grant.pid
    if (!$search -or $search.Current.ControlType -ne [Windows.Automation.ControlType]::Edit) { throw 'send-target' }
    $value=$null
    if (!$search.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$value) -or
        $value.Current.IsReadOnly -or ![string]::IsNullOrEmpty($value.Current.Value)) { throw 'send-target' }
    try {
        Click-SendElement $grant $search
        if (![string]::IsNullOrEmpty($value.Current.Value)) { throw 'send-target' }
        $value.SetValue($query)
        $until=[DateTime]::UtcNow.AddSeconds(4)
        $previous=$null; $stable=$false
        do {
            if ($value.Current.Value -cne $query) { throw 'send-target' }
            $options=@(Get-SearchRecipients $grant $query)
            $signature=($options.key -join [char]30)
            if ($options.Count -and $signature -ceq $previous) { $stable=$true; break }
            $previous=$signature
            Start-Sleep -Milliseconds 180
        } while ([DateTime]::UtcNow -lt $until)
        if (!$stable) { throw 'send-target' }
        $key=$options[0].key
        if ($null -eq $message) {
            if ($query -cne '文件传输助手' -or $options.Count -ne 1 -or $options[0].name -cne $query) { throw 'chat-target' }
        } elseif ($options.Count -gt 1) {
            $key=Select-SearchRecipient $options $message
        } else { Confirm-WindowMessage $options[0].name $message $grant }
        Enter-SendWindow $grant $true
        if ($value.Current.Value -cnotin '',$query) { throw 'send-target' }
        if ($value.Current.Value -ceq '' -or !@(Get-SearchRecipients $grant $query | Where-Object key -CEQ $key).Count) {
            try { Click-SendElement $grant $search } catch { throw 'search-reopen-hit' }
            if ($value.Current.Value -ceq '') { $value.SetValue($query) }
        }
        $until=[DateTime]::UtcNow.AddSeconds(3)
        do {
            if ($value.Current.Value -cne $query) { throw 'send-target' }
            $matches=@(Get-SearchRecipients $grant $query | Where-Object key -CEQ $key)
            if ($matches.Count -gt 1) { throw 'chat-ambiguous' }
            if ($matches.Count -eq 1) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $until)
        if ($matches.Count -ne 1) { throw 'send-target' }
        $candidate=$matches[0]
        $invoked=$false
        try { Click-SendElement $grant $candidate.row $true; $invoked=$true }
        catch { if ($_.Exception.Message -eq 'send-unverified') { $invoked=$true } }
        $invoke=$null
        if (!$invoked -and $candidate.row.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)) {
            try { $invoke.Invoke(); $invoked=$true } catch {}
        }
        if (!$invoked) {
            $selection=$null
            if ($candidate.row.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$selection)) {
                try {
                    $selection.Select()
                    if (Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $candidate.name) { return $candidate.name }
                    $candidate.row.SetFocus()
                } catch {}
                $focus=$ae::FocusedElement
                $sameResult=$focus -and [Windows.Automation.Automation]::Compare($focus,$candidate.row)
                $sameSearch=$focus -and [Windows.Automation.Automation]::Compare($focus,$search)
                $handle=Resolve-Grant $grant
                if ($handle -and $value.Current.Value -ceq $query -and ($sameResult -or $sameSearch) -and $selection.Current.IsSelected) {
                    $invoked=[WxWindow]::OpenSelectedSearchResult($handle,$grant.pid)
                }
            }
            if (!$invoked) { throw 'search-result-hit' }
        }
        $until=[DateTime]::UtcNow.AddSeconds(3)
        do {
            if (Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $candidate.name) { return $candidate.name }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $until)
        throw 'send-target'
    } finally {
        try {
            if ((Resolve-Grant $grant) -and $value.Current.Value -ceq $query) { $value.SetValue('') }
        } catch {}
    }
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
    if ($packet.stayInChat -eq $true) {
        if ($grant.sendMode -cne 'session' -or !(Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $recipient)) { throw 'send-target' }
        $requested=$recipient
        # Do not focus the session list. That activates the selected private chat.
        Enter-SendWindow $grant $false
        if (!(Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $recipient)) { throw 'send-target' }
    } else {
        $requested=$recipient; $confirmedSearch=$false
        Enter-SendWindow $grant $true
        # Restoring a window can make the HWND visible before Qt rebuilds its session list.
        # Retry only the read-only lookup, before showing confirmation or interacting with the chat.
        $readyBy=[DateTime]::UtcNow.AddSeconds(4)
        while ($true) {
            try {
                $recipient=Get-ChatRecipient (Get-SendRoot $grant) $grant.pid $requested
                break
            } catch {
                if ($_.Exception.Message -notin 'chat-target','send-target','chat-ambiguous') { throw }
                if ($_.Exception.Message -eq 'chat-ambiguous' -or [DateTime]::UtcNow -ge $readyBy) {
                    $recipient=Open-SendRecipientFromSearch $grant $requested $message
                    $confirmedSearch=$true
                    break
                }
            }
            Start-Sleep -Milliseconds 150
        }
        $matchedAlias=![string]::Equals($recipient,$requested,[StringComparison]::Ordinal)
        if (!$confirmedSearch -and ($matchedAlias -or $grant.sendMode -isnot [string] -or $grant.sendMode -cne 'session')) {
            Confirm-WindowMessage $recipient $message $grant
            Enter-SendWindow $grant
        }
        if (!$confirmedSearch) { Open-SendRecipient $grant $recipient }
    }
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
                return @{verified=$true;recipient=$recipient;requestedRecipient=$requested;text=$message}
            }
        } while ([DateTime]::UtcNow -lt $until)
    } catch { throw 'send-unverified' }
    throw 'send-unverified'
}
`;
