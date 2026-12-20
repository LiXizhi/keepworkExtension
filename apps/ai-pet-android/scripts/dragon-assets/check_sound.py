#!/usr/bin/env python3
"""Verify bundled MP3s against their cue sheet, event IDs and drawable durations offline."""
import csv
import hashlib
import math
from pathlib import Path
import sys
from zipfile import ZipFile, ZIP_STORED
from mix import RATE, db, decode, rms
from sound import ASSETS, TRACKS, HERE, TTS, VOICE_ID, rows, cache_file


def verify(apk=None):
    plan = rows()
    expected = {r['id'] + '.mp3' for r in plan}
    if expected != {p.name for p in TRACKS.iterdir() if p.is_file()}:
        raise ValueError('Sound directory and cue sheet differ')
    with (HERE / 'sound-tracks.tsv').open(encoding='utf-8') as file:
        tracks = list(csv.DictReader(file, delimiter='\t'))
    if [t['id'] for t in tracks] != [r['id'] for r in plan]:
        raise ValueError('The voice take report must match the action catalog')
    if len({t['take_sha256'] for t in tracks}) != len(plan):
        raise ValueError('Voice takes cannot be reused across actions')
    spoken = sum(r['kind'] == '说话' for r in plan)
    seen = set()
    total = 0
    for r, record in zip(plan, tracks):
        if (record['take'] != cache_file(Path('.'), r, 'tts', VOICE_ID).name
                or record['voice_id'] != VOICE_ID or record['model'] != TTS
                or record['line'] != r['line'] or record['kind'] != r['kind']
                or int(record['clip_ms']) != r['duration'] or float(record['tempo']) != 1):
            raise ValueError('Inconsistent voice or cue in '+r['id'])
        track = TRACKS / (r['id'] + '.mp3')
        data = track.read_bytes()
        sha = hashlib.sha256(data).digest()
        samples = decode(track, 'anull')
        actual = round(len(samples)*1000/RATE)
        start = int(record['voice_ms'])
        length = int(record['voice_duration_ms'])
        if (sha.hex() != record['sha256'] or actual != int(record['mix_ms'])
                or len(data) != int(record['bytes']) or start < 0 or start > r['voice_ms']
                or length < 120 or start+length > actual
                or db(rms(samples[start*RATE//1000:(start+length)*RATE//1000])) < -44):
            raise ValueError('Invalid voice timing, level or mix hash for '+r['id'])
        if sha in seen or not 0 < actual <= r['duration']-40:
            raise ValueError(f'Duplicate or overlong sound {track.name} ({actual} ms)')
        if not math.isfinite(rms(samples)) or db(rms(samples)) < -72 or max(map(abs,samples)) >= .992:
            raise ValueError('Invalid level for '+track.name)
        seen.add(sha)
        total += len(data)
    print(f'PASS {len(plan)} unique tracks, {spoken} spoken, {len(plan)-spoken} vocal gestures, one voice, {total} bytes')
    if apk:
        with ZipFile(apk) as z:
            base = 'assets/' + TRACKS.name + '/'
            if sorted(x for x in z.namelist() if x.startswith(base)) != sorted(base+n for n in expected):
                raise ValueError('APK sound catalog mismatch')
            for n in expected:
                if z.getinfo(base+n).compress_type != ZIP_STORED or z.read(base+n) != (TRACKS/n).read_bytes():
                    raise ValueError('APK sound must match and be addressable via AssetManager.openFd: '+n)
                art = 'dragon/' + Path(n).stem + '.webp'
                if z.read('assets/'+art) != (ASSETS/art).read_bytes():
                    raise ValueError('APK image mismatch: '+n)
        print('PASS all MP3 and WebP pairs match',Path(apk).name)


if __name__ == '__main__':
    verify(sys.argv[1] if len(sys.argv)>1 else None)
