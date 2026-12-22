"""Timing rules shared by the physical QA driver and offline comparison."""
import array
from functools import lru_cache
from pathlib import Path
import sys
import wave

BASE = Path(__file__).resolve().parent / 'prompts'
STAGES = ('user-final', 'screen-tool', 'screen-vision', 'screen-sent',
          'screen-audio', 'screen-write', 'screen-playing')
CARD_NAMES = ('red-circle-583', 'blue-triangle-926', 'green-square-741')
MAX_TURNS = 5


def prompt_number(build, turn, page):
    if build == 101 and turn in (1, 2):
        return 1 if turn == 1 else 3 if page == 2 else 2
    if build == 102 and 1 <= turn <= MAX_TURNS:
        return 1 if turn == 1 else 2 if turn % 2 == 0 else 3
    raise ValueError('Unsupported test version or turn')


@lru_cache(maxsize=3)
def active_length(wav):
    """Exactly the 98 threshold and 10 ms windows, only on known Mac test clips."""
    if wav not in (1, 2, 3):
        raise ValueError('Unknown clip')
    with wave.open(str(BASE / f'{wav}.wav'), 'rb') as f:
        if (f.getnchannels(), f.getsampwidth(), f.getframerate()) != (1, 2, 16000):
            raise ValueError('Unexpected clip format')
        data = array.array('h', f.readframes(f.getnframes()))
    if sys.byteorder != 'little':
        data.byteswap()
    active = [i for i in range(0, len(data), 160)
              if sum(x*x for x in data[i:i+160]) > 160 * 232**2]
    if not active:
        raise ValueError('Empty test signal')
    return (active[-1] + 160 - active[0]) // 16


def stamps(voice, t0, start, stop):
    """Preserve every event, including retriggers, in the interval for this prompt."""
    by_name = {}
    for name, offset in voice:
        t = t0 + offset
        if start <= t <= stop:
            by_name.setdefault(name, []).append(t)
    for values in by_name.values():
        values.sort()  # stageAt can report an earlier mic tick asynchronously.
    first = {name: values[0] for name, values in by_name.items()}
    # Acknowledgments before the observation should not count as answers.
    for name in ('screen-audio', 'screen-write', 'screen-playing'):
        first.pop(name, None)
        for t in by_name.get(name, []):
            if 'screen-sent' in first and t >= first['screen-sent']:
                first[name] = t
                break
    return first, by_name


def anchor(row):
    # 98 reported capture-signal only once. 100 emits a new screen-signal
    # per audible onset. Never move the time anchor to a later burst of noise.
    name = 'capture-signal' if row['turn'] == 1 else 'screen-signal'
    stamp = row['events_phone'].get(name)
    start = row.get('start_phone')
    if start is None or stamp is None or not 0 < stamp - start < 500:
        return None
    length = active_length(row['wav'])
    return dict(estimated_end=name + ' + active_duration', capture_delay=stamp-start,
                onset=name, active_duration=length, estimated_end_phone=stamp+length)


def check_turn(row):
    if not row['matched']:
        return 'INCOMPLETE'
    if row.get('turn') == 1 and row.get('wav') != 1:
        return 'WRONG_PROMPT'
    http = row['http']
    if http.get('status') != 200 or http.get('frames', 0) <= 0 or http.get('jpeg', 0) <= 0:
        return 'NO_HTTP_EVIDENCE'
    ts = row['events_phone']
    # The direct path can publish its full subtitle on the first audio chunk.
    # A subsequent stream error is explicit evidence of an incomplete reply.
    if 'screen-direct-interrupted' in ts:
        return 'DIRECT_INTERRUPTED'
    if not all(k in ts for k in STAGES):
        return 'MISSING_STAGE'
    if not all(len(row['all_events_phone'][k]) == 1 for k in
               ('user-final', 'screen-tool', 'screen-vision', 'screen-sent')):
        return 'AMBIGUOUS_TURN'
    info = anchor(row)
    if not info:
        return 'SIGNAL_NOT_ALIGNED'
    order = [info['estimated_end_phone']] + [ts[k] for k in STAGES]
    if order != sorted(order) or not row['start_phone'] < row.get('end_phone', 0) < ts['screen-playing']:
        return 'ORDER_NOT_VERIFIED'
    return None
