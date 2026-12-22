"""One bounded V5 102 personal voice call. Sound comes only from this Mac's normal output."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import queue
import re
import signal
import subprocess as sp
import threading
import time
if __package__:
    from .timing import CARD_NAMES, MAX_TURNS, anchor, check_turn, prompt_number, stamps
else:
    from timing import CARD_NAMES, MAX_TURNS, anchor, check_turn, prompt_number, stamps

HERE = Path(__file__).resolve().parent
APP = 'com.baifan.mobile.v5qa'
CARDS = 'com.baifan.cardcheck102'
MAIN = APP + '/com.keepwork.mobile.MainActivity'
PROMPTS = {
    1: '88610cb125328db75e2b6aa55aae46e6a4c6a08b7a830586955198fea6543b33',
    2: 'ae33117070c045f227f15c9aeb854ef99fc9de74867fd78d8437fb729451738b',
    3: 'd7a4436dff3d4abccf3bfacb4bcb243cedd620f401cbb5f9cebeb07508d2d67e',
}
MIC_EVENT = re.compile(r'MIC102 (\d+) R([0-5]) ([A-Z_]+)(?: ((?:[a-z]+=\d+ ?)+|[A-Z_]+))?')
ASR_BITS = re.compile(r'wav=[123] page=[01] night=[01] liquid=[01] screen=[01] phone=[01] again=[01]')
VOICE_EVENT = re.compile(r'D/PetVoice\s*(?:\(\s*\d+\))?:\s*([a-z0-9-]+) \+(\d+)ms')
SCREEN_EVENT = re.compile(r'D/PetScreen\s*(?:\(\s*\d+\))?:\s*(t0=\d+|frames=\d+(?: jpeg=\d+ body=\d+ prepare=\d+ connect=\d+ write=\d+ wait=\d+ read=\d+ status=\d+)?)')


def millis():
    return time.monotonic_ns() / 1e6


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def pump(proc, q, src):
    for line in proc.stdout:
        q.put((src, line.strip()))
    q.put((src, None))


def stop(proc):
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(1)
        except sp.TimeoutExpired:
            proc.kill()
            proc.wait(2)


class Run:
    def __init__(self, args):
        self.args = args
        self.adb = [args.adb]
        port = os.environ.get('CARD_PORT') or os.environ.get('ADB_SERVER_PORT')
        if port:
            self.adb += ['-P', str(int(port))]
        self.adb += ['-s', args.device]
        self.events = queue.Queue()
        self.instrument = self.logger = self.player = self.pid = None
        self.stopped = self.complete = self.passed = self.system_idle = False
        self.error = None
        self.emergency = False
        self.voice, self.screen, self.mic, self.plays = [], [], [], []
        self.folder = args.folder

    def log(self, text):
        print(text, flush=True)
        with (self.folder / 'events.log').open('a') as f:
            print(text, file=f)

    def sh(self, cmd, timeout=5):
        return sp.check_output(self.adb + ['exec-out', cmd], timeout=timeout, stderr=sp.DEVNULL).decode().strip()

    def spawn(self, src, cmd):
        proc = sp.Popen(self.adb + cmd, stdout=sp.PIPE, stderr=sp.DEVNULL, text=True, errors='replace')
        threading.Thread(target=pump, args=(proc, self.events, src), daemon=True).start()
        return proc

    def preflight(self):
        require(self.args.live, 'Requires an authorized live test')
        require(self.folder.parent.is_dir() and not self.folder.exists(), 'Need a new run directory')
        require(self.args.device and not self.args.device.startswith('emulator-'), 'Specify a hardware device')
        require(self.sh('getprop ro.kernel.qemu') != '1', 'Hardware required')
        require(self.sh('getprop ro.product.model') == 'XIG03', 'Expected the Redmi XIG03')
        require(0 < self.args.volume <= 1, 'Invalid afplay volume')
        require(Path('/usr/bin/afplay').is_file(), 'Need Mac afplay')
        for wav in PROMPTS:
            self.wav(wav)
        require(self.sh('dumpsys window policy | grep -c showing=true || true') == '0', 'Unlock first')
        require(self.idle(), 'Voice or screen service busy or projection state unknown')
        for pkg, filename in [(CARDS, 'cards.sha256'), (APP, 'target.sha256')]:
            expected = (self.folder.parent / filename).read_text().split()[0]
            require(re.fullmatch('[0-9a-f]{64}', expected), 'Invalid build digest')
            have = self.sh("pm path " + pkg + " | cut -d: -f2 | xargs sha256sum | cut -d' ' -f1", 12)
            require(have == expected, 'Missing or mismatched build ' + pkg)
        self.sh('am force-stop ' + CARDS)
        self.sh('am start -W -n ' + CARDS + '/.Cards --ez prepareOnly true --ei page ' + str(self.args.page))
        require(self.cards_active(), 'Cards not foreground')

    @staticmethod
    def wav(i):
        require(i in PROMPTS, 'Unknown question')
        path = HERE / 'prompts' / (str(i) + '.wav')
        require(sha256(path.read_bytes()).hexdigest() == PROMPTS[i], 'Unexpected prompt content')
        return path

    def idle(self):
        return self.sh("dumpsys media_projection | head -4 | grep -cE '^[[:space:]]*null[[:space:]]*$'") == '1' and all(
            self.sh('dumpsys activity services ' + package +
                    " | grep -cE 'ServiceRecord.*(PhoneScreenService|VoiceSessionService)' || true") == '0'
            for package in (APP, 'com.baifan.mobile'))

    def cards_active(self):
        return self.sh("dumpsys window | grep mCurrentFocus | grep -cF '" + CARDS + "/' || true") == '1'

    def sync(self):
        best = None
        for _ in range(3):
            a = millis()
            stamp = float(self.sh('cat /proc/uptime', 2).split()[0]) * 1000
            b = millis()
            sample = dict(rtt=round(b - a, 2), offset=round(stamp - (a + b) / 2, 2))
            if best is None or sample['rtt'] < best['rtt']:
                best = sample
        return best

    def play(self, turn, fields):
        require(self.player is None and turn == len(self.plays) + 1 and turn <= self.args.count,
                'Unexpected prompt')
        page = (self.args.page + turn - 1) % 3
        require(fields == dict(page=page, wav=prompt_number(102,turn,page)),
                'Unexpected page or question')
        require(self.cards_active(), 'Lost card before playback')
        before = self.sync()
        wav = fields['wav']
        start = millis()
        self.player = sp.Popen(['/usr/bin/afplay', '-v', str(self.args.volume), str(self.wav(wav))],
                               stdout=sp.DEVNULL, stderr=sp.DEVNULL)
        self.plays.append(dict(turn=turn, card=CARD_NAMES[fields['page']], wav=wav,
                               start_host=round(start, 2), before=before))
        self.log('AFPLAY_START ' + json.dumps(self.plays[-1]))

    def check_player(self):
        if self.player is None:
            return
        item = self.plays[-1]
        rc = self.player.poll()
        end = millis()
        require(end - item['start_host'] < 9000, 'afplay timeout')
        if rc is None:
            return
        require(rc == 0, 'afplay failed')
        self.player = None
        after = self.sync()
        before = item['before']
        offset = (after['offset'] + before['offset']) / 2
        item.update(end_host=round(end, 2), after=after, start_phone=round(item['start_host'] + offset),
                    end_phone=round(end + offset))
        self.log('AFPLAY_END ' + json.dumps(item))

    def receive(self, src, line):
        if src == 'log':
            if not line:
                require(self.stopped, 'PetVoice stream closed')
                return
            v = VOICE_EVENT.fullmatch(line)
            s = SCREEN_EVENT.fullmatch(line)
            if v:
                self.voice.append((v[1], int(v[2])))
                self.log('PetVoice ' + v[1] + ' +' + v[2] + 'ms')
            elif s:
                self.screen.append(dict((k, int(v)) for k,v in re.findall(r'([a-z0-9]+)=(\d+)', s[1])))
                self.log('PetScreen ' + s[1])
            return
        if line is None:
            self.complete = True
            return
        if line == 'INSTRUMENTATION_CODE: -1':
            self.passed = True
            return
        event = MIC_EVENT.fullmatch(line)
        if not event:
            return  # never persist raw output, stack traces or arbitrary system text
        if event[3] == 'ASR' and not ASR_BITS.fullmatch(event[4] or ''):
            return
        self.log(line)
        when, turn, name = int(event[1]), int(event[2]), event[3]
        fields = {k:int(v) for k,v in re.findall(r'([a-z]+)=(\d+)', event[4] or '')}
        self.mic.append((when, turn, name, fields))
        if name == 'PID':
            self.pid = str(fields['id'])
            require(self.sh('pidof ' + APP) == self.pid, 'Wrong PID')
            self.logger = self.spawn('log', ['logcat', '-T', '1', '--pid=' + self.pid, '-v', 'brief',
                                             'PetVoice:D', 'PetScreen:D', '*:S'])
        elif name == 'OPEN_APP':
            require(self.cards_active(), 'Expected cards before foreground admission')
            self.sh('am start --activity-single-top -n ' + MAIN + ' --ez openCompanionStage true')
        elif name == 'PLAY':
            self.play(turn, fields)
        elif name in ('ERROR', 'STOPPED'):
            stop(self.player)
            self.player = None
            if name == 'ERROR':
                self.error = dict(turn=turn, reason=event[4])
            if name == 'STOPPED':
                self.stopped = fields.get('ok') == 1

    def summary(self):
        t0 = [s['t0'] for s in self.screen if 't0' in s]
        http = [s for s in self.screen if 'frames' in s]
        rows = []
        for item in self.plays:
            i = item['turn']
            marks = [(tm, key, fields) for tm, n, key, fields in self.mic if n == i]
            start = item.get('start_phone', next((t for t,k,_ in marks if k == 'PLAY'), 0))
            end = next((tm for tm, n, key, _ in self.mic if key == 'MATCH' and n == i), 10**15)
            timeline, every = stamps(self.voice, t0[0], start, end) if len(t0) == 1 else ({}, {})
            item['events_phone'] = timeline
            item['all_events_phone'] = every
            item['prompt_flags'] = [f for _, k, f in marks if k == 'ASR' and f['wav'] == item['wav']]
            item['after_afplay_ms'] = {name: t-item['end_phone'] for name, t in timeline.items()} if 'end_phone' in item else {}
            item['http'] = http[i-1] if i <= len(http) else {}
            page = CARD_NAMES.index(item['card'])
            match = dict(page=page, number=int(item['card'].split('-')[-1]), color=1, shape=1, head=1, recorder=1)
            item['matched'] = (any(k == 'MATCH' and fields == match for _, k, fields in marks)
                               and any(k == 'ANSWER' and fields.get('match') == 1 for _, k, fields in marks)
                               and [f.get('match') for _,k,f in marks if k == 'QUESTION'] == [1])
            item['anchor'] = anchor(item)
            reason = self.error['reason'] if self.error and self.error['turn'] == i else check_turn(item)
            item['verified'] = reason is None
            if reason:
                item['failure'] = reason
            rows.append(item)
        ready = any(k == 'READY' and f == dict(builtin=1,recorder=1,player=1,sampling=1) for _,_,k,f in self.mic)
        ok = (self.complete and self.passed and self.stopped and self.system_idle and ready and not self.emergency
              and any(k == 'ISOLATED' for _,_,k,_ in self.mic)
              and self.error is None and len(rows) == self.args.count
              and {'capture-frame', 'uplink-frame', 'personal-route-ready'} <= {k for k,_ in self.voice}
              and sum(k == 'screen-tool' for k,_ in self.voice) == len(rows)
              and len(http) == len(rows) and all(r['verified'] for r in rows))
        result = dict(build=102, verified=ok, stopped=self.stopped, system_idle=self.system_idle, turns=rows,
                      requested=self.args.count, error=self.error, emergency=self.emergency)
        (self.folder / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
        return ok

    def test(self):
        self.preflight()
        self.folder.mkdir(exist_ok=False)
        self.passed = False
        require(self.idle(), 'Another session started before the test')
        limit = millis() + (135000 if self.args.pick_cards else 215000) + max(0, self.args.count-2)*35000
        try:
            self.instrument = self.spawn('test', ['shell', 'am', 'instrument', '-w', '-e', 'page', str(self.args.page),
                                    '-e', 'count', str(self.args.count), '-e', 'live', 'yes',
                                    '-e', 'pickCards', 'yes' if self.args.pick_cards else 'no',
                                    CARDS + '/com.keepwork.mobile.MicCheck'])
            while not self.complete:
                require(millis() < limit, 'Host hard timeout')
                self.check_player()
                try:
                    self.receive(*self.events.get(timeout=.008 if self.player else .2))
                except queue.Empty:
                    pass
            time.sleep(.25)
            while not self.events.empty():
                self.receive(*self.events.get_nowait())
        finally:
            stop(self.player)
            try:
                if self.stopped:
                    for _ in range(10):
                        if self.idle():
                            break
                        time.sleep(.15)
                if self.pid and (not self.stopped or not self.idle()) and self.sh('pidof ' + APP) == self.pid:
                    self.sh('am force-stop ' + APP)
                    self.emergency = True
                    self.log('EMERGENCY_STOP')
                require(self.idle(), 'Verify microphone and projection shutdown')
                self.system_idle = True
                self.log('SYSTEM_IDLE')
            finally:
                stop(self.logger)
                stop(self.instrument)
                verified = self.summary()
        require(verified, 'Run incomplete or evidence insufficient')


if __name__ == '__main__':
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('folder', type=Path)
    p.add_argument('--live', action='store_true', required=True,
                   help='one real microphone call with up to five public prompts on the test card')
    p.add_argument('--pick-cards', action='store_true',
                   help='accept only the single-app Android prompt for Baifan Cards 102')
    p.add_argument('--device', default=os.getenv('CARD_DEVICE', ''))
    p.add_argument('--adb', default=os.getenv('ADB', 'adb'))
    p.add_argument('--page', type=int, choices=[0,1,2], default=0)
    p.add_argument('--count', type=int, choices=range(1,MAX_TURNS+1), default=3)
    p.add_argument('--volume', type=float, default=.40)
    signal.signal(signal.SIGTERM, lambda *_: (_ for _ in ()).throw(KeyboardInterrupt()))
    try:
        Run(p.parse_args()).test()
    except RuntimeError as e:
        raise SystemExit(str(e))
    except (KeyboardInterrupt, OSError, ValueError, sp.SubprocessError):
        raise SystemExit('Stopped or unavailable. Check permitted events and device status.')
