#!/usr/bin/env python3
"""Mix the local ElevenLabs takes. No API calls and no key required."""
import argparse
from array import array
from concurrent.futures import ThreadPoolExecutor
import csv
from hashlib import sha256
import math
from pathlib import Path
import subprocess
import sys
from sound import rows, cache_file, SEED, TRACKS, VOICE_ID, TTS

RATE = 32000
# Do not layer a second breath, mouth or kiss effect over the character's voice.
VOICE_ONLY = {'idle_breath', 'sleepy', 'sleep', 'sigh', 'breath_release', 'blow_kiss', 'blow_soup',
              'anticipation', 'warm_hands', 'beatbox_pose', 'tear_wipe', 'peaceful_close'}
QUIET = {'idle_breath', 'sleep', 'listen', 'sleepy', 'peaceful_close', 'work_wait', 'lonely', 'anticipation'}
SUBDUED = {'idle_look', 'think', 'shush', 'work_think', 'breath_release', 'sigh', 'tear_wipe', 'shell_listen',
            'ice_cream', 'flute', 'harmonica', 'blow_kiss', 'stumble_recover'}


def ffmpeg(args, data=None):
    return subprocess.run(['ffmpeg','-nostdin','-v','error',*args],input=data,
                          stdout=subprocess.PIPE,check=True).stdout


def decode(file, filters):
    samples = array('f', ffmpeg(['-i',str(file),'-af',filters,'-ac','1','-ar',str(RATE),
                                  '-f','f32le','-']))
    if sys.byteorder != 'little':
        samples.byteswap()
    if len(samples) < RATE // 10 or max(map(abs, samples)) < .00025:
        raise ValueError('Silent or missing take: '+file.name)
    return samples


def ms(n):
    return round(RATE * n / 1000)


def gain(db):
    return 10**(db / 20)


def db(value):
    return 20*math.log10(max(1e-10,value))


def rms(data):
    return math.sqrt(sum(x*x for x in data)/max(len(data),1))


def gain_for(samples, target, ceiling):
    # Ignore quiet gaps, so a single tap cannot get louder just because the clip is longer.
    levels = [rms(samples[i:i+ms(25)]) for i in range(0,len(samples),ms(25))]
    gate = max(levels) * gain(-24)
    active = rms([v for v in levels if v >= gate])
    return min(gain(target)/active, gain(ceiling)/max(map(abs, samples)), gain(30))


def spoken(samples):
    # Leave padding around soft syllables, trim only the outside, never internal pauses.
    step = ms(10)
    levels = [rms(samples[i:i+step]) for i in range(0,len(samples),step)]
    active = [i for i,x in enumerate(levels) if x >= max(levels)*gain(-40)]
    return samples[max(0,active[0]*step-ms(55)):(active[-1]+1)*step+ms(85)]


def add(output, src, start, amp, fade_in, fade_out):
    n = min(len(src), len(output)-start)
    for i in range(n):
        output[start+i] += src[i]*amp*min(1, i/ms(fade_in), (n-1-i)/ms(fade_out))
    return start+n


def mix(r, args):
    clip = r['id']
    quiet = clip in QUIET
    soft = r['group'] == '日常' or clip in SUBDUED
    room = ms(r['duration']-150)
    output = array('f',[0.0])*room
    stop = 0
    if clip not in VOICE_ONLY:
        fx_path = cache_file(args.cache, r, 'sfx', None)
        fx = decode(fx_path, 'highpass=f=80,lowpass=f='+str(5000 if quiet else 11000))
        fx_db = -42 if quiet else (-37 if soft else -34)
        fx_gain = gain_for(fx, fx_db, -24 if quiet else -18)
        stop = add(output, fx, ms(r['sfx_ms']), fx_gain, 95 if quiet else 6, 220 if quiet else 65)
    start = ms(r['voice_ms'])
    file = cache_file(args.cache, r, 'tts', VOICE_ID, SEED)
    filters = 'highpass=f=95,lowpass=f=12400'
    voice = spoken(decode(file, filters))
    if len(voice) + start > room:
        start = max(ms(40), room - len(voice))
    if len(voice) + start > room:
        raise ValueError(f'{clip} needs a shorter performance, keep the natural voice and pace')
    voice_duration = round(1000*len(voice)/RATE)
    target = -25 if quiet else (-22 if soft or clip == 'talk_small' else -19)
    amp = gain_for(voice, target, -6 if quiet else -3.5)
    stop = max(stop, add(output, voice, start, amp, 7, 25))
    output = output[:min(room,stop+ms(35))]
    peak = max(map(abs,output))
    if peak > gain(-2.4):
        output = array('f',(s*gain(-2.4)/peak for s in output))
    if sys.byteorder!='little':
        output.byteswap()
    encoded = ffmpeg(['-f','f32le','-ar',str(RATE),'-ac','1','-i','-','-map_metadata','-1',
                      '-c:a','libmp3lame','-b:a','80k','-write_xing','0','-f','mp3','-'],output.tobytes())
    dest = args.out / (clip+'.mp3')
    temp=dest.with_suffix('.part')
    temp.write_bytes(encoded)
    temp.replace(dest)
    decoded = decode(dest, 'anull')
    total=round(1000*len(decoded)/RATE)
    if total>r['duration']-40 or max(map(abs,decoded))>.992:
        raise ValueError(f'Bad export {clip} {total} ms')
    return (clip, r['duration'], total, r['line'], round(start*1000/RATE), voice_duration, 1.0,
            round(db(rms(decoded)),1), round(db(max(map(abs,decoded))),1), len(encoded), sha256(encoded).hexdigest(),
            r['kind'], VOICE_ID, TTS, file.name, sha256(file.read_bytes()).hexdigest())


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--cache',type=Path,required=True)
    p.add_argument('--out',type=Path,default=TRACKS)
    p.add_argument('--report',type=Path,required=True)
    p.add_argument('--only',nargs='+')
    args = p.parse_args()
    args.out.mkdir(parents=True,exist_ok=True)
    plan=[r for r in rows() if not args.only or r['id'] in args.only]
    if args.only and len(plan)!=len(set(args.only)):
        raise ValueError('Unknown or excluded action')
    errors=[]
    def checked(r):
        try:
            return mix(r,args)
        except Exception as e:
            errors.append((r['id'],str(e)))
            return None
    with ThreadPoolExecutor(max_workers=4) as pool:
        out=[record for record in pool.map(checked,plan) if record]
    if errors:
        for err in errors[:10]:
            print(*err,file=sys.stderr)
        raise SystemExit(f'{len(errors)} failed mixes')
    if any(len({record[col] for record in out}) != len(out) for col in (10, -1)):
        raise ValueError('Duplicate voice takes or mixes')
    with args.report.open('w',encoding='utf-8', newline='') as f:
        w=csv.writer(f, delimiter='\t',lineterminator='\n')
        w.writerow('id clip_ms mix_ms line voice_ms voice_duration_ms tempo rms_db peak_db bytes sha256 kind voice_id model take take_sha256'.split())
        w.writerows(out)
    print('Rendered',len(out),'unique MP3 files, bytes',sum(record[9] for record in out))


if __name__=='__main__':
    main()
