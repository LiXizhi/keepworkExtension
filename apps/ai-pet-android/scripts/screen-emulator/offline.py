"""Run one screen test with a private TLS relay and a simulated upstream."""
import asyncio,contextlib,json,logging,os,re,ssl,sys,tempfile,time
from pathlib import Path
import xml.etree.ElementTree as ET
import avd
from paths import APP, ROOT, CODE, FIXTURE_SPEAKER
sys.path.insert(0,str(APP/'tools/personal-voice'))
from aiohttp import web
from access import Access
from relay import VoiceRelay
from cases import SCENARIOS
from scenes import Call, exercise

version=CODE
app='com.baifan.mobile.offlineqa'
cards='com.baifan.lab.cards'
sysui='com.android.systemui'
scenario=sys.argv[1]
assert scenario in SCENARIOS or scenario=='overlay'
out=ROOT/f'{version}-controlled-{scenario}'
vision_ms=1200
out.mkdir()
os.umask(0o077)
logging.disable(logging.CRITICAL)
def note(*msg):
    print(*msg,flush=True)
    with (out/'run.log').open('a') as f: print(*msg,file=f)
def shim(command):return avd.sh(command)
def focus():return shim('dumpsys window | grep mCurrentFocus')
def select(labels,required):
    for _ in range(5):
        page=avd.call('exec-out','uiautomator dump /dev/tty').decode()
        if '<hierarchy' not in page:continue
        tree=ET.fromstring(page[page.index('<hierarchy'):page.rindex('</hierarchy>')+12]).iter('node')
        rows=[(a.get('text') or a.get('content-desc'),a.get('bounds'),a.get('package')) for a in tree
              if (a.get('text') or a.get('content-desc')) and a.get('package') in [app,sysui,'android']]
        if required and not any(re.search(required,r[0],re.I) for r in rows):break
        for text,b,pkg in rows:
            if text.lower() not in [l.lower() for l in labels]:continue
            assert pkg in focus() or pkg=='android' and (app in focus() or sysui in focus())
            l,t,r,b=map(int,re.findall(r'\d+',b))
            note('Picker',text)
            shim(f'input tap {(l+r)//2} {(t+b)//2}')
            time.sleep(.75)
            return
        time.sleep(.35)
    raise RuntimeError('Picker options absent '+str([r[0][:35] for r in rows])[:300])
def page(k):
    assert k in 'ABCD'
    assert 'Status: ok' in shim('am start -W -n '+cards+'/.CardsActivity --es card '+k)
    wait(lambda:cards in focus(),3)
    note('Card',k)
def appstart(action):return shim(f'am start -W -f 0x18000000 -n {app}/com.keepwork.mobile.Lab --es mode {action} --es profile {scenario} --ei visionMs {vision_ms}')
def command(action):
    assert action in ('mute','pause','resume','stop','hangup')
    note('Action',action)
    shim("am broadcast -n '"+app+"/com.keepwork.mobile.Lab$Action' --es mode "+action)
def projection():return shim('dumpsys media_projection|head -6')
def logs():return shim('logcat -d -v raw -s BaifanTest:I PetVoice:D PetScreen:D')
def wait(pred,timeout=8):
    until=time.monotonic()+timeout
    while time.monotonic()<until:
        if pred():return
        time.sleep(.12)
    raise RuntimeError('Timeout waiting for test state')
def recent_state():return [s for s in logs().splitlines() if s.startswith('STATE ')][-1]
class Mock:
    speaker=FIXTURE_SPEAKER
    def __init__(self):self.calls=[]
    @contextlib.asynccontextmanager
    async def realtime(self):
        c=Call(note,scenario)
        self.calls.append(c)
        yield c
    @contextlib.asynccontextmanager
    async def speech(self,text):
        assert len(self.calls)==1
        yield self.calls[0].speak(text)

    async def opened(self,request,response):
        if request.path=='/tts' and response.status==101 and self.calls:
            self.calls[0].mark('tts-open',self.calls[0].current)
class DemoPair:
    def __init__(self,db): self.db=db
    def authorize(self,v):return self.db.authorize(v)
    def paired(self,v):return self.db.paired(v)
    def pair(self,code):
        return self.db.pair(self.db.issue()) if code=='00000000' else None
def drive(loop,provider):
    def submit(coro):return asyncio.run_coroutine_threadsafe(coro,loop)
    assert 'null' in projection()
    assert 'Success' in avd.call('install','-r',ROOT/'cards.apk').decode()
    assert 'Success' in avd.call('install','-r',ROOT/'offline.apk').decode()
    assert f'versionCode={version} ' in shim('dumpsys package '+app+' | grep versionCode=')
    assert 'Success' in shim('pm clear '+app)
    overlay=None
    if scenario=='overlay':
        from overlay import Overlay, PET
        shim('appops set '+app+' SYSTEM_ALERT_WINDOW allow')
        overlay=Overlay(shim,app,note)
    shim('pm grant '+app+' android.permission.RECORD_AUDIO')
    shim('pm grant '+app+' android.permission.POST_NOTIFICATIONS')
    shim('input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard; input keyevent KEYCODE_HOME; logcat -c')
    time.sleep(.65)
    page('A')
    assert 'Status: ok' in appstart('setup')
    wait(lambda:'INIT build=' in logs())
    assert f'INIT build={version} login=true personal=true paired=true' in logs()
    if overlay:
        page('A')
        overlay.baseline()
        assert 'Status: ok' in appstart('share')
        select(['取消'],'让伙伴看手机屏幕')
        page('A')
        assert 'null' in projection() and overlay.expect("Grant cancelled") == overlay.original
        assert 'Status: ok' in appstart('share')
    select(['选择共享范围'],'让伙伴看手机屏幕')
    select(['Start','Start now','Next','Continue','开始','下一步'],r'one app|a single app|single app|one application|单个应用')
    wait(lambda:sysui in focus(),6)
    select(['Baifan Cards'],None)
    wait(lambda:app in projection() and cards in focus(),6)
    if overlay:
        assert not provider.calls and 'VoiceSessionService' not in shim('dumpsys activity services '+app)
        overlay.sharing(calling=False)
        overlay.rotate()
        assert app in projection() and cards in focus()
    assert 'Status: ok' in appstart('voice')
    wait(lambda:len(provider.calls)==1 and provider.calls[0].frames>0,15)
    session=provider.calls[0]
    if overlay:
        page('A')
        wait(lambda:session.frames>=5 and 'sampling=true' in recent_state() and 'cached=true' in recent_state())
        overlay.sharing(calling=True)
        assert app in projection() and cards in focus()
        overlay.cancel_end()
        assert 'voice=true' in recent_state() and app in projection()
        overlay.tap_call_action(0)
        wait(lambda:'mute=true' in recent_state() and 'sampling=false' in recent_state())
        overlay.dismiss_controls()
        overlay.tap_call_action(0)
        wait(lambda:'mute=false' in recent_state() and 'sampling=true' in recent_state())
        overlay.dismiss_controls()
        overlay.tap_call_action(1)
        wait(lambda:'share=false' in recent_state() and 'null' in projection())
        assert 'voice=true' in recent_state()
        overlay.restored()
    else:
        exercise(session,submit,scenario,version,logs,recent_state,command,page,wait,focus,projection,shim,app,cards,vision_ms)
    assert len(provider.calls)==1
    command('hangup')
    wait(lambda:'voice=false' in recent_state())
    if overlay:
        assert overlay.expect("After hangup") == overlay.original
    note('PASS',version,scenario)
async def main():
    avd.verify()
    info=json.loads((avd.home/'device.json').read_text())
    note('Verified isolated API35 guest',info['serial'],'private ADB',info['port'])
    provider=Mock()
    tls=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(ROOT/'tmp/fixture.crt',ROOT/'tmp/fixture.key')
    with tempfile.TemporaryDirectory(dir=ROOT/'tmp') as store:
        db=Access(Path(store))
        relay=VoiceRelay(DemoPair(db),provider)
        server=relay.application()
        server.on_response_prepare.append(provider.opened)
        runner=web.AppRunner(server,access_log=None,shutdown_timeout=1,handler_cancellation=True,auto_decompress=False)
        await runner.setup()
        try:
            port=info['port']+12000
            await web.TCPSite(runner,'127.0.0.1',port,ssl_context=tls).start()
            avd.call('reverse','tcp:19761',f'tcp:{port}')
            await asyncio.to_thread(drive,asyncio.get_running_loop(),provider)
        finally:
            (out/'android.log').write_text(logs())
            if provider.calls:
                provider.calls[0].save(out,version,scenario,vision_ms)

            note('Captured Android timing markers')
            if app in projection() or 'VOICE_DISPATCH' in logs() and 'PASS ' not in (out/'run.log').read_text():
                command('hangup')
            if scenario=='overlay':
                shim('am force-stop '+app)
                shim('appops set '+app+' SYSTEM_ALERT_WINDOW default')
            avd.call('reverse','--remove','tcp:19761')
            await runner.cleanup()
            db.close()
if __name__=='__main__':asyncio.run(main())
