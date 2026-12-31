// Run the shipped Windows script against synthetic images. No desktop, Tencent
// process, user clipboard or live messages are accessed by these fixtures.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {execFileSync} = require('node:child_process');
const ts = require('typescript');

require.extensions['.ts'] = (mod, file) => mod._compile(ts.transpileModule(fs.readFileSync(file, 'utf8'), {
    compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022},
}).outputText, file);
const {wechatWindowScript:script} = require('../src/core/wechatWindowScript.ts');
const prelude = script.slice(0,script.lastIndexOf('\ntry {'));
const windows = {skip:process.platform !== 'win32'};
function run(body) {
    const bootstrap = '[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);' +
        '[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);& ([ScriptBlock]::Create([Console]::In.ReadToEnd()))';
    return JSON.parse(execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',bootstrap],
        {input:body,encoding:'utf8',timeout:45000,windowsHide:true}).trim());
}

test('UIA-only diagnostic exits before visual sessions and refuses both recognition engines', windows, () => {
    const read=prelude.slice(prelude.indexOf('function Read-Window('));
    const guard=read.indexOf('if (!$list -and $request.uiaOnly -eq $true)');
    assert.ok(guard>=0 && guard<read.indexOf('Read-VisualSessions $grant'));
    const result=run(prelude+String.raw`
$request=@{uiaOnly=$true}
function Read-BundledVisualWords { throw 'unexpected-bundled-ocr' }
$errors=@(foreach($offer in @($false,$true)) {
    $request.offerOcrInbox=$offer
    $image=[Drawing.Bitmap]::new(4,4)
    try { Read-VisualWords $image;throw 'unexpected recognition' }
    catch { $_.Exception.Message }
})
ConvertTo-Json -InputObject $errors -Compress
`);
    assert.deepEqual(result,['uia-only','uia-only']);
});

test('OCR grant checks run before any chat action and distinguish a closed window from an account mismatch', windows, () => {
    const runRequest = body => run(prelude + body + script.slice(prelude.length));
    const request = "$request=@{action='read';window=@{ocrInboxVersion=1;chatReadVersion=1;ocrAvatar='avatar'}}\n";
    assert.equal(runRequest(request).code,'ocr-account');
    assert.equal(runRequest(request+"$request.window.ocrAccount='fixture'\nfunction Resolve-Grant { return }\n").code,'ocr-window');
    const denied = runRequest(request+"$request.action='send';$request.window.ocrAccount='fixture';$request.window.sendMode='confirm'\n");
    assert.equal(denied.value.state,'not_sent');
});

test('account checks use the avatar center on Windows 4.2 and older sidebars, even before a conversation is selected', windows, () => {
    const result=run(prelude+String.raw`
$screen=[Drawing.Bitmap]::new(855,641)
$g=[Drawing.Graphics]::FromImage($screen)
$g.Clear([Drawing.Color]::WhiteSmoke)
if ([WxWindow]::InboxHasContent($screen)) { throw 'blank frame accepted' }
$g.FillRectangle([Drawing.Brushes]::LightGray,0,0,61,641)
$g.FillRectangle([Drawing.Brushes]::White,74,44,178,26)
$g.FillRectangle([Drawing.Brushes]::Silver,301,33,1,608)
$edge=[WxWindow]::InboxEdge($screen)
if (![WxWindow]::InboxHasContent($screen)) { throw 'painted frame rejected' }
$blank=[WxWindow]::OwnAvatarY($screen)
$g.FillRectangle([Drawing.Brushes]::Brown,13,43,36,36)
$center=[WxWindow]::OwnAvatarY($screen)
$first=[WxWindow]::OwnAvatar($screen)
$g.FillRectangle([Drawing.Brushes]::LightGray,0,0,61,641)
$g.FillRectangle([Drawing.Brushes]::Brown,13,28,36,36)
$old=[WxWindow]::OwnAvatarY($screen)
$same=$first -and $first -ceq [WxWindow]::OwnAvatar($screen)
$g.FillRectangle([Drawing.Brushes]::WhiteSmoke,74,44,178,26)
$missing=[WxWindow]::InboxEdge($screen)
$g.Dispose();$screen.Dispose()
@{edge=$edge;blank=$blank;center=$center;old=$old;same=$same;missing=$missing}|ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{edge:301,blank:0,center:61,old:46,same:true,missing:0});
});

test('a covered client retries only after focus verification and never retries protected windows', windows,()=>{
    const read=script.match(/^function Get-InboxBitmap\(.*?^\}/ms)[0].replaceAll('[WxWindow]', '[BitmapFixture]');
    const result=run(prelude+'\n'+read+String.raw`
Add-Type -ReferencedAssemblies System.Drawing.dll -TypeDefinition @'
public class BitmapFixture {
    public static string InboxCaptureError="ocr-covered";
    public static bool InboxNeedsForeground=true;
    public static int Captures=0;
    public static System.Drawing.Bitmap InboxBitmap(System.IntPtr h, int pid, bool popup){
        Captures++;
        if(h.ToInt32()!=10 || pid!=12 || popup)throw new System.Exception("wrong window");
        return Captures==2 ? new System.Drawing.Bitmap(855,641) : null;
    }
    public static string OwnAvatar(object b){return "avatar";}
}
'@
$request=@{action='select'}
$script:focus=0
function Enter-InboxWindow($guard,$focus) { if (!$focus) {throw 'focus missing'};$script:focus++;$guard.strict=$true }
function Assert-InboxGuard {}
$guard=@{hwnd=[IntPtr]10;grant=@{pid=12};strict=$false}
$picture=Get-InboxBitmap $guard $true
$picture.Dispose()
if (!$guard.visibleClient) { throw 'lost visible capture requirement' }
$guard.strict=$false
[BitmapFixture]::InboxCaptureError='ocr-protected'
try { $null=Get-InboxBitmap $guard $true;throw 'accepted' }
catch { if ($_.Exception.Message -ne 'ocr-protected') {throw} }
@{captures=[BitmapFixture]::Captures;focus=$script:focus} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{captures:3,focus:1});
});

test('manual identification explains blank or invalid IDs without submitting the local form',windows,()=>{
    const result=run(prelude+String.raw`
@{empty=Get-InboxAccountHint '  ';number=Get-InboxAccountHint '12345678901';
  label=Get-InboxAccountHint '微信号：wxid_test';valid=Get-InboxAccountHint ' wxid_test '} | ConvertTo-Json -Compress
`);
    assert.match(result.empty,/不能留空/);
    assert.match(result.number,/手机号/);
    assert.match(result.label,/前缀/);
    assert.equal(result.valid,'');
});

test('the final post-dialog read ignores form input but rejects a changed window without reusing the relaxed guard',windows,()=>{
    const result=run(prelude+String.raw`
function Start-Sleep {}
$script:handle=[IntPtr]4
function Resolve-Grant {return $script:handle}
function Get-InboxBitmap($guard,$identify) {
    if (!$identify -or !$guard.confirmedView -or $guard.strict) { throw 'old guard' }
    if ($script:changed) { $script:handle=[IntPtr]5 }
    return [Drawing.Bitmap]::new(2,2)
}
$guard=@{hwnd=[IntPtr]4;grant=@{pid=2};strict=$true;tick=7;interrupted=$false}
$image=Get-ConfirmedInboxBitmap $guard
$image.Dispose()
$script:changed=$true
try { $null=Get-ConfirmedInboxBitmap $guard;throw 'changed window accepted' }
catch {if ($_.Exception.Message -ne 'gone') {throw}}
@{strict=$guard.strict;tick=$guard.tick;relaxed=!!$guard.confirmedView} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{strict:true,tick:7,relaxed:false});
});

test('consent waits for stable input and reports connection instructions when interrupted',windows,()=>{
    const wait=script.match(/^function Wait-InboxConsentIdle .*?^\}/ms)[0]
        .replaceAll('[WxWindow+DraftPalette]', '[InputFixture]').replaceAll('[WxWindow]', '[InputFixture]');
    const check=run(prelude+'\n'+wait+String.raw`
Add-Type -TypeDefinition @'
public class InputFixture {
    public static int Count;
    public static bool Moving;
    public static int InputTick(){return Moving || Count<4 ? ++Count : 4;}
    public static bool Quiet(){return true;}
}
'@
function Start-Sleep { $script:waits++ }
$script:waits=0
Wait-InboxConsentIdle
if ($script:waits -ne 8) {throw 'unexpected idle time'}
$request=@{action='select';offerOcrInbox=$true}
function Select-Grant { [InputFixture]::Moving=$true;Wait-InboxConsentIdle }
`+script.slice(prelude.length));
    assert.equal(check.ok,false);
    assert.match(check.error,/连接微信/);
    assert.doesNotMatch(check.error,/读取可见消息/);
});

test('a deferred account check never restores a window or switches tabs',windows,()=>{
    const read=script.match(/^function Read-Window\(.*?^\}/ms)[0]
        .replaceAll('[WxWindow]', '[VisibleFixture]')
        .replaceAll('[Windows.Automation.AutomationElement]', '[VisibleFixture]');
    const result=run(prelude+'\n'+read+String.raw`
class VisibleFixture {
    static [bool]$Hidden
    static [bool]$Minimized
    static [bool] IsWindowVisible([int]$h) {return ![VisibleFixture]::Hidden}
    static [bool] IsIconic([int]$h) {return [VisibleFixture]::Minimized}
    static [string] ClassName([int]$h) {return 'fixture'}
    static [object] FromHandle([int]$h) {return @{Current=@{ProcessId=7}}}
}
function Resolve-Grant { 1 }
function Restore-WxReadWindow { throw 'unexpected wake' }
function Restore-WxChatTab { throw 'unexpected tab switch' }
function Find-SessionList { if ($case -eq 'ready') { @{Current=@{ProcessId=7}} } }
function Get-WxPage { @{rows=@(@{name='fixture'})} }
$request=@{visibleOnly=$true}
$results=foreach ($case in 'hidden','minimized','no-list','ready') {
    [VisibleFixture]::Hidden=$case -eq 'hidden'
    [VisibleFixture]::Minimized=$case -eq 'minimized'
    Read-Window @{pid=7;unified=$true} $true
}
ConvertTo-Json -InputObject $results -Depth 4 -Compress
`);
    assert.match(result[0].status,/还原/);
    assert.match(result[1].status,/还原/);
    assert.equal(result[2].uiaUnavailable,true);
    assert.equal(result[3].status,'已连接');
    assert.equal(result[3].rows[0].name,'fixture');
});

test('the bundled OCR recognizes a synthetic conversation strip including rows below the old five-row limit', {
    skip: process.platform !== 'win32' || Number(require('node:os').release().split('.')[2]) < 17763,
}, () => {
    const dir = path.resolve(__dirname,'../apps/mcp-rust/crates/keepwork-mcp/src/personas/ocr').replaceAll("'","''");
    const actual=run(prelude+String.raw`
. '${dir}/recognize.ps1' '${dir}/ch_PP-OCRv4_rec_winml.onnx'
$request=@{window=@{ocrInboxVersion=1}}
function Assert-InboxGuard {}
function Get-InboxBitmap { return $screen.Clone() }
$screen=[Drawing.Bitmap]::new(950,628)
$g=[Drawing.Graphics]::FromImage($screen)
$g.Clear([Drawing.Color]::White)
$g.FillRectangle([Drawing.Brushes]::Gray,0,0,60,628)
$g.FillRectangle([Drawing.Brushes]::Brown,14,28,36,36)
$g.FillRectangle([Drawing.Brushes]::WhiteSmoke,60,32,270,596)
$g.FillRectangle([Drawing.Brushes]::White,73,43,195,26)
$font=[Drawing.Font]::new('Microsoft YaHei',11)
foreach ($i in 0..7) {
    $m=65*$i
    $g.FillRectangle([Drawing.Brushes]::Blue,72,(94+$m),36,36)
    $g.DrawString('测试联系人',$font,[Drawing.Brushes]::Black,117,(91+$m))
    $g.DrawString('12:30',$font,[Drawing.Brushes]::Black,275,(91+$m))
    $g.DrawString('测试消息',$font,[Drawing.Brushes]::DimGray,117,(114+$m))
}
$g.FillEllipse([Drawing.Brushes]::Red,100,89,16,16)
$font.Dispose(); $g.Dispose()
$page=Get-InboxPage @{}
$cached=Read-InboxDirectory @{} @{action='read';windowStamp=$page.stamp}
@{account=!![WxWindow]::OwnAvatar($screen);count=$page.entries.Count;first=$page.entries[0].row;
    last=$page.entries[-1].row;cached=$cached.unchanged} | ConvertTo-Json -Depth 4 -Compress
$screen.Dispose()
`);
    assert.equal(actual.account,true);
    assert.equal(actual.count,8);
    assert.equal(actual.first.name,'测试联系人');
    assert.equal(actual.first.unread,1);
    assert.equal(actual.last.time,'12:30');
    assert.equal(actual.last.preview,'测试消息');
    assert.equal(actual.cached,true);
});

test('two scale reads identify a labeled ID with or without the Qt profile shadow', {
    skip: process.platform !== 'win32' || Number(require('node:os').release().split('.')[2]) < 17763,
}, () => {
    const dir = path.resolve(__dirname,'../apps/mcp-rust/crates/keepwork-mcp/src/personas/ocr').replaceAll("'","''");
    const actual=run(prelude+String.raw`
. '${dir}/recognize.ps1' '${dir}/ch_PP-OCRv4_rec_winml.onnx'
$request=@{offerOcrInbox=$true}
$font=[Drawing.Font]::new('Microsoft YaHei',9)
$ids=@(foreach ($pad in 0,24) {
    $card=[Drawing.Bitmap]::new((280+2*$pad),(272+2*$pad))
    $g=[Drawing.Graphics]::FromImage($card)
    $g.Clear([Drawing.Color]::WhiteSmoke)
    $g.FillRectangle([Drawing.Brushes]::Blue,(24+$pad),(22+$pad),60,60)
    $g.DrawString('测试昵称',$font,[Drawing.Brushes]::Black,(97+$pad),(26+$pad))
    $g.DrawString('微信号：abcdefghi',$font,[Drawing.Brushes]::DimGray,(97+$pad),(50+$pad))
    $g.DrawString('地区：上海',$font,[Drawing.Brushes]::DimGray,(97+$pad),(68+$pad))
    $g.Dispose()
    Read-InboxProfileId $card
    $card.Dispose()
})
$font.Dispose()
ConvertTo-Json -InputObject $ids -Compress
`);
    assert.deepEqual(actual,['abcdefghi','abcdefghi']);
});

test('a 4.2 light chat has gray and green bubbles, a verified read boundary, and no send permission', windows, () => {
    const result=run(prelude+String.raw`
$screen=[Drawing.Bitmap]::new(855,641)
$g=[Drawing.Graphics]::FromImage($screen)
$g.Clear([Drawing.Color]::White)
$g.FillRectangle([Drawing.Brushes]::Gray,0,0,60,641)
$g.FillRectangle([Drawing.Brushes]::Brown,14,43,36,36)
$g.FillRectangle([Drawing.Brushes]::WhiteSmoke,60,32,241,609)
$g.FillRectangle([Drawing.Brushes]::White,73,43,174,26)
$g.FillRectangle([Drawing.Brushes]::SeaGreen,61,81,240,65)
$g.FillRectangle([Drawing.Brushes]::Blue,72,94,36,36)
$g.FillRectangle([Drawing.Brushes]::Blue,321,120,36,36)
$g.FillRectangle([Drawing.Brushes]::Brown,795,176,36,36)
$gray=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(237,237,239))
$green=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(158,242,154))
$g.FillRectangle($gray,371,120,152,36)
$g.FillRectangle($green,520,176,258,36)
$g.FillRectangle([Drawing.Brushes]::Black,539,187,24,14)
$g.FillEllipse([Drawing.Brushes]::Orange,565,184,19,19)
$g.FillRectangle($gray,309,496,532,2)
$g.FillRectangle([Drawing.Brushes]::DimGray,323,598,22,8)
$g.Dispose();$gray.Dispose();$green.Dispose()
$anchor=([WxWindow]::InboxRows($screen,62,80,301))[0].Anchor
$frame=[WxWindow]::InspectInbox($screen,$anchor,$false,$true,$true)
$receipt=[WxWindow]::InspectInbox($screen,$anchor,$false,$true)
if ($receipt.Bubbles | Where-Object { $_.Direction -eq 'out' -and $_.Image }) { throw 'mixed media as receipt' }
Clear-InboxImages $receipt
$send=[WxWindow]::InspectInbox($screen,$anchor,$false,$false)
@{directions=@($frame.Bubbles.Direction);images=@($frame.Bubbles | Where-Object {$_.Image}).Count;
  top=$frame.EditorTop;send=$send.SendReady;empty=$send.Empty;sendTop=$send.EditorTop} | ConvertTo-Json -Compress
Clear-InboxImages $frame
$screen.Dispose()
`);
    assert.deepEqual(result,{directions:['in','out'],images:2,top:497,send:false,empty:false,sendTop:0});
});

test('bundled OCR retains the words next to a colored icon but does not transcribe two pictures', {
    skip: process.platform !== 'win32' || Number(require('node:os').release().split('.')[2]) < 17763,
}, () => {
    const dir = path.resolve(__dirname,'../apps/mcp-rust/crates/keepwork-mcp/src/personas/ocr').replaceAll("'","''");
    const result=run(prelude+String.raw`
. '${dir}/recognize.ps1' '${dir}/ch_PP-OCRv4_rec_winml.onnx'
$request=@{window=@{ocrInboxVersion=1}}
$screen=[Drawing.Bitmap]::new(855,641)
$g=[Drawing.Graphics]::FromImage($screen)
$g.Clear([Drawing.Color]::FromArgb(250,250,250))
$green=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(158,242,154))
$font=[Drawing.Font]::new('Microsoft YaHei',11)
foreach($y in 121,305,447){$g.FillRectangle([Drawing.Brushes]::Brown,795,$y,36,36)}
$g.FillRectangle([Drawing.Brushes]::Black,531,121,247,122)
$g.FillRectangle([Drawing.Brushes]::Black,531,305,247,81)
$g.FillRectangle($green,657,447,121,36)
$g.DrawString('测试消息',$font,[Drawing.Brushes]::Black,666,455)
$g.FillEllipse([Drawing.Brushes]::Orange,739,455,20,20)
$font.Dispose();$green.Dispose();$g.Dispose()
function Get-InboxFrame($guard,$bubbles) {
    $frame=[WxWindow+DraftFrame]::new()
    $frame.ChatLeft=301;$frame.EditorTop=496;$frame.AccountAvatar='fixture';$frame.ChatStamp='frame'
    if ($bubbles) { [WxWindow]::ChatRegions($screen,$frame,$true) }
    return $frame
}
$page=Read-InboxMessagePage @{}
ConvertTo-Json -InputObject @($page.messages.text) -Compress
$screen.Dispose()
`);
    assert.deepEqual(result.slice(0,2),['[图片或其他消息]','[图片或其他消息]']);
    assert.match(result[2],/测试消息/);
});

test('directory retains seven rows on a rejected wheel and merges three overlapping screens on retry', windows, () => {
    const result=run(prelude+String.raw`
function Get-InboxPage {
    $slots=@(foreach($i in $script:p..($script:p+6)){@{Anchor="a$i";Y=(112+65*($i-$script:p))}})
    $missing=@{}
    $entries=@(foreach($s in $slots){
        if ($script:p -eq 4 -and $s.Anchor -eq 'a9') { $missing[$s.Y]=$true;continue }
        $bad=$script:p -eq 4 -and $s.Anchor -in 'a4','a10'
        $key=if ($bad) { 'uncertain'+$s.Anchor } else { $s.Anchor }
        @{slot=$s;row=@{key=$key;name=$key;ambiguous=$bad};trusted=!$bad}
    })
    return @{entries=$entries;slots=$slots;mark="page$script:p";height=560;missing=($missing.Count -gt 0);missingSlots=$missing}
}
function Move-InboxPage($guard,$page,$dir){
    if ($script:reject) {throw 'scan-scroll'}
    $script:p=[Math]::Max(0,[Math]::Min(8,$script:p+4*$dir))
    return Get-InboxPage
}
$script:p=0;$script:reject=$true
$guard=@{deadline=[DateTime]::UtcNow.AddSeconds(10)}
$blocked=Read-InboxDirectory $guard @{action='directory'}
$script:reject=$false
$ok=Read-InboxDirectory $guard @{action='directory'}
if (($ok.rows.key -join ',') -cne ((0..14 | ForEach-Object { "a$_" }) -join ',')) { throw 'slot order' }
$slots=@(@{Y=112;Anchor='x';Unread=$false;Pinned=$false})
$entry=Convert-InboxRows $slots @(@{Text='文件传输助手 昨天05:57';BoundingRect=@{X=2;Y=28;Height=30;Width=250}}) 80
if ($entry.row.legacyDateKeys -notcontains [WxWindow]::InboxKey('文件传输助手 昨天05:57','x')) { throw 'legacy' }
@{partial=$blocked.rows.Count;complete=$blocked.complete;rows=$ok.rows.Count;restored=$ok.restored;
  done=$ok.complete;name=$entry.row.name;time=$entry.row.time} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{partial:7,complete:false,rows:15,restored:true,done:true,name:'文件传输助手',time:'昨天05:57'});
});

test('duplicate names are selected by avatar and the profile accepts one explicit WeChat ID only', windows, () => {
    const result=run(prelude+String.raw`
$slots=@(@{Y=112;Anchor='A';Unread=$false;Pinned=$true},@{Y=177;Anchor='B';Unread=$true;Pinned=$false})
function Word($y,$name) { @{Text=$name;Confidence=0.99;BoundingRect=@{X=2;Y=$y;Height=30;Width=130}} }
$words=@((Word 28 '小陈'),(Word 74 '[3条][有人@我]'),(Word 158 '小陈'),(Word 204 '测试消息'))
$page=@{entries=@(Convert-InboxRows $slots $words 80)}
try { $null=Find-InboxRow $page @{recipient='小陈'};throw 'accepted ambiguous name' }
catch { if ($_.Exception.Message -ne 'chat-ambiguous') { throw } }
$selected=Find-InboxRow $page @{recipient='小陈';rowKey=$page.entries[1].row.key}
@{selected=$selected.slot.Anchor;first=$page.entries[0].row;
    valid=Get-InboxAccountNumber @('昵称','微信号：wxid_abc123');
    ambiguous=Get-InboxAccountNumber @('微信号:wxid_first','微信号:wxid_second');
    invalid=Get-InboxAccountNumber @('微信号: ******','wxid_test1')} | ConvertTo-Json -Depth 4 -Compress
`);
    assert.equal(result.selected,'B');
    assert.equal(result.first.mentioned,true);
    assert.equal(result.first.unread,3);
    assert.equal(result.valid,'wxid_abc123');
    assert.equal(result.ambiguous,null);
    assert.equal(result.invalid,null);
});

test('a blocked scroll keeps the visible client focused and returns only a verified snapshot',windows,()=>{
    const result=run(prelude+String.raw`
function Restore-InboxWindow { throw 'premature focus restore' }
function Get-InboxLatest { throw 'scan-input-blocked' }
function Read-InboxMessagePage { return @{stamp='a';messages=@(@{text='screen';direction='incoming'})} }
$guard=@{grant=@{history=$true};strict=$true;visibleClient=$true;deadline=[DateTime]::UtcNow.AddSeconds(10)}
$packet=@{recipient='测试';includeHistory=$true;limit=1}
$result=Read-InboxMessages $guard $packet @{ChatStamp='a'}
try { $null=Read-InboxMessages $guard $packet @{ChatStamp='b'};throw 'changed screen' }
catch { if ($_.Exception.Message -ne 'chat-changed') {throw} }
$guard.background=$true
try { $null=Read-InboxMessages $guard $packet @{ChatStamp='a'};throw 'automatic read' }
catch { if ($_.Exception.Message -ne 'scan-input-blocked') {throw} }
@{visible=$result.visibleOnly;text=$result.messages[0].text;history=$result.history} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{visible:true,text:'screen',history:null});
});

test('Qt history sends one notch per input and stops the burst on user input',windows,()=>{
    const result=run(prelude+String.raw`
function Get-InboxFrame { return @{ChatStamp=[string]$script:y;EditorTop=480;ChatLeft=200} }
function Assert-InboxGuard { if ($script:stop) { throw 'scan-user' } }
function Invoke-InboxWheel($guard,$x,$y,$dir) {
    if ([Math]::Abs($dir) -ne 1) { throw 'single notch required' }
    $script:y+=$dir
    if ($guard.cancel) { $script:stop=$true }
}
$script:y=0
$up=Move-InboxHistory @{} (Get-InboxFrame) -3
$down=Move-InboxHistory @{} $up 6
try { $null=Move-InboxHistory @{cancel=$true} $down -3;throw 'ignored input' }
catch { if ($_.Exception.Message -ne 'scan-user') {throw} }
@{up=$up.ChatStamp;down=$down.ChatStamp;stop=$script:y} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{up:'-3',down:'3',stop:2});
});

test('OCR stitches clipped bubbles before recognition and restores the latest 1 to 100 messages',windows,()=>{
    const result=run(prelude+String.raw`
$source=[Drawing.Bitmap]::new(400,(126*65))
$g=[Drawing.Graphics]::FromImage($source)
$g.Clear([Drawing.Color]::WhiteSmoke)
$green=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(158,242,154))
foreach ($n in 1..126) {
    $y=($n-1)*65+10
    $g.FillRectangle([Drawing.Brushes]::Brown,342,$y,36,36)
    $g.FillRectangle($green,205,$y,125,36)
    $ink=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb($n,$n,$n))
    $g.FillRectangle($ink,221,($y+9),30,18)
    $ink.Dispose()
}
$green.Dispose();$g.Dispose()
function Get-InboxFrame {
    $image=[Drawing.Bitmap]::new(400,496)
    $g=[Drawing.Graphics]::FromImage($image)
    $g.DrawImageUnscaled($source,0,(82-$script:i))
    $g.Dispose()
    $f=[WxWindow+DraftFrame]::new()
    $f.EditorTop=496;$f.ChatStamp=[string]$script:i
    $f.Strip=[WxWindow+InboxStrip]::new($image,$f)
    $image.Dispose()
    return $f
}
function Get-InboxLatest { $script:i=$source.Height-414; return Get-InboxFrame }
function Move-InboxHistory($guard,$frame,$dir) {
    $script:maxStep=[Math]::Max([int]$script:maxStep,(-$dir))
    $script:i=[Math]::Max(0,$script:i+$script:distance*$dir)
    return Get-InboxFrame
}
function Read-VisualWords($image) {
    try { 'row'+$image.GetPixel(66,32).R } finally { $image.Dispose() }
}
$guard=@{grant=@{history=$true};deadline=[DateTime]::UtcNow.AddSeconds(85)}
$script:distance=60;$script:maxStep=0
$views=@(foreach ($n in 1,7,50,100) {
    $result=Read-InboxMessages $guard @{recipient='测试';includeHistory=$true;limit=$n} $null
    if (!$result.history.restored -or $script:i -ne $source.Height-414) { throw 'position' }
    if ($result.messages.Count -ne $n -or $result.history.reason -ne 'limit') {
        throw "expected $n, got $($result.messages.Count) in $($result.history.screens) screens: $($result.history.unverifiedReason)"
    }
    for ($j=0;$j -lt $n;$j++) {
        if ($result.messages[$j].text -cne "row$(127-$n+$j)") { throw "order $j" }
    }
    $result.messages.Count
})
if ($script:maxStep -ne 3 -or $result.history.screens -ge 50) { throw 'step adaptation' }
$script:distance=508
$gap=Read-InboxMessages $guard @{recipient='测试';includeHistory=$true;limit=100} $null
if ($gap.history.unverifiedReason -ne 'gap' -or !$gap.history.restored -or $gap.messages.Count -ge 10) { throw 'unverified gap' }
$source.Dispose()
$duplicate=@(@{id='a'},@{id='a'})
if ((Get-InboxOverlap $duplicate $duplicate 'id') -ne -1) { throw 'ambiguous' }
ConvertTo-Json -Compress -InputObject $views
`);
    assert.deepEqual(result,[1,7,50,100]);
});

test('OCR send dispatches once, rechecks without retry and never replaces an existing draft',windows,()=>{
    const dispatch=script.match(/^function Send-InboxMessage\(.*?^\}/ms)[0].replaceAll('[WxWindow]','[FakeInbox]');
    const result=run(prelude+'\n'+dispatch+String.raw`
Add-Type -TypeDefinition @'
public static class FakeInbox {
  public static int Clicks, Pasted;
  public static int InputTick(){return 0;}
  public static bool FocusDraft(int h,int pid,int tick,int x,int y){return true;}
  public static bool PasteDraft(int h,int pid,int tick,string s,string key,object f){Pasted++;return true;}
  public static bool ReadBackDraft(int h,int pid,int tick,string s,string key,object f){return true;}
  public static int ClickDraftSend(int h,int pid,int tick,string key,object f){Clicks++;return 1;}
}
'@
function Start-Sleep {}
function Assert-InboxGuard {}
function Get-InboxLatest {return @{ChatStamp='before';Empty=$true}}
function Get-InboxFrame {return @{ChatStamp='before';SendReady=$true;VerifiedAt=0}}
function Read-InboxMessagePage {
    $script:checks++
    $out=@{direction='outgoing';text='测试';id='old'}
    $new=@{direction='outgoing';text='测试';id='new'}
    if ($script:checks -le 2) {return @{empty=$true;tail=$true;messages=@($out);stamp='before'}}
    switch ($scenario) {
        'same' { $new.id='old' }
        'other' { $new.direction='incoming' }
        'error' { $new.failed=$true }
        'unknown' { throw 'chat-changed' }
    }
    return @{empty=$true;tail=$true;messages=@($out,$new);stamp='after'}
}
$guard=@{grant=@{pid=1;sendMode='session'};tick=0;hwnd=1;anchor='k'}
$packet=@{recipient='测试联系人';text='测试'}
try { $null=Send-InboxMessage $guard $packet @{Empty=$false};throw 'accepted draft' }
catch { if ($_.Exception.Message -ne 'send-draft') { throw } }
$states=@(foreach ($scenario in 'ok','same','other','error','unknown') {
    $script:checks=0
    (Send-InboxMessage $guard $packet @{Empty=$true}).state
})
@{states=$states;clicked=[FakeInbox]::Clicks;pasted=[FakeInbox]::Pasted} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{states:['verified','unknown','unknown','unknown','unknown'],clicked:5,pasted:5});
});

test('directory scrolls overlapping pages, restores, stops early on incremental scans and yields to the user',windows,()=>{
    const result=run(prelude+String.raw`
function Get-InboxPage {
    $items=@(foreach ($n in $script:offset..($script:offset+4)) {
        [pscustomobject]@{row=@{key="key$n";name="会话$n"};slot=@{Anchor="avatar$n";Y=112+($n-$script:offset)*65}}
    })
    return @{mark=[string]$script:offset;slots=$items.slot;entries=$items;height=410}
}
function Move-InboxPage($guard,$page,$direction,$recognize=$true) {
    if ($guard.interrupt -and $script:offset -eq 6) {
        $guard.interrupted=$true
        throw 'scan-user'
    }
    $script:offset=[Math]::Min(12,[Math]::Max(0,$script:offset+3*$direction))
    return Get-InboxPage
}
$script:offset=3
$guard=@{deadline=[DateTime]::UtcNow.AddSeconds(10)}
$all=Read-InboxDirectory $guard @{action='directory'}
if (!$all.complete -or !$all.restored -or $script:offset -ne 3) { throw 'full restore' }
$inc=Read-InboxDirectory $guard @{action='directory';incremental=$true}
if (!$inc.incremental -or !$inc.restored -or $inc.ContainsKey('complete')) { throw 'unexpected incremental status' }
$guard.interrupt=$true
$partial=Read-InboxDirectory $guard @{action='directory'}
if ($partial.complete -or $partial.restored -or $script:offset -ne 6 -or !$partial.notice) { throw 'interrupted' }
@{all=$all.rows.Count;incremental=$inc.rows.Count;partial=$partial.rows.Count} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{all:17,incremental:8,partial:11});
});

test('live profile validation blocks changed accounts even with the same avatar, handles closed windows and permits a confirmed profile',windows,()=>{
    const probe=script.match(/^function Get-InboxIdentity\(.*?^\}/ms)[0].replaceAll('[WxWindow]','[FakeProfile]');
    const result=run(prelude+'\n'+probe+String.raw`
Add-Type -ReferencedAssemblies System.Drawing.dll -TypeDefinition @'
using System;
using System.Drawing;
public class FakeProfile {
    public static string Stamp="stable";
    public static bool Open=false;
    public static IntPtr InboxPopup(IntPtr h,int pid,bool search){return Open ? new IntPtr(2) : IntPtr.Zero;}
    public static int InboxEdge(object b){return 320;}
    public static int OwnAvatarY(object b){return 61;}
    public static string OwnAvatar(object b){return "same";}
    public static bool AllowClick=true;
    public static bool FocusInbox(IntPtr h,int pid,int serial,int x,int y){return Open=(AllowClick && x==32 && y==61);}
    public static Bitmap InboxBitmap(IntPtr h,int pid,bool popup,bool profile){return new Bitmap(280,160);}
    public static Bitmap InboxCrop(object image,int x,int y,int w,int h){return null;}
    public static string InboxStamp(object image,int x,int y,int w,int h){return Stamp;}
    public static bool CloseInboxPopup(IntPtr h,int pid,int serial){Open=false;return true;}
    public static int InputTick(){return 1;}
}
'@
function Start-Sleep {}
function New-InboxGuard($grant) {return @{hwnd=[IntPtr]1;grant=$grant;tick=1;strict=$true}}
function Resolve-Grant {return [IntPtr]1}
function Enter-InboxWindow {}
function Restore-InboxWindow {}
function Assert-InboxGuard {}
function Get-InboxBitmap {return [Drawing.Bitmap]::new(2,2)}
function Read-VisualWords { $args[0].Dispose();return $script:account }
$script:confirmations=0
function Confirm-InboxAccount { $script:confirmations++;return 'wxid_first' }
[FakeProfile]::AllowClick=$false
$typed=Get-InboxIdentity @{pid=1} $true
if ($typed.ocrProfile -cne 'manual' -or $typed.ocrAccount -cne 'wxid_first') { throw 'no local confirmation' }
try { $null=Get-InboxIdentity @{pid=1} $false $typed $true;throw 'silent profile reuse' }
catch { if ($_.Exception.Message -ne 'ocr-account') { throw } }
[FakeProfile]::AllowClick=$true
$script:account='微信号:wxid_first'
$bound=Get-InboxIdentity @{pid=1} $true
if ($bound.ocrProfile -cne 'verified' -or $script:confirmations -ne 1) { throw 'automatic proof' }
$request=@{persona='p';inboxOwner='u';savedInboxScope=[WxWindow]::InboxKey(('u'+[char]0+'p'),'wxid_first').Substring(4)}
$again=Get-InboxIdentity @{pid=1} $true
if ($again.ocrAccount -cne 'wxid_first' -or $script:confirmations -ne 1) { throw 'unexpected confirmation' }
function Wait-InboxConsentIdle {}
$request.window=@{pid=1;hwnd='1';started='2';unified=$true;ocrFallback=$true;history=$true;chatReadVersion=1}
$legacy=Start-InboxFallback $request.window
if ($legacy.localHistoryAccount) { throw 'offline grant inferred from OCR permission' }
$request.window.localHistoryAccount='wxid_first'
$same=Start-InboxFallback $request.window
if ($same.localHistoryAccount -cne $same.ocrAccount -or !$same.localHistoryAccount) { throw 'missing offline grant' }
$script:account='微信号:wxid_second'
try { $null=Start-InboxFallback $request.window;throw 'offline grant transferred' }
catch { if ($_.Exception.Message -ne 'local-history-account') { throw } }
$request.Remove('window')
try { $null=Get-InboxIdentity @{pid=1} $true -localHistory $true;throw 'typed account mismatch' }
catch { if ($_.Exception.Message -ne 'local-history-account') { throw } }
$changed=Get-InboxIdentity @{pid=1} $true
if ($script:confirmations -ne 3 -or $changed.ocrProfile -cne 'manual:stable') { throw 'silent account change' }
try { $null=Get-InboxIdentity @{pid=1} $false $bound;throw 'wrong account' }
catch { if ($_.Exception.Message -ne 'ocr-account') { throw } }
$script:account='***'
try { $null=Get-InboxIdentity @{pid=1} $true -localHistory $true;throw 'offline access without identity' }
catch { if ($_.Exception.Message -ne 'local-history-account') { throw } }
$manual=Get-InboxIdentity @{pid=1} $true
if ($manual.ocrProfile -cne 'manual:stable') { throw 'manual proof' }
$valid=Get-InboxIdentity @{pid=1} $false $manual
[FakeProfile]::Stamp='changed'
try { $null=Get-InboxIdentity @{pid=1} $false $manual;throw 'wrong profile' }
catch { if ($_.Exception.Message -ne 'ocr-account') { throw } }
function Get-Candidates {}
try { $null=Resolve-InboxIdentity @{};throw 'no windows' }
catch { if ($_.Exception.Message -ne 'gone') { throw } }
@{account=$valid.ocrAccount;closed=![FakeProfile]::Open} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{account:'wxid_first',closed:true});
});

test('background probes never wake hidden windows and search refuses changed results and existing queries',windows,()=>{
    const search=script.match(/^function Search-Inbox\(.*?^\}/ms)[0].replaceAll('[WxWindow]','[FakeSearch]');
    const result=run(prelude+'\n'+search+String.raw`
Add-Type -TypeDefinition @'
using System;
public static class FakeSearch {
    public static int Inputs, Stamp, Opened;
    public static int InboxEdge(object b){return 330;}
    public static IntPtr InboxPopup(IntPtr h,int pid,bool search){return IntPtr.Zero;}
    public static int InboxStamp(object b,int x,int y,int w,int height){return Stamp++;}
    public static object InboxCrop(object b,int x,int y,int w,int height){return null;}
    public static bool FocusDraft(IntPtr h,int pid,int tick,int x,int y){return true;}
    public static bool SearchText(IntPtr h,int pid,string query,int tick){Inputs++;return true;}
    public static int InputTick(){return 1;}
    public static bool OpenInboxSearchResult(IntPtr h,int pid,IntPtr popup,int x,int y,int tick){Opened++;return true;}
    public static bool CloseInboxPopup(IntPtr h,int pid,int tick){return true;}
}
'@
function Start-Sleep {}
function New-InboxGuard {return @{background=$true;hidden=$true}}
function Enter-InboxWindow {throw 'unexpected wake'}
function Restore-InboxWindow {}
$probe=Invoke-Inbox @{action='read';window=@{chatReadVersion=1;ocrAccount='wxid_test';ocrAvatar='avatar'};background=$true}
function Assert-InboxGuard {}
function Enter-InboxWindow {}
function Get-InboxBitmap {return [Drawing.Bitmap]::new(2,2)}
function Read-VisualWords {return $script:field}
function Get-InboxSearchPage {
    $script:seen++
    return @{popup=[IntPtr]1;stamp=if ($changed) {$script:seen} else {1};entries=@(
        @{row=@{name='小陈';key='first'};trusted=$true;slot=@{X=30;Y=52}},
        @{row=@{name='小陈';key='second'};trusted=$true;slot=@{X=30;Y=110}}
    )}
}
$guard=@{hwnd=[IntPtr]1;grant=@{pid=1};tick=1}
$script:field='原有文字'
try { $null=Search-Inbox $guard '小陈';throw 'replaced original query' }
catch { if ($_.Exception.Message -ne 'search-busy') { throw } }
$script:field='搜索'
$options=Search-Inbox $guard '小陈'
$target=@{recipient='小陈';rowKey='second'}
$changed=$true
try { $null=Search-Inbox $guard '小陈' $target;throw 'ignored change' }
catch { if ($_.Exception.Message -ne 'chat-changed') { throw } }
$changed=$false
$match=Search-Inbox $guard '小陈' $target
@{deferred=$probe.deferred;rows=$options.rows.Count;opened=[FakeSearch]::Opened;inputs=[FakeSearch]::Inputs;
    selected=$match.row.key} | ConvertTo-Json -Compress
`);
    assert.deepEqual(result,{deferred:true,rows:2,opened:1,inputs:3,selected:'second'});
});
