"""Close the disposable test AVD and private ADB exclusively."""
import avd,json,time,subprocess,socket
assert __debug__
root=avd.home
data=json.loads((root/'device.json').read_text())
assert data['name'].startswith("BaifanOffline") and data['serial'].startswith("emulator-") and 22000<=data['port']<=27499
avd.verify()
env,adb=avd.args()
assert adb[1:]==['-P',str(data['port']),'-s',data['serial']] and int(env['ANDROID_ADB_SERVER_PORT'])==data['port']
def note(msg):
 print(msg,flush=True)
 with (root/'closed.log').open('a') as f: print(msg,file=f)
assert 'null' in avd.sh('dumpsys media_projection|head -6')
services=avd.sh('dumpsys activity services com.baifan.mobile.offlineqa')
assert 'VoiceSessionService' not in services and 'PhoneScreenService' not in services
assert not avd.call('reverse','--list').strip()
note(data['name']+' '+data['serial']+', API 35, port '+str(data['port'])+'. No projection, voice, capture or reverse forwarding active.')
avd.call('emu','kill')
time.sleep(2)
subprocess.run(adb[:3]+['kill-server'],env=env,check=True,timeout=15)
console=int(data['serial'].split('-')[1])
for port in [console,console+1,data['port'],data['port']+12000]:
 for _ in range(30):
  with socket.socket() as s:
   s.settimeout(.25)
   if s.connect_ex(('127.0.0.1',port))!=0:break
  time.sleep(.3)
 else: raise RuntimeError('Listener still present')
note('PASS isolated AVD, private ADB and simulation closed.')
(root/'device.json').rename(root/'archived-device.json')
