"""Only the dedicated, offline Android 15 display. No shared ADB or USB."""
import os,sys,subprocess as sp,time,uuid,json,socket
from pathlib import Path
from paths import ROOT as home, TOOLS as tools
sdk=tools/'android-sdk'
def args():
    info=json.loads((home/'device.json').read_text())
    assert 22000 <= info['port'] <= 27499
    assert info['name'].startswith('BaifanOffline') and info['serial'].startswith('emulator-')
    assert info['env']['HOME']==str(home/'runtime'/info['name'])
    assert info['env']['ANDROID_ADB_SERVER_PORT']==str(info['port'])
    return info['env'],[str(sdk/'platform-tools/adb'),'-P',str(info['port']),'-s',info['serial']]
def call(*cmd,timeout=25):
    env,adb=args()
    return sp.check_output(adb+list(cmd),env=env,timeout=timeout)
def sh(cmd):return call('shell',cmd).decode().strip()
def verify():
    info=json.loads((home/'device.json').read_text())
    assert 22000<=info['port']<=27499 and info['serial'].startswith('emulator-') and info['name'].startswith('BaifanOffline')
    assert call('emu','avd','name').splitlines()[0]==info['name'].encode()
    assert sh('getprop ro.kernel.qemu')=='1' and sh('getprop ro.build.version.sdk')=='35'
    assert sh('settings get global airplane_mode_on')=='1'
def boot():
    assert not (home/'device.json').exists()
    name='BaifanOffline'+uuid.uuid4().hex[:8]
    console=5600+2*(uuid.uuid4().int%38); server=22000+(uuid.uuid4().int%5500)
    for port in (console,console+1,server,server+10000,server+10001,server+12000):
        with socket.socket() as s:s.bind(('127.0.0.1',port))
    temp=home/'runtime'/name
    temp.mkdir(parents=True,mode=0o700); t=str(temp)
    serial='emulator-'+str(console)
    env=dict(HOME=t,USER='baifanqa',PATH='/usr/bin:/bin:/usr/sbin:/sbin',LANG='en_US.UTF-8',
        TMPDIR=t+'/',ADB_USB='0',ADB_MDNS='0',JAVA_HOME=str(tools/'jdk-17.0.21+9/Contents/Home'),
        ANDROID_HOME=str(sdk),ANDROID_SDK_ROOT=str(sdk),ANDROID_USER_HOME=t,ANDROID_EMULATOR_HOME=t,ANDROID_AVD_HOME=t,
        ANDROID_ADB_SERVER_PORT=str(server),ADB_LOCAL_TRANSPORT_MAX_PORT='5553',ADB_MDNS_AUTO_CONNECT='none',
        ANDROID_ADB_LOG_PATH=t+'/adb.log',ANDROID_SERIAL=serial)
    def run(cmd,**kw):sp.run(cmd,env=env,check=True,timeout=90,**kw)
    p=temp/(name+'.avd')
    run([sdk/'cmdline-tools/19.0/bin/avdmanager','create','avd','--name',name,'--package','system-images;android-35;default;arm64-v8a','--path',p],input=b'no\n',stdout=sp.DEVNULL)
    with (p/'config.ini').open('a') as f:f.write('\nhw.lcd.width=720\nhw.lcd.height=1280\nhw.lcd.density=300\nhw.keyboard=yes\nhw.audioInput=yes\nhw.audioOutput=yes\n')
    if os.environ.get('BAIFAN_SPARSE_AVD')=='1':
        # Only initialize a new, private test image. Use the SDK's ext4 utility
        # and allocate blocks as the guest writes data.
        data=p/'userdata-qemu.img'
        with data.open('xb') as image:
            image.truncate(6*1024**3)
        run([sdk/'emulator/bin64/mkfs.ext4','-q','-b','4096','-m','0','-E',
             'lazy_itable_init=1,lazy_journal_init=1',data])
    run([sdk/'platform-tools/adb','-P',str(server),'--one-device',name,'start-server'])
    with (home/'boot.log').open('wb') as log:
        proc=sp.Popen([sdk/'emulator/emulator','-avd',name,'-port',str(console),'-no-audio','-no-window','-no-snapshot','-no-boot-anim','-gpu','auto','-camera-back','none','-camera-front','none','-feature','-BluetoothEmulation','-no-metrics','-net-socket','listen=127.0.0.1:'+str(server+10000),'-wifi-socket','listen=127.0.0.1:'+str(server+10001),'-memory','2400','-cores','4'],env=env,stdin=sp.DEVNULL,start_new_session=True,stdout=log,stderr=sp.STDOUT)
    (home/'device.json').write_text(json.dumps(dict(env=env,port=server,serial=serial,name=name,pid=proc.pid)))
    print(name,serial,server,flush=True)
    for _ in range(70):
        if proc.poll()!=None:raise RuntimeError('check boot.log')
        try:
            if sh('getprop sys.boot_completed')=='1':break
        except (sp.CalledProcessError,sp.TimeoutExpired):pass
        time.sleep(2)
    assert call('emu','avd','name').splitlines()[0]==name.encode() and sh('getprop ro.kernel.qemu')=='1'
    sh('settings put system screen_off_timeout 1800000; settings put global heads_up_notifications_enabled 0; svc wifi disable; cmd connectivity airplane-mode enable')
    verify()
    print(sh('wm size; wm density; getprop sys.boot_completed'))
    print('READY',flush=True)
if __name__=='__main__':
    assert sys.argv[1:]==['boot']
    boot()
