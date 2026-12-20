"""Offline only. Synthetic, redacted event timings. No ADB or media playback."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace

import run
from timing import active_length


def simulate(folder, mode='prefetch'):
    two = mode in ('prefetch', 'missing-onset', 'interrupted')
    r = run.Run(SimpleNamespace(folder=folder, adb='offline', device='offline', count=2 if two else 1))
    r.play = lambda *_: None

    def mark(t, name):
        r.receive('log', f'D/PetVoice( 1234): {name} +{t-1000}ms')

    def mic(t, n, event):
        r.receive('test', f'MIC101 {t} R{n} {event}')

    r.receive('log', 'D/PetScreen( 1234): t0=1000')
    mark(1100, 'personal-route-ready')
    mark(1200, 'capture-frame')
    mark(1300, 'uplink-frame')
    mark(1320, 'screen-preflight-start')
    mark(1370, 'screen-preflight-ready')
    mic(1350, 0, 'ISOLATED')
    mic(1400, 0, 'READY builtin=1 recorder=1 player=1 sampling=1')
    for turn in range(1, r.args.count+1):
        start = turn * 14000
        page, wav = turn-1, turn
        end = start + 220 + active_length(wav)
        mic(start-300, turn, f'PLAY page={page} wav={wav}')
        r.plays.append(dict(turn=turn, card=run.CARD_NAMES[page], wav=wav,
                            start_phone=start, end_phone=end+350))
        if turn == 1:
            mark(start+220, 'capture-signal')
        if turn == 1 or mode != 'missing-onset':
            mark(start+220, 'screen-signal')
        mark(start+830, 'screen-signal')
        mark(start+870, 'screen-asr-start')
        mark(start+1140, 'screen-draft')
        mark(start+2000, 'screen-draft')
        if mode != 'fallback':
            mark(end-1500, 'screen-prefetch')
        mark(end+170, 'screen-commit')
        mark(end+340, 'screen-ignore')
        mark(end+1230, 'speech-end-est')  # ambient noise, must not replace the fixed anchor
        mark(end+1300, 'user-final')
        mic(end+1320, turn, 'QUESTION match=1')
        mark(end+1500, 'screen-audio')  # premature acknowledgment
        mark(end+1550, 'screen-tool')
        if mode == 'interrupted' and turn == 2:
            mark(end+1580, 'user-final')
            mic(end+1610, turn, 'QUESTION match=0')
            mic(end+1620, turn, 'ERROR UNEXPECTED_SPEECH')
            break
        frames = 0 if mode == 'no-uplink' else 12
        r.receive('log', f'D/PetScreen( 1234): frames={frames} jpeg=4300 body=5050 prepare=1 connect=1 write=1 wait=431 read=1 status=200')
        mark(end+1560, 'screen-vision')
        mark(end+1570, 'screen-sent')
        mark(end+2500, 'screen-audio')
        mark(end+2680, 'screen-write')
        if mode != 'no-playback':
            mark(end+2700, 'screen-playing')
        mic(end+2840, turn, 'ANSWER match=1')
        if mode != 'no-match':
            number = run.CARD_NAMES[page].split('-')[-1]
            mic(end+3600, turn, f'MATCH page={page} number={number} color=1 shape=1 head=1 recorder=1')
    r.receive('log', 'D/PetVoice( 1234): random subtitle +9000ms')
    r.receive('log', 'D/PetScreen( 1234): frames=100 text=secret')
    r.receive('test', 'MIC101 8500 R1 ANSWER raw response')
    mic(end+4000, turn, 'STOPPED ok=1')
    r.receive('test', 'INSTRUMENTATION_CODE: 0' if mode == 'interrupted' else 'INSTRUMENTATION_CODE: -1')
    r.receive('test', None)
    r.system_idle = True
    r.log('SYSTEM_IDLE')
    ok = r.summary()
    assert ok == (mode in ('prefetch', 'fallback'))
    assert 'secret' not in (folder/'events.log').read_text()
    assert 'raw response' not in (folder/'events.log').read_text()
    result = json.loads(subprocess.check_output(
        [sys.executable, '-B', str(run.HERE/'compare.py'), str(folder)]))
    if ok:
        assert result['first_verified'] == 1 and result['question_end_to_play_median_ms'] == 2700
        for row in result['results']:
            assert row['first_pcm'] == 2500 and row['capture_delay'] == 220
            assert row['marker_counts']['screen-signal'] == 2
            assert row['marker_counts']['screen-draft'] == 2
            assert row['marker_counts']['screen-ignore'] == 1
            assert row['last_loud_frame_minus_est_end'] == 1230
            assert row['vision'] == 10 and row['http_total'] == 435
        if two:
            assert result['followup_question_end_to_play_median_ms'] == 2700
            assert result['prefetched_before_final'] == 2
        else:
            assert result['prefetch_lead_over_tool_median_ms'] is None
    elif mode == 'interrupted':
        assert result['results'][1]['failure'] == 'UNEXPECTED_SPEECH'
    else:
        assert not result['results'][-1]['turn_verified']


def main():
    for wav in run.PROMPTS:
        assert run.Run.wav(wav).is_file()
    try:
        run.Run.wav(4)
        raise AssertionError('unexpected prompt')
    except RuntimeError:
        pass
    assert [active_length(i) for i in (1,2,3)] == [5830,5320,5050]
    assert run.VOICE_EVENT.fullmatch('D/PetVoice: screen-sent +200ms')
    assert run.VOICE_EVENT.fullmatch('D/PetVoice  ( 1234): screen-asr-start +200ms')
    assert run.MIC_EVENT.fullmatch('MIC101 1234 R1 PLAY page=1 wav=2')
    assert not run.MIC_EVENT.fullmatch('MIC101 1234 R1 ANSWER raw response')
    for mode in ('prefetch','fallback','interrupted','missing-onset','no-uplink','no-playback','no-match'):
        with tempfile.TemporaryDirectory() as path:
            with contextlib.redirect_stdout(io.StringIO()):
                simulate(Path(path), mode)
        print('PASS', mode)


if __name__ == '__main__':
    main()
