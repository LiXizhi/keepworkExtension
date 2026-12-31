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
    $unified=[object]::Equals($request.offerUnified,$true)
    $fallback=$unified -and [object]::Equals($request.offerOcrFallback,$true)
    $ocr=[object]::Equals($request.offerOcrInbox,$true)
    $offerLocal=[object]::Equals($request.offerLocalHistory,$true) -and $request.uiaOnly -ne $true -and
        [object]::Equals($offerChatRead,$true) -and [object]::Equals($request.offerHistory,$true)
    $canDeferLocal=$unified -and !$ocr -and !$request.savedInboxScope -and [object]::Equals($request.allowVisibleOnly,$true)
    if ($ocr) { $offerChatRead=$false; $offerTargetDraft=$false }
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
            if ($unified) {
                $sendOption.Text='允许分身直接发送文字消息，免逐条确认'
                $details.Text='发送可能替换剪贴板，结果不确定时不会重发。切换至 OCR 收件后，发送权限随账号保留，直到你主动撤销。'
            } elseif ($ocr) {
                $sendOption.Text='允许分身自动发送文字消息，直到我主动撤销'
                $sendOption.Checked=$false
                $details.Text='发送前核对账号、会话和草稿。发送会替换剪贴板。结果不确定时只复查，不自动重发。'
            }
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
            if ($unified) {
                $chatDetails.Text='打开会话可能清除微信未读。窗口中可见的文字消息可交给当前分身处理。'
            }
            $form.Height+=76; $allow.Top+=76; $cancel.Top+=76
            $form.Controls.AddRange(@($chatOption,$chatDetails))
            if ([object]::Equals($request.offerHistory,$true)) {
                $historyOption=New-Object Windows.Forms.CheckBox -Property @{
                    Name='AllowHistory';Left=20;Top=$allow.Top;Width=457;Height=26
                    Text='允许自动翻页读取最近 100 条消息（不限日期）';Checked=$true;UseMnemonic=$false
                }
                $form.Height+=34; $allow.Top+=34; $cancel.Top+=34
                $form.Controls.Add($historyOption)
            }
            if ([object]::Equals($request.offerImagePreview,$true)) {
                $imageLabel=if ($request.offerChatMedia -eq $true) {
                    '同步头像、缩略图和视频封面，本机缓存微信查看器中已打开的匹配大图'
                } else { '同步可见图片缩略图和视频封面（仅在本机显示，不交给分身）' }
                $imageOption=New-Object Windows.Forms.CheckBox -Property @{
                    Name='AllowImagePreview';Left=20;Top=$allow.Top;Width=457;Height=26
                    Text=$imageLabel;Checked=$true;UseMnemonic=$false
                }
                $form.Height+=34; $allow.Top+=34; $cancel.Top+=34
                $form.Controls.Add($imageOption)
            }
        }
        if ([object]::Equals($offerTargetDraft,$true)) {
            $top=$allow.Top
            $targetOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowTargetDraft';Left=20;Top=$top;Width=457;Height=25
                Text='允许自动切换会话并填入草稿（由我手动发送）';Checked=$unified;UseMnemonic=$false
            }
            $targetDetails=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=($top+26);Width=437;Height=48;UseMnemonic=$false
                Text='本次连接可核对首屏头像、聊天标题和空输入框。打开聊天可能清除未读，填入会替换剪贴板。请在微信中核对后发送。'
            }
            $form.Height+=80; $allow.Top+=80; $cancel.Top+=80
            $form.Controls.AddRange(@($targetOption,$targetDetails))
            if ($unified) {
                $targetDetails.Text='助手先核对会话标题和空输入框。填入草稿会替换剪贴板，不会点击发送按钮。'
            } elseif ($sendOption) { $sendOption.Checked=$false }
        }
        if ($sendOption -or $targetOption) {
            $updateLabel={
                $allow.Text=if ($sendOption -and $sendOption.Checked) { '授权读取和发送' }
                    elseif ($targetOption.Checked) { '授权读取和填入' } else { '同意读取' }
            }
            & $updateLabel
            if ($targetOption) { $targetOption.add_CheckedChanged($updateLabel) }
            if ($sendOption) { $sendOption.add_CheckedChanged($updateLabel) }
        }
        if ($fallback -and $chatOption -and $historyOption) {
            $fallbackOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowOcrFallback';Left=20;Top=$allow.Top;Width=457;Height=26
                Text='UIA 不可用时，允许本机 OCR 持续收件，直到主动撤销';Checked=$true;UseMnemonic=$false
            }
            $form.Controls.Add($fallbackOption)
            $form.Height+=36; $allow.Top+=36; $cancel.Top+=36
        }
        if ($offerLocal) {
            $localOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowLocalHistory';Left=20;Top=$allow.Top;Width=457;Height=26
                Text='在本机保存会话列表和聊天记录，允许离线查看';Checked=$true;UseMnemonic=$false
            }
            $localDetails=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=($allow.Top+26);Width=437;Height=48;UseMnemonic=$false
                Text='本机 OCR 会核对微信号，可能切到微信。重启后，同一 Keepwork 账号和分身可在微信未启动时只读查看。可在渠道设置中撤销。'
            }
            if ($canDeferLocal) {
                $localDetails.Text='本机 OCR 可能切到微信核对账号。系统持续报告输入时只连接可见窗口。核验后，同一账号和分身可离线只读查看，可在渠道设置撤销。'
            }
            $form.Controls.AddRange(@($localOption,$localDetails))
            $form.Height+=80; $allow.Top+=80; $cancel.Top+=80
            $form.AutoScroll=$true
            $form.Height=[Math]::Min($form.Height,[Windows.Forms.Screen]::FromPoint([Windows.Forms.Cursor]::Position).WorkingArea.Height)
        }
        if ($chatOption) {
            # UIA history and images require message access. Background OCR
            # and offline viewing independently require the history scope.
            $updateReadOptions={
                foreach ($child in $historyOption,$imageOption) {
                    if (!$child) { continue }
                    $child.Enabled=$chatOption.Checked
                    if (!$child.Enabled) { $child.Checked=$false }
                }
                foreach ($child in $fallbackOption,$localOption) {
                    if (!$child) { continue }
                    $child.Enabled=$chatOption.Checked -and $historyOption.Checked
                    if (!$child.Enabled) { $child.Checked=$false }
                }
            }
            $chatOption.add_CheckedChanged($updateReadOptions)
            if ($historyOption) { $historyOption.add_CheckedChanged($updateReadOptions) }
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
                if ($request.uiaOnly -eq $true) {
                    $label.Text='分身「'+$persona+'」申请只读诊断当前微信窗口。只使用 Windows UI Automation 读取会话和消息，已禁用图片文字识别、发送和草稿。同步时可能滚动列表。助手退出后授权失效。'
                } elseif ($unified) {
                    $label.Text='分身「'+$persona+'」将优先用 Windows UIA 读取会话列表，必要时还原窗口、切回聊天页并滚动。UIA 授权在窗口关闭或助手退出后失效。'
                    if ($fallback) { $label.Text+='OCR 收件会核对账号、在本机保留近期消息，可能切至前台。缩略图和草稿仅限 UIA。' }
                } elseif ($ocr) {
                    $label.Text='分身「'+$persona+'」申请使用本机 OCR 持续同步微信，每个会话保留最近 100 条。同步可能切到前台、打开会话并清除微信未读。授权持续到主动撤销。确认后请暂停操作，助手将自动核对本人微信号。仅在换号或无法核实时需要确认。'
                }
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
        if ($fallback -and $fallbackOption -and $fallbackOption.Enabled -and $fallbackOption.Checked -and $grant.history) {
            $grant.ocrFallback=$true
        }
        $local=$offerLocal -and $localOption.Enabled -and $localOption.Checked -and ($ocr -or $grant.history)
        if ($ocr -or $local) {
            $timer.Stop()
            # Some desktops continuously update GetLastInputInfo. Only the
            # preflight may fall back to a passive read, never a started scan.
            try { Wait-InboxConsentIdle }
            catch {
                if (!$canDeferLocal -or !$local -or $_.Exception.Message -cne 'scan-user') { throw }
                if (!(Resolve-Grant $grant)) { throw 'gone' }
                $grant.localHistoryDeferred=$true
                return $grant
            }
            # A UIA grant uses only the verified account. Do not import any
            # background collection, send or other OCR permissions from this probe.
            $profile=Get-InboxIdentity $grant.Clone() $true -localHistory $local
            if ($ocr) { $grant=$profile }
            if ($local) { $grant.localHistoryAccount=$profile.ocrAccount }
        }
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
    if ($request.uiaOnly -eq $true) { $image.Dispose(); throw 'uia-only' }
    if ($request.window.ocrInboxVersion -eq 1 -or $request.offerOcrInbox -eq $true -or $request.offerLocalHistory -eq $true -or $request.action -cin 'ocr-identify','ocr-fallback') {
        try {
            if (!(Get-Command Read-BundledVisualWords -CommandType Function -ErrorAction SilentlyContinue)) { throw 'missing-ocr' }
            Read-BundledVisualWords $image $chat
            return
        } finally { $image.Dispose() }
    }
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
# This route is offered only by the desktop host. Never upgrade an existing
# session grant or the legacy five-row, preview-only OCR fallback in place.
function Wait-InboxConsentIdle {
    # A click closing the consent dialog can still be followed by mouse-up
    # and pointer movement. Wait BEFORE taking the guard's baseline, while
    # no window operation is in progress. Never resume an interrupted scan.
    $tick=[WxWindow]::InputTick()
    $quiet=0
    for ($step=0; $step -lt 40; $step++) {
        Start-Sleep -Milliseconds 80
        $now=[WxWindow]::InputTick()
        if ($now -eq $tick -and [WxWindow+DraftPalette]::Quiet()) {
            $quiet++
            if ($quiet -ge 5) { return }
        } else { $quiet=0 }
        $tick=$now
    }
    throw 'scan-user'
}
function New-InboxGuard($grant,[bool]$background) {
    $hwnd=Resolve-Grant $grant
    if (!$hwnd) { throw 'gone' }
    $guard=@{hwnd=$hwnd;grant=$grant;front=[WxWindow]::GetForegroundWindow()
        hidden=![WxWindow]::IsWindowVisible($hwnd);minimized=[WxWindow]::IsIconic($hwnd)
        background=$background;tick=[WxWindow]::InputTick();strict=$false;interrupted=$false
        deadline=[DateTime]::UtcNow.AddSeconds(95)}
    return $guard
}
function Assert-InboxGuard($guard,[bool]$focus=$false) {
    Assert-WechatKeyboardIdle
    if ((Resolve-Grant $guard.grant) -ne $guard.hwnd) { throw 'gone' }
    if ($guard.interrupted -or ($focus -and [WxWindow]::GetForegroundWindow() -ne $guard.hwnd) -or
        ($guard.strict -and $guard.tick -ne [WxWindow]::InputTick()) -or
        (!$guard.strict -and $guard.monitor -and $guard.monitor.Changed())) {
        $guard.interrupted=$true
        throw 'scan-user'
    }
}
function Enter-InboxWindow($guard,[bool]$focus=$false) {
    Assert-InboxGuard $guard
    $hwnd=$guard.hwnd
    $show=![WxWindow]::IsWindowVisible($hwnd) -or [WxWindow]::IsIconic($hwnd)
    if ($focus -or $show) {
        $now=[WxWindow]::InputTick()
        if ($guard.background -and (([Environment]::TickCount -band 4294967295L)-[long]$now -lt 3000 -or
            ($guard.front -eq $hwnd -and !$show -and !$guard.strict))) { throw 'scan-user' }
        $guard.strict=$true
        if ($guard.monitor) { $guard.tick=$now }
        Assert-InboxGuard $guard
        # The old background sender cannot restore hidden windows. OCR has
        # its own idle gate and restores the exact prior visibility on exit.
        if ($show -and ![WxWindow]::IsWindowVisible($hwnd) -and !(Open-WechatTrayWindow $guard.grant)) { throw 'window-in-tray' }
        if ($show -and [WxWindow]::IsIconic($hwnd)) { [void][WxWindow]::ShowWindowAsync($hwnd,9) }
        if ($show) {
            $until=[DateTime]::UtcNow.AddSeconds(3)
            while (![WxWindow]::IsWindowVisible($hwnd) -or [WxWindow]::IsIconic($hwnd)) {
                Assert-InboxGuard $guard
                if ([DateTime]::UtcNow -gt $until) { throw 'chat-foreground' }
                Start-Sleep -Milliseconds 80
            }
            Start-Sleep -Milliseconds 240
        }
        if ($focus -and [WxWindow]::GetForegroundWindow() -ne $hwnd) {
            Assert-InboxGuard $guard
            Enter-SendWindow $guard.grant $true
        }
        Assert-InboxGuard $guard $focus
    } elseif (!$guard.monitor) {
        $guard.monitor=[WxWindow+TranscriptInput]::new($hwnd)
    }
}
function Restore-InboxWindow($guard,[bool]$focusOnly=$false) {
    try {
        Assert-InboxGuard $guard
        $hwnd=$guard.hwnd
        if ($guard.strict -and $guard.front -ne [IntPtr]::Zero -and $guard.front -ne $hwnd -and [WxWindow]::GetForegroundWindow() -eq $hwnd) {
            [WxWindow]::ActivateWindow($guard.front,$hwnd)
        }
        if ($focusOnly) {
            $guard.strict=$false
            $guard.monitor=[WxWindow+TranscriptInput]::new($hwnd)
        } elseif ($guard.hidden) { [void][WxWindow]::ShowWindowAsync($hwnd,0) }
        elseif ($guard.minimized) { [void][WxWindow]::ShowWindowAsync($hwnd,7) }
    } catch { } # A user taking over always wins, including during cleanup.
}
function Get-InboxBitmap($guard,[bool]$identify=$false) {
    Assert-InboxGuard $guard
    $image=[WxWindow]::InboxBitmap($guard.hwnd,$guard.grant.pid,$false)
    if (!$image -and [WxWindow]::InboxCaptureError -eq 'ocr-covered' -and !$guard.strict -and !$guard.confirmedView) {
        Enter-InboxWindow $guard $true
        $image=[WxWindow]::InboxBitmap($guard.hwnd,$guard.grant.pid,$false)
    }
    if (!$image) {
        if ($identify -and $request.action -ceq 'select') { throw ([WxWindow]::InboxCaptureError) }
        if ([WxWindow]::InboxCaptureError -eq 'ocr-covered') { throw 'scan-user' }
        throw 'ocr-account'
    }
    if ([WxWindow]::InboxNeedsForeground) { $guard.visibleClient=$true }
    $avatar=[WxWindow]::OwnAvatar($image)
    if (!$avatar -or (!$identify -and ($avatar -cne $guard.grant.ocrAvatar -or !$guard.grant.ocrAccount))) {
        $image.Dispose()
        if ($identify -and $request.action -ceq 'select') { throw 'ocr-avatar' }
        throw 'ocr-account'
    }
    return $image
}
function Get-InboxAccountNumber($lines) {
    $ids=@(foreach ($line in $lines) {
        $normalized=([string]$line).Trim() -replace '(?<=[\u4e00-\u9fa5]) (?=[\u4e00-\u9fa5])',''
        if ($normalized -match '^(?:微信号|WeChat ID)\s*[:：]\s*([a-zA-Z][a-zA-Z0-9_-]{5,31})$') { $Matches[1] }
    })
    if ($ids.Count -eq 1) { return $ids[0] }
    return $null
}
function Read-InboxProfileId($card) {
    # Qt may include its 24px translucent margin in the client area. Keep
    # the avatar out of the line crop. Never use the nickname or phone number.
    $pad=if ($card.Width -ge 320) { 24 } else { 0 }
    $left=94+$pad
    $width=$card.Width-$left-8-$pad
    if ($width -lt 70 -or $card.Height -lt 87+$pad) { return }
    $ids=@(foreach ($zoom in 3,2) {
        $strip=[WxWindow]::InboxCrop($card,$left,(49+$pad),$width,19,$zoom)
        $id=Get-InboxAccountNumber @(Read-VisualWords $strip $true)
        if ($id) { $id }
    })
    if ($ids.Count -eq 2 -and $ids[0] -ceq $ids[1]) { return $ids[0] }
    if ($ids.Count -le 1) {
        # Older profile layouts sometimes place the label on a lower line.
        $strip=[WxWindow]::InboxCrop($card,$left,(26+$pad),$width,([Math]::Min(106,$card.Height-26-$pad)),3)
        $wide=Get-InboxAccountNumber @(Read-VisualWords $strip $true)
        if ($wide -and $ids.Count -eq 1 -and $wide -ceq $ids[0]) { return $wide }
    }
}
function Test-InboxKnownScope($recognized) {
    if (!$request.savedInboxScope) { return $true }
    if (!$recognized -or !$request.inboxOwner -or !$request.persona) { return $false }
    $prefix=$request.inboxOwner+[char]0+$request.persona
    $key=[WxWindow]::InboxKey($prefix,$recognized)
    return $key.Substring(4) -ieq $request.savedInboxScope
}
function Get-InboxAccountHint([string]$value) {
    if (!$value.Trim()) { return '请填写本人微信号，不能留空。' }
    if ($value.Trim() -cnotmatch '^[a-zA-Z][a-zA-Z0-9_-]{5,31}$') {
        return '请填写以字母开头的微信号，不能填写手机号、昵称或「微信号：」前缀。'
    }
    return ''
}
function Confirm-InboxAccount($guard,$recognized) {
    $form=New-Object Windows.Forms.Form -Property @{
        Text='Keepwork · 确认微信账号';Width=480;Height=287;StartPosition='CenterScreen';TopMost=$true
        MaximizeBox=$false;MinimizeBox=$false;FormBorderStyle='FixedDialog'
    }
    $timer=New-Object Windows.Forms.Timer -Property @{Interval=90000}
    try {
        $intro=if ($recognized) { '识别出的微信号与原账号不同，请确认是否切换账号。' } else { '无法可靠识别本人微信号，请手动核对。' }
        $help=New-Object Windows.Forms.Label -Property @{Left=18;Top=16;Width=425;Height=90;UseMnemonic=$false
            Text=($intro+[Environment]::NewLine+'手机微信点右下角「我」，查看昵称下方的「微信号」。也可点电脑微信左上角自己的头像查看。'+[Environment]::NewLine+'请只填写微信号本身。确认后会使用该账号的本地记录和授权。')}
        $box=New-Object Windows.Forms.TextBox -Property @{Left=20;Top=108;Width=419;MaxLength=64;Text=[string]$recognized}
        $hint=New-Object Windows.Forms.Label -Property @{Left=18;Top=136;Width=425;Height=38;ForeColor=[Drawing.Color]::Firebrick}
        $ok=New-Object Windows.Forms.Button -Property @{Left=210;Top=181;Width=115;Height=34;Text='确认本人账号';DialogResult='OK'}
        $cancel=New-Object Windows.Forms.Button -Property @{Left=334;Top=181;Width=105;Height=34;Text='取消';DialogResult='Cancel'}
        $validate={
            $hint.Text=Get-InboxAccountHint $box.Text
            $ok.Enabled=($hint.Text.Length -eq 0)
        }
        $box.add_TextChanged($validate)
        & $validate
        $form.Controls.AddRange(@($help,$box,$hint,$ok,$cancel))
        $form.CancelButton=$cancel
        $timer.add_Tick({$form.Close()}); $timer.Start()
        if ($form.ShowDialog() -ne 'OK') { throw 'denied' }
        if (Get-InboxAccountHint $box.Text) { throw 'ocr-id-format' }
        return $box.Text.Trim()
    } finally { $timer.Dispose();$form.Dispose() }
}
function Get-ConfirmedInboxBitmap($guard) {
    # The owner just typed into a native dialog. Recheck the very same signed
    # window, without comparing these events with the pre-dialog input tick.
    # This read-only observation is never reused to click, scroll or send.
    $hwnd=$guard.hwnd
    $grant=$guard.grant
    if ($guard.interrupted -or (Resolve-Grant $grant) -ne $hwnd) { throw 'gone' }
    Start-Sleep -Milliseconds 220
    $view=@{hwnd=$hwnd;grant=$grant;strict=$false;confirmedView=$true;interrupted=$false}
    for ($attempt=0;$attempt -lt 3;$attempt++) {
        try {
            $image=Get-InboxBitmap $view $true
            if ((Resolve-Grant $grant) -ne $hwnd) { $image.Dispose();throw 'gone' }
            return $image
        } catch {
            if ($_.Exception.Message -notin 'ocr-covered','ocr-capture') { throw }
            if ($attempt -eq 2) { throw 'ocr-confirm-view' }
            if ($attempt -eq 1 -and [WxWindow]::GetForegroundWindow() -ne $hwnd) {
                if (![WxWindow]::IsWindowVisible($hwnd) -or [WxWindow]::IsIconic($hwnd)) { throw 'ocr-confirm-view' }
                try { Wait-InboxConsentIdle } catch { throw 'ocr-confirm-view' }
                if ((Resolve-Grant $grant) -ne $hwnd) { throw 'gone' }
                Enter-SendWindow $grant $true
            }
            Start-Sleep -Milliseconds 240
        }
    }
    throw 'ocr-confirm-view'
}
function Get-InboxIdentity($grant,[bool]$interactive,$previous=$null,[bool]$background=$false,[bool]$localHistory=$false) {
    $guard=New-InboxGuard $grant $background
    try {
        Enter-InboxWindow $guard $true
        $image=Get-InboxBitmap $guard $true
        try {
            if (![WxWindow]::InboxEdge($image)) {
                if ($interactive) { throw 'ocr-layout' }
                throw 'ocr-account'
            }
            $avatar=[WxWindow]::OwnAvatar($image)
            $avatarY=[WxWindow]::OwnAvatarY($image)
        } finally { $image.Dispose() }
        if ([WxWindow]::InboxPopup($guard.hwnd,$grant.pid,$false) -ne [IntPtr]::Zero) {
            if ($interactive) { throw 'ocr-popup' }
            throw 'ocr-account'
        }
        Assert-InboxGuard $guard $true
        if (!$avatarY) { throw 'ocr-account' }
        $clicked=[WxWindow]::FocusInbox($guard.hwnd,$grant.pid,$guard.tick,32,$avatarY)
        if ($clicked) {
            $guard.tick=[WxWindow]::InputTick()
        } else {
            Assert-InboxGuard $guard $true
            # Only an explicit local connection may ask the owner to identify
            # this verified window by hand. Never infer an ID or silently
            # restore a session when the profile could not be opened.
            if (!$interactive -and ($background -or !$previous -or $previous.ocrProfile -cne 'manual')) { throw 'ocr-account' }
        }
        $popup=[IntPtr]::Zero
        for ($i=0; $clicked -and $i -lt 12; $i++) {
            Start-Sleep -Milliseconds 120
            Assert-InboxGuard $guard
            $popup=[WxWindow]::InboxPopup($guard.hwnd,$grant.pid,$false)
            if ($popup -ne [IntPtr]::Zero) { break }
        }
        $account=$null; $proof='manual'
        try {
            if ($popup -ne [IntPtr]::Zero) {
                Start-Sleep -Milliseconds 240
                Assert-InboxGuard $guard
                if ([WxWindow]::InboxPopup($guard.hwnd,$grant.pid,$false) -ne $popup) { throw 'ocr-account' }
                $card=[WxWindow]::InboxBitmap($popup,$grant.pid,$true,$true)
                if ($card) {
                    try {
                        $height=[Math]::Min(130,($card.Height-12))
                        $proof='manual:'+([WxWindow]::InboxStamp($card,76,10,($card.Width-84),$height))
                        $account=Read-InboxProfileId $card
                        if ([WxWindow]::InboxPopup($guard.hwnd,$grant.pid,$false) -ne $popup) { throw 'ocr-account' }
                    } finally { $card.Dispose() }
                }
            }
        } finally {
            Assert-InboxGuard $guard
            if ($popup -ne [IntPtr]::Zero -and [WxWindow]::InboxPopup($guard.hwnd,$grant.pid,$false) -eq $popup) {
                [void][WxWindow]::CloseInboxPopup($guard.hwnd,$grant.pid,$guard.tick)
                $guard.tick=[WxWindow]::InputTick()
                Start-Sleep -Milliseconds 180
            }
        }
        $recognized=$account
        # A manually typed ID alone cannot unlock a persistent offline copy.
        # A fallback may only carry over the original grant for this account.
        if ($localHistory -and (!$recognized -or
            ($request.window.localHistoryAccount -and $request.window.localHistoryAccount -cne $recognized))) {
            throw 'local-history-account'
        }
        $confirmedByOwner=$false
        if ($previous) {
            if ($avatar -cne $previous.ocrAvatar) { throw 'ocr-account' }
            if ($previous.ocrProfile -clike 'manual:*') {
                if ($proof -cne $previous.ocrProfile) { throw 'ocr-account' }
                $account=$previous.ocrAccount
            } elseif ($previous.ocrProfile -cne 'verified') {
                if ($background) { throw 'ocr-account' }
                $account=Confirm-InboxAccount $guard $recognized
                $confirmedByOwner=$true
            }
            if ($account -cne $previous.ocrAccount) { throw 'ocr-account' }
        } elseif ($interactive -and (!$recognized -or !(Test-InboxKnownScope $recognized))) {
            $account=Confirm-InboxAccount $guard $recognized
            $confirmedByOwner=$true
        }
        if (!$account) { throw 'ocr-account' }
        if ($localHistory -and $account -cne $recognized) { throw 'local-history-account' }
        $grant.ocrProfile=if ($account -ceq $recognized) { 'verified' } else { $proof }
        if ($interactive -or $confirmedByOwner) { $image=Get-ConfirmedInboxBitmap $guard }
        else { $image=Get-InboxBitmap $guard $true }
        try {
            if ([WxWindow]::OwnAvatar($image) -cne $avatar -or ![WxWindow]::InboxEdge($image)) { throw 'ocr-account' }
        } finally { $image.Dispose() }
        $grant.ocrInboxVersion=1; $grant.ocrAvatar=$avatar; $grant.ocrAccount=$account
        $grant.chatReadVersion=1; $grant.history=$true
        return $grant
    } finally { Restore-InboxWindow $guard }
}
function Start-InboxFallback($window) {
    if ($window.unified -ne $true -or $window.ocrFallback -ne $true -or
        $window.chatReadVersion -ne 1 -or $window.history -ne $true) { throw 'chat-permission' }
    $grant=@{pid=$window.pid;hwnd=$window.hwnd;started=$window.started;sendMode=$window.sendMode}
    if (!(Resolve-Grant $grant)) { throw 'gone' }
    Wait-InboxConsentIdle
    $local=![string]::IsNullOrEmpty($window.localHistoryAccount)
    $grant=Get-InboxIdentity $grant $true -localHistory $local
    if ($local) { $grant.localHistoryAccount=$grant.ocrAccount }
    return $grant
}
function Resolve-InboxIdentity($packet) {
    $choices=@(Get-Candidates | Where-Object {
        $h=Resolve-Grant $_
        $h -and [WxWindow]::ClassName($h) -notin 'WeChatLoginWndForPC','mmui::LoginWindow'
    })
    if (!$choices.Count) { throw 'gone' }
    if ($choices.Count -ne 1) { throw 'ocr-account' }
    $grant=Get-InboxIdentity $choices[0] $false $null $true
    $grant.sendMode=if ([object]::Equals($packet.sendEnabled,$true)) { 'session' } else { 'confirm' }
    return @{window=$grant}
}
function Join-InboxWords($words,[int]$gap=9) {
    $line='';$right=0
    foreach ($word in @($words | Sort-Object {$_.BoundingRect.X})) {
        if (!$word.Text) { continue }
        $r=$word.BoundingRect
        if ($line -and $r.X-$right -gt $gap) { $line+=' ' }
        $line+=$word.Text
        $right=$r.X+$r.Width
    }
    return $line.Trim()
}
function Convert-InboxRows($slots,$words,[int]$top,[bool]$search=$false,$missing=$null) {
    foreach ($slot in $slots) {
        $title=@();$detail=@()
        foreach ($word in $words) {
            $box=$word.BoundingRect
            $dy=$top+($box.Y+$box.Height/2)/2-$slot.Y
            if ($dy -lt -24 -or $dy -ge 24) { continue }
            if ($dy -lt 1 -or ($search -and $dy -lt 7)) { $title+=$word }
            else { $detail+=$word }
        }
        $name=Join-InboxWords $title
        $time='';$preview=Join-InboxWords $detail
        if (!$search -and $name -match '^(.+?)\s+((?:(?:昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天])\s*)?\d{1,2}[:：]\d{2}|昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天]|\d{1,4}[-/.]\d{1,2}([-/]\d{1,2})?)$') {
            $name=$Matches[1]; $time=$Matches[2]
        }
        if (!$name -or $name.Length -gt 200 -or $preview.Length -gt 500 -or $name -match '[\p{Cc}\u202A-\u202E\u2066-\u2069]') {
            if ($missing) { $missing.Value=$true }
            continue
        }
        if ($name -in '折叠的聊天','折叠的群聊','订阅号','服务通知','公众号','联系人','群聊','聊天记录','搜一搜') { continue }
        $unread=[int]$slot.Unread
        if ($preview -match '^[\[【](\d{1,4})\+?\s*条[\]】]') { $unread=[int]$Matches[1] }
        $mentioned=$preview -match '[\[【]有人\s*[@＠]\s*我[\]】]|[@＠]\s*所有人'
        $row=@{name=$name;key=[WxWindow]::InboxKey($name,$slot.Anchor);preview=$preview;time=$time
            pinned=$slot.Pinned;unread=$unread;mentioned=$mentioned}
        # Older clients included the day or full date in the identity. Match
        # the old key with this exact avatar, never by a name prefix alone.
        if (!$search -and $time -match '^(昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天])\s*(\d{1,2}[:：]\d{2})$') {
            $day=$Matches[1];$clock=$Matches[2]
            $row.legacyDateKeys=@([WxWindow]::InboxKey(($name+' '+$day),$slot.Anchor)
                [WxWindow]::InboxKey(($name+' '+$day+$clock),$slot.Anchor))
        }
        $row.ambiguous=($name -match '…|\.\.\.') -or @($title | Where-Object {$null -ne $_.Confidence -and $_.Confidence -lt 0.65}).Count -gt 0
        [pscustomobject]@{row=$row;slot=$slot;trusted=!$row.ambiguous}
    }
}
function Get-InboxCachedRows($guard,$image,$slots,[int]$edge,[ref]$missing) {
    # Adjacent pages share most of their rows. Reuse a recognition only for
    # byte-identical label pixels and avatar within this one directory scan.
    foreach ($slot in $slots) {
        $top=[Math]::Max(80,$slot.Y-26)
        $height=[Math]::Min($image.Height,$slot.Y+26)-$top
        $stamp=$slot.Anchor+':'+($slot.Y-$top)+':'+$height+':'+[WxWindow]::InboxStamp($image,115,$top,($edge-121),$height)
        if (!$guard.directoryCache.ContainsKey($stamp)) {
            $strip=[WxWindow]::InboxCrop($image,115,$top,($edge-121),$height)
            $words=@(Read-VisualWords $strip)
            $guard.directoryCache[$stamp]=[pscustomobject]@{words=$words}
        }
        $failed=$false
        Convert-InboxRows @($slot) $guard.directoryCache[$stamp].words $top $false ([ref]$failed)
        if ($failed) {
            $missing.Value=$true
            $guard.missingSlots[$slot.Y]=$true
        }
    }
}
function Get-InboxPage($guard,[bool]$recognize=$true) {
    $image=Get-InboxBitmap $guard
    try {
        $edge=[WxWindow]::InboxEdge($image)
        if (!$edge) { throw 'chat-list' }
        $slots=[WxWindow]::InboxRows($image,62,80,$edge)
        $mark=(@(foreach ($slot in $slots) { $slot.Anchor+':'+$slot.Y }) -join ',')
        $stamp=[WxWindow]::InboxStamp($image,70,80,($edge-81),($image.Height-80))
        $entries=@();$missing=$false
        if ($recognize) {
            if ($null -ne $guard.directoryCache) {
                $guard.missingSlots=@{}
                $entries=@(Get-InboxCachedRows $guard $image $slots $edge ([ref]$missing))
            } else {
                $strip=[WxWindow]::InboxCrop($image,115,80,($edge-121),($image.Height-80))
                $words=@(Read-VisualWords $strip)
                $entries=@(Convert-InboxRows $slots $words 80 $false ([ref]$missing))
            }
            if (!$entries.Count) { throw 'chat-list' }
        }
        Assert-InboxGuard $guard
        return @{mark=$mark;stamp=$stamp;edge=$edge;height=$image.Height;entries=$entries;slots=$slots;missing=$missing;missingSlots=$guard.missingSlots}
    } finally { $image.Dispose() }
}
function Invoke-InboxWheel($guard,[int]$x,[int]$y,[int]$direction) {
    if ($guard.visibleClient -and $guard.readNavigation) {
        if (!$guard.strict) { Enter-InboxWindow $guard $true }
        Assert-InboxGuard $guard $true
        if (![WxWindow]::VisibleInboxWheel($guard.hwnd,$guard.grant.pid,$x,$y,($direction*120),$guard.tick)) {
            Assert-InboxGuard $guard $true
            if ([WxWindow]::InboxInputRejected) { throw 'scan-input-blocked' }
            throw 'scan-scroll'
        }
        $guard.tick=[WxWindow]::InputTick()
        return
    }
    if (![WxWindow]::InboxWheel($guard.hwnd,$guard.grant.pid,$x,$y,($direction*120))) { throw 'scan-scroll' }
}
function Move-InboxPage($guard,$page,[int]$direction,[bool]$recognize=$true) {
    Assert-InboxGuard $guard
    if ($guard.monitor -and $guard.monitor.VerifyPosition) {
        $guard.monitor.VerifyPosition=$false
        if ((Get-InboxPage $guard $false).mark -cne $page.mark) { throw 'scan-user' }
    }
    Invoke-InboxWheel $guard 139 ([int](($page.height+80)/2)) $direction
    Start-Sleep -Milliseconds 240
    $next=Get-InboxPage $guard $false
    if ($page.edge -ne $next.edge -or $page.height -ne $next.height) { throw 'scan-order' }
    if ($page.mark -ceq $next.mark) {
        Start-Sleep -Milliseconds 180
        $next=Get-InboxPage $guard $false
    }
    if ($page.mark -ceq $next.mark -and $page.entries.Count) { return $page }
    if ($recognize) { return Get-InboxPage $guard }
    return $next
}
function Find-InboxRow($page,$packet) {
    $found=@($page.entries | Where-Object {
        $_.row.name -ceq $packet.recipient -and (!$packet.rowKey -or $_.row.key -ceq $packet.rowKey)
    })
    if ($found.Count -gt 1) { throw 'chat-ambiguous' }
    if ($found.Count -eq 1 -and $found[0].trusted) { return $found[0] }
}
function Get-InboxOverlap($older,$newer,[string]$field) {
    $match=0
    for ($n=1;$n -le [Math]::Min($older.Count,$newer.Count);$n++) {
        $i=0
        while ($i -lt $n -and $older[$older.Count-$n+$i].$field -ceq $newer[$i].$field) { $i++ }
        if ($i -eq $n) {
            if ($match) { return -1 }
            $match=$n
        }
    }
    return $match
}
function Restore-InboxPage($guard,$page,$saved,[int]$direction) {
    # Reversing the same number of wheel ticks is inaccurate at list edges.
    # Prefer the saved viewport; even after a partial row, keep its first item visible.
    for ($i=0;$i -lt 120 -and [DateTime]::UtcNow -lt $guard.deadline.AddSeconds(16);$i++) {
        if ($page.mark -ceq $saved.mark) { return $true }
        foreach ($slot in $page.slots) {
            if ($slot.Anchor -ceq $saved.slots[0].Anchor) {
                if ([Math]::Abs($slot.Y-$saved.slots[0].Y) -lt 5) { return $true }
                if (($slot.Y-$saved.slots[0].Y)*$direction -lt 0) { return $false }
            }
        }
        $next=Move-InboxPage $guard $page $direction $false
        if ($next.mark -ceq $page.mark) { break }
        $page=$next
    }
    return $false
}
function Get-InboxUniqueRows($page) {
    $keys=@{}
    foreach ($entry in $page.entries) {
        $key=$entry.row.key
        if ($keys[$key]) { $keys[$key].ambiguous=$true }
        else { $keys[$key]=$entry.row; $entry.row }
    }
}
function Read-InboxDirectory($guard,$packet) {
    $locate=$packet.action -in 'send','read-chat','verify-row'
    if ($packet.action -in 'directory','read-chat') { $guard.directoryCache=@{} }
    if ($packet.action -ceq 'read' -and $packet.windowStamp) {
        $probe=Get-InboxPage $guard $false
        if ($probe.stamp -ceq $packet.windowStamp) { return @{status='已连接';windowStamp=$probe.stamp;unchanged=$true} }
    }
    $saved=Get-InboxPage $guard
    $page=$saved
    if ($packet.action -ceq 'read') {
        return @{status='已连接';windowStamp=$page.stamp;rows=@(Get-InboxUniqueRows $page)}
    }
    if ($locate) {
        $found=Find-InboxRow $page $packet
        if ($found) { return $found }
        if ($packet.action -ceq 'verify-row') { throw 'chat-row-changed' }
    }
    $result=@{complete=$false;restored=$false;rows=@()}
    $direction=1;$found=$null;$edge=0;$seen=@{};$screens=0;$moved=$false;$missing=$false
    $offset=0;$positions=@{};$unreadable=@{}
    try {
        # Climb without OCR. A signature consists of fresh avatars plus their
        # actual positions, independent of a stale preview or selection colour.
        while ($edge -lt 2) {
            if ([DateTime]::UtcNow -ge $guard.deadline) { throw 'scan-timeout' }
            $next=Move-InboxPage $guard $page -1 $false
            if ($next.mark -ceq $page.mark) { $edge++;continue }
            $edge=0;$moved=$true;$page=$next
        }
        $page=Get-InboxPage $guard
        $edge=0
        while ($true) {
            if ([DateTime]::UtcNow -ge $guard.deadline) { throw 'scan-timeout' }
            if ($locate) {
                $found=Find-InboxRow $page $packet
                if ($found) { return $found }
            }
            # One physical row has one position in the verified chain of
            # overlapping avatar runs, even if OCR changes near a clip edge.
            $slotNumber=@{}
            for ($n=0;$n -lt $page.slots.Count;$n++) {
                $slot=$page.slots[$n]
                $pos=$offset+$n
                $slotNumber[$slot.Y]=$pos
                if ($page.missingSlots -and $page.missingSlots[$slot.Y] -and !$positions.ContainsKey($pos)) {
                    $unreadable[$pos]=$true
                }
            }
            if ($page.missing -and !$page.missingSlots) { $missing=$true }
            foreach ($item in $page.entries) {
                $pos=$slotNumber[$item.slot.Y]
                if ($null -eq $pos) { throw 'scan-order' }
                $unreadable.Remove($pos)
                $prior=$positions[$pos]
                if (!$prior -or ($item.trusted -and !$prior.trusted)) { $positions[$pos]=$item }
                elseif ($prior.trusted -and $item.trusted -and $prior.row.key -cne $item.row.key) {
                    $prior.row.ambiguous=$true
                }
            }
            if (!$edge) { $screens++ }
            if ($page.mark -ceq $saved.mark) { $direction=-1 }
            if ($packet.incremental -and $screens -ge 2) { break }
            $next=Move-InboxPage $guard $page 1
            if ($page.mark -ceq $next.mark) {
                if (++$edge -ge 2) {
                    # A blocked wheel and a full viewport do not prove the bottom.
                    $missing=$missing -or $unreadable.Count -gt 0
                    $result.complete=!$missing -and ($moved -or $page.slots[-1].Y+80 -lt $page.height)
                    if ($moved) { $direction=-1 }
                    if ($missing) { $result.notice='部分会话名称未能识别，已保留可确认的会话。' }
                    break
                }
                continue
            }
            $moved=$true;$edge=0
            $overlap=Get-InboxOverlap $page.slots $next.slots 'Anchor'
            if ($overlap -le 0) { $page=$next;throw 'scan-order' }
            $offset+=$page.slots.Count-$overlap
            $page=$next
        }
    } catch {
        if ($locate -or $_.Exception.Message -in 'gone','ocr-account','typing-deferred') { throw }
        $result.notice=switch ($_.Exception.Message) {
            'scan-user' { '检测到微信操作，已停止滚动。' }
            'scan-scroll' { '微信未接受滚动，已保留能确认的会话。请保持微信主窗口可见后重试。' }
            'scan-input-blocked' { 'Windows 拒绝了滚动。请以普通权限打开微信，或手动滚动微信列表以同步可见会话。' }
            'scan-timeout' { '本次同步达到时限。' }
            'chat-ambiguous' { '同名且头像相同，请在微信中设置不同备注。' }
            default { '微信会话列表发生变化，已保留能确认的会话。' }
        }
    } finally {
        if (!$found -and !$guard.interrupted) {
            try { $result.restored=Restore-InboxPage $guard $page $saved $direction } catch { $result.restored=$false }
        }
    }
    if ($locate) { throw 'chat-row-changed' }
    foreach ($pos in @($positions.Keys | Sort-Object)) {
        $row=$positions[$pos].row
        if (!$seen[$row.key]) { $result.rows+=$row; $seen[$row.key]=$row }
        else { $seen[$row.key].ambiguous=$true }
    }
    if (!$result.rows.Count) { $result.rows=@(Get-InboxUniqueRows $saved) }
    if (!$result.restored) {
        if (!$result.notice) { $result.notice='未能恢复微信列表的原位置。' }
        $result.complete=$false
    }
    if ($packet.incremental) {
        $result.Remove('complete')
        $result.incremental=$true
    } elseif (!$result.complete -and !$result.notice) { $result.notice='未能确认目录边界或原位置。已保留可确认的会话。' }
    return $result
}
function Get-InboxSearchPage($guard,$edge) {
    Assert-InboxGuard $guard
    $popup=[WxWindow]::InboxPopup($guard.hwnd,$guard.grant.pid,$true)
    if ($popup -eq [IntPtr]::Zero) {
        $popup=$guard.hwnd; $left=62; $top=80
        $image=Get-InboxBitmap $guard
    } else {
        $image=[WxWindow]::InboxBitmap($popup,$guard.grant.pid,$true)
        $left=0; $top=0; $edge=$image.Width
    }
    if (!$image) { throw 'search-result-hit' }
    try {
        $slots=[WxWindow]::InboxRows($image,$left,$top,$edge,$true)
        $strip=[WxWindow]::InboxCrop($image,($left+53),$top,($edge-$left-60),($image.Height-$top))
        $entries=@(Convert-InboxRows $slots @(Read-VisualWords $strip) $top $true)
        $stamp=[WxWindow]::InboxStamp($image,($left+5),$top,($edge-$left-15),($image.Height-$top))
        $rows=@()
        $last=$top; $section=''
        # Never open a message-history hit, a web search or a public account.
        foreach ($entry in $entries) {
            $end=$entry.slot.Y-21
            if ($end-$last -ge 19) {
                $header=[WxWindow]::InboxCrop($image,($left+5),$last,[Math]::Min(130,($edge-$left-10)),($end-$last))
                foreach ($line in @(Read-VisualWords $header $true)) {
                    $label=([string]$line -replace '\s','')
                    if ($label -match '^(联系人|群聊|最常使用|功能|公众号|聊天记录|网络搜索|搜一搜|小程序)') { $section=$Matches[1] }
                }
            }
            $last=$entry.slot.Y+22
            if (!$entry.trusted -or ($section -notin '联系人','群聊','最常使用' -and
                !($section -ceq '功能' -and $entry.row.name -ceq '文件传输助手'))) { continue }
            if ($section -ne '最常使用') { $entry.row.isGroup=$section -ceq '群聊' }
            $rows+=$entry
        }
        return @{popup=$popup;entries=$rows;stamp=$stamp}
    } finally { $image.Dispose() }
}
function Search-Inbox($guard,[string]$query,$target=$null) {
    if (!$query.Trim() -or $query.Length -gt 200 -or $query -match '[\p{Cc}\u202A-\u202E\u2066-\u2069]') { throw 'chat-name' }
    Enter-InboxWindow $guard $true
    $image=Get-InboxBitmap $guard
    try {
        $edge=[WxWindow]::InboxEdge($image)
        if (!$edge -or [WxWindow]::InboxPopup($guard.hwnd,$guard.grant.pid,$true) -ne [IntPtr]::Zero) { throw 'search-result-hit' }
        $field=[WxWindow]::InboxCrop($image,101,40,($edge-172),28)
        $placeholder=(@(Read-VisualWords $field $true) -join '') -replace '\s',''
        if ($placeholder -cnotin '搜索','Search') { throw 'search-busy' }
        $stamp=[WxWindow]::InboxStamp($image,80,42,($edge-154),24)
    } finally { $image.Dispose() }
    Assert-InboxGuard $guard $true
    if (![WxWindow]::FocusDraft($guard.hwnd,$guard.grant.pid,$guard.tick,132,53)) { throw 'search-result-hit' }
    $opened=$false
    try {
        Start-Sleep -Milliseconds 220
        $image=Get-InboxBitmap $guard
        try {
            if ([WxWindow]::InboxStamp($image,80,42,($edge-154),24) -ceq $stamp) { throw 'search-result-hit' }
        } finally { $image.Dispose() }
        Assert-InboxGuard $guard $true
        if (![WxWindow]::SearchText($guard.hwnd,$guard.grant.pid,$query,$guard.tick)) { throw 'search-result-hit' }
        $guard.tick=[WxWindow]::InputTick()
        Start-Sleep -Milliseconds 620
        $page=Get-InboxSearchPage $guard $edge
        $matchesByKey=@{}; $rows=@()
        foreach ($entry in $page.entries) {
            $row=$entry.row
            if ($matchesByKey[$row.key]) { throw 'chat-ambiguous' }
            $matchesByKey[$row.key]=$true
            $rows+=$row
        }
        if (!$target) {
            return @{rows=$rows;complete=$false;restored=$true;notice='只显示微信搜索中可核实的联系人与群聊。请用完整备注或群名缩小范围。'}
        }
        $match=Find-InboxRow $page $target
        if (!$match) { throw 'chat-target' }
        $next=Get-InboxSearchPage $guard $edge
        if ($next.popup -ne $page.popup -or $next.stamp -cne $page.stamp) { throw 'chat-changed' }
        Assert-InboxGuard $guard
        if (![WxWindow]::OpenInboxSearchResult($guard.hwnd,$guard.grant.pid,$page.popup,
            ($match.slot.X+45),$match.slot.Y,$guard.tick)) { throw 'search-result-hit' }
        $opened=$true
        Start-Sleep -Milliseconds 420
        return $match
    } finally {
        if (!$opened) {
            [void][WxWindow]::CloseInboxPopup($guard.hwnd,$guard.grant.pid,$guard.tick)
            $guard.tick=[WxWindow]::InputTick()
        }
    }
}
function Open-InboxTarget($guard,$packet) {
    if ($packet.recipient -isnot [string] -or !$packet.recipient.Trim() -or $packet.recipient.Length -gt 200 -or
        $packet.recipient -match '…|\.\.\.|[\p{Cc}\u202A-\u202E\u2066-\u2069]' -or
        ($packet.rowKey -and $packet.rowKey -cnotmatch '^ocr-[A-F0-9]{64}$')) { throw 'chat-name' }
    # New, searchable-only rows may not be in the conversation directory yet.
    # There is no name-only fallback for a row that has changed its identity.
    if (!$packet.rowKey -or $packet.searchResult) {
        $entry=Search-Inbox $guard $packet.recipient $packet
    } else {
        try { $entry=Read-InboxDirectory $guard $packet }
        catch {
            if ($_.Exception.Message -ne 'chat-row-changed' -or $packet.action -ceq 'verify-row') { throw }
            $entry=Search-Inbox $guard $packet.recipient $packet
        }
    }
    if (!$entry.slot.Selected -and $packet.action -ceq 'verify-row') { throw 'chat-target' }
    if (!$entry.slot.Selected -or $packet.action -ceq 'send') {
        Enter-InboxWindow $guard $true
        $fresh=Get-InboxPage $guard
        $match=Find-InboxRow $fresh $packet
        if (!$match -or $match.row.key -cne $entry.row.key) { throw 'chat-changed' }
        if (!$match.slot.Selected) {
            $check=Get-InboxPage $guard $false
            if ($check.stamp -cne $fresh.stamp) { throw 'chat-changed' }
            Assert-InboxGuard $guard $true
            if (![WxWindow]::FocusInbox($guard.hwnd,$guard.grant.pid,$guard.tick,($match.slot.X+55),$match.slot.Y)) {
                if ($packet.action -ceq 'read-chat') {
                    if ([WxWindow]::InboxInputRejected) { throw 'scan-input-blocked' }
                    throw 'chat-open'
                }
                throw 'send-hit'
            }
            $guard.tick=[WxWindow]::InputTick()
            Start-Sleep -Milliseconds 410
        }
    }
    $guard.anchor='ocr:'+$entry.slot.Anchor
    $frame=[WxWindow]::DraftLayout($guard.hwnd,$guard.grant.pid,$guard.anchor,$true,$false,($packet.action -ceq 'read-chat'))
    if (!$frame) { throw 'chat-changed' }
    $group=$false
    if (!(Test-DraftHeading $frame.Title $packet.recipient ([ref]$group))) { throw 'chat-target' }
    if (!$frame.ChatStamp) { throw 'chat-boundary' }
    if ($frame.AccountAvatar -cne $guard.grant.ocrAvatar) { throw 'ocr-account' }
    $guard.heading=$frame.Heading; $guard.group=$group
    Assert-InboxGuard $guard
    return $frame
}
function Get-InboxFrame($guard,[bool]$bubbles=$false,[bool]$capture=$false) {
    Assert-InboxGuard $guard
    $frame=[WxWindow]::DraftLayout($guard.hwnd,$guard.grant.pid,$guard.anchor,$false,$bubbles,($guard.readNavigation -eq $true),$capture)
    if (!$frame -or !$frame.Selected -or !$frame.ChatStamp -or $frame.Heading -cne $guard.heading) {
        Clear-InboxImages $frame
        throw 'chat-changed'
    }
    if ($frame.AccountAvatar -cne $guard.grant.ocrAvatar) { Clear-InboxImages $frame; throw 'ocr-account' }
    return $frame
}
function Clear-InboxImages($frame) {
    foreach ($bubble in $frame.Bubbles) {
        if ($bubble.Image) { $bubble.Image.Dispose() }
        if ($bubble.SenderImage) { $bubble.SenderImage.Dispose() }
    }
}
function Convert-InboxBubbles($guard,$frame,[int]$limit) {
    $messages=@()
    try {
        foreach ($bubble in @($frame.Bubbles | Select-Object -Last $limit)) {
            $outgoing=$bubble.Direction -ceq 'out'
            $direction=if ($outgoing) { 'outgoing' } else { 'incoming' }
            $text='[图片或其他消息]'
            if ($bubble.Image) {
                $lines=@(Read-VisualWords $bubble.Image $true)
                $text=($lines -join [char]10).Trim() -replace '(?<=[\u3400-\u9fff]) +(?=[\u3400-\u9fff])',''
                if (!$text -or $text.Length -gt 12000) { $text='[未识别的消息]' }
            }
            $message=@{id=$bubble.Id;text=$text;direction=$direction}
            if ($bubble.Failed) { $message.failed=$true }
            if ($guard.group -and !$outgoing -and $bubble.SenderImage) {
                $sender=(@(Read-VisualWords $bubble.SenderImage $true) -join '').Trim()
                if ($sender -and $sender.Length -le 100) { $message.sender=$sender }
            }
            $messages+=$message
        }
    } finally { Clear-InboxImages $frame }
    return $messages
}
function Read-InboxMessagePage($guard) {
    $frame=Get-InboxFrame $guard $true
    $messages=@(Convert-InboxBubbles $guard $frame 100)
    $fresh=Get-InboxFrame $guard
    if ($fresh.ChatStamp -cne $frame.ChatStamp) { throw 'chat-changed' }
    return @{messages=$messages;stamp=$frame.ChatStamp;empty=$fresh.Empty;tail=$frame.AtTail;frame=$fresh}
}
function Move-InboxHistory($guard,$page,[int]$direction) {
    if (!$direction -or $direction -lt -3 -or $direction -gt 6) { throw 'scan-scroll' }
    $fresh=Get-InboxFrame $guard
    if ($fresh.ChatStamp -cne $page.ChatStamp -or $fresh.EditorTop -ne $page.EditorTop) { throw 'chat-changed' }
    # Some Qt builds treat any wheel delta as one notch. Dispatch individual
    # notches, still checking the selected window and input before each one.
    $sign=[Math]::Sign($direction)
    for ($i=0;$i -lt [Math]::Abs($direction);$i++) {
        if ($i) { Start-Sleep -Milliseconds 36; Assert-InboxGuard $guard }
        Invoke-InboxWheel $guard ($page.ChatLeft+145) ([int](($page.EditorTop+82)/2)) $sign
    }
    Start-Sleep -Milliseconds 235
    $next=Get-InboxFrame $guard $false ($direction -lt 0)
    if ($next.ChatStamp -ceq $page.ChatStamp) {
        Start-Sleep -Milliseconds 230
        $next=Get-InboxFrame $guard $false ($direction -lt 0)
    }
    return $next
}
function Get-InboxLatest($guard,$frame,[DateTime]$until,[int]$step=1) {
    $stalled=0
    while ($stalled -lt 2) {
        if ([DateTime]::UtcNow -ge $until) { throw 'scan-timeout' }
        $next=Move-InboxHistory $guard $frame $step
        if ($next.ChatStamp -ceq $frame.ChatStamp) { $stalled++ } else { $stalled=0 }
        $frame=$next
    }
    return $frame
}
function Read-InboxMessages($guard,$packet,$frame) {
    $history=[object]::Equals($packet.includeHistory,$true) -and [object]::Equals($guard.grant.history,$true)
    $limit=if ($null -eq $packet.limit) { 100 } else { [int]$packet.limit }
    if ($limit -lt 1 -or $limit -gt 100) { throw 'chat-limit' }
    if ($guard.strict -and !$guard.visibleClient) { Restore-InboxWindow $guard $true }
    $visibleFallback=$false;$h=$null
    if ($history) {
        # Keep the background poll bounded. A manual request may first have
        # to undo an interrupted scroll before it can start reading.
        if (!$guard.background) { $guard.deadline=$guard.deadline.AddSeconds(60) }
        try { $frame=Get-InboxLatest $guard $frame $guard.deadline 6 }
        catch {
            if ($guard.background -or $_.Exception.Message -notin 'scan-input-blocked','scan-scroll') { throw }
            # A denied wheel is not proof of the latest page. Only present
            # the still-verified frame, separately from durable history.
            $visibleFallback=$true;$history=$false
        }
    }
    if (!$history) {
        $latest=Read-InboxMessagePage $guard
        if ($latest.stamp -cne $frame.ChatStamp) { throw 'chat-changed' }
        $messages=@($latest.messages)
    } else {
        # Compare the actual overlapping pixels rather than OCR of clipped
        # bubbles. Recheck the signed window, account and heading at each step.
        $latest=Get-InboxFrame $guard $false $true
        if (!$latest.Strip -or $latest.ChatStamp -cne $frame.ChatStamp) { throw 'chat-changed' }
        $scan=[WxWindow+InboxTranscript]::new($latest.Strip)
        $count=$scan.Segment($true).Bubbles.Count
        $h=@{version=2;maxMessages=100;screens=1;visibleCount=[Math]::Min($limit,$count);restored=$true;reason='unverified'}
        $checkAt=$scan.Height
        $stalled=0;$step=1
        try {
            while ($count -lt $limit) {
                if ([DateTime]::UtcNow -ge $guard.deadline.AddSeconds(-22)) { $h.reason='timeout'; break }
                $next=Move-InboxHistory $guard $frame (-$step)
                if ($next.ChatStamp -ceq $frame.ChatStamp) {
                    if (++$stalled -lt 2) { continue }
                    if ($scan.Segment($true).Bubbles.Count) { $h.reason='start' }
                    else { $h.unverifiedReason='empty' }
                    break
                }
                $stalled=0;$h.restored=$false;$h.screens++
                $frame=$next
                $dy=$scan.Add($next.Strip)
                # If the client accelerated a multi-notch scroll, walk back
                # one notch at a time. Never splice across an unverified gap.
                for ($back=1;$dy -le 0 -and $back -lt $step;$back++) {
                    $frame=Move-InboxHistory $guard $frame 1
                    $next=Get-InboxFrame $guard $false $true
                    if ($next.ChatStamp -cne $frame.ChatStamp) { throw 'chat-changed' }
                    $h.screens++
                    $dy=$scan.Add($next.Strip)
                }
                if ($dy -le 0) { $h.unverifiedReason='gap';break }
                # Measure the actual pixels per detent. Keep at least half
                # the previous screen for alignment even at high wheel speeds.
                if ($back -gt 1) { $step=1 }
                else { $step=[int][Math]::Max(1.0,[Math]::Min(3.0,[Math]::Floor($next.Strip.Height*$step/(2.0*$dy)))) }
                if ($scan.Height -ge $checkAt) {
                    $count=$scan.Segment($true).Bubbles.Count
                    $checkAt=$scan.Height+[Math]::Min(1200,($limit-$count)*45)
                }
            }
        } catch {
            if ($_.Exception.Message -notin 'scan-user','scan-scroll','scan-input-blocked','scan-timeout') { throw }
            $h.unverifiedReason='interrupted'
        } finally {
            if (!$h.restored -and !$guard.interrupted) {
                try {
                    $bottom=Get-InboxLatest $guard $frame $guard.deadline.AddSeconds(9) 6
                    $h.restored=$bottom.ChatStamp -ceq $latest.ChatStamp
                } catch { if ($_.Exception.Message -in 'ocr-account','gone') { throw } }
            }
        }
        $messages=@(Convert-InboxBubbles $guard ($scan.Segment($false)) $limit)
        if ($messages.Count -ge $limit) { $h.reason='limit' }
    }
    $result=@{verified=$true;recipient=$packet.recipient;isGroup=$guard.group
        messages=@($messages | Select-Object -Last $limit);truncated=$h.reason -ne 'start'}
    if ($history) { $result.history=$h }
    if ($visibleFallback) { $result.visibleOnly=$true }
    return $result
}
function Test-InboxReceipt($before,$after,[string]$body) {
    if (!$after.empty -or !$after.tail -or $after.stamp -ceq $before.stamp -or !$after.messages.Count) { return $false }
    $last=$after.messages[-1]
    if ($last.direction -cne 'outgoing' -or $last.failed -or $last.text -in '[未识别的消息]','[图片或其他消息]') { return $false }
    if (![string]::Equals(($last.text -replace '\r?\n',''),($body -replace '\r?\n',''),[StringComparison]::Ordinal)) { return $false }
    # A stale identical outgoing bubble is never evidence. The verified suffix
    # before dispatch must be followed by at least one new bubble afterwards.
    if (!$before.messages.Count) { return $after.messages.Count -eq 1 }
    if ($last.id -ceq $before.messages[-1].id) { return $false }
    $overlap=Get-InboxOverlap $before.messages $after.messages 'id'
    return $overlap -gt 0 -and $overlap -lt $after.messages.Count
}
function Send-InboxMessage($guard,$packet,$frame) {
    $grant=$guard.grant;$hwnd=$guard.hwnd
    $body=$packet.text
    if ($grant.sendMode -cne 'session' -or $packet.quote -or $body -isnot [string] -or !$body.Trim() -or
        $body.Length -gt 12000 -or $body -match '[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]') { throw 'send-invalid' }
    if (!$frame.Empty) { throw 'send-draft' }
    if ($packet.expectedStamp -and $packet.expectedStamp -cne $frame.ChatStamp) { throw 'send-review' }
    $frame=Get-InboxLatest $guard $frame $guard.deadline
    $before=Read-InboxMessagePage $guard
    if (!$before.empty -or $before.stamp -cne $frame.ChatStamp -or
        ($packet.expectedStamp -and $packet.expectedStamp -cne $before.stamp)) { throw 'send-review' }
    Assert-InboxGuard $guard $true
    if (![WxWindow]::FocusDraft($hwnd,$grant.pid,$guard.tick,$frame.EditorX,$frame.EditorY)) { throw 'send-hit' }
    Start-Sleep -Milliseconds 95
    if (![WxWindow]::PasteDraft($hwnd,$grant.pid,$guard.tick,$body,$guard.anchor,$frame)) { throw 'send-review' }
    $guard.tick=[WxWindow]::InputTick()
    Start-Sleep -Milliseconds 210
    $prepared=Get-InboxFrame $guard
    if (!$prepared.SendReady -or $prepared.ChatStamp -cne $before.stamp) { throw 'send-review' }
    if (![WxWindow]::ReadBackDraft($hwnd,$grant.pid,$guard.tick,$body,$guard.anchor,$prepared)) { throw 'send-draft' }
    $guard.tick=$prepared.VerifiedAt
    Assert-InboxGuard $guard $true
    $receipt=@{state='unknown';verified=$false;recipient=$packet.recipient;text=$body;message='已尝试发送一次，未核实新增本人气泡。请在微信中确认。'}
    # This is the only dispatch site. Everything after it is strictly read-only,
    # including failures, interrupted polling, lost focus and mismatched data.
    try {
        $sent=[WxWindow]::ClickDraftSend($hwnd,$grant.pid,$guard.tick,$guard.anchor,$prepared)
        if ($sent -lt 0) {
            $receipt.state='not_sent';$receipt.message='窗口或草稿发生变化，未点击发送。'
            return $receipt
        }
        foreach ($wait in 280,460,720,1050,1550) {
            Start-Sleep -Milliseconds $wait
            try {
                $after=Read-InboxMessagePage $guard
                if (!(Test-InboxReceipt $before $after $body)) { continue }
                Start-Sleep -Milliseconds 250
                $stable=Read-InboxMessagePage $guard
                if ($stable.stamp -ceq $after.stamp -and (Test-InboxReceipt $before $stable $body)) {
                    $receipt.verified=$true;$receipt.state='verified';$receipt.message=$stable.messages[-1]
                    break
                }
            } catch { if ($_.Exception.Message -ne 'chat-changed') { break } }
        }
    } catch { }
    return $receipt
}
function Invoke-Inbox($packet) {
    $grant=$packet.window
    if ($grant.chatReadVersion -ne 1 -or !$grant.ocrAccount -or !$grant.ocrAvatar) { throw 'ocr-account' }
    if ($packet.action -ceq 'send' -and $grant.sendMode -cne 'session') { throw 'send-invalid' }
    if ($packet.action -ceq 'send' -or $packet.verifyIdentity -eq $true) {
        # A sign-out can reuse the HWND and an avatar. Verify the account or
        # the separately confirmed profile before any send or periodic audit.
        $probe=@{pid=$grant.pid;started=$grant.started;hwnd=$grant.hwnd}
        $null=Get-InboxIdentity $probe $false $grant ($packet.background -eq $true)
    }
    $guard=New-InboxGuard $grant ($packet.background -eq $true)
    $guard.readNavigation=$packet.action -in 'read-chat','directory'
    try {
        if ($packet.action -ceq 'read' -and $guard.background -and ($guard.minimized -or $guard.hidden)) {
            # Directory sweeps may restore the window while idle. Cheap checks
            # must not bounce the taskbar or pretend to have read a hidden page.
            return @{deferred=$true;notice='微信已最小化，等待下一轮增量同步。'}
        }
        Enter-InboxWindow $guard
        if ($packet.action -in 'read','directory') { return Read-InboxDirectory $guard $packet }
        if ($packet.action -ceq 'ocr-search') { return Search-Inbox $guard $packet.query }
        if ($packet.action -notin 'read-chat','send','verify-row') { throw 'chat-permission' }
        $frame=Open-InboxTarget $guard $packet
        if ($packet.action -ceq 'verify-row') { return @{verified=$true;recipient=$packet.recipient} }
        if ($packet.action -ceq 'send') {
            $clipboard=[WxWindow+InboxClipboard]::Capture()
            try { return Send-InboxMessage $guard $packet $frame }
            finally { if ($clipboard) { $clipboard.Restore($grant.pid,$packet.text,$guard.tick) } }
        }
        return Read-InboxMessages $guard $packet $frame
    } finally { Restore-InboxWindow $guard }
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
    $faces=@(); $slots=[Collections.Generic.List[int]]::new()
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
        if ($directoryPhotos -and !$row.cut -and $current.ClassName -ceq 'mmui::ChatSessionCell' -and
            $current.AutomationId -ceq ('session_item_'+$row.name) -and $rect.Left -ge $area.Left-1 -and
            $rect.Right -le $area.Right+1 -and !$directoryPhotos.byKey.ContainsKey($row.key)) {
            $slots.AddRange([int[]]@($rect.Left,$rect.Top,$rect.Right,$rect.Bottom))
            $faces+=@{item=$item;rect=$rect;row=$row}
        }
        $rows+=$row
    }
    if ($faces.Count -and $directoryPhotos.remaining -gt 0 -and (Resolve-Grant $grant) -eq $handle) {
        # A capture error must not prevent the first UIA scroll. Disable only
        # optional avatar capture for the rest of this pass.
        try { $photos=[WxWindow]::SessionAvatarSlots($handle,$slots.ToArray()) }
        catch { $photos=$null; $directoryPhotos.remaining=0 }
        if ($photos -and $photos.Length -eq $faces.Count -and $list.Current.BoundingRectangle -eq $area) {
            for ($i=0;$i -lt $faces.Count;$i++) {
                $face=$faces[$i];$url=$photos[$i]
                if (!$url -or $url.Length -gt 10000 -or $url.Length -gt $directoryPhotos.remaining) { continue }
                try {
                    $fresh=$face.item.Current
                    if ($fresh.ProcessId -ne $grant.pid -or $fresh.IsOffscreen -or $fresh.BoundingRectangle -ne $face.rect -or
                        $fresh.ClassName -cne 'mmui::ChatSessionCell' -or $fresh.AutomationId -cne ('session_item_'+$face.row.name) -or
                        (Get-WxRowKey $face.item) -cne $face.row.key) { continue }
                    if ($directoryPhotos.visibleOnly) { $face.row.avatarPreview=$url }
                    else { $directoryPhotos.byKey[$face.row.key]=@{name=$face.row.name;url=$url} }
                    $directoryPhotos.remaining-=$url.Length
                } catch { continue }
            }
        }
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
    $wheel=if ($guard.singleWheel) { 1 } else { $page.wheel }
    $normalStep=$units -eq 0
    if ($page.scroll -and $page.percent -ge 0) {
        $step=[Math]::Max(0.5,$page.scroll.Current.VerticalViewSize * 0.58)
        $next=[Math]::Max(0.0,[Math]::Min(100.0,($page.percent+$direction*$step)))
        $page.scroll.SetScrollPercent(-1,$next)
    } else {
        $area=$page.area
        if (!$units) { $units=120*$wheel }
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
    # Qt can accept a multi-notch WM_MOUSEWHEEL without moving the list.
    # Probe once per direction, on an unchanged viewport and only for an
    # explicit directory scan. Never replay a targeting or restoration step.
    if ($guard.probeWheel -and $normalStep -and $units -gt 120 -and
        $nextPage.mark -ceq $page.mark -and $nextPage.area -eq $page.area -and
        !$guard.probed.ContainsKey($direction)) {
        $guard.probed[$direction]=$true
        $nextPage=Move-WxPage $grant $nextPage $direction $guard 120
        if ($nextPage.mark -cne $page.mark) {
            $guard.singleWheel=$true
            $guard.stride=0
            $wheel=1
            $units=120
        }
    }
    if ($units -eq 120*$wheel) {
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
function Read-WxDirectory($grant,$target,[bool]$retry=$true) {
    $startedScan=[DateTime]::UtcNow
    # Scope the cache to this one explicit list scan and its overlapping pages.
    $directoryPhotos=$null
    if (!$target -and $request.action -ceq 'directory' -and [object]::Equals($request.includeDirectoryAvatars,$true) -and
        $grant.chatReadVersion -eq 1 -and [object]::Equals($grant.imagePreview,$true)) {
        $directoryPhotos=@{byKey=@{};remaining=4*1024*1024}
    }
    $guard=@{until=[DateTime]::UtcNow.AddSeconds(80);input=[WxWindow]::InputTick();backgroundList=[IntPtr]::Zero
        probeWheel=(!$target -and $request.action -ceq 'directory');probed=@{}}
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
                $guard.probeWheel=$false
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
                                $wheel=if ($guard.singleWheel) { 1 } else { $page.wheel }
                                $units=[Math]::Max(1,[int]([Math]::Abs($distance)*120*$wheel/$guard.stride))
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
    # If the whole ordered scan succeeded but the wheel landed between rows,
    # verify one fresh pass from the settled viewport. Never retry user input,
    # an incomplete traversal, or any targeted operation.
    if ($grant.unified -and $retry -and !$target -and $result.complete -and !$result.restored -and
        [DateTime]::UtcNow -lt $startedScan.AddSeconds(35) -and
        ![WxWindow]::UserChanged($guard.input,$guard.backgroundList) -and (Resolve-Grant $grant) -eq $saved.handle) {
        $fresh=Read-WxDirectory $grant $null $false
        if ($fresh.complete -and $fresh.restored) {
            $fresh.notice='已自动重新同步会话，列表位置可能与首次读取前略有不同。'
        }
        return $fresh
    }
    if (!$result.restored) {
        $result.complete=$false
        $result.notice=([string]$result.notice+' 未能确认已恢复原列表位置。').Trim()
    }
    if (!$result.complete) { $result.notice='本次读取 '+$result.rows.Count+' 个会话，同步未完成。'+$result.notice }
    if (!(Resolve-Grant $grant)) { throw 'gone' }
    if ($directoryPhotos) {
        foreach ($row in $result.rows) {
            $photo=$directoryPhotos.byKey[$row.key]
            if ($photo -and $photo.name -ceq $row.name) { $row.avatarPreview=$photo.url }
        }
    }
    return $result
}
function Assert-WxSelected($packet,[switch]$ReturnRow) {
    $grant=$packet.window
    $root=Get-SendRoot $grant
    if (!(Test-RecipientTitle $root $grant.pid $packet.recipient)) { throw 'chat-target' }
    $sessions=Find-SessionList $root
    if (!$sessions -or $sessions.Current.ProcessId -ne $grant.pid) { throw 'chat-target' }
    $matches=0
    foreach ($row in $sessions.FindAll('Children',[Windows.Automation.Condition]::TrueCondition)) {
        $key=Get-WxRowKey $row
        if ($ReturnRow -and $row.Current.AutomationId -ceq ('session_item_'+$packet.recipient) -and
            $key -cne $packet.rowKey) { throw 'chat-ambiguous' }
        if ($key -cne $packet.rowKey) { continue }
        $selection=$null
        $verified=Read-Row $row
        if ($row.Current.ProcessId -ne $grant.pid -or $row.Current.IsOffscreen -or
            $verified.name -cne $packet.recipient -or
            !$row.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$selection) -or
            !$selection.Current.IsSelected) { throw 'chat-target' }
        if ($ReturnRow) {
            if ($row.Current.ClassName -cne 'mmui::ChatSessionCell' -or
                $row.Current.AutomationId -cne ('session_item_'+$packet.recipient) -or
                (Get-WxRowKey $row) -cne $key) { throw 'chat-target' }
            $verified.key=$key
        }
        $matches++
    }
    if ($matches -ne 1) { throw 'chat-target' }
    if ($ReturnRow) { return $verified }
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
# One bounded recovery on an explicit read. Invoke only the uniquely named
# chat button in Weixin's own navigation toolbar, never a search result.
function Restore-WxChatTab($grant,$handle,$root) {
    if ($grant.unified -ne $true -or $request.uiaOnly -eq $true -or $request.background -eq $true -or
        $request.action -notin 'read','directory','read-chat') { return $false }
    $ae=[Windows.Automation.AutomationElement]
    $tick=[WxWindow]::InputTick()
    $front=[WxWindow]::GetForegroundWindow()
    try {
        $bar=$root.FindFirst('Descendants',(Property-Is $ae::AutomationIdProperty 'MainView.main_tabbar'))
        if (!$bar -or $bar.Current.ProcessId -ne $grant.pid -or $bar.Current.IsOffscreen -or
            $bar.Current.ControlType -ne [Windows.Automation.ControlType]::ToolBar) { return $false }
        $buttons=@($bar.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Button))) |
            Where-Object { $_.Current.Name -match '^(微信|聊天|Chats|WeChat)(\s*[(（]?\d+\+?[)）]?)?$' })
        if ($buttons.Count -ne 1) { return $false }
        $tab=$buttons[0]
        if ($tab.Current.ProcessId -ne $grant.pid -or $tab.Current.IsOffscreen -or !$tab.Current.IsEnabled -or
            (Resolve-Grant $grant) -ne $handle -or (Find-SessionList $root)) { return $false }
        if ($tick -ne [WxWindow]::InputTick()) { throw 'scan-user' }
        $action=$null
        try {
            if ($tab.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$action)) { $action.Invoke() }
            elseif ($tab.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$action)) { $action.Select() }
        } catch { } # Some Qt builds expose the button without an action.
        Start-Sleep -Milliseconds 350
        if (Find-SessionList $root) { return $true }
        # Qt may ignore Invoke. Use fresh UIA geometry and a verified foreground
        # hit once. Never click by a fixed desktop coordinate or after input.
        if ($tick -ne [WxWindow]::InputTick()) { throw 'scan-user' }
        Enter-SendWindow $grant $true
        if ((Resolve-Grant $grant) -ne $handle -or (Find-SessionList $root)) { return $false }
        $rect=$tab.Current.BoundingRectangle
        if ($tab.Current.IsOffscreen -or $rect.IsEmpty -or !$bar.Current.BoundingRectangle.Contains($rect) -or
            $tab.Current.ProcessId -ne $grant.pid -or $tab.Current.Name -notin '微信','聊天','Chats','WeChat' -or
            [WxWindow]::GetForegroundWindow() -ne $handle) { return $false }
        if ($tick -ne [WxWindow]::InputTick()) { throw 'scan-user' }
        return ([WxWindow]::ClickVerifiedClient($handle,$grant.pid,[int]($rect.X+$rect.Width/2),[int]($rect.Y+$rect.Height/2)) -eq 1)
    } catch {
        if ($_.Exception.Message -in 'scan-user','gone','typing-deferred') { throw }
        return $false
    } finally {
        if ($front -ne [IntPtr]::Zero -and $front -ne $handle -and [WxWindow]::GetForegroundWindow() -eq $handle -and
            $tick -eq [WxWindow]::InputTick()) { [WxWindow]::ActivateWindow($front,$handle) }
    }
}
function Restore-WxReadWindow($grant,$handle,[bool]$requireList) {
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) {
        try { Enter-SendWindow $grant $true } catch {
            if ($_.Exception.Message -in 'window-in-tray','gone','typing-deferred') { throw }
            throw 'chat-foreground'
        }
        if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
    } elseif (!$grant.unified) { return }
    if (!$requireList) { return }
    if ($grant.unified) {
        $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
        if (Find-SessionList $root) { return }
        [void](Restore-WxChatTab $grant $handle $root)
    }
    # Qt can expose the HWND before its list. Retry only the read-only probe.
    $readyBy=[DateTime]::UtcNow.AddSeconds(3)
    while ($true) {
        try { $null=Get-WxPage $grant; return }
        catch {
            if ($_.Exception.Message -ne 'chat-list') { throw }
            if ([DateTime]::UtcNow -ge $readyBy) {
                if ($grant.unified -and $grant.ocrFallback -and (Resolve-Grant $grant) -eq $handle) { throw 'uia-missing' }
                throw
            }
        }
        Start-Sleep -Milliseconds 150
    }
}
function Read-Window($grant,[bool]$directory=$false) {
    $handle=Resolve-Grant $grant
    if (!$handle) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
    $visibleOnly=[object]::Equals($request.visibleOnly,$true)
    if ($visibleOnly) {
        # Do not wake, restore or switch tabs while input is active.
        if (!$grant.unified -or !$directory) { throw 'chat-permission' }
    } elseif ($directory -and ![WxWindow]::IsWindowVisible($handle)) {
        Restore-WxReadWindow $grant $handle (!$grant.unified)
    } elseif ([WxWindow]::IsIconic($handle)) {
        [void][WxWindow]::ShowWindowAsync($handle,9) # SW_RESTORE, only after consent.
        for ($i=0; $i -lt 15 -and [WxWindow]::IsIconic($handle); $i++) { Start-Sleep -Milliseconds 100 }
    }
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { return @{status='请先打开并还原已授权的微信主窗口'} }
    $attempted=$false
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
        if ($grant.unified -and !$visibleOnly -and !$attempted) {
            $attempted=$true
            [void](Restore-WxChatTab $grant $handle $root)
        }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $readyBy)
    if (!$list -and $request.uiaOnly -eq $true) {
        return @{status='未能读取会话列表';notice='UIA 只读诊断：微信窗口有效，等待 3 秒仍未找到可见的会话列表，未调用 OCR。请切回微信聊天页再检查。'}
    }
    if (!$list -and $grant.unified) {
        return @{status='未能读取会话列表';uiaUnavailable=$true;notice='未能恢复微信聊天页，请打开会话列表后重新检查。'}
    }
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
        # A deferred connection skips the full scan. Reuse its verified avatar
        # slots only on the current page, leaving room in the 256 KiB read reply.
        $directoryPhotos=$null
        if ($visibleOnly -and $request.action -ceq 'read' -and $request.uiaOnly -ne $true -and
            [object]::Equals($request.includeDirectoryAvatars,$true) -and $grant.chatReadVersion -eq 1 -and
            [object]::Equals($grant.imagePreview,$true)) {
            $directoryPhotos=@{visibleOnly=$true;byKey=@{};remaining=128*1024}
        }
        try { return @{status='已连接';rows=@((Get-WxPage $grant).rows | Where-Object { !$_.cut })} }
        catch {
            if ($grant.unified -and $_.Exception.Message -eq 'chat-list') {
                Start-Sleep -Milliseconds 350
                try { return @{status='已连接';rows=@((Get-WxPage $grant).rows | Where-Object { !$_.cut })} }
                catch {
                    if ($_.Exception.Message -ne 'chat-list' -or (Resolve-Grant $grant) -ne $handle) { throw }
                    return @{status='未能读取会话列表';uiaUnavailable=$true;notice='微信未提供可读取的会话条目，请检查聊天页。'}
                }
            }
            if ($grant.unified) { throw }
            return @{status='已连接';notice='当前会话列表不可读取，请在微信中打开聊天页。'}
        }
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
