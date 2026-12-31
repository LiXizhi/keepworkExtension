// Static Windows helper resource; concatenated in wechatWindowScript without editing its contents.
export const wechatWindowHistory = String.raw`function Get-ChatRecipient($root,$processId,[string]$recipient,[bool]$allowOpenSuffix=$false) {
    $exact=@(); $suffix=@()
    $allowSuffix=[Globalization.StringInfo]::ParseCombiningCharacters($recipient).Length -ge 2
    $sessions=Find-SessionList $root
    if ($sessions -and $sessions.Current.ProcessId -eq $processId) {
        $ae=[Windows.Automation.AutomationElement]
        $rows=$sessions.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)))
        $area=$sessions.Current.BoundingRectangle
        foreach ($row in $rows) {
            $current=$row.Current
            if ($current.IsOffscreen -or $current.ProcessId -ne $processId -or $current.BoundingRectangle.IsEmpty -or
                !$area.IntersectsWith($current.BoundingRectangle)) { continue }
            $name=(Read-Row $row).name
            if (!$name) { continue }
            if ([string]::Equals($name,$recipient,[StringComparison]::Ordinal)) { $exact+= @{name=$name;row=$row} }
            elseif ($allowSuffix -and $name.EndsWith($recipient,[StringComparison]::Ordinal)) { $suffix+= @{name=$name;row=$row} }
        }
    }
    if ($exact.Count -gt 1) { throw 'chat-ambiguous' }
    if (Test-RecipientTitle $root $processId $recipient) { return $recipient }
    $options=if ($exact.Count) { ,$exact } else { ,$suffix }
    if ($options.Count -gt 1) { throw 'chat-ambiguous' }
    if (!$options.Count -and $allowSuffix -and $allowOpenSuffix) {
        $ae=[Windows.Automation.AutomationElement]
        $heading=Find-SendElement $root $ae::AutomationIdProperty 'content_view.top_content_view.title_h_view.left_v_view.left_content_v_view.left_ui_.big_title_line_h_view.current_chat_name_label' $processId
        if ($heading) {
            $openName=$heading.Current.Name
            if ($openName -and $openName.EndsWith($recipient,[StringComparison]::Ordinal) -and
                (Test-RecipientTitle $root $processId $openName)) { return $openName }
        }
    }
    if ($options.Count -ne 1) { throw 'chat-target' }
    $candidate=$options[0]; $name=$candidate.name
    if (![string]::Equals((Read-Row $candidate.row).name,$name,[StringComparison]::Ordinal) -or
        ![string]::Equals($candidate.row.Current.AutomationId,'session_item_'+$name,[StringComparison]::Ordinal)) { throw 'chat-target' }
    return $name
}
function Find-ChatTranscript($root,$processId) {
    $list=Find-SendElement $root ([Windows.Automation.AutomationElement]::AutomationIdProperty) 'chat_message_list' $processId
    if ($list -and $list.Current.ControlType -eq [Windows.Automation.ControlType]::List -and
        $list.Current.ClassName -ceq 'mmui::RecyclerListView' -and !$list.Current.BoundingRectangle.IsEmpty) { return $list }
}
function Get-ChatBubbles($list,$processId,[bool]$idsOnly=$false) {
    $area=$list.Current.BoundingRectangle
    $items=$list.FindAll('Children',(Property-Is ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::ListItem)))
    foreach ($item in $items) {
        $row=$item.Current
        if ($row.ProcessId -ne $processId -or $row.IsOffscreen -or
            $row.AutomationId -cnotmatch '(?:^|\.)chat_bubble_item_view$') { continue }
        $rect=$row.BoundingRectangle
        if ($rect.IsEmpty -or $rect.Height -le 0 -or $rect.Width -le 0 -or $rect.Top -lt $area.Top-1 -or
            $rect.Bottom -gt $area.Bottom+1 -or $rect.Left -lt $area.Left-1 -or $rect.Right -gt $area.Right+1) { continue }
        # Do not access the previous conversation's text when collecting IDs before a switch.
        $sticker=$false; $duration=$null
        if ($row.ClassName -cin 'mmui::ChatBubbleReferItemView','mmui::ChatVideoItemView') {
            if (!$idsOnly) {
                $sticker=Test-WxSticker $row
                if (!$sticker) { $duration=Get-WxVideoDuration $row }
                if (!$sticker -and $null -eq $duration) { continue }
            }
        } elseif ($row.ClassName -cnotin 'mmui::ChatTextItemView','mmui::ChatImageItemView') { continue }
        $id=$item.GetRuntimeId() -join '.'
        if (!$id) { throw 'chat-changed' }
        @{id=$id; element=$item; rect=$rect; isImage=($row.ClassName -ceq 'mmui::ChatImageItemView'); isSticker=$sticker; videoDuration=$duration}
    }
}
function Add-ChatImagePreviews($packet,$handle,$list,$images) {
    # Keep the existing 256 KiB pipe limit, including escaped text and JSON.
    $remaining=144*1024
    $stickers=@()
    foreach ($image in $images) {
        $r=$image.row.rect
        if ($image.row.element.Current.BoundingRectangle -ne $r) { throw 'chat-changed' }
        $url=[WxWindow]::ImagePreview($handle,$r.Left,$r.Top,$r.Right,$r.Bottom,$image.message.direction)
        if ($url -and $url.Length -le $remaining) {
            $image.message.imagePreview=$url
            if ($image.row.isSticker) {
                $stickers+=@{value=$image.message;item=$image.row.element;rect=$r;id=$image.row.id}
            }
            if ($image.row.isImage -and $packet.includeChatMedia -eq $true) {
                $image.message.imageKey=Get-WechatNoticeKey 'image-preview' $image.message.direction $url
            }
            $remaining-=$url.Length
        }
    }
    if ($stickers.Count -and $packet.includeChatMedia -eq $true) {
        Add-WxStickerMotion $packet $list $handle $stickers $false $remaining
    }
    # A scroll, a recycled Qt row or a switch during capture invalidates the snapshot.
    $root=Get-SendRoot $packet.window
    $checked=Find-ChatTranscript $root $packet.window.pid
    if (!$checked -or ![Windows.Automation.Automation]::Compare($list,$checked)) { throw 'chat-changed' }
    $current=@(Get-ChatBubbles $checked $packet.window.pid)
    foreach ($image in $images) {
        $row=$current[$image.index]
        if ($row.isImage -ne $image.row.isImage -or $row.isSticker -ne $image.row.isSticker -or
            $row.videoDuration -cne $image.row.videoDuration -or $row.id -cne $image.row.id -or $row.rect -ne $image.row.rect) { throw 'chat-changed' }
    }
    Assert-WxSelected $packet
}
function Find-WxChatImage($packet,$list,$handle,[bool]$allowMissing=$false) {
    $found=$null; $others=@()
    foreach ($row in (Get-ChatBubbles $list $packet.window.pid)) {
        if (!$row.isImage) { continue }
        $r=$row.rect
        $side=[WxWindow]::BubbleDirection($handle,$r.Left,$r.Top,$r.Right,$r.Bottom)
        if ($side -cnotin 'incoming','outgoing') { continue }
        $target=[Drawing.Rectangle]::Empty
        $url=[WxWindow]::ImagePreview($handle,$r.Left,$r.Top,$r.Right,$r.Bottom,$side,[ref]$target)
        if (!$url -or $target.IsEmpty) { continue }
        if ((Get-WechatNoticeKey 'image-preview' $side $url) -cne $packet.imageKey) {
            if ($packet.action -ceq 'fetch-images') { $others+=$url }
            continue
        }
        if ($found) { throw 'chat-image' }
        $found=@{id=$row.id;rect=$r;target=$target;preview=$url}
    }
    if (!$found -and !$allowMissing) { throw 'chat-image' }
    if ($found -and $packet.action -ceq 'fetch-images') {
        # A viewer matching another visible photo as well is ambiguous.
        if ($others.Count -ge 100 -or $others -ccontains $found.preview) { throw 'chat-image' }
        $found.previews=[string[]](@($found.preview)+$others)
    }
    return $found
}
function Seek-WxChatImage($packet,$list,$handle,$batch=$null) {
    # Rust accepts only a signed click on a key from this grant's synced
    # history. Never dispatch a click from cached geometry or from a partial row.
    $guard=New-WxHistoryGuard $packet $list
    if ($batch) {
        $guard.until=$batch.until
        $guard.input.ExpectedInput=$batch.tick
    }
    $page=Get-WxHistoryPage $packet $list
    $guard.repeat=12
    # Anchor the first seek at the newest edge. The desktop requests missing
    # images newest first. After a verified viewer closes, continue toward
    # older images without replaying the entire chat for each remaining key.
    while (!$batch -or !$batch.locatedOne) {
        if ([WxWindow]::GetForegroundWindow() -ne $handle) { throw 'scan-user' }
        $next=Move-WxHistoryPage $packet $list $page 1 $guard
        if ($next.mark -ceq $page.mark) { break }
        $page=$next
    }
    $seen=0; $stride=145
    while ($true) {
        if ([WxWindow]::GetForegroundWindow() -ne $handle -or $guard.input.Changed()) { throw 'scan-user' }
        if (@($page.rows | Where-Object { $_.kind -ceq 'mmui::ChatImageItemView' -and $_.message }).Count) {
            $match=Find-WxChatImage $packet $list $handle $true
            if ($match) { return $match }
        }
        if ($seen -ge 100 -or !$page.rows.Count) { break }
        $space=$page.area.Height
        if ($page.rows[0].partial -and $page.rows[0].kind -ceq 'mmui::ChatImageItemView') {
            # Leave the bottom of this photo on screen. A short visible
            # strip usually leaves room for more than a single wheel tick.
            $space=if ($batch) { $space-$page.rows[0].bottom } else { 0 }
        }
        $guard.repeat=[Math]::Max(1,[Math]::Min(6,[int][Math]::Floor($space/$stride)))
        $next=Move-WxHistoryPage $packet $list $page -1 $guard
        if ($next.mark -ceq $page.mark) { break }
        $n=Get-WxHistoryOverlap $next.rows $page.rows
        if (!$n) { throw 'chat-image' }
        if ($batch) {
            # Estimate wheel travel from the verified overlap, allowing for
            # acceleration. Always check the next page before clicking.
            $moved=$next.rows[$next.rows.Count-$n].top-$page.rows[0].top
            if ($moved -gt 0 -and $guard.repeat -ge 2) {
                $stride=[Math]::Max(100.0,1.8*$moved/$guard.repeat)
            }
        }
        for ($i=$n;$i -lt $page.rows.Count;$i++) { if ($page.rows[$i].message -or $page.rows[$i].partial) { $seen++ } }
        $page=$next
    }
    throw 'chat-image'
}
function Open-WxChatImage($packet,$batch=$null) {
    $grant=$packet.window
    if (!$packet.rowKey -or $packet.background -or $grant.chatReadVersion -ne 1 -or
        ![object]::Equals($grant.imagePreview,$true) -or $packet.imageKey -cnotmatch '^[A-Za-z0-9+/]{43}=$') { throw 'chat-permission' }
    # Only a signed single click on a verified history key may change chats.
    # Batch fetches and older clients are confined to the selected conversation.
    $seek=[object]::Equals($packet.seekImage,$true) -and [object]::Equals($grant.history,$true)
    # Get-WxPage needs a visible client. Restore the granted window before
    # inspecting the selected row. Never select a different chat here.
    if (!$batch) { Enter-SendWindow $grant $true }
    $switch=$seek -and !$batch -and $packet.action -ceq 'open-image' -and [object]::Equals($packet.switchConversation,$true)
    if ($switch -and !(Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $packet.recipient)) {
        # Reuse exact row selection and the two stable transcript reads. Keep
        # action=open-image: no search, recycled-row remapping or history read.
        $opened=Read-ChatWindow $packet
        if (!$opened.verified -or $opened.recipient -cne $packet.recipient) { throw 'chat-target' }
    } else {
        Assert-WxTarget $packet $false
    }
    Assert-WxSelected $packet
    $handle=Resolve-Grant $grant
    if (!$handle -or [WxWindow]::GetForegroundWindow() -ne $handle) { throw 'chat-foreground' }
    $tick=[WxWindow]::InputTick()
    if ($batch -and ($batch.tick -ne $tick -or $batch.handle -ne $handle)) { throw 'scan-user' }
    $list=Find-ChatTranscript (Get-SendRoot $grant) $grant.pid
    if (!$list) { throw 'chat-list' }
    Assert-WxHistoryList $packet $list
    $first=Find-WxChatImage $packet $list $handle $seek
    if (!$first -and $seek) {
        $first=Seek-WxChatImage $packet $list $handle $batch
        if (!$batch) { $tick=[WxWindow]::InputTick() }
    }
    Assert-WxHistoryList $packet $list
    $second=Find-WxChatImage $packet $list $handle
    $target=$second.target
    if ($first.id -cne $second.id -or $first.rect -ne $second.rect -or $first.target -ne $target -or
        $first.preview -cne $second.preview) { throw 'chat-image' }
    if ($batch) {
        Assert-WxHistoryList $packet $list
        Assert-WxImageBatch $batch
    }
    Assert-WechatKeyboardIdle
    if ((Resolve-Grant $grant) -ne $handle -or [WxWindow]::GetForegroundWindow() -ne $handle -or
        [WxWindow]::InputTick() -ne $tick) { throw 'chat-image' }
    $x=$target.Left+[int]($target.Width/2); $y=$target.Top+[int]($target.Height/2)
    if ($batch) {
        if ([WxWindow]::ClickPhoto($handle,$grant.pid,$x,$y,$tick) -ne 1) {
            Assert-WxImageBatch $batch
            throw 'chat-image'
        }
        return $second
    }
    if ([WxWindow]::ClickVerifiedClient($handle,$grant.pid,$x,$y) -ne 1) { throw 'chat-image' }
    return @{requested=$true;recipient=$packet.recipient}
}
function Assert-WxImageBatch($batch) {
    Assert-WechatKeyboardIdle
    if ([DateTime]::UtcNow -ge $batch.until) { throw 'scan-timeout' }
    if ((Resolve-Grant $batch.grant) -ne $batch.handle) { throw 'gone' }
    if ([WxWindow]::InputTick() -ne $batch.tick) { throw 'scan-user' }
}
function Read-WxOpenedCopy($packet,$batch,$photo) {
    $main=$batch.handle; $owner=$batch.grant.pid
    $by=[DateTime]::UtcNow.AddSeconds(5)
    $view=[IntPtr]::Zero; $previous=$null
    # Wait for two identical larger renders, not the viewer's loading frame.
    # Never dismiss an unrecognized viewer, even after a timeout.
    while ([DateTime]::UtcNow -lt $by) {
        Start-Sleep -Milliseconds 180
        Assert-WxImageBatch $batch
        $current=[WxWindow]::PhotoViewer($main,$owner)
        $front=[WxWindow]::GetForegroundWindow()
        if ($view -eq [IntPtr]::Zero) {
            if ($current -eq [IntPtr]::Zero -and $front -eq $main) { continue }
            if ($current -eq [IntPtr]::Zero -or $current -eq [IntPtr](-1) -or $batch.existing -contains $current) { throw 'chat-image' }
            $view=$current
        }
        if ($current -ne $view -or $front -ne $view) { throw 'scan-user' }
        $copy=[WxWindow]::OpenViewerCopy($main,$owner,$photo.previews,$view)
        if (!$copy) { $previous=$null; continue }
        if ($copy.Length -ne 2 -or $copy[0] -cne '0' -or !$copy[1]) { throw 'chat-image' }
        if (![string]::Equals($previous,$copy[1],[StringComparison]::Ordinal)) { $previous=$copy[1]; continue }
        Assert-WxSelected $packet
        Assert-WxImageBatch $batch
        if (![WxWindow]::CloseFetchedViewer($main,$owner,$view,$batch.tick)) { throw 'chat-image' }
        # Closing the viewer is asynchronous on some Qt builds. Never force
        # focus back to WeChat if the user or another program took over.
        $closedBy=[DateTime]::UtcNow.AddSeconds(1)
        do {
            Assert-WxImageBatch $batch
            $current=[WxWindow]::PhotoViewer($main,$owner)
            $front=[WxWindow]::GetForegroundWindow()
            if ($current -eq [IntPtr]::Zero -and $front -eq $main) {
                Assert-WxSelected $packet
                return $copy[1]
            }
            if (($current -ne $view -and $current -ne [IntPtr]::Zero) -or
                ($front -ne $main -and $front -ne $view -and $front -ne [IntPtr]::Zero)) { throw 'scan-user' }
            Start-Sleep -Milliseconds 60
        } while ([DateTime]::UtcNow -lt $closedBy)
        break
    }
    throw 'chat-image'
}
function Get-WxImageCopies($packet) {
    $grant=$packet.window
    if ($packet.action -cne 'fetch-images' -or $packet.recipient -isnot [string] -or !$packet.recipient -or
        $packet.rowKey -isnot [string] -or !$packet.rowKey -or $packet.background -or
        $grant.chatReadVersion -ne 1 -or ![object]::Equals($grant.imagePreview,$true) -or
        $packet.imageKeys -isnot [array] -or $packet.imageKeys.Count -lt 1 -or $packet.imageKeys.Count -gt 6) { throw 'chat-permission' }
    $unique=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($key in $packet.imageKeys) {
        if ($key -isnot [string] -or $key -cnotmatch '^[A-Za-z0-9+/]{43}=\z' -or !$unique.Add($key)) { throw 'chat-permission' }
    }
    $tick=[WxWindow]::InputTick()
    $returnTo=[WxWindow]::GetForegroundWindow()
    $handle=Resolve-Grant $grant
    if (!$handle -or ![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { throw 'chat-foreground' }
    # A signed refresh can hand focus to WeChat during the history read.
    # On a blurred client, never bring WeChat over a different application.
    if ($packet.requireWechatForeground -and $returnTo -ne $handle) {
        return @{verified=$true;recipient=$packet.recipient;copies=@();reason='interrupted'}
    }
    # Keep time for process startup and serializing copies within the 110s
    # native call. Extra time is only available after a verified saveable copy.
    $started=[DateTime]::UtcNow
    $batch=@{handle=$handle;grant=$grant;tick=$tick;until=$started.AddSeconds(75);existing=[WxWindow]::ProcessWindows($grant.pid)}
    # The signed keys belong to the already selected row. No directory lookup,
    # tray restoration or switching chats is permitted here.
    Assert-WxTarget $packet $false
    Assert-WxSelected $packet
    $result=@{verified=$true;recipient=$packet.recipient;copies=@()}; $remaining=6*1024*1024
    $restore=$false
    try {
        if ($batch.existing -notcontains $handle -or [WxWindow]::PhotoViewer($handle,$grant.pid) -ne [IntPtr]::Zero) { throw 'viewer-busy' }
        Assert-WxImageBatch $batch
        if ($returnTo -ne $handle) {
            if ($returnTo -eq [IntPtr]::Zero -or [WxWindow]::GetForegroundWindow() -ne $returnTo) { throw 'scan-user' }
            [WxWindow]::ActivateWindow($handle,$returnTo)
            $by=[DateTime]::UtcNow.AddSeconds(1)
            while ([WxWindow]::GetForegroundWindow() -eq $returnTo -and [DateTime]::UtcNow -lt $by) {
                Start-Sleep -Milliseconds 60
                Assert-WxImageBatch $batch
            }
            $restore=[WxWindow]::GetForegroundWindow() -eq $handle
        }
        foreach ($key in $packet.imageKeys) {
            Assert-WxImageBatch $batch
            if ([WxWindow]::GetForegroundWindow() -ne $handle -or
                [WxWindow]::PhotoViewer($handle,$grant.pid) -ne [IntPtr]::Zero) { throw 'scan-user' }
            $one=@{action='fetch-images';window=$grant;recipient=$packet.recipient;rowKey=$packet.rowKey;imageKey=$key;seekImage=$true}
            $photo=Open-WxChatImage $one $batch
            $url=Read-WxOpenedCopy $one $batch $photo
            if (!$url -or $url.Length -gt $remaining) { $result.reason='limit'; break }
            $result.copies+=@{key=$key;url=$url}
            if (!$batch.locatedOne) { $batch.until=$started.AddSeconds(95) }
            $batch.locatedOne=$true
            $remaining-=$url.Length
        }
    } catch {
        # Do not discard earlier independently verified images on interruption.
        $result.reason=switch ($_.Exception.Message) {
            'viewer-busy' { 'busy' }
            'scan-timeout' { 'timeout' }
            { $_ -in 'scan-user','typing-deferred','chat-foreground' } { 'interrupted' }
            { $_ -in 'chat-target','chat-changed','chat-list','gone' } { 'changed' }
            default { 'unverified' }
        }
    } finally {
        if ($restore -and $result.reason -notin 'interrupted','changed' -and
            [WxWindow]::GetForegroundWindow() -eq $handle -and [WxWindow]::InputTick() -eq $tick) {
            [WxWindow]::ActivateWindow($returnTo,$handle)
        }
    }
    return $result
}
function Test-WxHistoryStamp([string]$text) {
    # Match only a whole label on a time separator, never a message body.
    $day='(?:今天|昨天|前天|(?:星期|周)[日一二三四五六天]|(?:\d{4}[年./-])?\d{1,2}[月./-]\d{1,2}日?(?:\s*(?:星期|周)[日一二三四五六天])?)'
    $clock='(?:凌晨|早上|上午|中午|下午|晚上)?\s*(?:[01]?\d|2[0-3])[:：][0-5]\d(?:[:：][0-5]\d)?'
    return $text -match "^($day(\s*$clock)?|$clock)$"
}
function Test-WxSticker($control) {
    # The Qt class is shared with other cards. Neither a text bubble with
    # this name nor an arbitrary reference card is a sticker.
    return $control.ClassName -ceq 'mmui::ChatBubbleReferItemView' -and
        $control.Name -cmatch '\A(?:\[动画表情\]|动画表情(?: \[[^\[\]\r\n]{1,64}\])?)\z'
}
function Get-WxVideoDuration($control) {
    # WeChat 4 exposes "视频 0:20" on the same Qt class as stickers and
    # references. Accept only a complete media label, never arbitrary card text.
    if ($control.ClassName -cin 'mmui::ChatBubbleReferItemView','mmui::ChatVideoItemView' -and
        $control.Name -cmatch '\A(?:视频|\[视频\])(?:[ \t]+([0-9]{1,3}:[0-5][0-9](?::[0-5][0-9])?))?\z') {
        return [string]$Matches[1]
    }
}
function ConvertTo-WxStickerGif($frames,[int]$delay,[int]$limit) {
    # WIC supplies a local palette and compressed image block for each tile.
    # Its GIF encoder drops timing metadata, so add the loop and delays here.
    Add-Type -AssemblyName PresentationCore,WindowsBase
    $out=[IO.MemoryStream]::new()
    try {
        $count=0; $previous=$null
        foreach ($url in $frames) {
            # Hold still frames for their original duration without filling
            # the byte budget before the first change in a slow animation.
            if ($url -ceq $previous) {
                $duration+=$delay
                $out.Position=$delayOffset
                $out.WriteByte($duration -band 255)
                $out.WriteByte($duration -shr 8)
                $out.Position=$out.Length
                continue
            }
            $stream=[IO.MemoryStream]::new([Convert]::FromBase64String($url.Split(',')[1]))
            $part=[IO.MemoryStream]::new()
            try {
                $image=[Windows.Media.Imaging.BitmapImage]::new()
                $image.BeginInit()
                $image.CacheOption='OnLoad'
                # Transparent artwork can change its non-background bounds.
                # Decode subsequent crops onto the same GIF canvas.
                $image.DecodePixelWidth=112
                if ($count) { $image.DecodePixelHeight=$height }
                $image.StreamSource=$stream
                $image.EndInit()
                $encoder=[Windows.Media.Imaging.GifBitmapEncoder]::new()
                $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($image))
                $encoder.Save($part)
                $data=$part.ToArray()
            } finally { $stream.Dispose(); $part.Dispose() }
            if (($data[10] -band 128) -or $data[13] -ne 44 -or !($data[22] -band 128) -or $data[-1] -ne 59) { return }
            if (!$count) {
                $height=$image.PixelHeight
                $out.Write($data,0,13)
                $loop=[byte[]](33,255,11)+[Text.Encoding]::ASCII.GetBytes('NETSCAPE2.0')+[byte[]](3,1,0,0,0)
                $out.Write($loop,0,$loop.Length)
            }
            if ($image.PixelHeight -ne $height -or $out.Length+$data.Length -gt $limit) { break }
            $previous=$url; $duration=$delay; $delayOffset=$out.Length+4
            $out.Write([byte[]](33,249,4,4,$delay,0,0,0),0,8)
            $out.Write($data,13,$data.Length-14)
            $count++
        }
        if ($count -ge 2) {
            $out.WriteByte(59)
            return 'data:image/gif;base64,'+[Convert]::ToBase64String($out.ToArray())
        }
    } finally { $out.Dispose() }
}
function Test-WxStickerSlot($record,$processId) {
    $c=$record.item.Current
    return $c.ProcessId -eq $processId -and !$c.IsOffscreen -and $c.BoundingRectangle -eq $record.rect -and
        $c.AutomationId -cmatch '(?:^|\.)chat_bubble_item_view$' -and (Test-WxSticker $c) -and
        ($record.item.GetRuntimeId() -join '.') -ceq $record.id
}
function Add-WxStickerMotion($packet,$list,$handle,$records,[bool]$history,[int]$remaining) {
    # Sample the verified viewport in one bounded batch. Only the encoded
    # preview, never individual samples or the original file, leaves the reader.
    if (!$records.Count -or $packet.includeChatMedia -ne $true -or $remaining -le 0) { return }
    $area=$list.Current.BoundingRectangle
    $batch=@($records | Sort-Object { $_.rect.Top } -Descending | Select-Object -First 3)
    foreach ($s in $batch) { $s.frames=@($s.value.imagePreview) }
    $timer=[Diagnostics.Stopwatch]::StartNew()
    for ($i=1;$i -lt 9;$i++) {
        $wait=115*$i-$timer.ElapsedMilliseconds
        if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
        if ($timer.ElapsedMilliseconds -gt 1050) { break }
        Assert-WxSelected $packet
        if ($list.Current.BoundingRectangle -ne $area) { throw 'chat-changed' }
        foreach ($s in $batch) {
            if (!(Test-WxStickerSlot $s $packet.window.pid)) { throw 'chat-changed' }
            $r=$s.rect
            $frame=if ($history) {
                [WxWindow]::HistoryImagePreview($handle,$r.Left,$r.Top,$r.Right,$r.Bottom,$s.value.direction)
            } else {
                [WxWindow]::ImagePreview($handle,$r.Left,$r.Top,$r.Right,$r.Bottom,$s.value.direction)
            }
            if (!(Test-WxStickerSlot $s $packet.window.pid)) { throw 'chat-changed' }
            if ($frame) { $s.frames+=$frame }
        }
    }
    $timer.Stop()
    foreach ($s in $batch) {
        if (!($s.frames -cne $s.frames[0])) { continue }
        $limit=[Math]::Min(73728,[int](($remaining+$s.value.imagePreview.Length-24)*0.75))
        $delay=[Math]::Min(100,[Math]::Max(2,[int]($timer.ElapsedMilliseconds/(10*($s.frames.Count-1)))))
        try { $gif=ConvertTo-WxStickerGif $s.frames $delay $limit } catch { continue }
        if (!$gif -or $gif.Length -gt $remaining+$s.value.imagePreview.Length) { continue }
        $remaining-=$gif.Length-$s.value.imagePreview.Length
        $s.value.imagePreview=$gif
    }
}
function New-WxHistoryGuard($packet,$list) {
    $handle=Resolve-Grant $packet.window
    if (!$handle) { throw 'gone' }
    return @{input=[WxWindow+TranscriptInput]::new($handle);until=[DateTime]::UtcNow.AddSeconds(90);repeat=1}
}
function Assert-WxHistoryList($packet,$list) {
    Assert-WxSelected $packet
    $root=Get-SendRoot $packet.window
    $current=Find-ChatTranscript $root $packet.window.pid
    if (!$current -or ![Windows.Automation.Automation]::Compare($list,$current)) { throw 'chat-changed' }
}
function Get-WxHistoryPage($packet,$list,[switch]$sampleStickers) {
    Assert-WxHistoryList $packet $list
    $handle=Resolve-Grant $packet.window
    if (!$handle) { throw 'gone' }
    $area=$list.Current.BoundingRectangle
    if ($area.IsEmpty -or $area.Height -lt 36 -or $area.Width -lt 32) { throw 'chat-list' }
    $photosEnabled=$packet.rowKey -and $packet.action -cin 'read-chat','peek-chat' -and [object]::Equals($packet.window.imagePreview,$true) -and
        [object]::Equals($packet.includeImagePreviews,$true) -and [object]::Equals($packet.includeChatMedia,$true)
    $rows=@(); $captures=@(); $stickers=@(); $slots=[Collections.Generic.List[int]]::new()
    $items=$list.FindAll('Children',(Property-Is ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::ListItem)))
    foreach ($item in $items) {
        $c=$item.Current
        $rect=$c.BoundingRectangle
        if ($c.ProcessId -ne $packet.window.pid -or $c.IsOffscreen -or $rect.IsEmpty -or
            $rect.Bottom -le $area.Top -or $rect.Top -ge $area.Bottom -or $rect.Width -le 0 -or $rect.Height -le 0 -or
            $rect.Left -lt $area.Left-1 -or $rect.Right -gt $area.Right+1) { continue }
        $id=$item.GetRuntimeId() -join '.'
        if (!$id) { throw 'chat-changed' }
        $row=@{id=$id;top=[int]($rect.Top-$area.Top);bottom=[int]($rect.Bottom-$area.Top);kind=$c.ClassName}
        $duration=if ($c.ClassName -cin 'mmui::ChatBubbleReferItemView','mmui::ChatVideoItemView') { Get-WxVideoDuration $c }
        if ($c.ClassName -ceq 'mmui::ChatItemView') {
            # System notices also have this class. Only accept a whole time label.
            $label=([string]$c.Name).Trim()
            if ($label.Length -le 48 -and (Test-WxHistoryStamp $label)) { $row.stamp=$label }
        } elseif ($c.AutomationId -cmatch '(?:^|\.)chat_bubble_item_view$' -and
                  ($c.ClassName -cin 'mmui::ChatTextItemView','mmui::ChatImageItemView' -or $null -ne $duration -or (Test-WxSticker $c))) {
            $row.sticker=$c.ClassName -ceq 'mmui::ChatBubbleReferItemView' -and $null -eq $duration
            # Keep the media placeholder in history. The list formats the
            # optional name differently from the bubble: [动画表情] Name.
            if ($row.sticker -and $c.Name -cmatch '\A动画表情 \[(.+)\]\z') {
                $row.stickerPreview='[动画表情] '+$Matches[1]
            }
            $row.videoDuration=$duration
            $row.sawTop=$rect.Top -ge $area.Top-1
            $row.sawBottom=$rect.Bottom -le $area.Bottom+1
            $body=if ($null -ne $duration) { '[视频]' } elseif ($row.sticker) { '[动画表情]' } elseif ($c.ClassName -ceq 'mmui::ChatImageItemView') { '[图片]' } else { $c.Name }
            if ([string]::IsNullOrWhiteSpace($body)) {
                # Keep the geometry when a clipped control has not exposed
                # its value yet. Never synthesize a body for it.
                if ($row.sawTop -and $row.sawBottom) { continue }
            } elseif ($row.sawTop -and $row.sawBottom) {
                $row.message=@{text=$body}
            } else {
                # An upper edge may show the avatar of an oversized bubble.
                # A partial row never grants preview or reply access.
                $row.partial=@{text=$body}
            }
            $value=if ($row.message) { $row.message } else { $row.partial }
            if ($null -ne $duration) { $value.videoDuration=$duration }
            $end=[Math]::Min([double]$area.Bottom,[double]$rect.Bottom)
            if ($row.sawTop -and $end-$rect.Top -ge 38 -and ($row.message -or $row.partial)) {
                $side=[WxWindow]::BubbleDirection($handle,$rect.Left,$rect.Top,$rect.Right,$end)
                if ($side -cin 'incoming','outgoing') { $value.direction=$side }
                if ($side -ceq 'covered' -or ($photosEnabled -and $row.message)) {
                    $slots.AddRange([int[]]@($rect.Left,$rect.Top,$rect.Right,$end))
                    $captures+=@{row=$row;value=$value;item=$item;rect=$rect;id=$id;kind=$row.kind;complete=[bool]$row.message;sticker=$row.sticker}
                }
            }
        } elseif ($c.ClassName -cnotmatch '^mmui::Chat[A-Za-z]+ItemView$') { continue }
        # Retain unsupported cells as geometry-only anchors. Their text never
        # enters the result or the message count.
        $rows+=$row
    }
    Assert-WxHistoryList $packet $list
    if ($captures.Count -and (Resolve-Grant $packet.window) -eq $handle -and $list.Current.BoundingRectangle -eq $area) {
        if ($photosEnabled) {
            $photos=[string[]]::new($captures.Count)
            $sides=[WxWindow]::HistoryBubbleSlots($handle,$slots.ToArray(),$photos)
        } else {
            $sides=[WxWindow]::HistoryBubbleDirections($handle,$slots.ToArray())
        }
        if ($sides -and $sides.Length -eq $captures.Count) {
            for ($i=0; $i -lt $captures.Count; $i++) {
                if ($sides[$i] -cnotin 'incoming','outgoing') { continue }
                $record=$captures[$i]
                if ($record.value.direction -and $record.value.direction -cne $sides[$i]) { continue }
                try {
                    $current=$record.item.Current
                    if ($current.ProcessId -ne $packet.window.pid -or $current.IsOffscreen -or
                        $current.BoundingRectangle -ne $record.rect -or $current.ClassName -cne $record.kind -or
                        ($record.item.GetRuntimeId() -join '.') -cne $record.id -or
                        ($record.sticker -and !(Test-WxSticker $current)) -or
                        ($null -ne $record.value.videoDuration -and (Get-WxVideoDuration $current) -cne $record.value.videoDuration) -or
                        ($record.kind -ceq 'mmui::ChatTextItemView' -and $current.Name -cne $record.value.text)) { continue }
                    $record.value.direction=$sides[$i]
                    if ($photosEnabled -and $record.complete -and $photos[$i]) { $record.value.avatarPng=$photos[$i] }
                } catch { continue } # Scrolled out during rendering. Leave the direction unset.
            }
        }
        if ($photosEnabled -and $packet.includeHistoryMedia -eq $true -and ($packet.includeHistory -eq $true -or $packet.action -ceq 'peek-chat') -and
            [object]::Equals($packet.window.history,$true)) {
            foreach ($record in $captures) {
                if (!$record.complete -or (!$record.sticker -and $null -eq $record.value.videoDuration -and $record.kind -cne 'mmui::ChatImageItemView') -or
                    $record.value.direction -cnotin 'incoming','outgoing') { continue }
                try {
                    $r=$record.rect
                    $url=[WxWindow]::HistoryImagePreview($handle,$r.Left,$r.Top,$r.Right,$r.Bottom,$record.value.direction)
                    if (!$url) { continue }
                    $fresh=$record.item.Current
                    if ($fresh.ProcessId -ne $packet.window.pid -or $fresh.IsOffscreen -or $fresh.BoundingRectangle -ne $r -or
                        $fresh.ClassName -cne $record.kind -or ($record.item.GetRuntimeId() -join '.') -cne $record.id -or
                        ($record.sticker -and !(Test-WxSticker $fresh)) -or
                        ($null -ne $record.value.videoDuration -and (Get-WxVideoDuration $fresh) -cne $record.value.videoDuration) -or
                        $list.Current.BoundingRectangle -ne $area) { continue }
                    $record.value.imagePreview=$url
                    if ($record.sticker) { $stickers+=$record }
                    if ($record.kind -ceq 'mmui::ChatImageItemView' -and $packet.action -ceq 'read-chat') {
                        $record.value.imageKey=Get-WechatNoticeKey 'image-preview' $record.value.direction $url
                    }
                } catch { continue }
            }
            if ($sampleStickers -and $stickers.Count) {
                Add-WxStickerMotion $packet $list $handle $stickers $true (96*1024)
            }
        }
        Assert-WxHistoryList $packet $list
    }
    $rows=@($rows | Sort-Object { $_.top })
    # Qt recycles runtime ids. A position match after restoration must survive
    # new ids, but changes to text, type or coordinates must invalidate it.
    $mark=($rows | ForEach-Object { "$($_.top)/$($_.bottom)/$($_.kind)/$($_.stamp)/$($_.videoDuration)/$($_.stickerPreview)/$($_.message.text.Length)/$($_.message.text)/$($_.partial.text)" }) -join '|'
    $atTop=$rows.Count -gt 0 -and [Math]::Abs($rows[0].top) -le 1
    $fits=$atTop -and $rows[-1].bottom -lt $area.Height-2
    $cutBottom=$rows.Count -gt 0 -and $rows[-1].bottom -gt $area.Height+1
    return @{rows=$rows;stickers=$stickers;mark=$mark;area=$area;handle=$handle;atTop=$atTop;fits=$fits;seekLatest=$true;cutBottom=$cutBottom}
}
function Add-WxHistoryMotion($packet,$list,$page,$all,$guard) {
    # Only after seeking the newest edge or accepting a contiguous older
    # page. Map fresh UIA slots to the merged prefix, never by recycled id.
    if (!$page.stickers.Count -or $guard.motionMs -ge 12000 -or $guard.motionBytes -lt 4096 -or
        [DateTime]::UtcNow.AddSeconds(2) -ge $guard.until) { return }
    $batch=@()
    foreach ($slot in ($page.stickers | Sort-Object { $_.rect.Top } -Descending)) {
        $index=[array]::IndexOf($page.rows,$slot.row)
        if ($index -lt 0 -or $index -ge $all.Count) { continue }
        $row=$all[$index]
        if (!$row.sticker -or $row.sampled -or !$row.message.imagePreview -or
            $row.message.direction -cne $slot.value.direction) { continue }
        $row.sampled=$true
        $slot.value=$row.message
        $batch+=$slot
        if ($batch.Count -eq 3) { break }
    }
    if (!$batch.Count) { return }
    if ($guard.input.Changed()) { throw 'scan-user' }
    Assert-WxHistoryList $packet $list
    $watch=[Diagnostics.Stopwatch]::StartNew()
    Add-WxStickerMotion $packet $list $page.handle $batch $true $guard.motionBytes
    $guard.motionMs+=$watch.ElapsedMilliseconds
    foreach ($slot in $batch) {
        if ($slot.value.imagePreview.StartsWith('data:image/gif;')) { $guard.motionBytes-=$slot.value.imagePreview.Length }
        [void]$slot.Remove('frames')
    }
    Assert-WxHistoryList $packet $list
    if ($guard.input.Changed()) { throw 'scan-user' }
}
function Move-WxHistoryPage($packet,$list,$page,[int]$direction,$guard) {
    if ([DateTime]::UtcNow -ge $guard.until) { throw 'scan-timeout' }
    Assert-WxHistoryList $packet $list
    $area=$list.Current.BoundingRectangle
    if ($area -ne $page.area -or (Resolve-Grant $packet.window) -ne $page.handle) { throw 'chat-changed' }
    if ($guard.input.Changed()) { throw 'scan-user' }
    if ($guard.input.VerifyPosition) {
        $guard.input.VerifyPosition=$false
        $check=Get-WxHistoryPage $packet $list
        if ($check.mark -cne $page.mark -or $check.area -ne $area -or $check.handle -ne $page.handle) { throw 'scan-user' }
    }
    # Qt can treat a large wheel delta as a single 50px step. Use short
    # guarded batches and check the resulting overlap every time.
    for ($i=0; $i -lt $guard.repeat; $i++) {
        if ($i) {
            Start-Sleep -Milliseconds 10
            if ($area -ne $list.Current.BoundingRectangle -or (Resolve-Grant $packet.window) -ne $page.handle) { throw 'chat-changed' }
            if ($i%4 -eq 0) { Assert-WxHistoryList $packet $list }
        }
        if ($guard.input.Changed()) { throw 'scan-user' }
        if (![WxWindow]::WheelList($page.handle,[int]($area.Left+$area.Width*0.5),[int]($area.Top+$area.Height*0.5),($direction*120))) { throw 'scan-scroll' }
    }
    Start-Sleep -Milliseconds 210
    $next=Get-WxHistoryPage $packet $list
    if ($next.mark -ceq $page.mark) {
        Start-Sleep -Milliseconds 210
        $next=Get-WxHistoryPage $packet $list
    }
    if ($guard.input.Changed()) { throw 'scan-user' }
    return $next
}
function Read-WxHistoryAgain($packet,$list,$page,$guard) {
    # The first UIA snapshot can fall between two Qt layouts while WeChat
    # loads an older block. Wait in place before trying any reverse motion.
    if ([DateTime]::UtcNow -ge $guard.until) { throw 'scan-timeout' }
    if ($guard.input.Changed()) { throw 'scan-user' }
    Start-Sleep -Milliseconds 320
    $next=Get-WxHistoryPage $packet $list
    if ($page.area -ne $next.area -or $page.handle -ne $next.handle) { throw 'chat-changed' }
    if ($guard.input.Changed()) { throw 'scan-user' }
    return $next
}
function Get-WxHistoryOverlap($older,$newer,[bool]$samePosition=$false) {
    # Match an ordered suffix/prefix, never globally deduplicate bodies or Qt ids.
    $rebuilt=0
    for ($n=[Math]::Min($older.Count,$newer.Count); $n -gt 0; $n--) {
        if ($samePosition -and $n -ne $newer.Count) { break }
        $valid=$true; $same=0
        for ($i=0; $i -lt $n; $i++) {
            $a=$older[$older.Count-$n+$i]; $b=$newer[$i]
            if ($a.id -ceq $b.id) { $same++ }
            $sideA=if ($a.message) { $a.message.direction } else { $a.partial.direction }
            $sideB=if ($b.message) { $b.message.direction } else { $b.partial.direction }
            if ($a.kind -cne $b.kind -or $a.sticker -ne $b.sticker -or $a.videoDuration -cne $b.videoDuration -or $a.stamp -cne $b.stamp -or
                ($sideA -and $sideB -and $sideA -cne 'unknown' -and $sideB -cne 'unknown' -and $sideA -cne $sideB) -or
                ($a.partial -and $b.partial -and $a.partial.text -cne $b.partial.text) -or
                ($a.partial -and $b.message -and $a.partial.text -cne $b.message.text) -or
                ($b.partial -and $a.message -and $b.partial.text -cne $a.message.text) -or
                ($a.message -and $b.message -and $a.message.text -cne $b.message.text)) {
                $valid=$false; break
            }
        }
        if (!$valid) { continue }
        if ($same -eq $n) { return $n }
        # Qt can rebuild some or all cells when it loads an older block.
        # Accept a unique alignment only with two distinct complete texts
        # and the same positive displacement of every edge, including clips.
        if ($n -lt 2) { continue }
        $dy=$older[$older.Count-$n].top-$newer[0].top
        if ($dy -lt 0 -or (!$samePosition -and !$dy) -or ($samePosition -and $dy)) { continue }
        $texts=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        for ($i=0; $i -lt $n; $i++) {
            $a=$older[$older.Count-$n+$i]; $b=$newer[$i]
            if ([Math]::Abs($a.top-$b.top-$dy) -gt 1 -or [Math]::Abs($a.bottom-$b.bottom-$dy) -gt 1) {
                $valid=$false; break
            }
            if ($a.kind -ceq 'mmui::ChatTextItemView' -and $a.message -and $b.message) {
                [void]$texts.Add($a.message.text)
            }
        }
        if ($valid -and $texts.Count -ge 2) {
            if ($rebuilt) { return 0 }
            $rebuilt=$n
        }
    }
    return $rebuilt
}
function Find-WxHistoryAnchor($rows,$known) {
    # Loading another block can rebuild every Qt id. A reverse wheel step
    # need not land on the old pixel offset. Look for a unique, complete
    # viewport inside the verified run, never just a matching row or id.
    $texts=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($row in $rows) {
        if ($row.kind -ceq 'mmui::ChatTextItemView' -and $row.message) { [void]$texts.Add($row.message.text) }
    }
    if ($texts.Count -lt 2) { return }
    $match=$null
    for ($start=0; $start -le $known.Count-$rows.Count; $start++) {
        $valid=$true
        for ($i=0; $i -lt $rows.Count; $i++) {
            $a=$rows[$i]; $b=$known[$start+$i]
            # Verified rows came from different screens. Compare heights,
            # not their absolute positions or the recycled control ids.
            if ($a.kind -cne $b.kind -or $a.videoDuration -cne $b.videoDuration -or $a.stamp -cne $b.stamp -or
                [Math]::Abs(($a.bottom-$a.top)-($b.bottom-$b.top)) -gt 1 -or
                ($i -and [Math]::Abs($a.top-$rows[$i-1].bottom) -gt 1)) { $valid=$false; break }
            $value=if ($a.message) { $a.message } else { $a.partial }
            if ($value) {
                if (!$b.message -or $value.text -cne $b.message.text -or
                    ($value.direction -cin 'incoming','outgoing' -and $b.message.direction -cin 'incoming','outgoing' -and
                     $value.direction -cne $b.message.direction)) { $valid=$false; break }
            } elseif ($b.message -or $b.partial) { $valid=$false; break }
        }
        if ($valid) {
            if ($null -ne $match) { return }
            $match=$start
        }
    }
    return $match
}
function Repair-WxHistoryGap($packet,$list,$page,$previous,$guard,$probe,$known) {
    # A large batch may cross a whole page while older rows are loading.
    # Recheck the same window first, then walk toward the last verified page.
    # The page count, retry count and overall request deadline are all bounded.
    $guard.repeat=1
    $height=$previous.area.Height
    $stride=if ($probe -gt 0) { $probe } else { $height/10 }
    $budget=[Math]::Min(32,[Math]::Max(12,[int][Math]::Ceiling(2.5*$height/$stride)))
    $until=[DateTime]::UtcNow.AddSeconds(16)
    $retries=0
    $page=Read-WxHistoryAgain $packet $list $page $guard
    for ($i=0; $i -le $budget -and [DateTime]::UtcNow -lt $until; $i++) {
        if ($page.mark -ceq $previous.mark) {
            # A reload can replace even the controls of the old viewport.
            # Require an exact, stable match before using the new IDs. Never
            # append these rows twice or trust an all-image rebuild.
            if ($retries -ge 2 -or $i -eq $budget) { break }
            $page=Read-WxHistoryAgain $packet $list $page $guard
            if ($page.mark -ceq $previous.mark) {
                if (!$page.rows.Count -or $page.rows.Count -ne $previous.rows.Count -or
                    (Get-WxHistoryOverlap $page.rows $previous.rows $true) -ne $previous.rows.Count) { break }
                $previous=$page
                $retries++
                $page=Move-WxHistoryPage $packet $list $previous -1 $guard
                continue
            }
        }
        $join=Get-WxHistoryOverlap $page.rows $previous.rows
        if ($join) {
            $dy=$page.rows[$page.rows.Count-$join].top-$previous.rows[0].top
            if ($dy -le 0) { break }
            if ($dy -le $height*0.65) {
                return @{page=$page;overlap=$join}
            }
        }
        if ($i -and !$join -and $known) {
            $anchor=Find-WxHistoryAnchor $page.rows $known
            if ($null -ne $anchor) {
                $check=Read-WxHistoryAgain $packet $list $page $guard
                if ($check.mark -ceq $page.mark -and (Find-WxHistoryAnchor $check.rows $known) -eq $anchor) {
                    return @{page=$check;anchor=$anchor}
                }
                $page=$check
                continue
            }
        }
        if ($i -eq $budget -or (!$join -and !$known -and (Get-WxHistoryOverlap $previous.rows $page.rows))) { break }
        $next=Move-WxHistoryPage $packet $list $page 1 $guard
        if ($next.mark -ceq $page.mark) { break }
        $page=$next
    }
    return @{page=$page;overlap=0}
}
function Get-WxHistoryOffset($page,$target) {
    # The starting position may be on either side of the current view.
    # A shared row gives the signed distance even when a wheel batch was
    # clipped at the newest edge. Never use this estimate to merge messages.
    $n=Get-WxHistoryOverlap $page.rows $target.rows
    if ($n) { return $page.rows[$page.rows.Count-$n].top-$target.rows[0].top }
    $n=Get-WxHistoryOverlap $target.rows $page.rows
    if ($n) { return $page.rows[0].top-$target.rows[$target.rows.Count-$n].top }
}
# The Rust helper opts into one extra, bounded line on its private stdout pipe.
# Copy display fields only. Never change the rows used for overlap or replies.
function Write-WxHistoryPreview($packet,$page) {
    $messages=@(); $stamp=$null; $remaining=144*1024
    foreach ($row in $page.rows) {
        if ($row.stamp) { $stamp=$row.stamp }
        if (!$row.message) { continue }
        $m=@{text=$row.message.text}
        if ($stamp) { $m.time=$stamp }
        if ($row.message.direction -cin 'incoming','outgoing') {
            $m.direction=$row.message.direction
            $image=$row.message.imagePreview
            if ($packet.includeHistoryMedia -and $image -and $image.Length -le $remaining) {
                $m.imagePreview=$image
                $remaining-=$image.Length
            }
        }
        if ($null -ne $row.message.videoDuration) { $m.videoDuration=$row.message.videoDuration }
        $messages+=$m
    }
    if (!$messages.Count -or $messages.Count -gt 100) { return }
    $frame=@{verified=$true;recipient=$packet.recipient;messages=$messages} | ConvertTo-Json -Depth 4 -Compress
    if ([Text.Encoding]::UTF8.GetByteCount($frame) -le 512*1024) {
        [Console]::Out.WriteLine('WX-PREVIEW '+$frame)
        [Console]::Out.Flush()
    }
}
function Read-WxHistory($packet,$list,$initial,$ids,$deadline=[DateTime]::UtcNow.AddSeconds(110)) {
    $guard=New-WxHistoryGuard $packet $list
    if ($guard.until -gt $deadline.AddSeconds(-15)) { $guard.until=$deadline.AddSeconds(-15) }
    $guard.motionMs=0; $guard.motionBytes=768*1024
    $first=Get-WxHistoryPage $packet $list
    $h=@{version=2;maxMessages=100;screens=1;visibleCount=0;restored=$true;reason='unverified'}
    $unverifiedReason='empty'; $stoppedBeforeOlderPage=$false
    # Bind previews and delegated reply context to the original stable viewport
    # by id. The Qt provider can enumerate its children out of visual order.
    $byId=@{}
    foreach ($row in $first.rows) {
        if (!$row.message) { continue }
        if ($byId.ContainsKey($row.id)) { throw 'chat-changed' }
        $byId[$row.id]=$row
    }
    if ($byId.Count -ne $initial.messages.Count -and !$initial.truncated) { throw 'chat-changed' }
    for ($i=0; $i -lt $initial.messages.Count; $i++) {
        $row=$byId[$ids[$i]]; $m=$initial.messages[$i]
        if (!$row -or $row.visible -or $row.message.videoDuration -cne $m.videoDuration) { throw 'chat-changed' }
        if ($row.message.text -cne $m.text) {
            if (!$initial.truncated -or !$row.message.text.StartsWith($m.text,[StringComparison]::Ordinal)) { throw 'chat-changed' }
            continue
        }
        if ($row.message.direction -cin 'incoming','outgoing') {
            if ($m.direction -cin 'incoming','outgoing' -and $m.direction -cne $row.message.direction) { throw 'chat-changed' }
            $m.direction=$row.message.direction
        }
        if ($row.message.avatarPng) { $m.avatarPng=$row.message.avatarPng }
        if ($row.message.imagePreview) {
            $m.imagePreview=$row.message.imagePreview
            if ($row.message.imageKey) { $m.imageKey=$row.message.imageKey }
        }
        $row.message=$m; $row.visible=$true
    }

    $page=$first; $seek=0; $steps=@(); $all=@(); $unit=0; $probe=0; $slow=0
    $fallback=@(); $lastAnchorCount=-1
    $guard.repeat=1
    try {
        # A newly opened Qt list may still be empty. Give it time to bind,
        # then request older rows once before seeking the newest edge. Rows
        # loaded this way were not in the original visible/reply context.
        if ($first.seekLatest -and !$first.rows.Count) {
            $page=Read-WxHistoryAgain $packet $list $page $guard
            if (!$page.rows.Count) {
                $page=Move-WxHistoryPage $packet $list $page -1 $guard
                $page=Read-WxHistoryAgain $packet $list $page $guard
            }
            if ($page.rows.Count) { $first=$page }
        }
        # The user may have left this conversation scrolled up. Seek the
        # newest edge before counting. Never append the intervening pages.
        if ($first.seekLatest) {
            while ($true) {
                $next=Move-WxHistoryPage $packet $list $page 1 $guard
                if ($next.mark -ceq $page.mark) {
                    if ($next.cutBottom) { throw 'scan-bottom' }
                    break
                }
                $taken=$guard.repeat
                $overlap=Get-WxHistoryOverlap $page.rows $next.rows
                if ($overlap) {
                    $shift=$page.rows[$page.rows.Count-$overlap].top-$next.rows[0].top
                    if (!$seek) { $unit=$shift }
                    elseif ($unit -gt 0 -and $shift -gt 0 -and $shift%$unit -eq 0) {
                        $taken=[Math]::Min($taken,[int]($shift/$unit))
                    }
                }
                $page=$next; $seek+=$taken; $h.restored=$false
                # Skip in larger batches only while seeking the newest edge.
                if ($page.area) { $guard.repeat=12 }
            }
        }
        $guard.repeat=1
        $latest=$page.mark
        $all=@($page.rows)
        Add-WxHistoryMotion $packet $list $page $all $guard
        if ($packet.includeHistoryPreview -eq $true -and $page.seekLatest -and !$page.cutBottom) {
            Assert-WxHistoryList $packet $list
            Write-WxHistoryPreview $packet $page
        }
        while ($all.Count) {
            # Count verified bubbles after merging, never per page.
            $count=0; $total=0
            foreach ($row in $all) {
                if ($row.message) { $count++; $total+=$row.message.text.Length }
            }
            if ($count -ge $h.maxMessages) { $h.reason='limit'; break }
            if ($total -gt 120000) { $h.reason='size'; break }
            if ($packet.includeHistoryMedia -and $page.rows[0].partial -and
                ($page.rows[0].sticker -or $null -ne $page.rows[0].videoDuration -or $page.rows[0].kind -ceq 'mmui::ChatImageItemView')) {
                $guard.repeat=1
            }
            $next=Move-WxHistoryPage $packet $list $page -1 $guard
            if ($next.mark -ceq $page.mark -and $page.area -and !$page.fits) {
                $next=Read-WxHistoryAgain $packet $list $page $guard
                if ($next.mark -ceq $page.mark) {
                    # Probe a stalled page once. Do not leave a long read in
                    # single-tick mode after the client resumes loading.
                    if ($guard.repeat -gt 1) { $slow=3 }
                    $guard.repeat=1
                    $next=Move-WxHistoryPage $packet $list $page -1 $guard
                }
            }
            if ($next.mark -ceq $page.mark) {
                if ($page.fits -or ($h.screens -gt 1 -and $page.atTop)) { $h.reason='start' }
                else { $unverifiedReason='stationary' }
                break
            }
            $steps+=$guard.repeat
            $previous=$page; $page=$next
            $h.restored=$page.mark -ceq $first.mark
            # Use actual adjacent viewports. Merged rows may carry positions
            # from earlier pages, especially for bubbles clipped at the edges.
            $n=Get-WxHistoryOverlap $next.rows $previous.rows
            if ($n -and $previous.area) {
                # A single oversized row can share a runtime ID even when
                # the two windows have no pixels in common.
                $dy=$next.rows[$next.rows.Count-$n].top-$previous.rows[0].top
                if ($dy -le 0 -or $dy -ge $previous.area.Height) { $n=0 }
            }
            if (!$n -and $previous.area) {
                $known=if ($all.Count -gt $lastAnchorCount) { ,$all }
                $repair=Repair-WxHistoryGap $packet $list $page $previous $guard $probe $known
                $page=$repair.page
                $n=$repair.overlap
                $slow=3
                $h.restored=$page.mark -ceq $first.mark
                $next=$page
                if ($null -ne $repair.anchor) {
                    # Replay the discarded prefix with fresh ids. Keep the
                    # previous verified result if the replay is interrupted.
                    $lastAnchorCount=$all.Count
                    $fallback=$all
                    $all=@($all[$repair.anchor..($all.Count-1)])
                    $guard.repeat=1
                    continue
                }
            }
            if (!$n) {
                # The older page was never appended. The verified run from
                # the newest edge is intact, even though history is partial.
                $unverifiedReason='gap'; $stoppedBeforeOlderPage=$true
                break
            }
            $prefix=$next.rows.Count-$n
            # A row may appear on three or more pages. A missing observation
            # in the middle cannot erase an earlier verified direction.
            for ($i=0; $i -lt $n; $i++) {
                $known=$all[$i]; $fresh=$next.rows[$prefix+$i]
                $a=if ($known.message) { $known.message.direction } else { $known.partial.direction }
                $b=if ($fresh.message) { $fresh.message.direction } else { $fresh.partial.direction }
                if ($a -cin 'incoming','outgoing' -and $b -cin 'incoming','outgoing' -and $a -cne $b) {
                    $unverifiedReason='gap'; $n=0; break
                }
            }
            if (!$n) { break }
            $pixels=$page.rows[$prefix].top-$previous.rows[0].top
            if ($slow) {
                $slow--
                $guard.repeat=if ($slow) { 1 } else { 2 }
            } elseif ($page.area -and $pixels -gt 0) {
                # Start with a conservative allowance for acceleration.
                # A 37px probe can become 205px for three ticks. Then use
                # observed displacement to adjust to the actual wheel speed.
                if ($guard.repeat -eq 1) {
                    $probe=$pixels
                    $stride=[Math]::Max(84,2*$probe)
                    $extra=[int][Math]::Floor(($page.area.Height*0.55-$probe)/$stride)
                    $guard.repeat=[Math]::Max(1,[Math]::Min(6,1+$extra))
                } elseif ($pixels -gt $page.area.Height*0.65) {
                    $guard.repeat--
                } elseif ($guard.repeat -lt 8 -and $probe -gt 0) {
                    $stride=[Math]::Max([double]$probe,($pixels-$probe)/($guard.repeat-1))
                    if ($pixels+$stride -le $page.area.Height*0.63) { $guard.repeat++ }
                }
            }
            for ($i=0; $i -lt $n; $i++) {
                $known=$all[$i]; $fresh=$next.rows[$prefix+$i]
                if ($known.message) {
                    $side=if ($fresh.message) { $fresh.message.direction } else { $fresh.partial.direction }
                    if ($known.message.direction -cnotin 'incoming','outgoing' -and $side -cin 'incoming','outgoing') {
                        $known.message.direction=$side
                    }
                    if (!$known.message.imagePreview -and $fresh.message.imagePreview) {
                        $known.message.imagePreview=$fresh.message.imagePreview
                        if ($fresh.message.imageKey) { $known.message.imageKey=$fresh.message.imageKey }
                    }
                    if (!$known.message.avatarPng -and $fresh.message.avatarPng) { $known.message.avatarPng=$fresh.message.avatarPng }
                    continue
                }
                if ($fresh.message) {
                    if ($fresh.message.direction -cnotin 'incoming','outgoing' -and $known.partial.direction -cin 'incoming','outgoing') {
                        $fresh.message.direction=$known.partial.direction
                    }
                    $all[$i]=$fresh
                } elseif ($known.partial -and $fresh.partial) {
                    # A tall bubble may never fit on one screen. Count it
                    # once after both edges were seen in a continuous run.
                    $prior=$previous.rows[$i]
                    if ($known.id -cne $fresh.id -or $known.partial.text -cne $fresh.partial.text -or
                        [Math]::Abs(($known.bottom-$known.top)-($fresh.bottom-$fresh.top)) -gt 1 -or
                        $fresh.top-$prior.top -ge $page.area.Height) {
                        $all[$i]=$fresh
                    } elseif ($known.sawBottom -and $fresh.sawTop) {
                        $all[$i]=$fresh.Clone()
                        $all[$i].message=$fresh.partial
                    }
                }
            }
            if ($prefix) { $all=@($next.rows[0..($prefix-1)])+$all }
            $h.screens++
            Add-WxHistoryMotion $packet $list $page $all $guard
        }
    } catch {
        switch ($_.Exception.Message) {
            'scan-user' { $h.reason='interrupted'; $h.restored=$false }
            'scan-timeout' { $h.reason='timeout' }
            'scan-bottom' { $unverifiedReason='bottom' }
            'scan-scroll' { $unverifiedReason='scroll' }
            default { throw }
        }
    }
    if ($fallback.Count -gt $all.Count) { $all=$fallback }
    if (!$h.restored -and $h.reason -ne 'interrupted') {
        $guard.until=[DateTime]::UtcNow.AddSeconds(36)
        if ($guard.until -gt $deadline) { $guard.until=$deadline }
        try {
            # Qt clips the last step at the top. If reversing it overshoots
            # the original position, the verified newest edge is our anchor.
            for ($i=$steps.Count-1; $i -ge 0; $i--) {
                # Long scans must leave time for the return trip too.
                $guard.repeat=if ($page.area -and $steps.Count -gt 4) { 12 } else { $steps[$i] }
                $next=Move-WxHistoryPage $packet $list $page 1 $guard
                if ($next.mark -ceq $first.mark) { $h.restored=$true; break }
                if ($next.mark -ceq $page.mark) { break }
                $page=$next
                if ($page.mark -ceq $latest) { break }
            }
            if (!$h.restored -and $seek -and (!$steps.Count -or $page.mark -ceq $latest)) {
                $remaining=$seek; $corrections=0; $distance=[double]::PositiveInfinity
                while ($true) {
                    $offset=if ($unit -gt 0 -and $page.area) { Get-WxHistoryOffset $page $first }
                    if ($null -ne $offset) {
                        # Prefer the nearest reachable wheel position over
                        # replaying an accelerated or partly clipped batch.
                        if ([Math]::Abs($offset) -le $unit/2 -or [Math]::Abs($offset) -ge $distance -or $corrections -ge 18) { break }
                        $distance=[Math]::Abs($offset)
                        $corrections++
                        $direction=[Math]::Sign($offset)
                        $guard.repeat=[Math]::Max(1,[Math]::Min(6,[int][Math]::Floor($distance/(2.5*$unit))))
                    } elseif ($remaining -gt 0 -and !$corrections) {
                        $direction=-1
                        $guard.repeat=[Math]::Min(12,$remaining)
                        $remaining-=$guard.repeat
                    } else { break }
                    $next=Move-WxHistoryPage $packet $list $page $direction $guard
                    if ($next.mark -ceq $first.mark) { $h.restored=$true; break }
                    if ($next.mark -ceq $page.mark) { break }
                    $page=$next
                }
            }
        } catch {
            if ($_.Exception.Message -eq 'scan-user') { $h.reason='interrupted' }
            elseif ($_.Exception.Message -notin 'scan-timeout','scan-scroll') { throw }
        }
    }
    Assert-WxSelected $packet

    # A separator labels subsequent bubbles across page boundaries. It never
    # consumes a slot or establishes a date cutoff.
    $messages=@(); $stamp=$null; $clipped=$false
    foreach ($row in $all) {
        if ($row.stamp) { $stamp=$row.stamp }
        elseif ($row.message) {
            if ($stamp) { $row.message.time=$stamp }
            if ($row.visible) { $h.visibleCount++ } else { $h.visibleCount=0 }
            $messages+=$row.message
        } elseif ($row.sticker -or $null -ne $row.videoDuration -or $row.kind -cin 'mmui::ChatTextItemView','mmui::ChatImageItemView') { $clipped=$true }
    }
    # The last scroll can add several rows beyond the cap. Keep the newest
    # suffix in chronological order, also respecting the native pipe budget.
    $keep=0; $length=0
    for ($i=$messages.Count-1; $i -ge 0 -and $keep -lt $h.maxMessages; $i--) {
        $length+=$messages[$i].text.Length
        if ($length -gt 120000) { $h.reason='size'; break }
        $keep++
    }
    if (!$keep) { $messages=@() }
    elseif ($keep -lt $messages.Count) { $messages=@($messages[($messages.Count-$keep)..($messages.Count-1)]) }
    $h.visibleCount=[Math]::Min($keep,$h.visibleCount)
    if ($h.reason -eq 'unverified') { $h.unverifiedReason=$unverifiedReason }
    if ($stoppedBeforeOlderPage -and $h.reason -eq 'unverified' -and $keep -gt 0 -and $packet.includeHistoryMedia) {
        $h.verifiedImageRange=$true
    }
    # Bound total payload inside the 2 MiB history pipe, alongside the text
    # and avatar budgets. Keep recent previews first, never discard messages.
    if ($packet.includeHistoryMedia) {
        $remaining=1024*1024
        for ($i=$messages.Count-1; $i -ge 0; $i--) {
            $m=$messages[$i]
            if (!$m.imagePreview) { continue }
            if ($m.imagePreview.Length -gt $remaining) {
                [void]$m.Remove('imagePreview'); [void]$m.Remove('imageKey')
            } else { $remaining-=$m.imagePreview.Length }
        }
    }
    $initial.messages=$messages
    $initial.truncated=$clipped -or $h.reason -ne 'start'
    $initial.history=$h
    return $initial
}
function Add-WxChatAvatars($result,$history) {
    # Share identical pixels, never assume all incoming rows have the same sender.
    $photos=[Collections.Generic.List[string]]::new()
    $remaining=if ($history) { 128*1024 } else { 40*1024 }
    for ($i=$result.messages.Count-1; $i -ge 0; $i--) {
        $m=$result.messages[$i]
        $url=$m.avatarPng
        [void]$m.Remove('avatarPng')
        if (!$url -or $url.Length -gt 10000 -or $m.direction -cnotin 'incoming','outgoing') { continue }
        $index=$photos.IndexOf($url)
        if ($index -lt 0) {
            if ($url.Length -gt $remaining) { continue }
            $remaining-=$url.Length
            $index=$photos.Count
            $photos.Add($url)
        }
        $m.avatarIndex=$index
    }
    if ($photos.Count) { $result.avatarPreviews=$photos.ToArray() }
}
# Qt can move the selected cell just outside the list when new messages
# reorder it. Only a passive read may use that cell, never a click or scan.
function Get-WxOpenRow($packet,$target) {
    $rows=(Get-WxPage $packet.window).rows
    $row=Find-WxTargetRow $rows $target
    if ($row) { return $row }
    if ($target.key -cnotmatch '#[A-F0-9]{64}$' -or $packet.rowKey -cne $target.key -or
        @($rows | Where-Object { $_.name -ceq $target.name -and $_.key -cne $target.key }).Count) {
        throw 'chat-target'
    }
    return Assert-WxSelected $packet -ReturnRow
}
# A passive refresh must never use Read-ChatWindow: even a visible-only
# manual read may restore a minimized window, navigate, or request focus.
function Read-WxOpenChat($packet) {
    $grant=$packet.window
    if ($grant.chatReadVersion -ne 1 -or $grant.history -ne $true -or !$packet.rowKey) { throw 'chat-permission' }
    $target=@{key=$packet.rowKey;name=$packet.recipient;context=$packet.rowContext}
    $row=Get-WxOpenRow $packet $target
    if (!$row) { throw 'chat-target' }
    $packet.rowKey=$row.key
    Assert-WxSelected $packet
    $list=Find-ChatTranscript (Get-SendRoot $grant) $grant.pid
    if (!$list) { throw 'chat-list' }
    $media=$packet.includeChatMedia
    if ($media) { $packet.includeChatMedia=$false }
    $before=Get-WxHistoryPage $packet $list
    Start-Sleep -Milliseconds 100
    if ($media) { $packet.includeChatMedia=$true }
    # Repeated passive polls of an unchanged viewport still verify every
    # message, but need not spend another second recording the same stickers.
    $stickerView=$null
    if ($media -and $packet.includeHistoryMedia -and ($before.rows | Where-Object { $_.sticker -and $_.message })) {
        $stickerView=Get-WechatNoticeKey 'sticker-view' $packet.rowKey $before.mark
    }
    $sample=$stickerView -and $stickerView -cne $packet.previousStickerView
    $page=Get-WxHistoryPage $packet $list -sampleStickers:$sample
    if ($page.mark -cne $before.mark -or $page.cutBottom) { throw 'chat-changed' }
    $messages=@(); $stamp=$null; $length=0
    foreach ($item in $page.rows) {
        if ($item.stamp) { $stamp=$item.stamp }
        if (!$item.message) { continue }
        if ($stamp) { $item.message.time=$stamp }
        $length+=$item.message.text.Length
        if ($length -gt 24000 -or $messages.Count -ge 40) { throw 'chat-changed' }
        $messages+=$item.message
    }
    Assert-WxHistoryList $packet $list
    $remaining=144*1024
    for ($i=$messages.Count-1; $i -ge 0; $i--) {
        foreach ($field in 'imagePreview','avatarPng') {
            if (!$messages[$i][$field]) { continue }
            $size=$messages[$i][$field].Length
            if ($size -gt $remaining) { [void]$messages[$i].Remove($field) } else { $remaining-=$size }
        }
    }
    $result=@{verified=$true;recipient=$packet.recipient;messages=$messages;fits=$page.fits}
    if ($stickerView) { $result.stickerView=$stickerView }
    # A complete bottom bubble alone doesn't prove that the user is at
    # the latest message. Recheck the selected row and its stable preview.
    if ($packet.includeLatestPage -and $messages.Count -and $page.rows[-1].message -and
        ($page.fits -or [Math]::Abs($page.area.Height-$page.rows[-1].bottom) -le 2) -and $row.preview) {
        $last=$messages[-1].text.Trim()
        if ($page.rows[-1].stickerPreview) { $last=$page.rows[-1].stickerPreview }
        # A Qt reply includes its quoted context, while the session row shows
        # only the reply. Keep the entire bubble for display and deduplication.
        if ($last -cmatch '\A([^\r\n]+)\r?\n引用 [^\r\n]{1,128} 的消息 : \S') {
            $last=$Matches[1].Trim()
        }
        $matchesPreview=$row.preview -ceq $last -or $row.preview.EndsWith(': '+$last,[StringComparison]::Ordinal)
        # Qt elides long text in the session list, including URLs cut mid-escape.
        # Only use a long, unique prefix for display. Keep the complete bubble.
        if (!$matchesPreview -and $page.rows[-1].kind -ceq 'mmui::ChatTextItemView' -and
            $row.preview.EndsWith('…',[StringComparison]::Ordinal)) {
            $prefix=$row.preview.Substring(0,$row.preview.Length-1)
            $sep=$prefix.IndexOf(': ',[StringComparison]::Ordinal)
            if ($sep -gt 0 -and $sep -le 128 -and !$last.StartsWith($prefix,[StringComparison]::Ordinal)) {
                $prefix=$prefix.Substring($sep+2)
            }
            $matchesPreview=$prefix.Length -ge 128 -and $last.Length -gt $prefix.Length -and
                $last.StartsWith($prefix,[StringComparison]::Ordinal) -and
                @($messages | Where-Object { $_.text.Trim().StartsWith($prefix,[StringComparison]::Ordinal) }).Count -eq 1
        }
        if ($last -and $matchesPreview) {
            $current=Get-WxOpenRow $packet $target
            if ($current -and $current.key -ceq $row.key -and $current.preview -ceq $row.preview -and
                $current.time -ceq $row.time) {
                Assert-WxHistoryList $packet $list
                $result.latestVerified=$true
                # The transcript groups bubbles under one time separator.
                # Preserve the separately verified session time for the list.
                if ($current.time -cmatch '\A(?:[01]?\d|2[0-3]):[0-5]\d\z') { $result.latestTime=$current.time }
            }
        }
    }
    return $result
}
function Read-ChatWindow($packet,[IntPtr]$returnTo=[IntPtr]::Zero) {
    # Leave headroom for serialization under the 125s native call timeout.
    $readDeadline=[DateTime]::UtcNow.AddSeconds(115)
    $grant=$packet.window; $recipient=$packet.recipient
    # ConvertFrom-Json can materialize a JSON integer as Int32 or Int64.
    if (!([object]::Equals($grant.chatReadVersion,1) -or [object]::Equals($grant.chatReadVersion,[long]1))) { throw 'chat-permission' }
    if ($recipient -isnot [string] -or [string]::IsNullOrWhiteSpace($recipient) -or $recipient.Length -gt 200 -or
        $recipient -match '[\p{Cc}\p{Zl}\p{Zp}\u202A-\u202E\u2066-\u2069]') { throw 'chat-name' }
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    $historyRead=$packet.rowKey -and $packet.action -ceq 'read-chat' -and
        [object]::Equals($grant.history,$true) -and [object]::Equals($packet.includeHistory,$true)
    if ($historyRead) { $initialInput=[WxWindow]::InputTick() }
    $photoSwitch=$packet.action -ceq 'open-image'
    if ($photoSwitch) {
        if (!$packet.rowKey -or [WxWindow]::GetForegroundWindow() -ne $handle) { throw 'chat-target' }
        $inputTick=[WxWindow]::InputTick()
    } else { Restore-WxReadWindow $grant $handle ([bool]$packet.rowKey) }
    if ($packet.rowKey) { Assert-WxTarget $packet $true }
    try { $root=Get-SendRoot $grant } catch { throw 'chat-foreground' }
    $search=$false
    try { $name=Get-ChatRecipient $root $grant.pid $recipient $true } catch {
        if ($packet.rowKey -or $_.Exception.Message -ne 'chat-target' -or $recipient -cnotin '文件传输助手','传输助手') { throw }
        $search=$true
    }
    if ($packet.rowKey -and $name -cne $recipient) { throw 'chat-target' }
    $oldIds=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    if ($search -or !(Test-RecipientTitle $root $grant.pid $name)) {
        $oldList=Find-ChatTranscript $root $grant.pid
        if ($oldList) {
            foreach ($bubble in (Get-ChatBubbles $oldList $grant.pid $true)) { [void]$oldIds.Add($bubble.id) }
        }
        if ($photoSwitch) {
            if ([WxWindow]::GetForegroundWindow() -ne $handle -or [WxWindow]::InputTick() -ne $inputTick) { throw 'scan-user' }
        } else {
            try { Enter-SendWindow $grant $true } catch { if ($_.Exception.Message -eq 'window-in-tray') { throw }; throw 'chat-foreground' }
        }
        if ($search) {
            try { $name=Open-SendRecipientFromSearch $grant $recipient $null } catch { throw 'chat-target' }
        } else {
            if (![string]::Equals((Get-ChatRecipient (Get-SendRoot $grant) $grant.pid $recipient $true),$name,[StringComparison]::Ordinal)) { throw 'chat-changed' }
            try { Open-SendRecipient $grant $name $packet.rowKey } catch { throw 'chat-target' }
        }
    }
    $deadline=[DateTime]::UtcNow.AddSeconds(3)
    if ($packet.rowKey) { Assert-WxSelected $packet }
    $previous=$null; $previousList=$null; $triedFocus=$false
    do {
        if ($photoSwitch -and ([WxWindow]::GetForegroundWindow() -ne $handle -or [WxWindow]::InputTick() -ne $inputTick)) { throw 'scan-user' }
        $root=Get-SendRoot $grant
        if (!(Test-RecipientTitle $root $grant.pid $name)) { throw 'chat-changed' }
        $list=Find-ChatTranscript $root $grant.pid
        if (!$list) {
            if ($grant.unified -and $packet.rowKey -and $packet.background -ne $true) {
                do {
                    Start-Sleep -Milliseconds 160
                    Assert-WxSelected $packet
                    $root=Get-SendRoot $grant
                    $list=Find-ChatTranscript $root $grant.pid
                } while (!$list -and [DateTime]::UtcNow -lt $deadline)
                if (!$list -and $grant.ocrFallback) { throw 'uia-missing' }
            }
            if (!$list) { throw 'chat-list' }
        }
        $rows=@(Get-ChatBubbles $list $grant.pid)
        $messages=@(); $ids=@(); $images=@(); $length=0; $truncated=$false; $stale=$false
        # Bound the result to the last visible message rows without changing the scroll position.
        for ($i=$rows.Count-1; $i -ge 0; $i--) {
            if ($oldIds.Contains($rows[$i].id)) { $stale=$true; break }
            $video=$null -ne $rows[$i].videoDuration
            $text=if ($video) { '[视频]' } elseif ($rows[$i].isSticker) { '[动画表情]' } elseif ($rows[$i].isImage) { '[图片]' } else { $rows[$i].element.Current.Name }
            if ([string]::IsNullOrWhiteSpace($text)) { continue }
            if ($messages.Count -ge 40) { $truncated=$true; break }
            if ($length+$text.Length -gt 12000) {
                $truncated=$true
                if ($messages.Count) { break }
                $end=12000
                if ([char]::IsHighSurrogate($text[$end-1])) { $end-- }
                $text=$text.Substring(0,$end)
            }
            $message=@{text=$text}
            if ($video) { $message.videoDuration=$rows[$i].videoDuration }
            if ($packet.rowKey) {
                $rect=$rows[$i].rect
                $side=[WxWindow]::BubbleDirection($handle,$rect.Left,$rect.Top,$rect.Right,$rect.Bottom)
                if (!$historyRead -and $side -ceq 'covered' -and !$triedFocus -and [WxWindow]::GetForegroundWindow() -ne $handle) {
                    # A refresh can start with Keepwork covering the current conversation.
                    # Focus only the verified transcript. The outer scope restores foreground.
                    Assert-WxSelected $packet
                    $triedFocus=$true
                    try { $list.SetFocus() } catch {}
                    $stale=$true
                    break
                }
                if ($side -cin 'incoming','outgoing') { $message.direction=$side }
                if (($rows[$i].isImage -or $rows[$i].isSticker -or $video) -and $message.direction -and $images.Count -lt 6 -and
                    [object]::Equals($grant.imagePreview,$true) -and [object]::Equals($packet.includeImagePreviews,$true)) {
                    $images+=@{index=$i;row=$rows[$i];message=$message}
                }
            }
            $messages=@($message) + $messages; $ids=@($rows[$i].id) + $ids; $length+=$text.Length
        }
        $root=Get-SendRoot $grant
        if (!(Test-RecipientTitle $root $grant.pid $name)) { throw 'chat-changed' }
        $checked=Find-ChatTranscript $root $grant.pid
        if (!$checked -or ![Windows.Automation.Automation]::Compare($list,$checked)) { throw 'chat-changed' }
        $result=@{verified=$true;recipient=$name;messages=$messages;truncated=$truncated}
        if (!$stale) {
            $signature=ConvertTo-Json -InputObject @($ids,$messages) -Depth 5 -Compress
            if ($previousList -and [Windows.Automation.Automation]::Compare($list,$previousList) -and
                [string]::Equals($previous,$signature,[StringComparison]::Ordinal)) {
                $verifiedRecipient=if ($search) { $name } else { $recipient }
                if (![string]::Equals((Get-ChatRecipient $root $grant.pid $verifiedRecipient $true),$name,[StringComparison]::Ordinal) -or
                    !(Test-RecipientTitle $root $grant.pid $name)) { throw 'chat-changed' }
                if (!(Resolve-Grant $grant)) { throw 'gone' }
                if ($packet.rowKey) { Assert-WxSelected $packet }
                if ($images.Count -and !($historyRead -and $packet.includeHistoryMedia)) { Add-ChatImagePreviews $packet $handle $list $images }
                if ($historyRead) {
                    # Opening a different row may briefly require the foreground.
                    # Give it back before the long scan, unless the user acted.
                    if ($returnTo -ne [IntPtr]::Zero -and $returnTo -ne $handle -and
                        [WxWindow]::GetForegroundWindow() -eq $handle -and $initialInput -eq [WxWindow]::InputTick()) {
                        [WxWindow]::ActivateWindow($returnTo,$handle)
                    }
                    $result=Read-WxHistory $packet $list $result $ids $readDeadline
                } elseif ($packet.includeChatMedia -eq $true) {
                    $page=Get-WxHistoryPage $packet $list
                    foreach ($item in $page.rows) {
                        if (!$item.message.avatarPng) { continue }
                        $index=[array]::IndexOf($ids,$item.id)
                        if ($index -lt 0) { continue }
                        $m=$messages[$index]
                        if ($m.text -ceq $item.message.text -and $m.videoDuration -ceq $item.message.videoDuration -and $m.direction -ceq $item.message.direction) {
                            $m.avatarPng=$item.message.avatarPng
                        }
                    }
                }
                if ($packet.includeChatMedia -eq $true) { Add-WxChatAvatars $result $historyRead }
                if ($historyRead -and $packet.includeHistoryMedia -eq $true) {
                    # A Qt cell can have a new runtime ID after directory scrolling.
                    # Return the actual verified key to the native session only.
                    $result.verifiedRowKey=$packet.rowKey
                }
                # No UI input. Keep this optional surface separate from text and reply context.
                if ($historyRead -and $packet.includeImageCache -eq $true -and $packet.includeHistoryMedia -eq $true -and
                    $packet.includeChatMedia -eq $true -and $packet.includeImagePreviews -eq $true -and
                    [object]::Equals($grant.imagePreview,$true) -and (Resolve-Grant $grant) -eq $handle) {
                    $photos=@($result.messages | Where-Object { $_.imagePreview -and $_.imageKey })
                    if ($photos.Count) {
                        $copy=[WxWindow]::OpenViewerCopy($handle,$grant.pid,[string[]]@($photos | ForEach-Object { $_.imagePreview }))
                        if ($copy -and $copy.Length -eq 2 -and (Resolve-Grant $grant) -eq $handle) {
                            $result.viewerCopy=@{key=$photos[[int]$copy[0]].imageKey;url=$copy[1]}
                        }
                    }
                }
                return $result
            }
            $previous=$signature; $previousList=$list
        } else { $previous=$null; $previousList=$null }
        Start-Sleep -Milliseconds 130
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'chat-changed'
}

`;
