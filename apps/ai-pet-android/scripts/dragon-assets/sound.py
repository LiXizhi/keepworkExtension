#!/usr/bin/env python3
"""Validate sound cues or fetch individual source tracks from ElevenLabs into an external cache."""
import argparse
import csv
import hashlib
import json
import os
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
import re
import sys
import threading
import time
import urllib.error
import urllib.request

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parents[1] / 'cloud/src/main/assets'
TRACKS = ASSETS / 'dragon-sound'
TTS = 'eleven_v4'
SFX = 'eleven_text_to_sound_v2'
SEED = 6281
VOICE_ID = 'JKAvRaTQzRjJ6x2JntmM'  # Tangcuyu Naixiong Chibi, used for speech and vocal gestures.


def rows():
    def read_tsv(path):
        with path.open(encoding='utf-8') as f:
            return list(csv.DictReader(f, delimiter='\t'))
    plan = read_tsv(HERE / 'sound-cues.tsv')
    catalog = [line.split('\t') for line in (ASSETS / 'dragon-catalog.tsv').read_text().splitlines()]
    durations = {row['id']: int(row['durationMs']) for row in read_tsv(HERE / 'pack.tsv')}
    ids = [r['id'] for r in plan]
    if len(set(ids)) != 189 or ids != [r[0] for r in catalog] or set(ids) != durations.keys():
        raise ValueError('The 189 cues must match the catalog in order and the WebP pack by ID')
    if len({row['sfx_prompt'] for row in plan}) != len(plan):
        raise ValueError('Each action needs its own foley direction')
    for r, (clip, label, group) in zip(plan, catalog):
        r.update(label=label, group=group, duration=durations[clip])
        for k in ('sfx_ms', 'sfx_duration_ms', 'voice_ms'):
            r[k] = int(r[k])
        if (not re.fullmatch('[a-z0-9_]+', clip) or not r['line'].strip() or not r['sfx_prompt']
                or not 700 <= r['sfx_duration_ms'] <= 4300 or r['sfx_ms'] < 0
                or r['sfx_ms'] + r['sfx_duration_ms'] > r['duration']-120
                or not 0 <= r['voice_ms'] <= r['duration']-750
                or (r['tts'] or r['line']).strip() == '-' or r['line'].strip() == '-' or r['kind'] not in {'说话', '出声'}
                or (r['kind'] == '出声') != bool(r['tts'].strip())):
            raise ValueError('Invalid timing or line for '+clip)
    return plan


def job(row, kind, voice_id, seed=SEED):
    if kind == 'tts':
        if voice_id != VOICE_ID:
            raise ValueError('All actions must use the same configured character voice')
        path = 'text-to-speech/' + voice_id
        params = dict(model_id=TTS, text=row['tts'] or row['line'], language_code='zh',
                      voice_settings={'stability': 0.5}, seed=seed)
    else:
        path = 'sound-generation'
        params = dict(model_id=SFX, text=row['sfx_prompt'], duration_seconds=row['sfx_duration_ms']/1000,
                      prompt_influence=0.48, loop=False)
    return path, params


def cache_file(cache, row, kind, voice_id, seed=SEED):
    data = json.dumps(job(row, kind, voice_id, seed), sort_keys=True).encode()
    return cache / kind / (row['id'] + '-' + hashlib.sha256(data).hexdigest()[:16] + '.mp3')


def get_key(env_file):
    if not env_file:
        return os.environ.get('ELEVENLABS_API_KEY', '')
    for line in env_file.read_text().splitlines():
        m = re.match(r'^\s*(?:export\s+)?ELEVENLABS_API_KEY\s*=\s*([^\s#]+)', line)
        if m:
            return m.group(1).strip('"\'')
    return ''


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def fetch(plan, args):
    if not args.cache or not args.generate:
        raise ValueError('Use --cache and --generate for credit-consuming requests')
    token = get_key(args.env_file)
    if not token:
        raise ValueError('Missing ELEVENLABS_API_KEY')
    cancel = threading.Event()
    tasks = []
    for r in plan:
        for kind in args.generate:
            file = cache_file(args.cache, r, kind, args.voice_id, args.seed)
            if not file.is_file() or file.stat().st_size < 800:
                tasks.append((r, kind, file))

    def submit(r, kind, file):
        file.parent.mkdir(parents=True, exist_ok=True)
        endpoint, payload = job(r, kind, args.voice_id, args.seed)
        req = urllib.request.Request('https://api.elevenlabs.io/v1/' + endpoint + '?output_format=mp3_44100_128',
                                     headers={'xi-api-key': token, 'Content-Type': 'application/json',
                                              'Accept': 'audio/mpeg'}, data=json.dumps(payload).encode())
        for attempt in range(5):
            if cancel.is_set():
                return 'cancelled', 0
            try:
                with urllib.request.build_opener(NoRedirect).open(req, timeout=110) as response:
                    data = response.read()
                    if len(data) < 800 or 'audio' not in response.headers.get('content-type', ''):
                        raise ValueError('Invalid audio response')
                    cost = float(response.headers.get('character-cost') or 0)
                tmp = file.with_suffix('.part')
                tmp.write_bytes(data)
                tmp.replace(file)
                return f'{kind} {r["id"]} {len(data)} bytes', cost
            except urllib.error.HTTPError as err:
                if err.code == 429 and attempt < 4:
                    time.sleep(min(30, 2**(attempt+1)))
                    continue
                if err.code in (400, 401, 402, 403, 422, 429):
                    cancel.set()
                message = err.read().decode(errors='replace').replace(token, '<redacted>')
                raise RuntimeError(f'{kind} {r["id"]}: HTTP {err.code} {message[:190]}') from None
        raise RuntimeError('Unexpected retry state')

    print(len(tasks), 'uncached requests', flush=True)
    failures, credits = 0, 0
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        results = {pool.submit(submit,*t): t[2] for t in tasks}
        for n, future in enumerate(as_completed(results), 1):
            try:
                info, cost = future.result()
                if info != 'cancelled':
                    credits += cost
                    print(n, info, 'credits', cost, flush=True)
            except Exception as err:
                failures += 1
                print('ERROR', results[future].name, str(err).replace(token,'<redacted>')[:240], flush=True)
                if failures >= 5:
                    cancel.set()
    print('Reported credits', credits, 'failed', failures)
    return int(bool(failures))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--generate', nargs='+', choices=['sfx','tts'], help='Generate missing takes, consuming credits')
    parser.add_argument('--voice-id', default=VOICE_ID, choices=[VOICE_ID])
    parser.add_argument('--cache', type=Path)
    parser.add_argument('--env-file', type=Path)
    parser.add_argument('--seed', default=SEED, type=int)
    parser.add_argument('--only', nargs='+')
    parser.add_argument('--workers', type=int, choices=range(1,6), default=3)
    args = parser.parse_args()
    plan = rows()
    if args.only:
        plan = [r for r in plan if r['id'] in args.only]
        if len(plan) != len(set(args.only)):
            raise ValueError('Unknown action ID')
    print(len(plan),'cues,',sum(r['kind'] == '说话' for r in plan),'spoken,', sum(r['kind']=='出声' for r in plan),'vocal gestures,',
          sum(r['sfx_duration_ms'] for r in plan)/1000, 's foley', flush=True)
    if args.generate:
        sys.exit(fetch(plan, args))
