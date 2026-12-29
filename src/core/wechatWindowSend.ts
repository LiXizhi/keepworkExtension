// Included in the same PowerShell process as Resolve-Grant and Read-Window.
export const wechatWindowSend = String.raw`
function Assert-WechatKeyboardIdle() {
    if ($null -ne $request.typingEvent -and [WxTyping]::Blocked()) { throw 'typing-deferred' }
}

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
    Assert-WechatKeyboardIdle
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
            Assert-WechatKeyboardIdle
            if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
            if ([DateTime]::UtcNow -ge $wakeBy) { throw 'window-in-tray' }
            Start-Sleep -Milliseconds 100
        }
        if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
        $foreground=[WxWindow]::GetForegroundWindow()
    } else {
        if (![WxWindow]::IsIconic($handle) -and $foreground -eq $handle) { return }
        $showCommand=if ([WxWindow]::IsIconic($handle)) { 9 } else { 5 }
        Assert-WechatKeyboardIdle
        [void][WxWindow]::ShowWindowAsync($handle,$showCommand)
    }
    Assert-WechatKeyboardIdle
    [WxWindow]::ActivateWindow($handle,$foreground)
    Assert-WechatKeyboardIdle
    $until=[DateTime]::UtcNow.AddSeconds(2)
    if (($allowListFocus -or ($grant.sendMode -is [string] -and $grant.sendMode -ceq 'session')) -and [WxWindow]::GetForegroundWindow() -ne $handle) {
        # No foreground confirmation form exists in this mode. Ask the verified window's own UIA provider for focus.
        try {
            $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
            if ($root.Current.ProcessId -eq $grant.pid) {
                # Restoring a covered group must not activate a different session.
                # Focus the verified transcript itself, never the editor.
                if ($request.background -eq $true -and $request.recipient -and
                    ($request.ifCurrent -ceq $request.recipient -or $request.quote)) {
                    if (!(Test-RecipientTitle $root $grant.pid $request.recipient)) { throw 'chat-changed' }
                    $list=Find-SendElement $root ([Windows.Automation.AutomationElement]::AutomationIdProperty) 'chat_message_list' $grant.pid
                    if (!$list -or $list.Current.ControlType -ne [Windows.Automation.ControlType]::List) { throw 'chat-changed' }
                } else {
                    $list=Find-SessionList $root
                }
                if ($list -and $list.Current.ProcessId -eq $grant.pid) {
                    Assert-WechatKeyboardIdle
                    $list.SetFocus()
                }
            }
        } catch {
            # A provider can reject a focus request. Only the foreground HWND below authorizes input.
        }
        Assert-WechatKeyboardIdle
        if ([WxWindow]::GetForegroundWindow() -ne $handle) { [void][WxWindow]::FlashWindow($handle,$true) }
        $until=[DateTime]::UtcNow.AddSeconds(8)
    }
    do {
        Assert-WechatKeyboardIdle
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
    try {
        if ($packet.action -eq 'read-chat') { return Read-ChatWindow $packet $foreground }
        if ($packet.action -eq 'directory') {
            Restore-WxReadWindow $grant $handle $true
            return Read-WxDirectory $grant $null
        }
        if ($packet.rowKey) { Assert-WxTarget $packet $true }
        try { return Send-WindowMessage $packet }
        catch {
            if ($null -ne $request.typingEvent -and [WxTyping]::Deferred) { throw }
            # Only explicit pre-dispatch refusals are drafts. Unknown outcomes are never retried.
            if ($packet.quote -and $_.Exception.Message -in 'send-target','send-review','send-draft','send-editor','send-hit','send-button','send-transcript') {
                return @{verified=$false;notSent=$true}
            }
            throw
        }
    } finally {
        try {
            # A background reply must stay in the chat it just verified.
            # History hands focus back before scrolling. Never take it back
            # from a user who chose to interact with WeChat during the read.
            if ($packet.stayInChat -eq $true -or ($packet.action -eq 'read-chat' -and $packet.includeHistory -eq $true)) { throw 'stay' }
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
    Assert-WechatKeyboardIdle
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

function Open-SendRecipient($grant,[string]$recipient,$rowKey=$null) {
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
    if ($rowKey -and (Get-WxRowKey $row) -cne $rowKey) { throw 'send-target' }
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

function Get-SendView($grant, [string]$recipient, [switch]$Receipt) {
    $root=Get-SendRoot $grant; $ae=[Windows.Automation.AutomationElement]
    if (!(Test-RecipientTitle $root $grant.pid $recipient)) { throw 'send-target' }
    $editor=Find-SendElement $root $ae::AutomationIdProperty 'chat_input_field' $grant.pid
    if (!$editor -or $editor.Current.ControlType -ne [Windows.Automation.ControlType]::Edit -or !$editor.Current.IsEnabled) { throw 'send-editor' }
    $list=Find-SendElement $root $ae::AutomationIdProperty 'chat_message_list' $grant.pid
    if (!$list -or $list.Current.ControlType -ne [Windows.Automation.ControlType]::List -or
        $list.Current.ClassName -cne 'mmui::RecyclerListView') { throw 'send-transcript' }
    # Qt can hide or rebuild the send button once the editor clears.
    if ($Receipt) { return @{editor=$editor;list=$list;processId=$grant.pid} }
    $sendNames=[Windows.Automation.OrCondition]::new((Property-Is $ae::NameProperty '发送'),(Property-Is $ae::NameProperty 'Send'))
    $sendCondition=[Windows.Automation.AndCondition]::new($sendNames,(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Button)))
    $buttons=@($root.FindAll('Descendants',$sendCondition) | Where-Object {$_.Current.ProcessId -eq $grant.pid -and !$_.Current.IsOffscreen})
    if ($buttons.Count -ne 1) { throw 'send-button' }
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
    Assert-WechatKeyboardIdle
    $value.SetValue($message)
}

function Get-QuoteTarget($view,$quote) {
    if (($view.list.GetRuntimeId() -join '.') -cne ($quote.transcriptId -join '.')) { throw 'send-review' }
    $rows=$view.list.FindAll('Children',(Property-Is ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::ListItem)))
    if (!$rows.Count) { throw 'send-review' }
    $target=$rows[$rows.Count-1]
    if ($quote.requireNative -is [bool] -and $quote.requireNative) {
        # Match the Rust observer's visible bubbles, ignoring day separators.
        # Earlier questions may have identical text. Only the observed ID can win.
        $target=$null; $tail=$null
        $wanted=$quote.bubbleId -join '.'
        foreach ($row in $rows) {
            $info=$row.Current
            if ($info.ProcessId -ne $view.processId -or $info.IsOffscreen -or
                $info.AutomationId -cnotmatch '(?:^|\.)chat_bubble_item_view$') { continue }
            $tail=$row.GetRuntimeId() -join '.'
            if (!$tail) { throw 'send-review' }
            if ($tail -ceq $wanted) {
                if ($target) { throw 'send-review' }
                $target=$row
            }
        }
        if (!$target -or $tail -cne ($quote.tailBubbleId -join '.')) { throw 'send-review' }
    }
    $c=$target.Current
    # A reply can itself quote an older message. Verify the entire incoming UIA
    # name, even though the composer previews only the newly written question.
    $bubble=if ($null -ne $quote.rawBubbleText) { $quote.rawBubbleText } else { $quote.question }
    if ($c.ProcessId -ne $view.processId -or $c.IsOffscreen -or $c.ClassName -cne 'mmui::ChatTextItemView' -or
        $c.AutomationId -cnotmatch '(?:^|\.)chat_bubble_item_view$' -or
        ($target.GetRuntimeId() -join '.') -cne ($quote.bubbleId -join '.') -or
        !$bubble -or ![string]::Equals($c.Name,$bubble,[StringComparison]::Ordinal)) { throw 'send-review' }
    return $target
}

function Open-QuoteMenu($grant,$view,$quote) {
    $handle=Resolve-Grant $grant
    if (!$handle -or [WxWindow]::GetForegroundWindow() -ne $handle) { throw 'send-review' }
    $ae=[Windows.Automation.AutomationElement]
    $row=Get-QuoteTarget $view $quote
    $rect=$row.Current.BoundingRectangle
    $scale=[WxWindow]::GetDpiForWindow($handle)/96
    # Qt exposes the whole row, including avatar, nickname and whitespace, as one ListItem.
    $x=[int]($rect.Left+80*$scale); $y=[int]($rect.Top+40*$scale)
    $point=[Windows.Point]::new($x,$y)
    if (!$rect.Contains($point) -or !$view.list.Current.BoundingRectangle.Contains($point) -or
        ![Windows.Automation.Automation]::Compare($ae::FromPoint($point),$row)) { throw 'send-hit' }
    $prior=@([WxWindow]::ProcessWindows($grant.pid) | Where-Object { [WxWindow]::IsWindowVisible($_) })
    Assert-WechatKeyboardIdle
    if ([WxWindow]::RightClickBubble($handle,$grant.pid,$x,$y) -ne 1) { throw 'send-hit' }
    # An interrupted menu or preview belongs to the user. Never close it with
    # a global Escape or retry the send on top of it.
    if ($null -ne $request.typingEvent) { [WxTyping]::ManualReview=$true }
    for ($i=0;$i -lt 12;$i++) {
        Start-Sleep -Milliseconds 80
        Assert-WechatKeyboardIdle
        $new=@([WxWindow]::ProcessWindows($grant.pid) | Where-Object { $_ -notin $prior -and [WxWindow]::IsWindowVisible($_) })
        if (!$new.Count) { continue }
        if ($new.Count -ne 1) { throw 'send-review' }
        $menu=$ae::FromHandle($new[0])
        $area=$menu.Current.BoundingRectangle
        $area.Inflate(32*$scale,32*$scale)
        if ($menu.Current.ClassName -cne 'mmui::XMenu' -or !$area.Contains($point) -or
            $menu.Current.ProcessId -ne $grant.pid -or ![WxWindow]::SearchHasForeground($handle,$grant.pid)) { throw 'send-review' }
        return $menu
    }
}

function Get-QuotePreview($view) {
    $walker=[Windows.Automation.TreeWalker]::RawViewWalker
    $inputView=$view.editor
    for ($i=0;$i -lt 6 -and $inputView -and $inputView.Current.ClassName -cne 'mmui::ChatInputView';$i++) {
        $inputView=$walker.GetParent($inputView)
    }
    if (!$inputView -or $inputView.Current.ClassName -cne 'mmui::ChatInputView') { throw 'send-editor' }
    $class=[Windows.Automation.AutomationElement]::ClassNameProperty
    $bars=$inputView.FindAll('Descendants',(Property-Is $class 'mmui::ComposeReferView'))
    if (!$bars.Count) { return }
    if ($bars.Count -ne 1 -or $bars[0].Current.IsOffscreen -or $bars[0].Current.ProcessId -ne $view.processId) { throw 'send-review' }
    $refer=Find-SendElement $bars[0] $class 'mmui::ReferView' $view.processId
    if (!$refer) { throw 'send-review' }
    $label=Find-SendElement $refer $class 'mmui::XTextView' $view.processId
    if (!$label) { throw 'send-review' }
    return @{id=($bars[0].GetRuntimeId() -join '.');label=$label.Current.Name}
}

function Get-NativeQuoteSender([string]$label,[string]$question) {
    # Split once. An inner colon belongs to the question, never to the sender.
    $separator=$label.IndexOfAny([char[]]':：')
    if ($separator -lt 1 -or $separator -gt 100) { throw 'send-review' }
    $sender=$label.Substring(0,$separator)
    if ($sender.Trim().Length -ne $sender.Length -or $sender -match '[\p{Cc}\p{Zl}\p{Zp}]' -or
        $sender.StartsWith('[') -or $sender.StartsWith('@') -or $sender.StartsWith('＠')) { throw 'send-review' }
    $body=$label.Substring($separator+1).Replace([char]0x2005,[char]32).Trim([char]32)
    $expected=$question.Replace([char]0x2005,[char]32).Trim([char]32)
    if (!$expected.Length -or ![string]::Equals($body,$expected,[StringComparison]::Ordinal)) { throw 'send-review' }
    return $sender
}

function Test-QuoteLabel([string]$label,$quote,[switch]$Receipt) {
    # Compare the entire preview, never just a substring of a repeated question.
    # The mention separator is U+2005 in chat but may be a space in a summary.
    $label=$label.Replace([char]0x2005,[char]32)
    $question=$quote.question.Replace([char]0x2005,[char]32)
    # Qt can trim spaces in the preview/receipt, even when the original UIA
    # bubble has a leading space. Never trim the sender or the raw target.
    $prefixes=@(($quote.sender+': '),($quote.sender+'：'))
    if ($quote.requireNative -is [bool] -and $quote.requireNative) { $prefixes+=($quote.sender+':') }
    if ($Receipt) { $prefixes+=('引用 '+$quote.sender+' 的消息 : ') }
    $question=$question.Trim([char]32)
    if (!$question.Length) { return $false }
    foreach ($prefix in $prefixes) {
        if ($label.StartsWith($prefix,[StringComparison]::Ordinal) -and
            [string]::Equals($label.Substring($prefix.Length).Trim([char]32),$question,[StringComparison]::Ordinal)) { return $true }
    }
    return $false
}

function Select-QuoteItem($grant,$menu) {
    $hwnd=[IntPtr]$menu.Current.NativeWindowHandle
    $selected=$false
    $rows=$menu.FindAll('Descendants',(Property-Is ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::MenuItem)))
    $items=@($rows |
        Where-Object {$_.Current.ProcessId -eq $grant.pid -and $_.Current.IsEnabled -and !$_.Current.IsOffscreen -and
            $_.Current.ClassName -ceq 'mmui::XMenuView' -and $_.Current.Name -cin '引用','Quote','Reply','引用回复','引用回覆'})
    if ($items.Count -eq 1) {
        # Qt's FromPoint can return the popup itself. Require one menu row at
        # the point and the exact newly opened HWND for the physical click.
        $rect=$items[0].Current.BoundingRectangle
        $x=[int]($rect.Left+$rect.Width/2); $y=[int]($rect.Top+$rect.Height/2)
        $point=[Windows.Point]::new($x,$y)
        $hit=@($rows | Where-Object { $_.Current.BoundingRectangle.Contains($point) })
        if ($hit.Count -eq 1 -and [Windows.Automation.Automation]::Compare($hit[0],$items[0]) -and
            $menu.Current.BoundingRectangle.Contains($point)) {
            Assert-WechatKeyboardIdle
            $result=[WxWindow]::ClickQuoteItem((Resolve-Grant $grant),$grant.pid,$x,$y,$hwnd)
            if ($result -eq 0) { throw 'send-review' }
            $selected=$result -eq 1
        }
    }
    if (!$selected -and $hwnd -and [WxWindow]::IsWindowVisible($hwnd) -and
        [WxWindow]::GetForegroundWindow() -in @((Resolve-Grant $grant),$hwnd) -and
        [WxWindow]::WindowProcess($hwnd) -eq $grant.pid) {
        Assert-WechatKeyboardIdle
        [Windows.Forms.SendKeys]::SendWait('{ESC}')
    }
    for ($i=0;$i -lt 10 -and [WxWindow]::IsWindowVisible($hwnd);$i++) { Start-Sleep -Milliseconds 60 }
    if (!$hwnd -or [WxWindow]::IsWindowVisible($hwnd)) { throw 'send-review' }
    return $selected
}

function Start-GroupQuote($packet,$view) {
    $grant=$packet.window; $quote=$packet.quote
    $native=$quote.requireNative -is [bool] -and $quote.requireNative
    if ($packet.stayInChat -ne $true -or $packet.background -ne $true -or $grant.chatReadVersion -ne 1 -or
        $grant.sendMode -cne 'session' -or !$quote.transcriptId.Count -or !$quote.bubbleId.Count -or
        !$quote.question -or !$quote.body -or
        ($null -ne $quote.requireNative -and $quote.requireNative -isnot [bool])) { throw 'send-invalid' }
    if ($native) {
        if (!$quote.tailBubbleId.Count -or $quote.body -isnot [string] -or $quote.question -isnot [string] -or
            ($null -ne $quote.sender -and ($quote.sender -isnot [string] -or !$quote.sender.Length)) -or
            ![string]::Equals($packet.text,$quote.body,[StringComparison]::Ordinal)) { throw 'send-invalid' }
    } elseif (!$quote.sender -or
        ![string]::Equals($packet.text,('@'+$quote.sender+' '+$quote.body),[StringComparison]::Ordinal)) { throw 'send-invalid' }
    if ((Get-SendEditorText $view.editor).Length -or (Get-QuotePreview $view)) { throw 'send-draft' }
    $original=$view.editor.Current.BoundingRectangle
    $menu=Open-QuoteMenu $grant $view $quote
    $selected=$false
    if ($menu) {
        [void](Get-QuoteTarget $view $quote)
        if ((Get-SendEditorText $view.editor).Length -or (Get-QuotePreview $view)) { throw 'send-draft' }
        $selected=Select-QuoteItem $grant $menu
    }
    for ($i=0;$i -lt 12;$i++) {
        Start-Sleep -Milliseconds 80
        Assert-WechatKeyboardIdle
        $preview=Get-QuotePreview $view
        if ($preview -or !$selected) { break }
    }
    $fresh=Get-SendView $grant $packet.recipient
    [void](Get-QuoteTarget $fresh $quote)
    if (![Windows.Automation.Automation]::Compare($view.editor,$fresh.editor) -or
        [WxWindow]::GetForegroundWindow() -ne (Resolve-Grant $grant) -or
        (Get-SendEditorText $fresh.editor).Length) { throw 'send-draft' }
    if ($preview) {
        if (!$selected -or !$preview.id) { throw 'send-review' }
        if ($native -and $null -eq $quote.sender) {
            $quote.sender=Get-NativeQuoteSender $preview.label $quote.question
        }
        if (!(Test-QuoteLabel $preview.label $quote)) { throw 'send-review' }
        if ($native) { Confirm-GroupQuote $fresh $quote $preview.id }
        return $preview.id
    }
    if ($native) { throw 'send-review' }
    # Only an unchanged empty composer permits the original text mention.
    if (!$original.Equals($fresh.editor.Current.BoundingRectangle) -or (Get-QuotePreview $fresh)) { throw 'send-review' }
    if ($null -ne $request.typingEvent) { [WxTyping]::ManualReview=$false }
}

function Confirm-GroupQuote($view,$quote,$previewId) {
    [void](Get-QuoteTarget $view $quote)
    $current=Get-QuotePreview $view
    if ($previewId) {
        if ($current.id -cne $previewId -or !(Test-QuoteLabel $current.label $quote)) { throw 'send-review' }
    } elseif ($current -or $quote.requireNative) { throw 'send-review' }
}

function Get-MessageEvidence($view,[string]$message,$quote=$null) {
    $ae=[Windows.Automation.AutomationElement]
    $items=$view.list.FindAll('Children',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)))
    $matching=@(); $lastId=$null
    foreach ($item in $items) {
        if ($item.Current.ProcessId -ne $view.processId -or $item.Current.IsOffscreen -or
            $item.Current.AutomationId -cnotmatch '(?:^|\.)chat_bubble_item_view$') { continue }
        # Only another visible bubble can supersede the last one, never a divider or recycled offscreen row.
        $lastId=$null
        $name=$item.Current.Name
        if ($quote) {
            if ($item.Current.ClassName -cnotin 'mmui::ChatTextItemView','mmui::ChatReferItemView') { continue }
            if (![string]::Equals($name,$message,[StringComparison]::Ordinal)) {
                if (!$name.StartsWith($message,[StringComparison]::Ordinal)) { continue }
                $suffix=$name.Substring($message.Length)
                if ($suffix -notmatch '^\r?\n' -or !(Test-QuoteLabel ($suffix -replace '^\r?\n','') $quote -Receipt)) { continue }
            }
        } elseif ($item.Current.ClassName -cne 'mmui::ChatTextItemView' -or
            ![string]::Equals($name,$message,[StringComparison]::Ordinal)) { continue }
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
    if ($packet.quote -and $packet.stayInChat -ne $true) { throw 'send-invalid' }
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
                if ($packet.rowKey -or $_.Exception.Message -notin 'chat-target','send-target','chat-ambiguous') { throw }
                if ($_.Exception.Message -eq 'chat-ambiguous' -or [DateTime]::UtcNow -ge $readyBy) {
                    $recipient=Open-SendRecipientFromSearch $grant $requested $message
                    $confirmedSearch=$true
                    break
                }
            }
            Start-Sleep -Milliseconds 150
        }
        $matchedAlias=![string]::Equals($recipient,$requested,[StringComparison]::Ordinal)
        if ($packet.rowKey -and $matchedAlias) { throw 'send-target' }
        if (!$confirmedSearch -and ($matchedAlias -or $grant.sendMode -isnot [string] -or $grant.sendMode -cne 'session')) {
            Confirm-WindowMessage $recipient $message $grant
            Enter-SendWindow $grant
        }
        if ($packet.rowKey) { Assert-WxTarget $packet $false }
        if (!$confirmedSearch) { Open-SendRecipient $grant $recipient $packet.rowKey }
    }
    $view=Get-SendView $grant $recipient
    $previewId=$null; $quoted=$null
    if ($packet.quote) {
        $previewId=Start-GroupQuote $packet $view
        if ($previewId) { $quoted=$packet.quote; $message=$quoted.body }
    }
    $draft=Get-SendEditorText $view.editor
    if ($packet.quote -and $draft.Length) { throw 'send-draft' }
    if ($draft.Length -ne 0 -and ![string]::Equals($draft,$message,[StringComparison]::Ordinal)) { throw 'send-draft' }
    $before=Get-MessageEvidence $view $message $quoted
    Assert-WechatKeyboardIdle
    if ($packet.rowKey) { Assert-WxSelected $packet }
    if ($draft.Length -eq 0) { Set-SendEditorText $view.editor $message }
    if ($null -ne $request.typingEvent) { [WxTyping]::ManualReview=$true }
    Assert-WechatKeyboardIdle
    $checked=Get-SendView $grant $recipient
    if (![Windows.Automation.Automation]::Compare($checked.editor,$view.editor) -or
        ![Windows.Automation.Automation]::Compare($checked.list,$view.list) -or
        ![Windows.Automation.Automation]::Compare($checked.send,$view.send) -or
        ![string]::Equals((Get-SendEditorText $checked.editor),$message,[StringComparison]::Ordinal)) { throw 'send-review' }
    if (!$checked.send.Current.IsEnabled) { throw 'send-button' }
    if ($packet.quote) {
        Confirm-GroupQuote $checked $packet.quote $previewId
        if (!(Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $recipient) -or
            ![string]::Equals((Get-SendEditorText $checked.editor),$message,[StringComparison]::Ordinal)) { throw 'send-review' }
    }
    if ($packet.rowKey) { Assert-WxSelected $packet }
    try { Click-SendElement $grant $checked.send }
    catch {
        # A lost mouse acknowledgement can still leave a completed send. Never click twice.
        if ($_.Exception.Message -ne 'send-unverified') { throw }
    }
    $until=[DateTime]::UtcNow.AddSeconds(6)
    do {
        Start-Sleep -Milliseconds 180
        try {
            $after=Get-SendView $grant $recipient -Receipt
            if (![Windows.Automation.Automation]::Compare($after.list,$checked.list)) { throw 'send-unverified' }
            $now=Get-MessageEvidence $after $message $quoted
            if ($now.matching.Count -gt $before.matching.Count -and $now.lastId -and $now.lastId -notin $before.matching -and
                (Get-SendEditorText $after.editor).Length -eq 0) {
                $receipt=@{verified=$true;recipient=$recipient;requestedRecipient=$requested;text=$message}
                if ($quoted) {
                    if (Get-QuotePreview $after) { continue }
                    $receipt.quotedBubbleId=$quoted.bubbleId
                    if ($quoted.requireNative) { $receipt.quotedSender=$quoted.sender }
                }
                return $receipt
            }
        } catch {
            # Transient UIA elements may disappear during layout. Only retry the read,
            # and stop immediately on a lost grant, changed recipient or different list.
            if ($_.Exception.Message -in 'gone','send-target','send-unverified') { throw 'send-unverified' }
        }
    } while ([DateTime]::UtcNow -lt $until)
    throw 'send-unverified'
}
`;
