import { wechatWindowNative } from './wechatWindowNative';
import { wechatWindowDirectory } from './wechatWindowDirectory';
import { wechatWindowHistory } from './wechatWindowHistory';
import { wechatWindowSend } from './wechatWindowSend';

// Keep ordering static: Rust extracts only these named resource fragments.
export const wechatWindowScript = String.raw`${wechatWindowNative}${wechatWindowDirectory}${wechatWindowHistory}${wechatWindowSend}
function Get-WechatNoticeKey([string]$source, [string]$caption, [string]$body) {
    $digest=[Security.Cryptography.SHA256]::Create()
    try {
        $bytes=[Text.Encoding]::UTF8.GetBytes($source+[char]0+$caption+[char]0+$body)
        return [Convert]::ToBase64String($digest.ComputeHash($bytes))
    } finally { $digest.Dispose() }
}

function Test-CompleteNoticeName([string]$name) {
    return ($name.Length -gt 0 -and $name.Length -le 128 -and
        $name -notmatch '[\r\n\x00-\x1F]|…|\.\.\.|\[\d+条\]|[（(]\d+\+?[)）]$')
}

function Get-BalloonNotice([string]$caption, [string]$body, [string]$source) {
    # Only the balloon's actual caption can identify a conversation. The text
    # of a message can itself contain names, labels and arbitrary line breaks.
    $conversation=''; $kind='unknown'; $mention='unknown'
    if ($caption -match '^(群聊|私聊|联系人|Group chat|Private chat|Contact)\s*[:：]\s*([^\r\n]+)\z') {
        $label=$Matches[1]
        $candidate=$Matches[2].Trim()
        if (Test-CompleteNoticeName $candidate) {
            $conversation=$candidate
            $kind=if ($label -in '群聊','Group chat') { 'group' } else { 'private' }
        }
    } elseif ($caption -notmatch '^(?:新消息|你(?:有|收到)一条新消息|New message)\z') {
        return
    }
    if ($kind -eq 'group' -and $body -match '^\s*\[有人@我\]') { $mention='self' }
    $notice=@{conversation=$conversation;kind=$kind;mention=$mention;key=(Get-WechatNoticeKey $source $caption $body)}
    # A single plain preview can be compared to a separately verified native
    # group message. A digest keeps the popup body inside this process.
    if ($kind -eq 'group' -and $mention -eq 'unknown' -and $body.Length -gt 0 -and $body.Length -le 1000 -and
        $body -notmatch '[\r\n@＠…\[\]]|\.\.\.') {
        $notice.previewHash=Get-WechatNoticeKey 'group-preview' '' $body
    }
    return $notice
}

function Get-HoverNotices($panel, [int]$processId) {
    $ae=[Windows.Automation.AutomationElement]
    $cells=$panel.FindAll('Descendants',(Property-Is $ae::ClassNameProperty 'mmui::UnreadMessageHoverViewCell'))
    foreach ($cell in $cells) {
        $c=$cell.Current
        if ($c.ProcessId -ne $processId -or $c.IsOffscreen) { continue }
        $name=''
        $names=@($cell.FindAll('Descendants',[Windows.Automation.Condition]::TrueCondition) | Where-Object {
            $_.Current.ProcessId -eq $processId -and !$_.Current.IsOffscreen -and
                $_.Current.AutomationId -cmatch '(?:^|\.)unread_hover_session_name$'
        })
        if ($names.Count -eq 1) {
            $candidate=([string]$names[0].Current.Name).Trim()
            if (Test-CompleteNoticeName $candidate) { $name=$candidate }
        }
        # Hover can expose yesterday's unread messages. These rows can guide
        # an existing alert but cannot, on their own, start a new wake episode.
        @{conversation=$name;kind='unknown';mention='unknown';requiresAttention=$true;key=(Get-WechatNoticeKey 'hover' $name '')}
    }
}

function Get-HiddenWindowProbe($grant, $handle) {
    $ae=[Windows.Automation.AutomationElement]
    $processId=[int]$grant.pid
    $notices=New-Object System.Collections.Generic.List[object]
    foreach ($popup in [WxWindow]::ProcessWindows($processId)) {
        if ($popup -eq $handle -or ![WxWindow]::IsWindowVisible($popup)) { continue }
        if ([WxWindow]::ClassName($popup) -cnotmatch '^(Qt\d+QWindow(?:Tool|ToolTip)SaveBits|QBalloonTip|mmui::UnreadMessageHoverWindow)$') { continue }
        try {
            $root=$ae::FromHandle($popup)
            if ($root.Current.ProcessId -ne $processId -or $root.Current.IsOffscreen) { continue }
            $panel=$root
            if ($panel.Current.ClassName -cne 'mmui::UnreadMessageHoverWindow') {
                $panel=$root.FindFirst('Descendants',(Property-Is $ae::ClassNameProperty 'mmui::UnreadMessageHoverWindow'))
            }
            if ($panel -and $panel.Current.ProcessId -eq $processId) {
                foreach ($row in Get-HoverNotices $panel $processId) {
                    if ($notices.Count -lt 32) { $notices.Add($row) }
                }
            } elseif ($root.Current.ClassName -ceq 'QBalloonTip') {
                $caption=[WxWindow]::WindowText($popup)
                $labels=@($root.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Text))) |
                    Where-Object { $_.Current.ProcessId -eq $processId -and !$_.Current.IsOffscreen } |
                    ForEach-Object { $_.Current.Name } | Where-Object { $_ -cne $caption } | Select-Object -First 2)
                $notice=Get-BalloonNotice $caption ([string]::Join([string][char]10,$labels)) ([string]$popup.ToInt64())
                if ($notice) { $notices.Add($notice) }
            }
        } catch { continue } # A disappearing toast is normal.
    }
    return @{notifications=$notices.ToArray()}
}
try {
    if ($null -ne $request.typingEvent) {
        try {
            [WxTyping]::Signal=[Threading.EventWaitHandle]::OpenExisting($request.typingEvent,[Security.AccessControl.EventWaitHandleRights]::Synchronize)
        } catch {
            # A missing monitor is not permission to take focus or retry in a loop.
            [WxTyping]::Deferred=$true
            [WxTyping]::ManualReview=$true
        }
        Assert-WechatKeyboardIdle
    }
    if ($request.action -eq 'select') { $value=Select-Grant $request.persona $request.offerSessionSend $request.offerChatRead $request.offerTargetDraft }
    elseif ($request.action -ceq 'ocr-identify') { $value=Resolve-InboxIdentity $request }
    elseif ($request.action -ceq 'ocr-fallback') { $value=Start-InboxFallback $request.window }
    elseif ($request.window.ocrInboxVersion -eq 1) { $value=Invoke-Inbox $request }
    elseif ($request.action -eq 'discover') {
        # A missing window must not start the picker, wake the tray or poll.
        $choices=@(foreach ($candidate in @(Get-Candidates)) {
            $handle=Resolve-Grant $candidate
            if (!$handle -or ![WxWindow]::IsWindowVisible($handle) -or
                [WxWindow]::ClassName($handle) -in 'WeChatLoginWndForPC','mmui::LoginWindow') { continue }
            $candidate.minimized=[WxWindow]::IsIconic($handle)
            $candidate
        })
        $value=@{windows=$choices}
    }
    elseif ($request.action -ceq 'read-visual-chat') { $value=Set-TargetDraft $request }
    elseif ($request.action -ceq 'submit-target-text') { $value=Submit-TargetText $request }
    elseif ($request.action -eq 'fill-target-draft') { $value=Set-TargetDraft $request }
    elseif ($request.action -eq 'fill-draft') {
        if ($request.text -isnot [string] -or [string]::IsNullOrWhiteSpace($request.text) -or $request.text.Length -gt 12000 -or
            $request.text.Contains([char]0) -or $request.background) { throw 'draft-fill' }
        Enter-SendWindow $request.window $false
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        $result=[WxWindow+DraftPalette]::Run($handle,$request.window.pid,$request.text)
        if ($result -notin 'paste-requested','canceled') { throw 'draft-fill' }
        $value=@{state=$result}
    }
    elseif ($request.action -eq 'read') { $value=Read-Window $request.window ($request.directory -eq $true) }
    elseif ($request.action -eq 'directory') { $value=Invoke-WindowChat $request }
    elseif ($request.action -ceq 'peek-chat') { $value=Read-WxOpenChat $request }
    elseif ($request.action -ceq 'open-image') { $value=Open-WxChatImage $request }
    elseif ($request.action -ceq 'fetch-images') { $value=Get-WxImageCopies $request }
    elseif ($request.action -eq 'verify-row') {
        Assert-WxTarget $request $false
        Assert-WxSelected $request
        $value=@{verified=$true;recipient=$request.recipient}
    }
    elseif ($request.action -eq 'observe-window') {
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        if ($request.window.chatReadVersion -ne 1) { throw 'chat-permission' }
        # Looking for a notification must never activate the window or tray.
        $hidden=![WxWindow]::IsWindowVisible($handle)
        $minimized=[WxWindow]::IsIconic($handle)
        if ($hidden -or $minimized) {
            $probe=Get-HiddenWindowProbe $request.window $handle
            $value=@{verified=$false;windowHidden=$true;notifications=$probe.notifications}
        } else {
            $value=@{verified=$true;wokenFromTray=$false;wokenFromMinimized=$false}
        }
    }
    elseif ($request.action -eq 'wake-window') {
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        if ($request.window.chatReadVersion -ne 1) { throw 'chat-permission' }
        $hidden=![WxWindow]::IsWindowVisible($handle)
        $minimized=[WxWindow]::IsIconic($handle)
        if ($hidden -or $minimized) {
            try { Enter-SendWindow $request.window $false } catch {
                if ($_.Exception.Message -eq 'window-in-tray') { throw }
                throw 'chat-foreground'
            }
            $handle=Resolve-Grant $request.window
            if (!$handle -or ![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { throw 'chat-foreground' }
        }
        $value=@{verified=$true;leftOpen=$true}
    }
    elseif ($request.action -eq 'park-wechat-window') {
        # Kept for older callers. Hiding here is what closed WeChat after each check.
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        $value=@{verified=$true;leftOpen=$true}
    }
    elseif ($request.action -eq 'open-group-chat') {
        $grant=$request.window; $recipient=$request.recipient
        if ($grant.chatReadVersion -ne 1) { throw 'chat-permission' }
        if ($recipient -isnot [string] -or [string]::IsNullOrWhiteSpace($recipient) -or $recipient.Length -gt 100) { throw 'chat-name' }
        Enter-SendWindow $grant $false
        $root=Get-SendRoot $grant
        if ($request.ifCurrent -and !(Test-RecipientTitle $root $grant.pid $request.ifCurrent)) { throw 'chat-changed' }
        $name=Get-ChatRecipient $root $grant.pid $recipient
        if (![string]::Equals($name,$recipient,[StringComparison]::Ordinal)) { throw 'chat-target' }
        $heading=Find-SendElement $root ([Windows.Automation.AutomationElement]::AutomationIdProperty) 'content_view.top_content_view.title_h_view.left_v_view.left_content_v_view.left_ui_.big_title_line_h_view.current_chat_name_label' $grant.pid
        $previous=if ($heading -and $heading.Current.Name -cne $recipient) { $heading.Current.Name }
        Open-SendRecipient $grant $recipient
        $value=@{verified=$true;recipient=$recipient;returnTo=$previous}
    }
    elseif ($request.action -eq 'restore-group-chat') {
        $grant=$request.window; $recipient=$request.recipient; $previous=$request.returnTo
        if ($grant.chatReadVersion -ne 1) { throw 'chat-permission' }
        if ($previous -isnot [string] -or [string]::IsNullOrWhiteSpace($previous) -or $previous.Length -gt 100) { throw 'chat-name' }
        $root=Get-SendRoot $grant
        if ([WxWindow]::GetForegroundWindow() -ne (Resolve-Grant $grant) -or
            !(Test-RecipientTitle $root $grant.pid $recipient)) { throw 'chat-changed' }
        $name=Get-ChatRecipient $root $grant.pid $previous
        if (![string]::Equals($name,$previous,[StringComparison]::Ordinal)) { throw 'chat-target' }
        Open-SendRecipient $grant $previous
        $value=@{verified=$true}
    }
    elseif ($request.action -in 'read-chat','send') { $value=Invoke-WindowChat $request }
    else { throw 'unknown' }
    @{ok=$true;value=$value} | ConvertTo-Json -Depth 5 -Compress
} catch {
    if ($_.Exception.Message -eq 'uia-missing' -and $request.window.ocrFallback -eq $true -and
        $request.action -in 'directory','read-chat' -and $request.background -ne $true) {
        @{ok=$true;value=@{uiaUnavailable=$true}} | ConvertTo-Json -Compress
        return
    }
    if ($request.window.ocrInboxVersion -eq 1 -or $request.action -cin 'ocr-identify','ocr-fallback' -or $request.offerOcrInbox -or $request.offerLocalHistory) {
        if (($request.action -ceq 'select' -and ($request.offerOcrInbox -or $request.offerLocalHistory)) -or $request.action -ceq 'ocr-fallback') {
            $hint=switch ($_.Exception.Message) {
                'local-history-account' { '无法核实离线记录对应的微信号。请打开本人微信聊天列表后重新连接，或取消勾选「允许离线查看」。' }
                'scan-user' { '核对微信账号时检测到键鼠操作或窗口切换。请点「连接微信」，授权后暂停操作，等待账号核对框。' }
                'ocr-capture' { '无法获取微信窗口画面。请还原并放大微信主窗口，再点「连接微信」。' }
                'ocr-window-state' { '所选微信窗口已隐藏、最小化或归属变化。请打开微信主窗口重新连接。' }
                'ocr-size' { '微信窗口过小或缩放比例不适配。请放大聊天窗口后再点「连接微信」。' }
                'ocr-protected' { '当前微信窗口不允许捕获画面，已暂停连接。' }
                'ocr-covered' { '微信无法后台取图，且窗口被遮挡。请移开遮挡后再点「连接微信」。' }
                'ocr-confirm-view' { '已收到微信号，但未能再次看清本人头像。请保持微信聊天列表可见后重新连接。' }
                'ocr-avatar' { '未识别到左上角本人头像。请确认微信已登录并显示聊天列表，再点「连接微信」。' }
                'ocr-layout' { '未识别到微信会话栏。请退出搜索，展开微信聊天列表，再点「连接微信」。' }
                'ocr-popup' { '微信窗口已有弹窗。请关闭资料卡或搜索浮窗，再点「连接微信」。' }
                'ocr-id-format' { '微信号格式不符。请重新连接并核对本人微信号，不能填写手机号或昵称。' }
            }
            if ($hint) {
                @{ok=$false;code='ocr-account';error=$hint} | ConvertTo-Json -Compress
                return
            }
        }
        if ($_.Exception.Message -in 'ocr-model','missing-ocr') {
            @{ok=$false;code='ocr-model';error='本机微信文字识别组件不可用，请检查系统与客户端安装'} | ConvertTo-Json -Compress
            return
        }
        if ($request.action -ceq 'ocr-identify' -and $_.Exception.Message -in 'scan-user','typing-deferred','send-foreground','chat-foreground','window-in-tray') {
            @{ok=$false;code='ocr-window';error='微信正在使用或窗口暂不可用，将稍后自动核验。'} | ConvertTo-Json -Compress
            return
        }
        if ($_.Exception.Message -eq 'gone') {
            @{ok=$false;code='ocr-window';error='微信窗口已关闭或更换，请重新连接'} | ConvertTo-Json -Compress
            return
        }
        if ($_.Exception.Message -eq 'ocr-account') {
            @{ok=$false;code='ocr-account';error='微信账号无法确认，请重新确认本人微信号'} | ConvertTo-Json -Compress
            return
        }
    }
    if ($null -ne $request.typingEvent -and [WxTyping]::Deferred) {
        $deferred=@{typingDeferred=$true;notSent=$true}
        if ([WxTyping]::ManualReview) { $deferred.manualReview=$true }
        @{ok=$true;value=$deferred} | ConvertTo-Json -Compress
        return
    }
    $failureLine=[int]$_.InvocationInfo.ScriptLineNumber
    $message=switch ($_.Exception.Message) {
        'no-window' { '等待微信主窗口超时，请从任务栏或系统托盘打开微信聊天列表后重新连接' }
        'missing-ocr' { '本机微信文字识别模型不可用，请检查客户端安装。' }
        'chat-limit' { '微信读取条数须在 1 到 100 之间。' }
        'search-busy' { '微信搜索框中已有内容或无法核对，未改动原输入。' }
        'denied' { '已取消本机微信窗口授权' }
        'timeout' { '等待本机微信窗口授权超时，请重新点击连接' }
        'hidden' { '无法在当前桌面显示授权窗口，请在微信所在的桌面启动本机助手后重试' }
        'gone' { '微信窗口已关闭或更换，请重新选择窗口' }
        'chat-permission' { '请重新连接 Windows 微信并勾选「允许读取指定会话的可见消息」' }
        'chat-name' { '请输入微信会话的完整名称，或至少两个字符的唯一名称后缀' }
        'chat-ambiguous' { '当前可见的多个微信会话符合此名称，请核对完整名称后重试' }
        'chat-image' { '当前微信窗口中无法唯一确认这张图片，请刷新消息后重试' }
        'chat-target' { '无法精确确认指定会话，请在已授权的微信主窗口打开该会话并使用完整名称重试' }
        'chat-row-changed' { '微信会话位置或标识已变化，请同步全部会话后重新选择。' }
        'scan-user' { '定位会话时检测到键鼠操作。请暂停操作微信，再点「读取可见消息」。' }
        'scan-order' { '定位时微信会话顺序变化，请重新同步全部会话。' }
        'scan-scroll' { '微信未接受滚动。请在微信打开目标会话后点「读取可见消息」。' }
        'scan-input-blocked' { 'Windows 拒绝了对微信的操作。请以普通权限启动微信，或手动打开目标会话并点「读取可见消息」。' }
        'chat-open' { '未能切换到目标会话。请在微信中打开该会话后点「读取可见消息」。' }
        'chat-boundary' { '未能定位微信聊天区与输入框的边界。请将微信主窗口放大后重试。' }
        'scan-timeout' { '定位微信会话超时，请打开目标会话后重试。' }
        'chat-foreground' { 'Windows 未能自动打开已授权的微信窗口，未读取聊天正文。请确认电脑已解锁、微信仍登录，然后重试。' }
        'chat-changed' { '微信的聊天标题或消息列表已变化，本次没有返回聊天文字。请打开目标会话后重试' }
        'chat-list' { '微信窗口未提供可确认的聊天消息列表，请在已授权窗口中打开目标会话后重试' }
        'window-in-tray' { '未能从系统托盘恢复原微信窗口。请确认托盘中的微信图标可用。本次未执行收发。' }
        'send-denied' { '已取消本条微信消息的发送' }
        'draft-fill' { '请在微信中核对草稿，未执行发送' }
        'draft-target' { '未能核对微信会话。请刷新会话列表，或选择手动填入。' }
        'draft-busy' { '微信已有草稿或无法确认空输入框，请在微信中检查。' }
        'send-timeout' { '本条微信消息的本机确认已超时，未发送' }
        'send-invalid' { '收件人或正文无效，未发送' }
        'send-target' {
            if ($request.action -eq 'read-chat') { '请在已授权的微信主窗口重新打开指定会话' }
            else { '微信窗口已打开，但当前会话列表或聊天标题未能确认收件人。未发送。' }
        }
        'search-reopen-hit' { '微信已找到联系人，但确认后无法重新打开搜索列表。本次未点击发送。' }
        'search-result-hit' { '微信已找到联系人，但无法安全打开该搜索条目。本次未点击发送。' }
        'send-editor' { '微信未提供可安全填写及回读的聊天输入框，未发送' }
        'send-draft' { '微信输入框有不同的草稿，已保留，未发送' }
        'send-button' { '微信未提供可核对的发送按钮，未发送' }
        'send-hit' { '微信窗口或目标控件未在前台完整显示，请移开遮挡并核对聊天窗口。未点击发送' }
        'send-foreground' { 'Windows 未将已授权的微信窗口切到前台。请打开微信主窗口：下次发起发送时，保持它在前台或点击任务栏中闪动的微信图标。本次未点击发送。' }
        'send-transcript' { '微信未提供可核对回执的消息列表，未发送' }
        'send-review' { '微信目标或草稿发生变化，未点击发送，请检查微信输入框' }
        'send-unverified' { '已尝试发送一次，微信未能确认结果。请在该联系人聊天中核对后再决定是否重发' }
        default {
            if ($request.window.ocrInboxVersion -eq 1) { "微信窗口读取失败（步骤 $failureLine），请保持主窗口可见后重试。" }
            else { 'Windows 未能读取该微信窗口，请在本机显示微信主窗口后重试' }
        }
    }
    if ($request.window.ocrInboxVersion -eq 1 -and $request.action -ceq 'send') {
        @{ok=$true;value=@{state='not_sent';verified=$false;recipient=$request.recipient;text=$request.text;message=$message}} | ConvertTo-Json -Compress
    }
    elseif ($request.action -ceq 'submit-target-text' -and $_.Exception.Message -in
        'draft-target','draft-fill','draft-busy','send-draft','send-review','send-hit','send-foreground','window-in-tray') {
        @{ok=$true;value=@{state='blocked';error=$message}} | ConvertTo-Json -Compress
    } else { @{ok=$false;error=$message} | ConvertTo-Json -Compress }
} finally {
    if ($null -ne $request.typingEvent -and [WxTyping]::Signal) { [WxTyping]::Signal.Dispose() }
}
`;
