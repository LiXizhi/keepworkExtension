"""V5 actions receive only the serial-checked functions of smoke-cloud-overlay.py."""
import re
import sys
import time
import subprocess
import xml.etree.ElementTree as ET

from emulator_ui import fresh_hierarchy


def check(device, window, snap, output, package):
    def record(message):
        with (output/'v5.log').open('a') as log:
            print(message, file=log)
        print(message, flush=True)

    def shell(*args):
        return device('shell', *args).decode()

    def ui():
        return fresh_hierarchy(lambda args: device(*args), output)

    def find(label, required=True, tries=2):
        for _ in range(tries):
            try:
                tree = ui()
            except (subprocess.CalledProcessError, RuntimeError):
                time.sleep(.5)
                continue
            for node in tree.iter('node'):
                if (node.get('package') == package and node.get('enabled') == 'true'
                        and label in (node.get('text'),node.get('content-desc'))):
                    return tuple(map(int,re.findall(r'\d+', node.get('bounds'))))
            time.sleep(.6)
        if required:
            raise AssertionError('Missing visible V5 control: ' + label)

    def tap_box(box):
        l,t,r,b = box
        assert r > l and b > t and 0 <= l < r <= 720 and 0 <= t < b <= 1280
        shell('input','tap',str((l+r)//2),str((t+b)//2))
        time.sleep(.55)

    def tap(label):
        tap_box(find(label))
        record('Tapped ' + label)

    def back():
        shell('input','keyevent','KEYCODE_BACK')
        time.sleep(.6)

    def no_audio():
        assert 'RECORD_AUDIO: granted=false' in shell('dumpsys','package',package)
        services = shell('dumpsys','activity','services', package)
        assert 'VoiceSessionService' not in services
        record('No microphone permission or voice service')

    def focus():
        for _ in range(8):
            state = shell('dumpsys','window')
            current = re.search(r'mCurrentFocus=.*? u\d+ ([^/\s]+)/',state)
            if current:
                return current.group(1)
            if 'mCurrentFocus=null' not in state:
                break
            time.sleep(.5)
        focused = next((line.strip() for line in state.splitlines() if 'mCurrentFocus=' in line), 'unknown')
        raise AssertionError('Missing focused activity: ' + focused)

    def frame(name, tag):
        section = window(name)
        (output/(tag+'.txt')).write_text(section)
        assert 'NOT_FOCUSABLE' in section, 'Overlay took focus: '+name
        bounds = re.search(r'\bframe=\[(\d+),(\d+)\]\[(\d+),(\d+)\]',section)
        assert bounds, 'Missing window frame: '+name
        return tuple(map(int,bounds.groups()))

    def hierarchy(tag):
        # The animated pet prevents uiautomator from reaching idle on API 35.
        # Read only the resumed activity's view classes and geometry instead.
        for _ in range(10):
            state = shell('dumpsys','activity',package+'/com.keepwork.mobile.MainActivity')
            if 'mResumed=true' in state and 'View Hierarchy:' in state:
                body = state.partition('View Hierarchy:')[2]
                rows = []
                stack = []
                for line in body.splitlines():
                    m = re.match(r'^( +)([.$a-zA-Z0-9_]+)\{\S+ ([VGI])[^}]*? (-?\d+),(-?\d+)-(-?\d+),(-?\d+)',line)
                    if not m:
                        continue
                    pad,name,flag,l,t,r,b = m.groups()
                    depth = len(pad)
                    while stack and stack[-1][0]>=depth:
                        stack.pop()
                    _,path,x,y,visible = stack[-1] if stack else (0,'',0,0,True)
                    path += '/' + name.split('.')[-1]
                    visible = visible and flag == 'V'
                    bounds = (x+int(l),y+int(t),x+int(r),y+int(b))
                    stack.append((depth,path,bounds[0],bounds[1],visible))
                    if visible and bounds[2] > bounds[0] and bounds[3] > bounds[1]:
                        rows.append((path,bounds))
                (output/(tag+'.txt')).write_text('\n'.join(str(row) for row in rows))
                if rows:
                    return rows
                (output/'missing-hierarchy.txt').write_text(body[:18000])
            time.sleep(.4)
        raise AssertionError('No resumed hierarchy: ' + tag)

    def controls(tag):
        rows = hierarchy(tag)
        buttons = [box for path,box in rows if path.endswith('/V5Controls/ImageButton')]
        assert len(buttons)==3, ('Expected expanded toolbar',buttons)
        return buttons

    def close_pairing(tag):
        try:
            tree = ui()
        except (subprocess.CalledProcessError, RuntimeError):
            # While the pet is animating the UI dump can time out. Verify a
            # card with a heading, close control and body before dismissing.
            card = [row for row in hierarchy(tag) if '/CompanionSurface$1/' in row[0]]
            header = [box for path,box in card if path.endswith('/LinearLayout/LinearLayout/TextView')]
            assert len(header)==2 and any(path.endswith('/CompanionSurface$1/LinearLayout/TextView')
                                          for path,_ in card), ('Missing pairing card',card)
            record('Pairing card geometry only; UI dump unavailable')
            tap_box(header[-1])
            return
        nodes = [n for n in tree.iter('node') if n.get('package') == package]
        assert any(n.get('text') == '连接电脑' for n in nodes), 'Missing pairing prompt'
        assert any(n.get('text') == '电脑配对与管理' and n.get('clickable') == 'true'
                   for n in nodes), 'Missing pairing action'
        close = next(n for n in nodes if n.get('content-desc') == '关闭')
        tap_box(tuple(map(int,re.findall(r'\d+',close.get('bounds')))))

    def check_quick_actions(box):
        # A non-focusable overlay is outside the active app's default UI dump.
        # On images that omit secure windows, still check the actual popup size
        # (300 dpi, 63 dp header/padding + up to five 46 dp rows).
        height = box[3] - box[1]
        assert 530 <= height <= 560, ('Expected a five-row quick actions popup',box)
        remote = '/sdcard/' + output.name + '-quick-actions.xml'
        try:
            if remote not in shell('uiautomator','dump','--windows',remote):
                raise RuntimeError('No multi-window dump')
            data = device('exec-out','cat',remote)
        except (RuntimeError, subprocess.CalledProcessError):
            record('Quick actions geometry only; multi-window dump unavailable')
            return
        (output/'quick-actions.xml').write_bytes(data)
        nodes = [n for n in ET.fromstring(data).iter('node') if n.get('package') == package]
        if not any(n.get('text') == '快捷操作' for n in nodes):
            record('Quick actions geometry only; overlay not in UI dump')
            return
        actions = []
        for node in nodes:
            if node.get('clickable') != 'true' or node.get('content-desc') == '关闭':
                continue
            l,t,r,b = map(int,re.findall(r'-?\d+',node.get('bounds')))
            if box[0] <= (l+r)//2 < box[2] and box[1] <= (t+b)//2 < box[3]:
                actions.append(node.get('text'))
        assert actions == ['全屏陪伴','看手机屏幕','电脑任务与审批','偏好与授权','停止悬浮'], actions
        record('Checked five floating quick actions')

    assert focus()==package
    assert any('/WorkspacePane/' in path for path,_ in hierarchy('classic'))
    # Fixed API 35 portrait fixture. Confirm the upgrade by the resulting dialog
    # and the actual three new tabs, not an assumed touch result.
    tap_box((30,399,690,489))
    tap('切换')
    time.sleep(1)
    initial = hierarchy('v5-entry')
    if not any('/V5Stage/' in path for path,_ in initial):
        raise AssertionError('V5 stage not created after upgrade')
    tabs = [box for path,box in initial if path.endswith('/Button') and box[1]>=1050 and box[3]<=1191]
    assert len(tabs)==3, ('Expected companion, records and profile tabs',tabs)
    pet_box = next(box for path,box in initial if path.endswith('/V5Stage/OverlayPetView'))
    targets = [box for path,box in initial if path.endswith('/V5Stage/LinearLayout/TextView')]
    assert len(targets)==2 and targets[0][2] <= targets[1][0], targets
    for label,box in zip(('工作区','会话'),targets):
        assert box[1] >= pet_box[3], ('Target above pet feet',label,box,pet_box)
        tap_box(box)
        close_pairing('pair-'+label)
    record('Both unpaired selectors below pet lead to pairing')
    tap_box(tabs[1])
    find('对话记录')
    tap('我的')
    find('悬浮外观')
    tap('本机文件')
    find('电脑工作区')
    find('本机文件')
    back()
    find('悬浮外观')
    back()
    mic = controls('after-back')[-1]
    record('Classic to V5, records/profile, local files and back via profile to companion')
    snap('v5-stage')
    if '--check-idle' in sys.argv:
        record('Waiting beyond the former one-minute standby timer')
        time.sleep(66)
        assert focus()==package
        mic = controls('after-idle')[-1]
        no_audio()
        record('Companion remained usable after 66 seconds without input')
    tap_box(mic)
    login = hierarchy('login-card')
    labels = [box for path,box in login if '/CompanionSurface$1/' in path and path.endswith('/TextView')]
    assert len(labels)==5, ('Missing login card with destination',labels)
    no_audio()
    back()
    controls('login-back')
    tap_box(tabs[0])
    header = [box for path,box in hierarchy('home-again') if path.endswith('/Button') and box[1]<135]
    assert len(header)==3, ('Missing companion header', header)
    tap_box(header[-1])
    time.sleep(1)
    other = focus()
    assert other != package, 'Expected another app under the overlay'
    toolbar = '语音工具栏'
    avatar = '白饭军团 AI 桌宠'
    dock = '白饭军团 · 语音与目标'
    dialog = '白饭军团 · 对话'
    pet = frame(avatar,'pet')
    bar = frame(toolbar,'toolbar-idle')
    assert pet[2]-pet[0] == pet[3]-pet[1] == 300, pet
    assert bar[3]-bar[1] in (82,83) and bar[2]-bar[0] in (82,83), bar
    assert bar[3] <= pet[1] and focus() == other
    snap('v5-overlay')
    tap_box(pet)
    wide = frame(toolbar,'toolbar-expanded')
    assert wide[2]-wide[0] in (246,249) and wide[3] <= pet[1], wide
    assert focus() == other
    snap('v5-expanded')
    expanded_pet = frame(avatar,'pet-expanded')
    target_bar = frame(dock,'targets-expanded')
    assert target_bar[1] >= expanded_pet[3] and target_bar[3]-target_bar[1] in (82,83), target_bar
    tap_box(wide)  # Middle of keyboard / more / microphone.
    check_quick_actions(frame(dialog,'overlay-quick-actions'))
    assert focus() == other
    tap_box(frame(avatar,'pet-quick-actions'))
    bar = frame(toolbar,'toolbar-closed')
    assert bar[2]-bar[0] in (82,83)
    tap_box(bar)
    frame(dialog,'overlay-login')
    assert focus() == other
    no_audio()
    record('Overlay over '+other+' retained focus, expanded, collapsed and opened unauthenticated dialog')
    # The login card would otherwise cover the profile's local files row when
    # the overlay reappears after leaving the full-screen companion.
    tap_box(frame(avatar,'pet-login'))
    bar = frame(toolbar,'toolbar-after-login')
    assert bar[2]-bar[0] in (82,83), bar
    shell('am','start','-W','-n',package+'/com.keepwork.mobile.MainActivity')
    time.sleep(1)
    controls('overlay-return')
    tap_box(tabs[2])
    tap('本机文件')
    tap('关闭浮层')
    for title in (toolbar, avatar, dock, dialog):
        window(title,False)
    no_audio()
    assert package.encode() not in device('logcat','-b','crash','-d')
    record('Overlay windows removed, no app crash')
    (output/'smoke-result.txt').write_text('PASS V5 offline overlay and login gate over '+other+'\n')
