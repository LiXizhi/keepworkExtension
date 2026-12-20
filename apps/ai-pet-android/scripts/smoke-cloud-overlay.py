#!/usr/bin/env python3
"""Cloud overlay smoke, no accounts / network / microphone. Disposable AVD only."""
import os
import json
import pathlib
import re
import socket
import sys
import subprocess
import tempfile
import time
import uuid
from emulator_ui import fresh_hierarchy

ROOT = pathlib.Path(__file__).resolve().parents[1]
SDK = ROOT / '.toolchains/android-sdk'
APK = ROOT / 'cloud/build/outputs/apk/debug/cloud-debug.apk'
PACKAGE = json.loads((APK.parent/'output-metadata.json').read_text())['applicationId']
V5 = '--v5' in sys.argv
GPU = 'host' if '--gpu-host' in sys.argv else 'auto'
if not __debug__:
    raise RuntimeError('Assertions must remain enabled')
# Do not inherit an adb server/socket or an existing device. Only the temporary
# emulator may register with this server. Never scan local or USB devices.
AVD = 'CloudSmoke' + uuid.uuid4().hex[:12]
CONSOLE = 5600 + (uuid.uuid4().int % 38) * 2
SERVER = 20000 + (uuid.uuid4().int % 9000)
ISOLATED_NET = SERVER + 10000
SERIAL = 'emulator-' + str(CONSOLE)
OUTPUT = ROOT / 'build/native-evidence/cloud-overlay'
if V5:
    OUTPUT = OUTPUT / AVD
OUTPUT.mkdir(parents=True, exist_ok=True)
print('Evidence',OUTPUT,flush=True)
(OUTPUT/'smoke-result.txt').write_text('RUNNING\n')
for port in [SERVER, CONSOLE, CONSOLE + 1, ISOLATED_NET, ISOLATED_NET + 1]:
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', port))
with tempfile.TemporaryDirectory(prefix='cloud-overlay-') as tmp:
    env = dict(os.environ, JAVA_HOME=str(ROOT / '.toolchains/jdk-17.0.21+9/Contents/Home'),
               ANDROID_HOME=str(SDK), ANDROID_SDK_ROOT=str(SDK), ANDROID_USER_HOME=tmp,
               ANDROID_EMULATOR_HOME=tmp, ANDROID_AVD_HOME=tmp, ANDROID_ADB_SERVER_PORT=str(SERVER),
               ADB_LOCAL_TRANSPORT_MAX_PORT='5553', ADB_MDNS_AUTO_CONNECT='none',
               ANDROID_ADB_LOG_PATH=str(OUTPUT/'adb.log'), ANDROID_SERIAL=SERIAL)
    for key in ('ADB_SERVER_SOCKET', 'ANDROID_ADB_SERVER_ADDRESS', 'ADB_VENDOR_KEYS',
                'http_proxy', 'HTTP_PROXY', 'https_proxy', 'HTTPS_PROXY'):
        env.pop(key, None)
    adb = [SDK/'platform-tools/adb', '-P', str(SERVER)]
    def run(cmd, **kw):
        return subprocess.run(cmd, env=env, capture_output=True, check=True, timeout=110, **kw).stdout
    def device(*cmd):
        return run(adb + ['-s', SERIAL, *cmd])
    def snap(name):
        (OUTPUT / (name + '.png')).write_bytes(device('exec-out', 'screencap', '-p'))
    def find_label(label, attempts):
        for _ in range(attempts):
            try:
                tree = fresh_hierarchy(lambda args: device(*args), OUTPUT)
            except (RuntimeError, subprocess.CalledProcessError):
                # A busy launcher or animated avatar can delay accessibility-idle.
                time.sleep(2)
                continue
            for item in tree.iter('node'):
                if item.get('text') == label and item.get('package') == PACKAGE:
                    a,b,x,y = map(int, re.findall(r'\d+', item.get('bounds')))
                    return ((x+a)//2, (y+b)//2)
            time.sleep(2)
        return None

    def tap(label):
        location = find_label(label, 1)
        if not location:
            # Screen coordinates here are only for the fixed 720x1280 / 300dpi
            # test fixture. Every tap has a separate window-state assertion below.
            assert re.search(r'mCurrentFocus=.*'+re.escape(PACKAGE)+r'/.*MainActivity',
                             device('shell','dumpsys','window').decode()), 'MainActivity not in focus'
            location = {'悬浮宠': (398, 338), '关闭浮层': (398, 338), '开始语音对话': (354, 553)}[label]
        device('shell','input','tap',str(location[0]),str(location[1]))
        time.sleep(1)

    def window(name, visible=True):
        for _ in range(24):
            frames = device('shell','dumpsys','window','-a').decode()
            (OUTPUT/'frames.txt').write_text(frames)
            section = next((w for w in re.split(r'Window #\d+ Window\{',frames)
                           if name+'}' in w.split('\n',1)[0]), '')
            if not visible and not section:
                return
            if visible and 'isVisible=true' in section and 'mHasSurface=true' in section:
                return section
            time.sleep(1)
        raise AssertionError(f'window {name} visibility != {visible}')

    run([SDK/'cmdline-tools/19.0/bin/avdmanager','create','avd','--name',AVD,'--package',
         'system-images;android-35;default;arm64-v8a','--path',tmp+'/'+AVD+'.avd'], input=b'no\n')
    with open(tmp+'/'+AVD+'.avd/config.ini','a') as cfg:
        cfg.write('\nhw.lcd.width=720\nhw.lcd.height=1280\nhw.lcd.density=300\nhw.keyboard=yes\n')
    run(adb + ['--one-device',AVD,'start-server'])
    process = None
    verified = False
    with (OUTPUT/'boot.log').open('wb') as log:
        try:
            process = subprocess.Popen([SDK/'emulator/emulator','-avd',AVD,'-port',str(CONSOLE),'-no-window',
                '-no-audio','-no-snapshot','-no-boot-anim','-gpu',GPU,'-camera-back','none','-camera-front','none',
                '-no-metrics','-net-socket','listen=127.0.0.1:'+str(ISOLATED_NET),
                '-wifi-socket','listen=127.0.0.1:'+str(ISOLATED_NET + 1),
                '-memory','2400','-cores','4'], env=env, stdout=log,stderr=subprocess.STDOUT)
            for _ in range(160):
                if process.poll() is not None:
                    raise RuntimeError('AVD failed; see boot.log')
                try:
                    if device('shell','getprop','sys.boot_completed').strip() == b'1': break
                except subprocess.CalledProcessError:
                    pass
                time.sleep(2)
            else: raise RuntimeError('AVD failed to boot')
            assert device('emu','avd','name').splitlines()[0] == AVD.encode()
            assert device('shell','getprop','ro.kernel.qemu').strip() == b'1'
            verified = True
            device('shell','settings','put','system','screen_off_timeout','1800000')
            device('shell','svc','wifi','disable')
            device('shell','cmd','connectivity','airplane-mode','enable')
            assert device('shell','settings','get','global','airplane_mode_on').strip()==b'1'
            assert b'Success' in device('install',APK)
            device('shell','input','keyevent','KEYCODE_WAKEUP')
            device('shell','pm','grant',PACKAGE,'android.permission.POST_NOTIFICATIONS')
            device('shell','appops','set',PACKAGE,'SYSTEM_ALERT_WINDOW','allow')
            device('shell','am','start','-W','-n',PACKAGE+'/com.keepwork.mobile.MainActivity')
            time.sleep(4)
            snap('home')
            if V5:
                from v5_cloud_smoke import check
                check(device, window, snap, OUTPUT, PACKAGE)
                print('PASS isolated V5 cloud overlay', OUTPUT)
                sys.exit(0)
            tap('悬浮宠')
            window('白饭军团 · 语音与目标')
            device('shell','am','start','-W','-a','android.settings.SETTINGS')
            for _ in range(50):
                state = device('shell','dumpsys','window').decode()
                if re.search(r'mCurrentFocus=.*com.android.settings/',state): break
                time.sleep(1)
            else: raise AssertionError('Settings is not foreground')
            # Settings can opt out of third-party overlays. Verify we respect OS
            # policy, then switch to the clock (or launcher on minimal images).
            state = device('shell','dumpsys','window','-a').decode()
            (OUTPUT/'settings-policy.txt').write_text(state)
            pet_window = re.search(r'Window #\d+ Window\{[^}]*白饭军团 AI 桌宠\}.*?(?=Window #\d+ Window\{)',state,re.S)
            if pet_window and 'mForceHideNonSystemOverlayWindow=true' in pet_window.group():
                assert 'isVisible=false' in pet_window.group()
            for action in (['-a','android.intent.action.SHOW_ALARMS'],
                           ['-a','android.intent.action.MAIN','-c','android.intent.category.HOME']):
                result = device('shell','cmd','package','resolve-activity','--brief',*action).decode().splitlines()
                if not result or '/' not in result[-1]: continue
                other = result[-1].split('/')[0]
                if other in {PACKAGE, 'android','com.android.settings'}: continue
                device('shell','am','start','-W',*action)
                for _ in range(15):
                    focused = device('shell','dumpsys','window').decode()
                    if re.search(r'mCurrentFocus=.*'+re.escape(other)+'/',focused): break
                    time.sleep(1)
                else: continue
                break
            else: raise AssertionError('No other foreground app')
            window('白饭军团 · 语音与目标')
            pet = window('白饭军团 AI 桌宠')
            time.sleep(2)
            snap('collapsed')
            # Android 35 omits frame= on some builds. The pet center is inside both
            # the screen-coordinate and the inset-relative bounds in this profile.
            bounds = re.search(r'\bframe=\[(\d+),(\d+)\]\[(\d+),(\d+)\]',pet)
            if bounds:
                l,t,r,b = map(int,bounds.groups())
            else:
                pos = re.search(r'mAttrs=\{\((\d+),(\d+)\)\((\d+)x(\d+)\)',pet)
                assert pos, 'pet bounds absent'
                l,t,w,h = map(int,pos.groups())
                r,b = l+w,t+h
            def toggle():
                device('shell','input','tap',str((l+r)//2),str((t+b)//2))
                time.sleep(1)
            toggle()
            popup = window('白饭军团 · 对话')
            assert 'NOT_FOCUSABLE' in popup
            # The physical edge must stay fixed as WRAP_CONTENT subtitles
            # change width. Our 300 dpi fixture rounds the 5dp inset to 9px.
            edge = 'LEFT' if l+r <= 720 else 'RIGHT'
            attrs = next(line for line in popup.splitlines() if 'mAttrs={' in line)
            assert 'mAttrs={(9,' in attrs and edge in attrs, 'unanchored popup: ' + attrs
            assert re.search(r'mCurrentFocus=.*'+re.escape(other)+'/',device('shell','dumpsys','window').decode())
            time.sleep(1)
            snap('expanded')
            toggle()
            window('白饭军团 · 对话',False)
            device('shell','am','start','-W','-n',PACKAGE+'/com.keepwork.mobile.MainActivity')
            time.sleep(1)
            tap('关闭浮层')
            time.sleep(1)
            window('白饭军团 · 语音与目标',False)
            window('白饭军团 AI 桌宠',False)
            if '--check-login' in sys.argv:
                tap('开始语音对话')
                time.sleep(2)
                # A secure window can be black in screenshots. Verify the actual
                # navigation from the login dialog to the lazily created Chat tab.
                def resumed(name):
                    for _ in range(8):
                        activity = device('shell','dumpsys','activity',
                                          PACKAGE+'/com.keepwork.mobile.'+name).decode()
                        if 'mResumed=true' in activity and 'View Hierarchy:' in activity:
                            return activity
                        time.sleep(1)
                    raise AssertionError(name + ' not resumed')

                def recording_denied():
                    assert b'RECORD_AUDIO: granted=false' in device('shell','dumpsys','package',PACKAGE)

                before = resumed('CompanionActivity')
                recording_denied()
                assert 'OverlayPetView' in before
                card = before.split('com.keepwork.mobile.CompanionSurface$1{',1)[1].split(
                    'com.keepwork.mobile.OverlayPetView{',1)[0]
                x,y = map(int,re.search(r' (\d+),(\d+)-\d+,\d+',card).groups())
                # Header, close, destination, explanatory text and login action.
                labels = re.findall(r'android.widget.TextView\{.*? (\d+),(\d+)-(\d+),(\d+)\}',card)
                assert len(labels)==5, 'login dialog or destination missing'
                l,t,r,b = map(int,labels[-1])
                device('shell','input','tap',str(x+(l+r)//2),str(y+(t+b)//2))
                time.sleep(2)
                destination = resumed('MainActivity')
                assert 'android.webkit.WebView{' in destination, 'Chat tab did not open'
                recording_denied()
                snap('login-destination')
            crashes = device('logcat','-b','crash','-d')
            assert PACKAGE.encode() not in crashes, 'application crash'
            (OUTPUT/'smoke-result.txt').write_text('PASS overlay over '+other+
                (' and login navigation' if '--check-login' in sys.argv else '')+'\n')
            print('PASS cloud overlay lifecycle over', other, OUTPUT)
        except Exception as failure:
            (OUTPUT/'smoke-result.txt').write_text('FAIL ' + str(failure) + '\n')
            if process and process.poll() is None and verified:
                (OUTPUT/'overlay-log.txt').write_bytes(device(
                    'logcat', '-d', '-s', 'PetOverlayService', 'AndroidRuntime', 'ActivityTaskManager'))
            if '--diagnose' in sys.argv and verified and process and process.poll() is None:
                import traceback
                (OUTPUT/'failure.txt').write_text(traceback.format_exc())
                snap('diagnose')
                time.sleep(100)
            raise
        finally:
            if process is not None and process.poll() is None:
                try:
                    if not verified: raise subprocess.CalledProcessError(1,'unverified emulator')
                    snap('last')
                    (OUTPUT/'crash.txt').write_bytes(device('logcat','-b','crash','-d'))
                except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                    pass
                process.terminate()
                try: process.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            run(adb+['kill-server'])
