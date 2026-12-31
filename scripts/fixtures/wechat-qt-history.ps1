# Synthetic transcript pages only. No UI Automation objects, user32 calls or real windows.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase,System.Drawing
class WxWindow {
    # Synthetic avatar slots keyed by absolute top coordinate.
    static [hashtable] $screen=@{}
    static [hashtable] $rendered=@{}
    static [Collections.ArrayList] $batches=[Collections.ArrayList]::new()
    static [object] $recycledItem
    static [string[]] $frames
    static [int] $samples
    static [int] $viewSamples
    static [int] $animatedViews
    static [string] HistoryImagePreview([IntPtr]$handle,[int]$left,[int]$top,[int]$right,[int]$bottom,[string]$side) {
        if ($handle -ne [IntPtr]7 -or $side -cne 'incoming') { throw 'unexpected preview' }
        # One sticker per view. A second capture starts a motion sample.
        [WxWindow]::viewSamples++
        if ([WxWindow]::viewSamples -eq 2) { [WxWindow]::animatedViews++ }
        $index=[WxWindow]::samples % [WxWindow]::frames.Length
        [WxWindow]::samples++
        return [WxWindow]::frames[$index]
    }
    static [string[]] HistoryBubbleSlots([IntPtr]$handle,[int[]]$rects,[string[]]$photos) {
        if ($handle -ne [IntPtr]7 -or $rects.Length -ne 4*$photos.Length) { throw 'unexpected slots' }
        [WxWindow]::viewSamples=0
        return @('incoming')*$photos.Length
    }
    static [string] BubbleDirection([IntPtr]$handle,[int]$left,[int]$top,[int]$right,[int]$bottom) {
        if ($handle -ne [IntPtr]7) { throw 'unexpected window' }
        if ([WxWindow]::screen.ContainsKey($top)) { return [WxWindow]::screen[$top] }
        return 'incoming'
    }
    static [string[]] HistoryBubbleDirections([IntPtr]$handle,[int[]]$rects) {
        if ($handle -ne [IntPtr]7 -or !$rects.Length -or $rects.Length%4) { throw 'unexpected batch' }
        [void][WxWindow]::batches.Add($rects.Clone())
        if ([WxWindow]::recycledItem) { [WxWindow]::recycledItem.Current.Name='Changed during rendering' }
        $sides=[string[]]::new($rects.Length/4)
        for ($i=0; $i -lt $rects.Length; $i+=4) {
            $sides[$i/4]=[WxWindow]::rendered[$rects[$i+1]]
        }
        return $sides
    }
}

# NATIVE_TEST_FUNCTIONS

# Keep the real parser for a separate test of synthetic Qt elements.
$parsePage=${function:Get-WxHistoryPage}

function Property-Is($property,$value) { return $value }
function Resolve-Grant($grant) { return [IntPtr]7 }
function Assert-WxHistoryList($packet,$list) { Assert-WxSelected $packet }
function New-WxHistoryGuard($packet,$list) {
    if ($script:scenario -ne 'history-motion') { return @{} }
    $inputGuard=[pscustomobject]@{}
    $inputGuard | Add-Member ScriptMethod Changed { return $false }
    return @{input=$inputGuard;until=[DateTime]::UtcNow.AddSeconds(90);repeat=1}
}
$script:selectedRecipient='Fixture chat'
function Assert-WxSelected($packet) {
    if ($packet.rowKey -cne 'fixture-key' -or $packet.recipient -cne $script:selectedRecipient -or $script:switched) {
        throw 'chat-changed'
    }
}
# 260 bubbles. The offset measures pixels from the newest edge.
function New-WheelPage([int]$offset,[int]$height,[int]$bubbleHeight=74) {
    $last=260-[int][Math]::Floor($offset/$bubbleHeight)
    $first=261-[int][Math]::Ceiling(($height+$offset)/$bubbleHeight)
    $rows=foreach ($n in $first..$last) {
        $top=$height+$offset-$bubbleHeight*(261-$n)
        $row=@{id="4.$n";kind='mmui::ChatTextItemView';top=$top;bottom=$top+$bubbleHeight}
        $row.sawTop=$top -ge 0
        $row.sawBottom=$row.bottom -le $height
        if ($row.sawTop -and $row.sawBottom) { $row.message=@{text="Message $n"} }
        else { $row.partial=@{text="Message $n"} }
        $row
    }
    return @{rows=$rows;mark="offset$offset";area=@{Height=$height};seekLatest=$true
        atTop=($offset -eq 260*$bubbleHeight-$height);cutBottom=($offset%$bubbleHeight -ne 0)}
}

# Layout is measured from the bottom. A fixture-only ordinal distinguishes
# independent pictures and identical messages without changing their text.
function New-MixedTranscript([int]$height,[int]$imageHeight,[int]$period,[double]$probe=37.5,[double]$extra=83.75) {
    $distance=0
    $cells=foreach ($n in 160..1) {
        $image=$n%$period -eq 0
        $size=if ($image) { $imageHeight-3*($n%3) } else { 47+17*($n%4) }
        $kind=if ($image) { 'mmui::ChatImageItemView' } else { 'mmui::ChatTextItemView' }
        $text=if ($image) { '[图片]' } elseif ($n%8 -in 2,3) { '重复' } else { "Message $n" }
        $side=if ($n%2) { 'incoming' } else { 'outgoing' }
        @{id="mixed.$n";kind=$kind;bottom=$distance;height=$size;message=@{text=$text;direction=$side;fixtureId=$n}}
        $distance+=$size
        if ($n%8 -eq 1) {
            @{id="time.$n";kind='mmui::ChatItemView';bottom=$distance;height=31;stamp=([datetime]::new(2026,1,2,8,0,0)).AddMinutes($n).ToString('HH:mm')}
            $distance+=31
        }
    }
    return @{cells=$cells; height=$height;max=$distance-$height;probe=$probe;extra=$extra}
}

function New-MixedPage($layout,[double]$offset) {
    $height=$layout.height
    $rows=@(foreach ($cell in $layout.cells) {
        $bottom=[int]($height+$offset-$cell.bottom)
        if ($bottom -le 0) { break }
        $top=$bottom-$cell.height
        if ($top -ge $height) { continue }
        $row=@{id=$cell.id;kind=$cell.kind;top=$top;bottom=$bottom}
        if ($cell.stamp) { $row.stamp=$cell.stamp }
        else {
            $row.sawTop=$top -ge 0
            $row.sawBottom=$bottom -le $height
            if ($row.sawTop -and $row.sawBottom) { $row.message=$cell.message.Clone() }
            else {
                $row.partial=$cell.message.Clone()
                if (!$row.sawTop -or $height-$top -lt 38) { $row.partial.Remove('direction') }
            }
        }
        $row
    })
    [Array]::Reverse($rows)
    return @{rows=$rows;mark="offset$offset";area=@{Height=$height};seekLatest=$true
        atTop=($offset -eq $layout.max);cutBottom=($rows[-1].bottom -gt $height)}
}
function Get-WxHistoryPage($packet,$list,[switch]$sampleStickers) {
    Assert-WxSelected $packet
    if ($script:scenario -eq 'history-motion') {
        $script:items=$script:pages[$script:position].items
        return & $parsePage @PSBoundParameters
    }
    if ($script:scenario -like 'empty-*') {
        if ($script:scenario -eq 'empty-delayed' -and $script:up) {
            $ready=New-Page 'loaded' @('a=Loaded later','b=Latest')
            $ready.seekLatest=$true
            $ready.fits=$true
            return $ready
        }
        return @{rows=@();mark='';seekLatest=$true}
    }
    if ($script:scenario -like 'mixed-*') { return New-MixedPage $script:pages $script:position }
    if ($script:scenario -eq 'distant') { return New-WheelPage (37*$script:position) 592 }
    if ($script:scenario -eq 'accelerated') { return New-WheelPage $script:position 415 }
    if ($script:scenario -like 'jump-*') {
        $state=$script:recovery
        if ($state.reads+$script:up+$script:down -gt 150) { throw 'unbounded recovery' }
        if ($script:transientFrame) {
            $script:transientFrame=$false
            return New-WheelPage ($script:position+336) 415 76
        }
        $page=New-WheelPage $script:position 415 $state.height
        if ($script:scenario -in 'jump-rebuild-repeat','jump-rebuild-images') {
            # At the 53-bubble boundary the viewport contains rows 207..213.
            # Keep their labels identical on both sides of the ID replacement.
            $images=$script:scenario -eq 'jump-rebuild-images'
            foreach ($row in $page.rows) {
                $index=[int]($row.id.Split('.')[-1])
                if ($index -lt 207 -or $index -gt 213) { continue }
                if ($images) { $row.kind='mmui::ChatImageItemView' }
                $body=if ($row.message) { $row.message } else { $row.partial }
                $body.text=if ($images) { '[图片]' } else { 'OK' }
            }
        }
        if ($state.generation) {
            # Reloading old records can replace all controls. On returning
            # to the verified screen, its layout is stable despite new IDs.
            if ($state.pending -and ($script:position -eq $state.boundary -or
                ($script:scenario -eq 'jump-drift' -and $script:position -lt $state.boundary))) {
                $state.pending=$false
                $state.returns++
            }
            foreach ($row in $page.rows) { $row.id="$($state.generation).$($row.id)" }
        }
        if (($state.pending -or ($state.jumped -and $script:scenario -eq 'jump-gap')) -and $script:position) {
            $page.mark="unverified-$script:position"
            foreach ($row in $page.rows) {
                $row.id="temporary.$($row.id)"
                if ($row.message) { $row.message.text='Unverified replacement' }
                if ($row.partial) { $row.partial.text='Unverified replacement' }
            }
        }
        return $page
    }
    # The real reader allocates fresh rows on every UI Automation pass.
    $snapshot=$script:pages[$script:position].Clone()
    $snapshot.rows=@(foreach ($row in $snapshot.rows) {
        $copy=$row.Clone()
        if ($row.message) { $copy.message=$row.message.Clone() }
        if ($row.partial) { $copy.partial=$row.partial.Clone() }
        $copy
    })
    return $snapshot
}
function Read-WxHistoryAgain($packet,$list,$page,$guard) {
    $script:recovery.reads++
    return Get-WxHistoryPage $packet $list
}
function Move-WxHistoryPage($packet,$list,$page,[int]$direction,$guard) {
    if ($script:scenario -like 'mixed-*') {
        if ($direction -eq -1) { $script:up++ } else { $script:down++ }
        # Fractional physical displacement, integer UI Automation rectangles.
        $step=$script:pages.probe+$script:pages.extra*($guard.repeat-1)
        $script:position=[Math]::Max(0.0,[Math]::Min([double]$script:pages.max,($script:position-$direction*$step)))
        return Get-WxHistoryPage $packet $list
    }
    if ($script:scenario -in 'distant','accelerated' -or $script:scenario -like 'jump-*') {
        if ($guard.repeat -lt 1) { throw 'invalid wheel count' }
        # Distant scrolls count fixed 37px ticks. In the small viewport,
        # a single tick moves 37px, three consecutive ticks move 205px.
        $step=$guard.repeat
        $max=504
        if ($script:scenario -ne 'distant') {
            $step=37+84*($guard.repeat-1)
            $max=260*74-415
        }
        if ($script:scenario -like 'jump-*') {
            $state=$script:recovery
            $max=260*$state.height-415
            if ($state.aborted) { throw 'moved after cancellation' }
            if ($direction -eq -1 -and $state.reload -and $script:position -eq $state.boundary) {
                # After 53 bubbles, the first attempt to load the older
                # block jumps three single ticks. Retrying from the restored
                # boundary works only with a single tick and a healthy list.
                if ($state.jumped -and $guard.repeat -eq 1 -and $script:scenario -ne 'jump-loop') {
                    if ($script:scenario -eq 'jump-rebuild-input') {
                        $state.aborted=$true
                        throw 'scan-user'
                    }
                    if ($script:scenario -eq 'jump-rebuild-switch') {
                        $state.aborted=$true
                        $script:switched=$true
                        throw 'chat-changed'
                    }
                    $state.resumed=$true
                } else {
                    $state.jumped=$true
                    $state.pending=$true
                    $state.generation++
                    $step=111
                }
            } elseif ($direction -eq -1 -and !$state.jumped -and $script:position -eq $state.boundary) {
                # The other cases lose continuity after 27 verified bubbles.
                $state.jumped=$true
                if ($script:scenario -eq 'jump-drift') {
                    # New ids and a 205px load jump. A 37px tick cannot
                    # return to the old offset (205 is not divisible by 37).
                    $state.generation++
                    $state.pending=$true
                    $step=205
                }
                elseif ($script:scenario -eq 'jump-transient') { $script:transientFrame=$true }
                elseif ($script:scenario -eq 'jump-stalled') { $step=0 }
                elseif ($script:scenario -in 'jump-large','jump-gap') { $step=947 }
                else { $step=541 }
            } elseif ($state.jumped -and $direction -eq -1) {
                $state.resumed=$true
            } elseif ($state.jumped -and !$state.resumed -and $guard.repeat -eq 1) {
                $state.rewinds++
                if ($state.rewinds -eq 2 -and $script:scenario -in 'jump-input','jump-switch') {
                    $state.aborted=$true
                    if ($script:scenario -eq 'jump-input') { throw 'scan-user' }
                    $script:switched=$true
                    throw 'chat-changed'
                }
            }
        }
        if ($direction -eq -1) {
            $script:up++
            $script:maxUpBatch=[Math]::Max($script:maxUpBatch,$guard.repeat)
        }
        elseif ($direction -eq 1) {
            $script:down++
            if (!$script:up) {
                $script:seekRequests++
                if ($script:position -gt 0 -and $script:position -lt $step) { $script:edgeClipped=$true }
            }
        } else { throw 'unexpected scroll direction' }
        $script:position=[Math]::Max(0,[Math]::Min($max,[int]($script:position-$direction*$step)))
        return Get-WxHistoryPage $packet $list
    }
    if ($direction -eq -1) {
        $script:up++
        if ($script:position -eq 1) {
            if ($script:scenario -eq 'interrupted') { throw 'scan-user' }
            if ($script:scenario -eq 'timeout') { throw 'scan-timeout' }
            if ($script:scenario -eq 'changed') { $script:switched=$true; throw 'chat-changed' }
        }
        if ($script:position+1 -lt $script:pages.Count) { $script:position++ }
    } elseif ($direction -eq 1) {
        $script:down++
        # When Qt clips a wheel event at the top, reversing it can skip the
        # original middle position and land directly at the newest edge.
        if ($script:scenario -eq 'overshoot' -and $script:position -eq 2) { $script:position=1 }
        if ($script:position -gt 0) { $script:position-- }
    } else { throw 'unexpected scroll direction' }
    $next=Get-WxHistoryPage $packet $list
    if ($direction -eq 1 -and $script:scenario -eq 'changed-after-restore') { $script:switched=$true }
    return $next
}

# Each page is ordered top to bottom. IDs prefixed with @ are time separators.
function New-Page([string]$mark,[string[]]$items) {
    $rows=@()
    foreach ($item in $items) {
        $id,$label=$item -split '=',2
        $row=@{id=$id;top=10+55*$rows.Count;bottom=65+55*$rows.Count}
        if ($id.StartsWith('@')) { $row.kind='mmui::ChatItemView'; $row.stamp=$label }
        elseif ($id.StartsWith('~')) { $row.kind='mmui::ChatVideoItemView' }
        else { $row.kind='mmui::ChatTextItemView'; $row.message=@{text=$label;direction='unknown'} }
        $rows+=$row
    }
    return @{rows=$rows;mark=$mark}
}

# The recycler allocated new controls. Four rows overlap after an
# upward scroll of 180px. Only the two middle bubbles are fully visible
# on both pages. The clipped bubbles must match the other page's text.
function New-RebuiltPages($variant) {
    $newer=New-Page 'newer' @('n0=Hidden','n1=First anchor','n2=Second anchor','n3=Third','n4=Fourth','n5=Newest')
    $older=New-Page 'older' @('o0=Older 1','o1=Older 2','o2=Older 3','o3=Older 4',
        'o4=Previously clipped','o5=First anchor','o6=Second anchor','o7=Hidden')
    $newer.area=@{Height=380}
    $older.area=@{Height=380}
    $older.atTop=$true
    $older.cutBottom=$true
    for ($i=0;$i -lt 6;$i++) {
        $row=$newer.rows[$i]
        $row.top=70*$i-40
        $row.bottom=$row.top+70
        $row.message.direction='incoming'
    }
    for ($i=0;$i -lt 8;$i++) {
        $row=$older.rows[$i]
        $row.top=if ($i -lt 4) { 35*$i } else { 140+70*($i-4) }
        $row.bottom=if ($i -lt 4) { 35*($i+1) } else { $row.top+70 }
        $row.message.direction='incoming'
    }
    $newer.rows[0].Remove('message')
    $newer.rows[0].partial=@{text='Previously clipped'}
    $newer.rows[0].sawTop=$false
    $newer.rows[0].sawBottom=$true
    $older.rows[7].Remove('message')
    $older.rows[7].partial=@{text='Third'}
    $older.rows[7].sawTop=$true
    $older.rows[7].sawBottom=$false
    switch ($variant) {
        'partial-rebuild' { $older.rows[5].id=$newer.rows[1].id }
        'repeat-only' {
            foreach ($row in $newer.rows[1,2]+$older.rows[5,6]) { $row.message.text='OK' }
        }
        { $_ -in 'image-only','single-text' } {
            $firstImage=if ($variant -eq 'image-only') { 1 } else { 2 }
            foreach ($i in $firstImage..2) {
                foreach ($row in $newer.rows[$i],$older.rows[$i+4]) {
                    $row.kind='mmui::ChatImageItemView'
                    $row.message.text='[图片]'
                }
            }
        }
        'direction-conflict' { $older.rows[6].message.direction='outgoing' }
        'shift-conflict' {
            foreach ($row in $older.rows[6,7]) { $row.top+=18; $row.bottom+=18 }
        }
    }
    return @($newer,$older)
}

# A 310px text bubble cannot fit in the 300px viewport. Its lower edge
# is present on the initial screen and the upper edge on the older screen.
function New-TallBubblePages($variant) {
    $newer=New-Page 'newer' @('t=Tall','n=Newest')
    $older=New-Page 'older' @('o=Oldest','t=Tall')
    $newer.area=@{Height=300}
    $older.area=@{Height=300}
    $newer.rows[0]=@{id='t';kind='mmui::ChatTextItemView';top=-100;bottom=210
        partial=@{text='Tall'};sawTop=$false;sawBottom=$true}
    $newer.rows[1].top=210
    $newer.rows[1].bottom=300
    $older.rows[0].top=0
    $older.rows[0].bottom=90
    $older.rows[1]=@{id='t';kind='mmui::ChatTextItemView';top=90;bottom=400
        partial=@{text='Tall'};sawTop=$true;sawBottom=$false}
    $older.atTop=$true
    $older.cutBottom=$true
    switch ($variant) {
        'changed-id' { $older.rows[1].id='replacement' }
        'changed-text' { $older.rows[1].partial.text='Other text' }
        'changed-height' { $older.rows[1].bottom+=25 }
        'disjoint-edges' {
            # Identical bubble but a jump skipped 30px between the two views.
            $newer.rows[0].top=-240
            $older.rows[1].bottom=540
        }
        'one-edge' {
            # A short movement exposes the bottom twice but never the top.
            $older.atTop=$false
            $older.rows=@(
                @{id='t';kind='mmui::ChatTextItemView';top=-50;bottom=260
                    partial=@{text='Tall'};sawTop=$false;sawBottom=$true}
                @{id='n';kind='mmui::ChatTextItemView';top=260;bottom=350
                    partial=@{text='Newest'};sawTop=$true;sawBottom=$false}
            )
        }
    }
    return @($newer,$older)
}

# Twelve consecutive screens with eight new bubbles per upward scroll.
# Adjacent pages also share timestamps and distinct bubbles with identical text.
function New-LongTranscript([int]$count) {
    $width=$count-11*8
    foreach ($p in 0..11) {
        $last=$count-8*$p
        $first=$last-$width+1
        $items=foreach ($n in $first..$last) {
            if ($n -eq 1) { '@day=2025年11月10日 08:30' }
            if ($n -eq 45) { '@later=2025年12月11日 14:20' }
            if ($n -eq 89) { '@today=11:00' }
            if ($n -in 9,10,89,90) { "$n=重复" } else { "$n=Message $n" }
        }
        $screen=New-Page "page$p" $items
        if ($count -lt 100 -and $p -eq 11) { $screen.atTop=$true }
        $screen
    }
    if ($count -ge 100) { New-Page 'must-not-reach' @('older=Unexpected scroll') }
}
function Invoke-HistoryCase($name,$screens,[int]$start=0) {
    $script:scenario=$name
    $script:pages=$screens
    $script:position=$start
    $script:up=0
    $script:down=0
    $script:seekRequests=0
    $script:maxUpBatch=0
    $script:edgeClipped=$false
    $script:transientFrame=$false
    $script:recovery=@{reads=0;rewinds=0;jumped=$false;resumed=$false;aborted=$false
        height=76;boundary=1677;reload=$false;generation=0;returns=0;pending=$false}
    if ($name -like 'jump-rebuild*' -or $name -eq 'jump-loop') {
        $script:recovery.height=78
        $script:recovery.boundary=3727
        $script:recovery.reload=$true
    }
    $script:switched=$false
    $packet=@{rowKey='fixture-key';recipient=$script:selectedRecipient;includeHistory=$true;window=@{pid=12;chatReadVersion=1;history=$true}}
    if ($name -eq 'overshoot') { $packet.includeHistoryPreview=$true }
    if ($script:scenario -in 'jump-gap','jump-loop','jump-rebuild-input') { $packet.includeHistoryMedia=$true }
    $list=@{id='fixture-transcript'}
    if ($name -eq 'history-motion') {
        $packet.action='read-chat'
        $packet.window.imagePreview=$packet.includeImagePreviews=$packet.includeChatMedia=$packet.includeHistoryMedia=$true
        $list=$script:motionList
    }
    $first=Get-WxHistoryPage $packet $list
    $visible=@(foreach($row in $first.rows) { if ($row.message) { $row.message.Clone() } })
    $ids=@(foreach($row in $first.rows) { if ($row.message) { $row.id } })
    if ($name -eq 'stale') { $ids[0]='replaced' }
    if ($name -eq 'direction-initial') {
        $visible[0].direction=''
        $visible[1].Remove('direction')
        $visible[2].Remove('direction')
    }
    if ($name -eq 'direction-initial-conflict') { $visible[0].direction='incoming' }
    if ($name -in 'unordered','direction-initial') { [array]::Reverse($ids); [array]::Reverse($visible) }
    $initial=@{verified=$true;messages=$visible;recipient=$packet.recipient;truncated=$false}
    $value=$null
    $failure=$null
    try { $value=Read-WxHistory $packet $list $initial $ids }
    catch { $failure=$_.Exception.Message }
    return @{value=$value;error=$failure;up=$script:up;down=$script:down;position=$script:position
        seekRequests=$script:seekRequests;edgeClipped=$script:edgeClipped;maxUpBatch=$script:maxUpBatch;recovery=$script:recovery}
}

$cases=@{}
# The passive reader has no mocks for moving, activating or opening a chat.
function Get-WxPage($grant) { return @{rows=@(@{key='fixture-key';name='Fixture chat';preview=$script:peekPreview;time='21:37'})} }
function Find-WxTargetRow($rows,$target) { if ($rows[0].key -ceq $target.key) { return $rows[0] } }
function Get-SendRoot($grant) { return 'root' }
function Find-ChatTranscript($root,$processId) { return 'transcript' }
$script:pages=@(New-Page 'visible' @('a=Previous','@time=21:37','b=From WeChat'))
$script:position=0
$peek=@{window=@{pid=12;history=$true;chatReadVersion=1};recipient='Fixture chat';rowKey='fixture-key'}
$cases.peek=Read-WxOpenChat $peek
$peek.includeLatestPage=$true
$script:pages[0].area=@{Height=$script:pages[0].rows[-1].bottom}
$script:peekPreview='Different latest message'
$cases.olderPeek=Read-WxOpenChat $peek
$script:peekPreview='From WeChat'
$cases.latestPeek=Read-WxOpenChat $peek
$longLink='https://example.invalid/path?q='+('a'*230)
$prefix=$longLink.Substring(0,136)
$script:pages[0].rows[-1].message.text=$longLink
$script:peekPreview='Member: '+$prefix+'…'
$cases.longGroupPeek=Read-WxOpenChat $peek
$script:peekPreview=$prefix+'…'
$cases.longDirectPeek=Read-WxOpenChat $peek
$script:peekPreview='Member: '+$prefix
$cases.missingEllipsisPeek=Read-WxOpenChat $peek
$script:peekPreview='Member: '+$prefix.Substring(0,24)+'…'
$cases.shortPrefixPeek=Read-WxOpenChat $peek
$script:peekPreview='Member: '+$prefix.Substring(0,135)+'Z…'
$cases.mismatchedPrefixPeek=Read-WxOpenChat $peek
$script:peekPreview='Member: '+$prefix+'…'
$script:pages[0].rows[0].message.text=$prefix+'different'
$cases.repeatedPrefixPeek=Read-WxOpenChat $peek
$script:pages[0].rows[0].message.text='Previous'
$script:peekPreview='Member: Done'
$script:pages[0].rows[-1].message.text="Done`r`n引用 Member 的消息 : Original"
$cases.quotedPeek=Read-WxOpenChat $peek
$script:pages[0].rows[-1].message.text="Done`nOrdinary second line"
$cases.multilinePeek=Read-WxOpenChat $peek
$script:pages[0].rows[-1].message.text="Different`n引用 Member 的消息 : Done"
$cases.unrelatedQuotePeek=Read-WxOpenChat $peek
$script:pages[0].rows[-1].message.text="Done`n引用 Member 的消息 : "
$cases.emptyQuotePeek=Read-WxOpenChat $peek
$script:peekPreview=$script:pages[0].rows[-1].message.text='[动画表情]'
$cases.stickerPeek=Read-WxOpenChat $peek
$script:pages[0].rows[-1].stickerPreview='[动画表情] 示例'
$script:peekPreview='[动画表情] 示例'
$cases.namedStickerPeek=Read-WxOpenChat $peek
$script:peekPreview='[动画表情] 另一张'
$cases.otherStickerPeek=Read-WxOpenChat $peek
$script:pages[0].cutBottom=$true
try { Read-WxOpenChat $peek | Out-Null } catch { $cases.clippedPeek=$_.Exception.Message }
$peek.recipient='Another chat'
try { Read-WxOpenChat $peek | Out-Null } catch { $cases.changedPeek=$_.Exception.Message }
$peek.window.history=$false
try { Read-WxOpenChat $peek | Out-Null } catch { $cases.deniedPeek=$_.Exception.Message }
$stamps=@{}
foreach ($label in '11:30','昨天 21:32','前天 00:00','星期三 下午 4:30','周四 09:30','星期五 11:00',
        '12月31日 星期三 09:00','2025年12月30日 23:59','撤回了一条消息','其他文字 08:30') {
    $stamps[$label]=Test-WxHistoryStamp $label
}
$cases.stamps=$stamps

# A regular bubble may be nothing but a date. Only a system time separator
# changes the interval. Other system notices and foreign controls are ignored.
function New-QtItem($index,$kind,$name,$processId=12,$top=($index*40+50),$height=36) {
    $item=[pscustomobject]@{id=$index;Current=@{
        ClassName="mmui::$kind";Name=$name;ProcessId=$processId;IsOffscreen=$false
        AutomationId='mock.chat_bubble_item_view';BoundingRectangle=[Windows.Rect]::new(10,$top,220,$height)
    }}
    $item | Add-Member ScriptMethod GetRuntimeId { return @(4,$this.id) }
    return $item
}
$script:items=@(
    New-QtItem 5 'ChatTextItemView' 'Foreign' 94
    New-QtItem 4 'ChatImageItemView' 'Image metadata'
    New-QtItem 3 'OtherControl' 'Unexpected'
    New-QtItem 2 'ChatTextItemView' '2025年12月30日 23:59'
    New-QtItem 1 'ChatItemView' '撤回了一条消息'
    New-QtItem 0 'ChatItemView' '昨天 23:40'
)
$list=[pscustomobject]@{Current=@{BoundingRectangle=[Windows.Rect]::new(0,50,240,300)}}
$list | Add-Member ScriptMethod FindAll {
    param($scope,$condition)
    if ($scope -ne 'Children' -or $condition -ne [Windows.Automation.ControlType]::ListItem) { throw 'unexpected query' }
    return $script:items
}
$packet=@{rowKey='fixture-key';recipient='Fixture chat';window=@{pid=12}}
$parsed=& $parsePage $packet $list
$cases.fits=Invoke-HistoryCase 'fits' @($parsed)
$cases.unordered=Invoke-HistoryCase 'unordered' @($parsed)
$script:items+=(New-QtItem 5 'ChatBubbleReferItemView' '动画表情' -height 52)
$script:items+=(New-QtItem 6 'ChatBubbleReferItemView' 'Other card')
$cases.stickers=Invoke-HistoryCase 'stickers' @((& $parsePage $packet $list))
$originalItems=$script:items[0..5]
$script:items=$originalItems+@(
    New-QtItem 5 'ChatBubbleReferItemView' '动画表情 [示例]' -height 52
    New-QtItem 6 'ChatBubbleReferItemView' '动画表情 [示例] other card'
)
$named=& $parsePage $packet $list
$cases.namedPreview=($named.rows | Where-Object { $_.sticker }).stickerPreview
$cases.namedStickers=Invoke-HistoryCase 'stickers' @($named)

# Exercise the real page parser, GIF encoder and overlap merger. Only the
# older views contain the sticker. The newest view supplies the reply context.
[WxWindow]::frames=@(foreach ($color in 'Red','Blue') {
    # A moving transparent sticker may have different crop dimensions.
    $bitmap=[Drawing.Bitmap]::new(132,$(if ($color -eq 'Red') { 132 } else { 128 }))
    $g=[Drawing.Graphics]::FromImage($bitmap)
    $stream=[IO.MemoryStream]::new()
    try {
        $g.Clear($color)
        $bitmap.Save($stream,[Drawing.Imaging.ImageFormat]::Jpeg)
        'data:image/jpeg;base64,'+[Convert]::ToBase64String($stream.ToArray())
    } finally { $stream.Dispose(); $g.Dispose(); $bitmap.Dispose() }
})
$script:motionList=$list
$motionPages=foreach ($start in 3,2,1) {
    @{items=@(foreach ($i in $start..($start+2)) {
        $top=50+100*($i-$start)
        if ($i -eq 2) { New-QtItem $i 'ChatBubbleReferItemView' '动画表情' -top $top -height 100 }
        else { New-QtItem $i 'ChatTextItemView' "Message $i" -top $top -height 100 }
    })}
}
$cases.motion=Invoke-HistoryCase 'history-motion' $motionPages
$cases.motion.animatedViews=[WxWindow]::animatedViews
$url=if ($cases.motion.value.messages) { $cases.motion.value.messages[1].imagePreview }
if ($url -clike 'data:image/gif;base64,*') {
    $stream=[IO.MemoryStream]::new([Convert]::FromBase64String($url.Split(',')[1]))
    $gif=[Drawing.Image]::FromStream($stream)
    try {
        $time=[Drawing.Imaging.FrameDimension]::Time
        $cases.motion.colors=@(for ($i=0;$i -lt $gif.GetFrameCount($time);$i++) {
            [void]$gif.SelectActiveFrame($time,$i)
            $pixel=$gif.GetPixel(10,10)
            if ($pixel.R -gt 220 -and $pixel.B -lt 30) { 'red' }
            elseif ($pixel.B -gt 220 -and $pixel.R -lt 30) { 'blue' }
        })
    } finally { $gif.Dispose(); $stream.Dispose() }
}
$script:items=@(
    New-QtItem 0 'ChatTextItemView' 'Before'
    New-QtItem 1 'ChatItemView' '04:59'
    New-QtItem 2 'ChatBubbleReferItemView' '视频 0:20' -height 52
    New-QtItem 4 'ChatTextItemView' 'After'
    New-QtItem 5 'ChatBubbleReferItemView' '视频 0:60'
    New-QtItem 6 'ChatBubbleReferItemView' '视频 0:20 other card'
)
$videoPage=& $parsePage $packet $list
$cases.videos=Invoke-HistoryCase 'videos' @($videoPage)
$script:items[2].Current.Name='视频 0:21'
$changed=& $parsePage $packet $list
$cases.durationChanged=$videoPage.mark -cne $changed.mark
$cases.videoOverlap=Get-WxHistoryOverlap @($videoPage.rows[2]) @($changed.rows[2])
$script:items[2].Current.AutomationId='some_other_view'
$cases.invalidVideo=Invoke-HistoryCase 'invalidVideo' @((& $parsePage $packet $list))
$script:items=$originalItems
$script:items+=(New-QtItem 6 'ChatVideoItemView' 'Not message text')
$video=& $parsePage $packet $list
$cases.videoAnchor=@($video.rows | Where-Object { $_.kind -eq 'mmui::ChatVideoItemView' })
# A blocked wheel with a bubble clipped by the bottom edge cannot prove
# that any of the fully visible bubbles belong to the newest viewport.
$script:items+=(New-QtItem 7 'ChatTextItemView' 'Clipped bottom')
[WxWindow]::screen=@{330='covered';10='covered'}
$clipped=& $parsePage $packet $list
$cases.cutBottom=Invoke-HistoryCase 'cutBottom' @($clipped)
$cases.bottomEdge=$clipped.rows[-1]
$script:items=@(New-QtItem 0 'ChatImageItemView' 'Private metadata')
$script:items[0].Current.BoundingRectangle=[Windows.Rect]::new(10,10,220,180)
$edgePage=& $parsePage $packet $list
$cases.topEdge=$edgePage.rows[0]
$cases.batchesBeforeCovered=[WxWindow]::batches.Count

# A screen can contain direct evidence, occluded rows and unreadable
# avatars at once. Two identical messages belong to different speakers.
$script:items=@(
    New-QtItem 0 'ChatTextItemView' 'Shared' -top 50 -height 55
    New-QtItem 1 'ChatImageItemView' 'Image metadata' -top 110 -height 55
    New-QtItem 2 'ChatTextItemView' 'Shared' -top 170 -height 55
    New-QtItem 3 'ChatTextItemView' 'No evidence' -top 230 -height 55
    New-QtItem 4 'ChatTextItemView' 'Still covered' -top 290 -height 55
)
[WxWindow]::screen=@{50='covered';110='covered';170='incoming';230='';290='covered'}
[WxWindow]::rendered=@{50='outgoing';110='incoming';170='outgoing';230='incoming';290=''}
$mixedPage=& $parsePage $packet $list
$cases.covered=@($mixedPage.rows | ForEach-Object { $_.message })
$cases.directionInitial=Invoke-HistoryCase 'direction-initial' @($mixedPage)
$cases.directionInitialConflict=Invoke-HistoryCase 'direction-initial-conflict' @($mixedPage)

# The avatar of a tall bubble is present only in the older viewport.
# Feed the real parser's two clipped rows through the history merger.
[WxWindow]::screen=@{140='covered'}
[WxWindow]::rendered=@{140='outgoing'}
$script:items=@(
    New-QtItem 1 'ChatTextItemView' 'Tall' -top -50 -height 310
    New-QtItem 2 'ChatTextItemView' 'Newest' -top 260 -height 90
)
$lower=& $parsePage $packet $list
$script:items=@(
    New-QtItem 0 'ChatTextItemView' 'Oldest' -top 50 -height 90
    New-QtItem 1 'ChatTextItemView' 'Tall' -top 140 -height 310
)
$upper=& $parsePage $packet $list
$cases.directionTall=Invoke-HistoryCase 'direction-tall' @($lower,$upper)
$cases.tallEdges=@($lower.rows[0].partial,$upper.rows[1].partial)
$cases.directionBatches=[WxWindow]::batches.ToArray()

# A single row can be recycled during rendering while adjacent rows
# remain stable. Only a complete avatar slot is eligible for a recheck.
$script:items=@(
    New-QtItem 0 'ChatTextItemView' 'Before rendering' -top 50 -height 55
    New-QtItem 1 'ChatTextItemView' 'Complete' -top 110 -height 38
    New-QtItem 2 'ChatTextItemView' 'Too short' -top 170 -height 37
)
[WxWindow]::screen=@{50='covered';110='covered';170='covered'}
[WxWindow]::rendered=@{50='incoming';110='outgoing';170='outgoing'}
[WxWindow]::recycledItem=$script:items[0]
$recheck=& $parsePage $packet $list
[WxWindow]::recycledItem=$null
$cases.recycledSlots=@($recheck.rows | ForEach-Object { $_.message })
$cases.recheckedRects=[WxWindow]::batches[-1]

# Directions can become readable during the next wheel step. Keep
# identity by row, including when adjacent messages repeat verbatim.
$newer=New-Page 'newer' @('a=Repeated','b=Repeated','c=Newest')
$older=New-Page 'older' @('o=Oldest','a=Repeated','b=Repeated')
$older.atTop=$true
foreach ($row in $newer.rows) { $row.message.Remove('direction') }
$older.rows[0].message.direction='outgoing'
$older.rows[1].message.direction='incoming'
$older.rows[2].message.direction='outgoing'
$cases.directionOverlap=Invoke-HistoryCase 'direction-overlap' @($newer,$older)
$newer.rows[1].message.direction='incoming'
$cases.directionOverlapConflict=Invoke-HistoryCase 'direction-overlap-conflict' @($newer,$older)

# An unclassified middle view must not erase an earlier contradiction.
$triple=@(
    New-Page 'latest' @('a=Shared','n=Newest')
    New-Page 'middle' @('m=Middle','a=Shared')
    New-Page 'older' @('o=Oldest','m=Middle','a=Shared')
)
$triple[2].atTop=$true
foreach ($screen in $triple) { foreach ($row in $screen.rows) { $row.message.Remove('direction') } }
$triple[0].rows[0].message.direction='incoming'
$triple[2].rows[1].message.direction='outgoing'
$triple[2].rows[2].message.direction='outgoing'
$cases.directionTripleConflict=Invoke-HistoryCase 'direction-triple-conflict' $triple
$dated=@(
    New-Page 'latest' @('4=重复','5=重复','@today=11:00','6=今天')
    New-Page 'middle' @('2=前天第二条','@yesterday=昨天 19:00','3=昨天第一条','4=重复','5=重复')
    New-Page 'older' @('@old=2025年12月30日 23:59','0=旧消息','@first=2025年12月31日 00:00','1=前天第一条','2=前天第二条','@yesterday=昨天 19:00')
    New-Page 'oldest' @('@early=2025年11月20日 18:00','early=更早','@old=2025年12月30日 23:59','0=旧消息')
)
$dated[-1].atTop=$true
$cases.dated=Invoke-HistoryCase 'dated' $dated
foreach ($count in 99,100,102) {
    $name="count$count"
    $cases[$name]=Invoke-HistoryCase $name @(New-LongTranscript $count)
}
$scrolled=@(New-LongTranscript 102)
foreach ($page in $scrolled) { $page.seekLatest=$true }
$cases.scrolled=Invoke-HistoryCase 'scrolled' $scrolled 3
$cases.empty=Invoke-HistoryCase 'empty-stable' @()
$cases.delayed=Invoke-HistoryCase 'empty-delayed' @()
$cases.drift=Invoke-HistoryCase 'jump-drift' @()
$anchor=(New-Page 'anchor' @('a=A','b=B')).rows
$verified=(New-Page 'verified' @('1=X','2=A','3=B','4=Y')).rows
$cases.anchors=@{
    unique=Find-WxHistoryAnchor $anchor $verified
    # PowerShell 5.1 serializes empty pipeline results as {} inside a hash.
    ambiguousRejected=$null -eq (Find-WxHistoryAnchor $anchor ($verified+$verified))
    repeatedRejected=$null -eq (Find-WxHistoryAnchor @($anchor[0],$anchor[0]) @($anchor[0],$anchor[0]))
}
$verified[2].bottom+=5
$cases.anchors.resized=Find-WxHistoryAnchor $anchor $verified
$verified[2].bottom-=5
$verified[1].message.direction='incoming'
$anchor[0].message.direction='outgoing'
$cases.anchors.conflict=Find-WxHistoryAnchor $anchor $verified
$cases.distant=Invoke-HistoryCase 'distant' @() 293
$cases.accelerated=Invoke-HistoryCase 'accelerated' @()
foreach ($scenario in 'jump-transient','jump-stalled','jump-recover','jump-large','jump-rebuild','jump-loop',
        'jump-gap','jump-input','jump-switch','jump-rebuild-input','jump-rebuild-switch',
        'jump-rebuild-repeat','jump-rebuild-images') {
    $cases[$scenario]=Invoke-HistoryCase $scenario @()
}
$script:selectedRecipient='模拟讨论组 (12)'
$cases.otherRecipient=Invoke-HistoryCase 'jump-recover' @()
$script:selectedRecipient='Fixture chat'
$cases['mixed-310']=Invoke-HistoryCase 'mixed-310' (New-MixedTranscript 310 280 3)
$cases['mixed-415']=Invoke-HistoryCase 'mixed-415' (New-MixedTranscript 415 370 2) 743
$cases['mixed-600']=Invoke-HistoryCase 'mixed-600' (New-MixedTranscript 600 525 5)
$cases['mixed-820']=Invoke-HistoryCase 'mixed-820' (New-MixedTranscript 820 770 4) 1497
$bridge=@(
    New-Page 'new' @('~3','~4','a=A','b=B')
    New-Page 'unsupported' @('~1','~2','~3','~4')
    New-Page 'old' @('x=X','y=Y','~1','~2')
)
$bridge[-1].atTop=$true
$cases.bridge=Invoke-HistoryCase 'bridge' $bridge
foreach ($variant in 'rebuilt','partial-rebuild','repeat-only','image-only','single-text','direction-conflict','shift-conflict') {
    $cases[$variant]=Invoke-HistoryCase $variant (New-RebuiltPages $variant)
}
foreach ($variant in 'both-edges','changed-id','changed-text','changed-height','one-edge','disjoint-edges') {
    $cases[$variant]=Invoke-HistoryCase $variant (New-TallBubblePages $variant)
}
$short=@($scrolled[0..2])
$short[-1].atTop=$true
$originalOut=[Console]::Out
$frames=New-Object IO.StringWriter
try {
    [Console]::SetOut($frames)
    $cases.overshoot=Invoke-HistoryCase 'overshoot' $short 1
} finally { [Console]::SetOut($originalOut) }
$cases.preview=$frames.ToString().Trim()
$plain=New-Page 'undated' @('u1=没有时间条','u2=早期消息','u3=最近消息')
$plain.fits=$true
$cases.undated=Invoke-HistoryCase 'undated' @($plain)
$last=New-Page 'last' @('a=A','b=B','c=C','d=D')
$earlier=New-Page 'earlier' @('y=Y','z=Z','a=A','b=B')
$gap=New-Page 'gap' @('r=R','s=S','t=T','u=U')
$cases.gap=Invoke-HistoryCase 'gap' @($last,$gap)
$recycled=New-Page 'recycled' @('y=Y','z=Z','a=Different text','b=B')
$cases.recycled=Invoke-HistoryCase 'recycled' @($last,$recycled)
$cases.blocked=Invoke-HistoryCase 'blocked' @($last)
foreach ($scenario in 'interrupted','changed','changed-after-restore','timeout','stale') {
    $cases[$scenario]=Invoke-HistoryCase $scenario @($last,$earlier)
}
# Repeatable combinations of different image densities, wheel responses,
# viewport sizes, recipients and initial positions. Return ordinals only.
$cases.matrix=@(foreach ($i in 0..35) {
    $script:selectedRecipient="模拟会话 $i"
    $height=250+(173*$i)%911
    $imageHeight=150+(211*$i)%685
    $period=2+$i%7
    $offset=if ($i%3 -eq 0) { 0 } else { 51+($i*457)%3600 }
    $probe=@(24,37.5,51.25,46)[$i%4]
    $extra=@(52,83.75,115,96)[$i%4]
    $layout=New-MixedTranscript $height $imageHeight $period $probe $extra
    $item=Invoke-HistoryCase "mixed-$i" $layout $offset
    @{index=$i;error=$item.error;history=$item.value.history;probe=$probe;delta=[Math]::Abs($item.position-$offset)
      ids=@($item.value.messages | ForEach-Object { $_.fixtureId })}
})
ConvertTo-Json -InputObject $cases -Depth 10 -Compress
