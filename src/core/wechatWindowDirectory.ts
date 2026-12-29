// Static Windows helper resource; concatenated in wechatWindowScript without editing its contents.
export const wechatWindowDirectory = String.raw`$validSignatures = @{}
function Is-Official($proc) {
    if (!$proc -or $proc.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) { return $false }
    $exe = $proc.Path
    if (!$exe -or [IO.Path]::GetFileName($exe) -notin 'Weixin.exe','WeChat.exe') { return $false }
    if (!$validSignatures.ContainsKey($exe)) {
        $signature = Get-AuthenticodeSignature -LiteralPath $exe
        $publisher = if ($signature.SignerCertificate) { $signature.SignerCertificate.GetNameInfo('SimpleName', $false) }
        $validSignatures[$exe] = $signature.Status -eq 'Valid' -and $publisher -in @(
            'Tencent Technology (Shenzhen) Company Limited', 'Tencent Technology (Shenzhen) Co., Ltd.',
            'Shenzhen Tencent Computer Systems Company Limited', '腾讯科技（深圳）有限公司', '深圳市腾讯计算机系统有限公司'
        )
    }
    return $validSignatures[$exe]
}
function Get-Identity($proc, [IntPtr]$handle) {
    return @{pid=$proc.Id; started=[string]$proc.StartTime.ToUniversalTime().Ticks; hwnd=[string]$handle.ToInt64()}
}
function Resolve-Grant($grant) {
    if (!$grant -or [string]$grant.hwnd -notmatch '^\d{1,19}$') { return }
    $proc = [WxWindow]::Identity([int]$grant.pid)
    if (!(Is-Official $proc) -or [string]$proc.StartTime.ToUniversalTime().Ticks -ne $grant.started) { return }
    $handle = [IntPtr]([long]$grant.hwnd)
    if ([WxWindow]::OwnsMainHandle($handle, $proc.Id)) { return $handle }
}
function Get-WechatWindowProcesses([bool]$visible) {
    foreach ($owner in [WxWindow]::MainWindowProcesses($visible)) {
        $proc = [WxWindow]::Identity($owner)
        if ($proc -and [IO.Path]::GetFileName($proc.Path) -in 'Weixin.exe','WeChat.exe') { $proc }
    }
}
function Get-Candidates {
    foreach ($proc in @(Get-WechatWindowProcesses $true)) {
        foreach ($handle in [WxWindow]::MainHandles($proc.Id,$true)) {
            $className = [WxWindow]::ClassName($handle)
            if ($className -notin 'WeChatMainWndForPC','WeChatLoginWndForPC','mmui::MainWindow','mmui::LoginWindow') {
                if ($className -notmatch '^Qt\d+QWindow' -or $handle -ne $proc.MainWindowHandle) { continue }
            }
            if (Is-Official $proc) { Get-Identity $proc $handle }
        }
    }
}
function Get-ShellTrayRoot([string]$class) {
    $handle=[WxWindow]::FindWindow($class,[IntPtr]::Zero)
    if (!$handle -or ![WxWindow]::IsWindowVisible($handle)) { return }
    $shell=[WxWindow]::Identity([WxWindow]::WindowProcess($handle))
    if (!$shell -or $shell.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId -or
        $shell.Path -ine (Join-Path $env:SystemRoot 'explorer.exe')) { return }
    return [Windows.Automation.AutomationElement]::FromHandle($handle)
}

function Get-TrayWechatIcon {
    $ae=[Windows.Automation.AutomationElement]
    foreach ($class in 'Shell_TrayWnd','TopLevelWindowForOverflowXamlIsland','NotifyIconOverflowWindow') {
        $root=Get-ShellTrayRoot $class
        if (!$root) { continue }
        $pidForTray=$root.Current.ProcessId
        foreach ($button in $root.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Button)))) {
            $item=$button.Current
            if ($item.ProcessId -eq $pidForTray -and $item.IsEnabled -and !$item.IsOffscreen -and
                $item.AutomationId -ceq 'NotifyItemIcon' -and $item.Name.Trim() -in '微信','WeChat','Weixin') {
                $button
            }
        }
    }
}

function Open-WechatTrayWindow($grant) {
    $handle=Resolve-Grant $grant
    if (!$handle) { return $false }
    if ([WxWindow]::IsWindowVisible($handle)) { return $true }
    # The Win10 overflow button is often absent from UIA. Only open the granted window.
    if ([Environment]::OSVersion.Version.Build -lt 22000 -and $request.action -in 'read-chat','directory','read') {
        if (Open-ClassicWechatTray @($grant)) { return $true }
    }
    $ae=[Windows.Automation.AutomationElement]
    $expanded=$false
    for ($attempt=0;$attempt -lt 5;$attempt++) {
        try {
            $icons=@(Get-TrayWechatIcon)
            if ($icons.Count -gt 1 -or (Resolve-Grant $grant) -ne $handle) { return $false }
            if ($icons.Count -eq 1) {
                $invoke=$null
                if (!$icons[0].TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)) { return $false }
                Assert-WechatKeyboardIdle
                $invoke.Invoke()
                return $true
            }
            if (!$expanded) {
                $root=Get-ShellTrayRoot 'Shell_TrayWnd'
                if ($root) {
                    $buttons=@($root.FindAll('Descendants',(Property-Is $ae::AutomationIdProperty 'SystemTrayIcon')) |
                        Where-Object { !$_.Current.IsOffscreen -and $_.Current.Name -in 'Show Hidden Icons','显示隐藏的图标','显示隐藏图标' })
                    if ($buttons.Count -eq 1) {
                        $invoke=$null
                        if ($buttons[0].TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)) {
                            Assert-WechatKeyboardIdle
                            $invoke.Invoke(); $expanded=$true
                        }
                    }
                }
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
        Start-Sleep -Milliseconds 200
    }
    return $false
}

function Open-ClassicWechatTray($candidates) {
    $shell=Get-ShellTrayRoot 'Shell_TrayWnd'
    if (!$shell) { return $false }
    $tray=[IntPtr]$shell.Current.NativeWindowHandle
    $explorer=$shell.Current.ProcessId
    for ($attempt=0; $attempt -lt 9; $attempt++) {
        if ($attempt) { Start-Sleep -Milliseconds 100 }
        $titles=@()
        foreach ($candidate in $candidates) {
            $handle=Resolve-Grant $candidate
            if (!$handle -or [WxWindow]::IsWindowVisible($handle)) { return $false }
            if ($candidates.Count -gt 1 -and ($candidate.pid -ne $candidates[0].pid -or
                $candidate.started -ne $candidates[0].started -or
                [WxWindow]::ClassName($handle) -notmatch '^Qt[0-9]+QWindowIcon$')) { return $false }
            $title=[WxWindow]::WindowText($handle).Trim()
            if ($title -notin '微信','WeChat','Weixin' -or $title -in $titles) { return $false }
            $titles+=$title
        }
        Assert-WechatKeyboardIdle
        $action=[WxWindow]::InvokeClassicWechat($tray,$explorer,($attempt -eq 0),$titles)
        if ($action -eq 1) { return $true }
        if (!$attempt -and $action -ne 2) { return $false }
    }
    return $false
}
function Restore-TrayCandidate {
    $candidates=@(foreach ($proc in @(Get-WechatWindowProcesses $false)) {
        if (!(Is-Official $proc)) { continue }
        foreach ($handle in [WxWindow]::MainHandles($proc.Id,$false)) {
            $className=[WxWindow]::ClassName($handle)
            if ($className -in 'WeChatMainWndForPC','mmui::MainWindow' -or $className -match '^Qt[0-9]+QWindowIcon$') {
                Get-Identity $proc $handle
            }
        }
    })
    if (!$candidates.Count) { return $false }
    if ([Environment]::OSVersion.Version.Build -lt 22000) {
        try {
            if (Open-ClassicWechatTray $candidates) { return $true }
        } catch { return $false }
    }
    if ($candidates.Count -ne 1) { return $false }
    return Open-WechatTrayWindow $candidates[0]
}
function Select-Grant($persona, $offerSessionSend, $offerChatRead, $offerTargetDraft) {
    $form = New-Object Windows.Forms.Form -Property @{
        Text='Keepwork · 连接本机微信窗口'; Width=520; Height=280; StartPosition='CenterScreen'
        TopMost=$true; ShowInTaskbar=$true; MaximizeBox=$false; MinimizeBox=$false; FormBorderStyle='FixedDialog'
    }
    $timer = New-Object Windows.Forms.Timer -Property @{Interval=110000}
    $scanTimer = New-Object Windows.Forms.Timer -Property @{Interval=100}
    $selection = @{choices=@(); failure=$null; shown=$false; wakeUntil=[DateTime]::MinValue}
    try {
        $label = New-Object Windows.Forms.Label -Property @{Left=18;Top=18;Width=469;Height=88;UseMnemonic=$false}
        $label.Text = '正在查找本机微信窗口并验证应用签名…'
        $box = New-Object Windows.Forms.ComboBox -Property @{Left=20;Top=108;Width=457;DropDownStyle='DropDownList'}
        $allow = New-Object Windows.Forms.Button -Property @{Left=258;Top=164;Width=105;Height=34;Text='同意读取';DialogResult='OK';Enabled=$false}
        $cancel = New-Object Windows.Forms.Button -Property @{Left=372;Top=164;Width=105;Height=34;Text='取消';DialogResult='Cancel'}
        $box.add_SelectedIndexChanged({$allow.Enabled = $box.SelectedIndex -ge 0})
        $form.Controls.AddRange(@($label,$box,$allow,$cancel))
        if ([object]::Equals($offerSessionSend,$true)) {
            $form.Height=345; $allow.Top=226; $cancel.Top=226
            $sendOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowSessionSend';Left=20;Top=146;Width=457;Height=26
                Text='本次连接免逐条确认';Checked=$true;UseMnemonic=$false
            }
            $details=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=175;Width=437;Height=45;UseMnemonic=$false
                Text='勾选后，分身可按你输入的收件人和正文直接发微信消息。断开连接、微信窗口关闭或助手重启后失效。'
            }
            $allow.Text='授权读取和发送'
            $sendOption.add_CheckedChanged({
                $allow.Text=if ($sendOption.Checked) { '授权读取和发送' } else { '同意读取' }
            })
            $form.Controls.AddRange(@($sendOption,$details))
        }
        if ([object]::Equals($offerChatRead,$true)) {
            $top=$allow.Top
            $chatOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowChatRead';Left=20;Top=$top;Width=457;Height=25
                Text='允许读取指定会话的可见消息';Checked=$true;UseMnemonic=$false
            }
            $chatDetails=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=($top+26);Width=437;Height=42;UseMnemonic=$false
                Text='你指定会话后，助手可打开该会话，将窗口中可见的文字消息交给当前分身模型处理。此授权随本次窗口连接失效。'
            }
            $form.Height+=76; $allow.Top+=76; $cancel.Top+=76
            $form.Controls.AddRange(@($chatOption,$chatDetails))
            if ([object]::Equals($request.offerHistory,$true)) {
                $historyOption=New-Object Windows.Forms.CheckBox -Property @{
                    Name='AllowHistory';Left=20;Top=$allow.Top;Width=457;Height=26
                    Text='同步最近 100 条消息（打开指定会话时自动滚动，不限日期）';Checked=$true;UseMnemonic=$false
                }
                $chatOption.add_CheckedChanged({$historyOption.Enabled=$chatOption.Checked})
                $form.Height+=34; $allow.Top+=34; $cancel.Top+=34
                $form.Controls.Add($historyOption)
            }
            if ([object]::Equals($request.offerImagePreview,$true)) {
                $imageOption=New-Object Windows.Forms.CheckBox -Property @{
                    Name='AllowImagePreview';Left=20;Top=$allow.Top;Width=457;Height=26
                    Text='同步可见图片缩略图（仅在本机显示，不交给分身）';Checked=$true;UseMnemonic=$false
                }
                $chatOption.add_CheckedChanged({$imageOption.Enabled=$chatOption.Checked})
                $form.Height+=34; $allow.Top+=34; $cancel.Top+=34
                $form.Controls.Add($imageOption)
            }
        }
        if ([object]::Equals($offerTargetDraft,$true)) {
            $top=$allow.Top
            $targetOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowTargetDraft';Left=20;Top=$top;Width=457;Height=25
                Text='允许自动切换会话并填入草稿（由我手动发送）';Checked=$false;UseMnemonic=$false
            }
            $targetDetails=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=($top+26);Width=437;Height=48;UseMnemonic=$false
                Text='本次连接可核对首屏头像、聊天标题和空输入框。打开聊天可能清除未读，填入会替换剪贴板。请在微信中核对后发送。'
            }
            $form.Height+=80; $allow.Top+=80; $cancel.Top+=80
            $form.Controls.AddRange(@($targetOption,$targetDetails))
            # A request for assisted drafting must not opt the user into sending.
            if ($sendOption) { $sendOption.Checked=$false }
            $updateLabel={
                $allow.Text=if ($sendOption -and $sendOption.Checked) { '授权读取和发送' }
                    elseif ($targetOption.Checked) { '授权读取和填入' } else { '同意读取' }
            }
            $targetOption.add_CheckedChanged($updateLabel)
            if ($sendOption) { $sendOption.add_CheckedChanged($updateLabel) }
        }
        $form.CancelButton=$cancel; $form.AcceptButton=$cancel
        $scanTimer.add_Tick({
            $scanTimer.Stop()
            try {
                # windowsHide can apply SW_HIDE to the first top-level window despite ShowDialog.
                # Explicitly show this HWND once the modal message loop has started.
                if (!$selection.shown) {
                    $handle = $form.Handle
                    [void][WxWindow]::ShowWindow($handle,5)
                    if (![WxWindow]::IsWindowVisible($handle)) { [void][WxWindow]::ShowWindow($handle,5) }
                    if (![WxWindow]::IsWindowVisible($handle)) { throw 'hidden' }
                    $form.Activate()
                    if (![WxWindow]::SetForegroundWindow($handle)) { [void][WxWindow]::FlashWindow($handle,$true) }
                    $form.Refresh()
                    $selection.shown=$true
                }
                $selection.choices = @(Get-Candidates)
                if (!$selection.choices.Count) {
                    if ($selection.wakeUntil -eq [DateTime]::MinValue) {
                        # A failed wake must not toggle the overflow on every scan.
                        $selection.wakeUntil=[DateTime]::UtcNow
                        if (Restore-TrayCandidate) { $selection.wakeUntil=[DateTime]::UtcNow.AddSeconds(6) }
                    }
                    $label.Text = if ([DateTime]::UtcNow -lt $selection.wakeUntil) {
                        '正在唤醒托盘中的微信，找到后会自动选中唯一窗口。'
                    } else {
                        '正在等待微信主窗口。请双击任务栏右下角的微信图标，打开聊天列表。如果图标已折叠，请先点「显示隐藏的图标」箭头。窗口出现后会自动刷新。'
                    }
                    $scanTimer.Interval=1500
                    $scanTimer.Start()
                    return
                }
                foreach ($choice in $selection.choices) {
                    [void]$box.Items.Add(('微信  ·  进程 {0}  ·  窗口 {1}' -f $choice.pid,$choice.hwnd))
                }
                if ($selection.choices.Count -eq 1) { $box.SelectedIndex=0 }
                $label.Text = '分身「' + $persona + '」申请在连接或手动检查时读取所选微信主窗口中可见的会话名称、摘要和时间。点击同步全部会话或定位会话时会滚动列表。无障碍控件不可用时，会在本机识别列表图片。最小化的窗口会还原。断开连接、微信窗口关闭或助手重启后授权失效。请选择要授权的窗口。'
            } catch {
                $selection.failure = $_.Exception.Message
                $form.Close()
            }
        })
        $timer.add_Tick({$form.Tag='timeout'; $form.Close()})
        $scanTimer.Start(); $timer.Start()
        $response = $form.ShowDialog()
        if ($selection.failure) { throw $selection.failure }
        if ($form.Tag -eq 'timeout') {
            if (!$selection.choices.Count) { throw 'no-window' }
            throw 'timeout'
        }
        if ($response -ne 'OK' -or $box.SelectedIndex -lt 0) { throw 'denied' }
        $grant = $selection.choices[$box.SelectedIndex]
        if (!(Resolve-Grant $grant)) { throw 'gone' }
        if ([object]::Equals($offerSessionSend,$true)) {
            $grant.sendMode=if ($sendOption.Checked) { 'session' } else { 'confirm' }
        }
        if ([object]::Equals($offerChatRead,$true) -and $chatOption.Checked) {
            $grant.chatReadVersion=1
            if ($historyOption -and $historyOption.Checked) { $grant.history=$true }
            if ($imageOption -and $imageOption.Checked) { $grant.imagePreview=$true }
        }
        if ([object]::Equals($offerTargetDraft,$true) -and $targetOption.Checked) { $grant.targetDraftVersion=1 }
        return $grant
    } finally { $scanTimer.Dispose(); $timer.Dispose(); $form.Dispose() }
}
function Property-Is($property, $value) {
    return [Windows.Automation.PropertyCondition]::new($property,$value)
}
function Find-SessionList($root) {
    $ae = [Windows.Automation.AutomationElement]
    foreach ($id in 'session_list','SessionList','SessionListView') {
        $list = $root.FindFirst('Descendants',(Property-Is $ae::AutomationIdProperty $id))
        if ($list -and !$list.Current.IsOffscreen) { return $list }
    }
    foreach ($className in 'mmui::ChatSessionList','mmui::SessionListView') {
        $list = $root.FindFirst('Descendants',(Property-Is $ae::ClassNameProperty $className))
        if ($list -and !$list.Current.IsOffscreen) { return $list }
    }
    foreach ($name in '会话','会话列表','聊天','Chats','Conversations') {
        $condition = [Windows.Automation.AndCondition]::new(
            (Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::List)),
            (Property-Is $ae::NameProperty $name))
        $list = $root.FindFirst('Descendants',$condition)
        if ($list -and !$list.Current.IsOffscreen) { return $list }
    }
}
function Read-Row($item) {
    # The row's accessible label belongs to the session list, never to the chat transcript.
    $name=''; $preview=''; $time=''; $pinned=$false
    foreach ($line in ([string]$item.Current.Name -split '\r?\n')) {
        $line=$line.Trim()
        if (!$line) { continue }
        if ($line -match '^(?:置顶(?:聊天)?|Pinned(?: chat)?)$') { $pinned=$true; continue }
        if (!$name) { $name=$line; continue }
        if (!$time -and $line -match '^(?:\d{1,2}:\d{2}|昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天]|\d{1,4}[-/.月]\d{1,2}(?:[-/.]\d{1,2}|日)?)(?:\s+\d{1,2}:\d{2})?$') {
            $time=$line; continue
        }
        if (!$preview) { $preview=$line }
    }
    if (!$name) { return }
    return @{name=$name.Substring(0,[Math]::Min(200,$name.Length));preview=$preview.Substring(0,[Math]::Min(500,$preview.Length));time=$time;pinned=$pinned}
}
function Convert-SessionWords($words,$anchors=$null) {
    $slots=@{}
    foreach ($word in $words) {
        $rect=$word.BoundingRect
        $y=($rect.Y+$rect.Height/2)/3
        $row=[int][Math]::Floor($y/65)
        if ($row -lt 0 -or $row -ge 5) { continue }
        $slot=2*$row+[int](($y%65) -ge 33)
        $slots[$slot]+= @($word)
    }
    for ($i=0;$i -lt 10;$i+=2) {
        if (!$slots[$i]) { continue }
        $parts=foreach ($slot in $i,($i+1)) {
            $line=''; $right=0
            foreach ($word in ($slots[$slot] | Sort-Object {$_.BoundingRect.X})) {
                if (!$word) { continue }
                $rect=$word.BoundingRect
                if ($line -and $rect.X-$right -gt 12) { $line+=' ' }
                $line+=$word.Text
                $right=$rect.X+$rect.Width
            }
            $line.Trim()
        }
        $name=$parts[0]; $time=''
        if ($name -match '^(.+?)\s+(\d{1,2}[:：]\d{2}|昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天])$') {
            $name=$Matches[1]; $time=$Matches[2]
        }
        if (!$name -or $name.Length -gt 200 -or $parts[1].Length -gt 500) { continue }
        $record=@{name=$name;preview=$parts[1];time=$time;pinned=$false}
        if ($anchors -and $anchors[$i/2]) { $record.draftAnchor=$anchors[$i/2] }
        $record
    }
}
function Read-VisualWords($image,$chat=$false) {
    if (!$image) { return }
    $width=$image.Width; $height=$image.Height
    $pixels=[WxWindow]::Pixels($image,$chat)
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null=[Windows.Media.Ocr.OcrEngine,Windows.Foundation,ContentType=WindowsRuntime]
    $null=[Windows.Graphics.Imaging.SoftwareBitmap,Windows.Foundation,ContentType=WindowsRuntime]
    $language=[Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages | Where-Object { $_.LanguageTag -like 'zh*' } | Select-Object -First 1
    if (!$language) { throw 'missing-ocr' }
    $engine=[Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($language)
    $buffer=[System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeBufferExtensions]::AsBuffer($pixels)
    $bitmap=[Windows.Graphics.Imaging.SoftwareBitmap]::CreateCopyFromBuffer($buffer,[Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8,$width,$height)
    try {
        $asTask=[System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
            $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -like 'IAsyncOperation?1'
        } | Select-Object -First 1
        $task=$asTask.MakeGenericMethod([Windows.Media.Ocr.OcrResult]).Invoke($null,@($engine.RecognizeAsync($bitmap)))
        if (!$task.Wait(4000)) { return }
        if ($chat) { $task.Result.Lines | ForEach-Object { $_.Text } }
        else { $task.Result.Lines | ForEach-Object { $_.Words } }
    } finally { $bitmap.Dispose() }
}
function Read-VisualSessions($grant,$handle) {
    if ((Resolve-Grant $grant) -ne $handle) { return }
    $anchors=if ($grant.targetDraftVersion -eq 1) { ,([string[]]::new(5)) }
    $image=[WxWindow]::PreviewStrip($handle,$grant.pid,$anchors)
    try { $rows=@(Convert-SessionWords @(Read-VisualWords $image) $anchors) }
    catch {
        if ($_.Exception.Message -eq 'missing-ocr') { return @{status='微信未提供会话控件';notice='请在 Windows 语言设置中安装中文文字识别后重新检查。'} }
        throw
    }
    if (!$rows.Count -or (Resolve-Grant $grant) -ne $handle) { return }
    return @{status='仅可预览会话';rows=$rows;notice='微信未提供无障碍控件。首屏由本机文字识别，可能有误。读取正文、发送和自动回复已停用，恢复无障碍支持后请重新连接。'}
}
function Test-DraftHeading($image,[string]$name,$group=$null) {
    $title=''
    $right=0
    foreach ($word in @(Read-VisualWords $image | Sort-Object {$_.BoundingRect.X})) {
        $rect=$word.BoundingRect
        if ($title -and $rect.X-$right -gt 12) { $title+=' ' }
        $title+=$word.Text
        $right=$rect.X+$rect.Width
    }
    if (!$title -or $title.Contains('…') -or $title.Contains('...')) { return $false }
    $groupTitle=$title -replace '\s*[(（]\s*[0-9]{1,5}\s*[)）]$',''
    if ($group) { $group.Value=$groupTitle -cne $title }
    if ([string]::Equals($title,$name,[StringComparison]::Ordinal)) { return $true }
    return [string]::Equals($groupTitle,$name,[StringComparison]::Ordinal)
}
function Read-VerifiedBubbles($packet,$handle,$initial,$group) {
    $f=[WxWindow]::DraftLayout($handle,$packet.window.pid,$packet.draftAnchor,$false,$true)
    if (!$f.Selected -or !$f.ChatStamp -or $f.Heading -cne $initial.Heading) {throw 'chat-changed'}
    $messages=@()
    try {
        foreach ($item in @($f.Bubbles | Select-Object -Last 20)) {
            $text=''
            if($item.Image) {
                $lines=@(Read-VisualWords $item.Image $true)
                $text=($lines -join [char]10).Trim() -replace '(?<=[\u3400-\u9fff]) +(?=[\u3400-\u9fff])',''
            }
            if(!$text -or $text.Length -gt 2000) {
                $messages+=@{id=$item.Id;direction='unknown';text='[未识别的消息]'}
            } else { $messages+=@{id=$item.Id;direction=$item.Direction;text=$text} }
        }
    } finally { foreach($item in $f.Bubbles){ if($item.Image){ $item.Image.Dispose() } } }
    $check=[WxWindow]::DraftLayout($handle,$packet.window.pid,$packet.draftAnchor,$false)
    if(!$check.Selected -or $check.Heading -cne $f.Heading -or $check.ChatStamp -cne $f.ChatStamp -or
        (Resolve-Grant $packet.window) -ne $handle) {throw 'chat-changed'}
    return @{messages=$messages;stamp=$f.ChatStamp;atTail=$f.AtTail;empty=$check.Empty;group=$group}
}
function Set-TargetDraft($packet) {
    $grant=$packet.window; $name=$packet.recipient; $body=$packet.text
    $reading=$packet.action -ceq 'read-visual-chat'
    $watching=$packet.observeOnly -eq $true -or !!$packet.expectedStamp
    if ($grant.targetDraftVersion -ne 1 -or $packet.background -or $name -isnot [string] -or
        [string]::IsNullOrWhiteSpace($name) -or $name -match '…|\.\.\.|[\r\n]' -or
        ($reading -and !$packet.draftAnchor) -or
        (!$reading -and ($body -isnot [string] -or [string]::IsNullOrWhiteSpace($body) -or $body.Length -gt 12000 -or $body.Contains([char]0)))) { throw 'draft-target' }
    if (!$watching) { Enter-SendWindow $grant $false }
    $handle=Resolve-Grant $grant
    if (!$handle -or [WxWindow]::GetForegroundWindow() -ne $handle) { throw 'draft-target' }
    $serial=[WxWindow]::LastInteraction()
    if ($packet.expectedStamp -and ([Environment]::TickCount -band 4294967295L)-[long]$serial -lt 3000) { throw 'send-review' }
    if (!$packet.draftAnchor) {
        # Native control path. Never call Invoke-WindowChat, which can send.
        Open-SendRecipient $grant $name
        $view=Get-SendView $grant $name
        if ((Get-SendEditorText $view.editor).Length -or (Get-QuotePreview $view)) { throw 'send-draft' }
        if ([WxWindow]::GetForegroundWindow() -ne $handle -or [WxWindow]::LastInteraction() -ne $serial -or
            !(Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $name)) { throw 'draft-target' }
        Set-SendEditorText $view.editor $body
        $fresh=Get-SendView $grant $name
        if (![string]::Equals((Get-SendEditorText $fresh.editor),$body,[StringComparison]::Ordinal)) { throw 'draft-fill' }
        return @{state='filled'}
    }
    $anchor=$packet.draftAnchor
    $fresh=Read-VisualSessions $grant $handle
    $matchesByName=@($fresh.rows | Where-Object { [string]::Equals($_.name,$name,[StringComparison]::Ordinal) })
    if ($matchesByName.Count -ne 1 -or $matchesByName[0].draftAnchor -cne $anchor) { throw 'draft-target' }
    $frame=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$false)
    if (!$frame) { throw 'draft-target' }
    if (!$frame.Selected) {
        if($watching){throw 'chat-changed'}
        if (![WxWindow]::FocusDraft($handle,$grant.pid,$serial,90,$frame.RowY)) { throw 'draft-target' }
        Start-Sleep -Milliseconds 350
    }
    $frame=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$true)
    $group=$false
    if (!$frame -or !$frame.Selected -or !(Test-DraftHeading $frame.Title $name ([ref]$group))) { throw 'draft-target' }
    if ($reading) { return Read-VerifiedBubbles $packet $handle $frame $group }
    if ($packet.expectedStamp -and (!$frame.Empty -or $frame.ChatStamp -cne $packet.expectedStamp)) { throw 'send-review' }
    if ($packet.action -ceq 'submit-target-text' -and $frame.SendReady) {
        return @{state='existing';serial=$serial;heading=$frame.Heading}
    }
    if (!$frame.Empty) { throw 'draft-busy' }
    $check=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$false)
    if (!$check.Selected -or !$check.Empty -or $check.Heading -cne $frame.Heading -or
        ($packet.expectedStamp -and $check.ChatStamp -cne $packet.expectedStamp) -or
        $check.EditorX -ne $frame.EditorX -or $check.EditorY -ne $frame.EditorY -or
        (Resolve-Grant $grant) -ne $handle -or
        ![WxWindow]::FocusDraft($handle,$grant.pid,$serial,$frame.EditorX,$frame.EditorY)) { throw 'draft-target' }
    Start-Sleep -Milliseconds 100
    if (![WxWindow]::PasteDraft($handle,$grant.pid,$serial,$body,$anchor,$frame)) { throw 'draft-fill' }
    return @{state='paste-requested';heading=$frame.Heading;serial=[WxWindow]::LastInteraction()}
}
# Only a one-use desktop send click can enter this path. No automatic retry.
function Submit-TargetText($packet) {
    $grant=$packet.window; $anchor=$packet.draftAnchor
    if ($packet.action -cne 'submit-target-text' -or !$anchor -or $packet.background) { throw 'draft-target' }
    $handle=Resolve-Grant $grant
    $prepared=Set-TargetDraft $packet
    if ($prepared.state -eq 'paste-requested') { Start-Sleep -Milliseconds 200 }
    $frame=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$true)
    if (!$frame.Selected -or !$frame.SendReady -or $frame.Heading -cne $prepared.heading -or
        ($packet.expectedStamp -and $frame.ChatStamp -cne $packet.expectedStamp) -or
        !(Test-DraftHeading $frame.Title $packet.recipient) -or (Resolve-Grant $grant) -ne $handle) { throw 'send-review' }
    if (![WxWindow]::ReadBackDraft($handle,$grant.pid,$prepared.serial,$packet.text,$anchor,$frame)) { throw 'send-draft' }
    if ((Resolve-Grant $grant) -ne $handle) { throw 'send-review' }
    $clicked=[WxWindow]::ClickDraftSend($handle,$grant.pid,$frame.VerifiedAt,$anchor,$frame)
    if ($clicked -lt 0) { throw 'send-hit' }
    if ($clicked -eq 1) {
        for ($i=0;$i -lt 6;$i++) {
            Start-Sleep -Milliseconds 160
            $receipt=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$false)
            if (!$receipt.Selected -or $receipt.Heading -cne $frame.Heading) { break }
            if ($receipt.Empty) { return @{state='submitted'} }
        }
    }
    return @{state='unknown'}
}
function Get-WxRowKey($item) {
    $runtime=$item.GetRuntimeId() -join '.'
    if (!$runtime) { throw 'chat-list' }
    # Qt reassigns a physical cell to the next conversation as it scrolls.
    # Keep the runtime ID for targeting, and bind it to the provider's item ID.
    $id=[string]$item.Current.AutomationId
    if ($item.Current.ClassName -ne 'mmui::ChatSessionCell' -or $id -cnotmatch '^session_item_.+') { return $runtime }
    $digest=[Security.Cryptography.SHA256]::Create()
    try {
        return $runtime+'#'+[BitConverter]::ToString($digest.ComputeHash([Text.Encoding]::UTF8.GetBytes($id))).Replace('-','')
    } finally { $digest.Dispose() }
}
# Directory scans are always explicit. Qt's XTableView often has no ScrollPattern.
# Send wheel messages to the granted HWND at the list bounds, never to the desktop.
function Get-WxPage($grant) {
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { throw 'chat-foreground' }
    $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
    $list=Find-SessionList $root
    if (!$list -or $list.Current.ProcessId -ne $grant.pid) { throw 'chat-list' }
    $area=$list.Current.BoundingRectangle
    if ($area.IsEmpty -or $area.Height -lt 36 -or $area.Width -lt 32) { throw 'chat-list' }
    $rows=@()
    foreach ($item in $list.FindAll('Children',[Windows.Automation.Condition]::TrueCondition)) {
        $current=$item.Current
        if ($current.ProcessId -ne $grant.pid -or $current.IsOffscreen -or
            ($current.ControlType -ne [Windows.Automation.ControlType]::ListItem -and
            $current.ClassName -notin 'mmui::ChatSessionCell','mmui::ChatSessionItem','mmui::ChatSessionItemView')) { continue }
        $rect=$current.BoundingRectangle
        if ($rect.IsEmpty -or $rect.Height -lt 1 -or !$area.IntersectsWith($rect) -or
            $rect.Top -ge $area.Bottom -or $rect.Bottom -le $area.Top) { continue }
        $row=Read-Row $item
        if (!$row) { continue }
        $row.key=Get-WxRowKey $item
        $row.top=[int]($rect.Top-$area.Top)
        $row.cut=$rect.Top -lt ($area.Top-1) -or $rect.Bottom -gt ($area.Bottom+1)
        $rows+=$row
    }
    # Windows PowerShell 5.1 does not sort a hashtable by a named property.
    $rows=@($rows | Sort-Object { $_.top })
    if (!$rows.Count -or !(Resolve-Grant $grant)) { throw 'chat-list' }
    $scroll=$null
    $percent=-1
    if ($list.TryGetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern,[ref]$scroll)) { $percent=$scroll.Current.VerticalScrollPercent }
    # A restored Qt viewport can have entirely new runtime IDs. Compare the
    # ordered provider IDs, labels and coordinates for position checks only.
    $mark=($rows | ForEach-Object { ($_.key -split '#')[-1]+':'+$_.top+':'+$_.name.Length+':'+$_.name }) -join '|'
    $wheel=1
    if ($list.Current.ClassName -eq 'mmui::XTableView') {
        $wheel=[Math]::Max(1,[Math]::Min(4,[int][Math]::Floor($area.Height/125)))
    }
    return @{rows=$rows;mark=$mark;handle=$handle;area=$area;scroll=$scroll;percent=$percent;wheel=$wheel}
}
function Move-WxPage($grant,$page,[int]$direction,$guard,[int]$units=0) {
    if ([DateTime]::UtcNow -ge $guard.until) { throw 'scan-timeout' }
    if ([WxWindow]::UserChanged($guard.input,$guard.backgroundList)) { throw 'scan-user' }
    if ((Resolve-Grant $grant) -ne $page.handle) { throw 'gone' }
    if ($page.scroll -and $page.percent -ge 0) {
        $step=[Math]::Max(0.5,$page.scroll.Current.VerticalViewSize * 0.58)
        $next=[Math]::Max(0.0,[Math]::Min(100.0,($page.percent+$direction*$step)))
        $page.scroll.SetScrollPercent(-1,$next)
    } else {
        $area=$page.area
        if (!$units) { $units=120*$page.wheel }
        if (![WxWindow]::WheelList($page.handle,[int]($area.Left+$area.Width*0.5),[int]($area.Top+$area.Height*0.5),($direction*$units))) { throw 'scan-scroll' }
    }
    # Qt is still animating and recycling cells at 110 ms on Windows.
    Start-Sleep -Milliseconds 220
    $nextPage=Get-WxPage $grant
    if ($nextPage.mark -ceq $page.mark) {
        Start-Sleep -Milliseconds 110
        $nextPage=Get-WxPage $grant
    }
    if ([WxWindow]::UserChanged($guard.input,$guard.backgroundList)) { throw 'scan-user' }
    if ($page.wheel -gt 1 -and $units -eq 120*$page.wheel) {
        $pos=[Array]::IndexOf(@($page.rows.key),$nextPage.rows[0].key)
        if ($pos -ge 0) {
            $pixels=[Math]::Abs($page.rows[$pos].top-$nextPage.rows[0].top)
            if ($pixels -gt $guard.stride) { $guard.stride=$pixels }
        }
    }
    return $nextPage
}
function Get-WxPageOffset($upper,$lower) {
    $offset=[Array]::IndexOf(@($upper.rows.key),$lower.rows[0].key)
    if ($offset -lt 0) { throw 'scan-order' }
    for ($i=0;$i -lt $lower.rows.Count -and $i+$offset -lt $upper.rows.Count;$i++) {
        $a=$upper.rows[$offset+$i];$b=$lower.rows[$i]
        if ($a.key -cne $b.key -or $a.name -cne $b.name) { throw 'scan-order' }
    }
    return $offset
}
function Get-WxRestoreDistance($page,$saved) {
    # At either edge the wheel can move less than a full step. Estimate the
    # residual distance only from unambiguous rows in the two viewports.
    $distance=$null
    $anchors=0
    foreach ($row in $saved.rows) {
        $key=($row.key -split '#')[-1]
        $matches=@($page.rows | Where-Object { ($_.key -split '#')[-1] -ceq $key -and $_.name -ceq $row.name })
        if ($matches.Count -ne 1) { continue }
        $shift=$matches[0].top-$row.top
        if ($null -ne $distance -and $shift -ne $distance) { return }
        $distance=$shift
        $anchors++
    }
    # One name-derived Qt provider ID may also occur far down the list.
    if ($anchors -ge 2) { return $distance }
}
function Find-WxTargetRow($rows,$target) {
    $index=-1
    for ($i=0;$i -lt $rows.Count;$i++) {
        if (![string]::Equals($rows[$i].name,$target.name,[StringComparison]::Ordinal)) { continue }
        if ($index -ge 0) { throw 'chat-ambiguous' }
        $index=$i
    }
    if ($index -lt 0 -or $rows[$index].cut) { return }
    $row=$rows[$index]
    if ($row.key -ceq $target.key) { return $row }
    # Only an explicit read may re-resolve a recycled Qt cell. The helper
    # supplies the ordered keys from the trusted directory, never the caller.
    $context=$target.context
    if ($context.Count -ne 5 -or $context[2] -cne $target.key -or $target.key -cnotmatch '#[A-F0-9]{64}$') { return }
    $neighbors=@{}
    for ($offset=-2;$offset -le 2;$offset++) {
        $pos=$index+$offset
        if ($pos -lt 0 -or $pos -ge $rows.Count) { continue }
        $expected=$context[$offset+2]
        if ($expected -cnotmatch '#[A-F0-9]{64}$') { return }
        $provider=$expected.Split('#')[-1]
        if (!$rows[$pos].key.EndsWith('#'+$provider,[StringComparison]::Ordinal)) { return }
        if ($offset -ne 0 -and $provider -cne $target.key.Split('#')[-1]) { $neighbors[$provider]=$true }
    }
    if ($neighbors.Count -ge 2) { return $row }
}
function Read-WxDirectory($grant,$target) {
    $guard=@{until=[DateTime]::UtcNow.AddSeconds(80);input=[WxWindow]::InputTick();backgroundList=[IntPtr]::Zero}
    $saved=Get-WxPage $grant
    if ((!$target -or $target.read) -and [WxWindow]::GetForegroundWindow() -ne $saved.handle) { $guard.backgroundList=$saved.handle }
    $page=$saved
    $result=@{rows=@();complete=$false;restored=$false}
    # Keep the verified run back to the starting viewport. The downward pass
    # starts at the same top, but Qt can allocate fresh cells on the way back.
    $climb=@($saved.rows)
    $seen=@{}
    $moved=$false
    $found=$false
    $steps=0
    $at=0
    try {
        # Establish the top without opening a chat. A blocked wheel alone cannot prove completeness.
        for ($edge=0;$edge -lt 2;) {
            if ($page.percent -eq 0) { break }
            $next=Move-WxPage $grant $page -1 $guard
            if ($next.mark -ceq $page.mark) { $edge++;continue }
            $edge=0;$steps++;$moved=$true
            $previous=$page;$page=$next
            $offset=Get-WxPageOffset $page $previous
            if ($offset -gt 0) { $climb=$page.rows[0..($offset-1)]+$climb }
            if ($climb.Count -gt 3000) { throw 'scan-limit' }
        }
        if ($page.percent -gt 0 -or $page.rows[0].top -lt -1) { throw 'scan-top' }
        $edge=0
        while ($true) {
            # A clipped row can become clickable on the next overlapping page.
            # Check before de-duplication so the second sighting is considered.
            if ($target) {
                $candidate=Find-WxTargetRow $page.rows $target
                if ($candidate) { $found=$true; return $candidate }
            }
            foreach ($row in $page.rows) {
                $key=$row.key
                if (!$key) { throw 'scan-scroll' }
                if ($seen.ContainsKey($key)) {
                    if ($seen[$key] -cne $row.name) { throw 'scan-order' }
                    continue
                }
                $seen[$key]=$row.name
                $result.rows+=$row
            }
            if ($result.rows.Count -gt 3000) { throw 'scan-limit' }
            if ($page.percent -ge 99.999) { $result.complete=$true; break }
            $next=Move-WxPage $grant $page 1 $guard
            if ($next.mark -ceq $page.mark) {
                $edge++
                if ($edge -lt 3) { continue }
                if (!$moved -or $page.percent -ge 0 -or $page.rows[-1].cut) { throw 'scan-scroll' }
                $result.complete=$true;break
            }
            $edge=0;$moved=$true;$at++
            $previous=$page;$page=$next
            # Require an ordered overlap. A jump or a reused row id cannot prove full coverage.
            $offset=Get-WxPageOffset $previous $page
            for ($i=$previous.rows.Count-$offset;$i -lt $page.rows.Count;$i++) {
                if ($seen.ContainsKey($page.rows[$i].key)) { throw 'scan-order' }
            }
        }
        if ($result.rows.Count -lt $climb.Count) { throw 'scan-order' }
    } catch {
        if ($_.Exception.Message -eq 'gone') { throw }
        if ($target.read -and $_.Exception.Message -in 'scan-user','scan-order','scan-timeout','chat-ambiguous') { throw }
        $result.complete=$false
        if ($climb.Count -gt $result.rows.Count) { $result.rows=$climb }
        $result.notice=switch ($_.Exception.Message) {
            'scan-user' { '检测到键鼠操作，已停止滚动。请重试，同步期间暂停操作微信。' }
            'scan-order' { '会话顺序变化或滚动跳行，未能连续读取。请重试。' }
            'scan-top' { '未能回到列表顶部。请在微信中滚到顶部后重试。' }
            'scan-scroll' { '无法继续滚动，请检查微信会话列表后重试。' }
            'scan-timeout' { '同步超时，请重试。' }
            'scan-limit' { '已达到本次同步的会话数量上限。' }
            default { '微信列表暂时不可读取，请打开聊天页后重试。' }
        }
    } finally {
        if (!$found -and ![WxWindow]::UserChanged($guard.input,$guard.backgroundList)) {
            try {
                $guard.until=[DateTime]::UtcNow.AddSeconds(35)
                if ($saved.percent -ge 0) {
                    if ((Resolve-Grant $grant) -eq $saved.handle) { $saved.scroll.SetScrollPercent(-1,$saved.percent); Start-Sleep -Milliseconds 140 }
                } else {
                    $delta=$steps-$at
                    $direction=[Math]::Sign($delta)
                    for ($i=0; $i -lt [Math]::Abs($delta)+3 -and $page.mark -cne $saved.mark; $i++) {
                        # Never keep scrolling past an unreachable starting position.
                        $distance=Get-WxRestoreDistance $page $saved
                        $units=0
                        if ($null -ne $distance) {
                            $toward=[Math]::Sign($distance)
                            if ($direction -and $toward -ne $direction) { break }
                            $direction=$toward
                            if ($guard.stride -gt 0 -and [Math]::Abs($distance) -lt $guard.stride) {
                                $units=[Math]::Max(1,[int]([Math]::Abs($distance)*120*$page.wheel/$guard.stride))
                            }
                        }
                        if (!$direction) { break }
                        $next=Move-WxPage $grant $page $direction $guard $units
                        if ($next.mark -ceq $page.mark) { break }
                        $page=$next
                    }
                }
                $final=Get-WxPage $grant
                $result.restored=$final.mark -ceq $saved.mark
                # Rebind only the exact restored viewport, never by title alone.
                if ($result.restored -and $result.rows.Count -ge $climb.Count) {
                    $first=$climb.Count-$saved.rows.Count
                    for ($i=0;$i -lt $final.rows.Count;$i++) {
                        $row=$result.rows[$first+$i]; $fresh=$final.rows[$i]
                        if ($row.name -cne $fresh.name -or ($row.key -split '#')[-1] -cne ($fresh.key -split '#')[-1]) {
                            $result.restored=$false; break
                        }
                    }
                    if ($result.restored) {
                        for ($i=0;$i -lt $final.rows.Count;$i++) { $result.rows[$first+$i]=$final.rows[$i] }
                    }
                }
            } catch { $result.restored=$false }
        }
    }
    if ($target.read) { throw 'chat-row-changed' }
    if ($target) { throw 'chat-target' }
    if (!$result.restored) {
        $result.complete=$false
        $result.notice=([string]$result.notice+' 未能确认已恢复原列表位置。').Trim()
    }
    if (!$result.complete) { $result.notice='本次读取 '+$result.rows.Count+' 个会话，同步未完成。'+$result.notice }
    if (!(Resolve-Grant $grant)) { throw 'gone' }
    return $result
}
function Assert-WxSelected($packet) {
    $grant=$packet.window
    $root=Get-SendRoot $grant
    if (!(Test-RecipientTitle $root $grant.pid $packet.recipient)) { throw 'chat-target' }
    $sessions=Find-SessionList $root
    if (!$sessions -or $sessions.Current.ProcessId -ne $grant.pid) { throw 'chat-target' }
    $matches=0
    foreach ($row in $sessions.FindAll('Children',[Windows.Automation.Condition]::TrueCondition)) {
        if ((Get-WxRowKey $row) -cne $packet.rowKey) { continue }
        $selection=$null
        if ($row.Current.ProcessId -ne $grant.pid -or $row.Current.IsOffscreen -or
            (Read-Row $row).name -cne $packet.recipient -or
            !$row.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$selection) -or
            !$selection.Current.IsSelected) { throw 'chat-target' }
        $matches++
    }
    if ($matches -ne 1) { throw 'chat-target' }
}
function Assert-WxTarget($packet,[bool]$locate) {
    if (!$packet.rowKey) { return }
    $grant=$packet.window
    $rows=(Get-WxPage $grant).rows
    $target=@{name=$packet.recipient;key=$packet.rowKey;read=($packet.action -ceq 'read-chat')}
    if ($target.read -and $locate) { $target.context=$packet.rowContext }
    $match=Find-WxTargetRow $rows $target
    if (!$match -and $locate -and !@($rows | Where-Object { $_.name -ceq $target.name -and !$_.cut }).Count) {
        $located=Read-WxDirectory $grant $target
        $rows=(Get-WxPage $grant).rows
        $match=Find-WxTargetRow $rows $target
        if ($match -and $match.key -cne $located.key) { throw 'chat-target' }
    }
    if (!$match) {
        if ($target.context) { throw 'chat-row-changed' }
        throw 'chat-target'
    }
    # Pin this request to the current physical cell for the click, selection,
    # title and final transcript checks. Never update the grant or the caller.
    $packet.rowKey=$match.key
}
function Restore-WxReadWindow($grant,$handle,[bool]$requireList) {
    if ([WxWindow]::IsWindowVisible($handle) -and ![WxWindow]::IsIconic($handle)) { return }
    try { Enter-SendWindow $grant $true } catch {
        if ($_.Exception.Message -in 'window-in-tray','gone','typing-deferred') { throw }
        throw 'chat-foreground'
    }
    if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
    if (!$requireList) { return }
    # Qt can expose the HWND before its list. Retry only the read-only probe.
    $readyBy=[DateTime]::UtcNow.AddSeconds(3)
    while ($true) {
        try { $null=Get-WxPage $grant; return }
        catch {
            if ($_.Exception.Message -ne 'chat-list' -or [DateTime]::UtcNow -ge $readyBy) { throw }
        }
        Start-Sleep -Milliseconds 150
    }
}
function Read-Window($grant,[bool]$directory=$false) {
    $handle=Resolve-Grant $grant
    if (!$handle) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
    if ($directory -and ![WxWindow]::IsWindowVisible($handle)) {
        Restore-WxReadWindow $grant $handle $true
    } elseif ([WxWindow]::IsIconic($handle)) {
        [void][WxWindow]::ShowWindowAsync($handle,9) # SW_RESTORE, only after consent.
        for ($i=0; $i -lt 15 -and [WxWindow]::IsIconic($handle); $i++) { Start-Sleep -Milliseconds 100 }
    }
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { return @{status='请先打开并还原已授权的微信主窗口'} }
    # Qt may populate its accessibility tree shortly after the picker closes or the window is restored.
    $readyBy=[DateTime]::UtcNow.AddSeconds(3)
    do {
        if (!(Resolve-Grant $grant)) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
        $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
        if (!$root -or $root.Current.ProcessId -ne $grant.pid) { return @{status='微信窗口暂时不可读取'} }
        if ($root.Current.ClassName -in 'WeChatLoginWndForPC','mmui::LoginWindow' -or [WxWindow]::ClassName($handle) -eq 'WeChatLoginWndForPC') {
            return @{status='请在本机微信客户端登录，再重新选择主窗口';expired=$true}
        }
        $list=Find-SessionList $root
        if ($list) { break }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $readyBy)
    if (!$list -and $root.Current.ClassName -match '^Qt\d+QWindow') {
        try {
            $visual=Read-VisualSessions $grant $handle
            if ($visual) { return $visual }
        } catch { } # Older Windows installations may lack WinRT OCR.
    }
    if (!$list -or $list.Current.ProcessId -ne $grant.pid) {
        return @{status='未能读取会话列表';notice='请打开微信聊天页，展开左侧会话列表并滚到顶部后点击刷新。若仍失败，微信可能未提供无障碍控件或本机无法识别列表。'}
    }
    if ($directory) {
        try { return @{status='已连接';rows=@((Get-WxPage $grant).rows | Where-Object { !$_.cut })} }
        catch { return @{status='已连接';notice='当前会话列表不可读取，请在微信中打开聊天页。'} }
    }
    $scroll=$null
    if ($list.TryGetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern,[ref]$scroll) -and $scroll.Current.VerticalScrollPercent -gt 0.1) {
        return @{status='已连接';notice='请将本机微信会话列表滚动到顶部后再检查，本次没有读取摘要。'}
    }
    $area=$list.Current.BoundingRectangle
    $ui=[Windows.Automation.AutomationElement]
    $candidate=[Windows.Automation.OrCondition]::new([Windows.Automation.Condition[]]@(
        (Property-Is $ui::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)),
        (Property-Is $ui::ClassNameProperty 'mmui::ChatSessionItem'),
        (Property-Is $ui::ClassNameProperty 'mmui::ChatSessionItemView')
    ))
    $items=$list.FindAll('Descendants',$candidate)
    $rows=@()
    foreach ($item in $items) {
        if ($item.Current.IsOffscreen -or $item.Current.ProcessId -ne $grant.pid) { continue }
        $bounds=$item.Current.BoundingRectangle
        if ($bounds.Height -le 0 -or $bounds.Width -le 0 -or $bounds.Top -lt ($area.Top-1) -or $bounds.Bottom -gt ($area.Bottom+1) -or $bounds.Right -le $area.Left -or $bounds.Left -ge $area.Right) { continue }
        $row=Read-Row $item
        if ($row) { $rows+= $row }
    }
    if (!(Resolve-Grant $grant)) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
    if (!$rows.Count) { return @{status='已连接';notice='已识别微信会话列表，当前没有可读取的可见会话条目。'} }
    $pinned=@($rows | Where-Object pinned)
    if (!$pinned.Count) { $pinned=@($rows | Select-Object -First 5) }
    $result=@{status='已连接';rows=$pinned}
    if (!($pinned | Where-Object preview)) { $result.notice='本次读取到会话名称，微信窗口没有提供可单独识别的预览文本。' }
    return $result
}
`;
