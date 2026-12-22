"""Check the physical Redmi runs from redacted events. All times are milliseconds."""
import json
from pathlib import Path
import re
import statistics
import sys

from timing import CARD_NAMES, anchor, check_turn, prompt_number, stamps

MARKERS = ('screen-signal', 'screen-asr-start', 'screen-draft', 'screen-commit',
           'screen-prefetch', 'screen-ignore', 'screen-tool', 'screen-vision',
           'screen-read-done', 'screen-direct-start', 'screen-direct-play', 'screen-direct-interrupted',
           'screen-sent', 'screen-audio', 'screen-write', 'screen-playing')
VOICE = re.compile(r'^PetVoice ([a-z0-9-]+) \+(\d+)ms$', re.M)


def require(cond, reason):
    if not cond:
        raise ValueError(reason)


def read(path):
    return json.loads(path.read_text())


def median(rows, key):
    values = [r[key] for r in rows if r.get(key) is not None]
    return statistics.median(values) if values else None


def check_call(folder):
    """Recover timing from events independently of the host driver's pass flag."""
    label = folder.name
    raw = read(folder / 'result.json')
    log = (folder / 'events.log').read_text()
    build = raw['build']
    require(build in (101, 102), 'Unexpected application build')
    require(set(re.findall(r'^MIC(\d+) ', log, re.M)) == {str(build)}, 'Mismatched instrumentation log')
    require(raw['stopped'] and raw['system_idle'] and 'SYSTEM_IDLE' in log
            and 'STOPPED ok=1' in log and 'EMERGENCY_STOP' not in log,
            label + ' needs an explicit normal shutdown check')
    times = [(k, int(t)) for k,t in VOICE.findall(log)]
    t0 = [int(t) for t in re.findall(r'^PetScreen t0=(\d+)$',log,re.M)]
    first = {k:t for k,t in reversed(times)}
    error = re.search(rf'^MIC{build} \d+ R(\d+) ERROR ([A-Z_]+)$',log,re.M)
    if not raw['turns']:
        yield dict(run=label, turn=1, turn_verified=False, call_verified=False,
                   stopped=raw['stopped'], failure=error[2] if error else 'NO_PROMPT')
        return
    require('READY builtin=1 recorder=1 player=1 sampling=1' in log, 'Missing hardware evidence')
    require('R0 ISOLATED' in log, 'Missing isolation check')
    require({'capture-frame','uplink-frame','personal-route-ready'} <= first.keys(), 'Missing personal uplink')
    require(sum(k == 'screen-preflight-start' for k,t in times) <= 1, 'Duplicate preflight')
    require(len(t0) == 1, 'Missing or ambiguous clock origin')
    http = [dict((k, int(v)) for k,v in re.findall(r'([a-z]+)=(\d+)', line))
            for line in log.splitlines() if line.startswith('PetScreen frames=')]
    if raw['verified']:
        require(not error and len(raw['turns']) == raw['requested'] == len(http)
                == sum(k == 'screen-tool' for k,t in times), 'Unexpected tool/HTTP count')
    for idx, row in enumerate(raw['turns'], start=1):
        i = row['turn']
        require(i == idx, 'Unexpected turn number')
        item = dict(run=label, build=build, turn=i, card=row['card'], wav=row['wav'], call_verified=raw['verified'],
                    stopped=raw['stopped'], turn_verified=row['verified'])
        if build == 102:
            flags = re.findall(rf'^MIC102 \d+ R{i} ASR (wav=[123] page=[01] night=[01] liquid=[01] screen=[01] phone=[01] again=[01])$',log,re.M)
            item['prompt_flags'] = [dict((k,int(v)) for k,v in re.findall(r'([a-z]+)=(\d+)', f)) for f in flags]
            require(item['prompt_flags'] == row['prompt_flags'], 'Prompt metadata mismatch')
        if not row['verified']:
            reason = error[2] if error and int(error[1]) == i else row.get('failure', 'INCOMPLETE')
            yield dict(**item, failure=reason,
                       marker_counts={k: len(row['all_events_phone'].get(k, [])) for k in MARKERS})
            continue
        page = CARD_NAMES.index(row['card'])
        number = row['card'].split('-')[-1]
        expected_wav = prompt_number(build, i, page)
        require(row['wav'] == expected_wav and
                (i == 1 or page == (CARD_NAMES.index(raw['turns'][i-2]['card']) + 1) % 3),
                'Wrong page or test WAV')
        match = re.search(rf'^MIC{build} (\d+) R{i} MATCH page={page} number={number} color=1 shape=1 head=1 recorder=1$',
                          log, re.M)
        require(match and f'R{i} QUESTION match=1' in log and f'R{i} ANSWER match=1' in log
                and f'R{i} QUESTION match=0' not in log and f'R{i} PLAY page={page} wav={expected_wav}' in log,
                'Missing prompt, number, shape, color or playback match')
        ts, all_events = stamps(times, t0[0], row['start_phone'], int(match[1]))
        require(row['events_phone'] == ts and row['all_events_phone'] == all_events,
                'Event summary does not match phone clock')
        require(len(http) >= i and row['http'] == http[i-1], 'Missing HTTP metadata')
        require(not check_turn(row), 'Timing or call evidence failed')
        info = anchor(row)
        require(info == row['anchor'], 'Inconsistent question anchor')
        end = info['estimated_end_phone']
        data = row['http']
        prefetch = ts.get('screen-prefetch')
        tool = ts['screen-tool']
        avail = ts['screen-vision']
        # This is the portion of the image request still on the critical path.
        # An early request can finish before the real tool callback is available.
        remainder = avail - tool
        item.update(info)
        item.update(question_end_to_play=ts['screen-playing']-end, first_pcm=ts['screen-audio']-end,
                    asr=ts['user-final']-end, routing=tool-ts['user-final'],
                    vision=remainder, send=ts['screen-sent']-avail, voice=ts['screen-audio']-ts['screen-sent'],
                    head=ts['screen-playing']-ts['screen-audio'],
                    preflight_completed_before_tool=first.get('screen-preflight-ready',float('inf')) < tool-t0[0],
                    write=data['write'], wait=data['wait'], frames=data['frames'],
                    afplay_exit_to_play=ts['screen-playing']-row['end_phone'],
                    last_loud_frame_minus_est_end=ts['speech-end-est']-end if 'speech-end-est' in ts else None,
                    prefetch_before_final=prefetch is not None and prefetch < ts['user-final'],
                    prefetch_lead_over_tool=tool-prefetch if prefetch is not None else None,
                    prefetch_to_vision=avail-prefetch if prefetch is not None else None,
                    direct_start_to_play=ts['screen-direct-play']-ts['screen-direct-start']
                        if 'screen-direct-play' in ts and 'screen-direct-start' in ts else None,
                    http_total=sum(data[k] for k in ('prepare','connect','write','wait','read')),
                    marker_counts={k:len(all_events.get(k, [])) for k in MARKERS},
                    relative_to_question_end={k:[t-end for t in times] for k,times in all_events.items()
                                              if k.startswith('screen-') or k in ('user-final','speech-end-est')})
        yield item
    if not raw['verified'] and all(r['verified'] for r in raw['turns']):
        # A call can end between the first answer and launching the next clip.
        yield dict(run=label, turn=int(error[1]) if error else len(raw['turns'])+1, turn_verified=False,
                   call_verified=False, stopped=raw['stopped'], failure=error[2] if error else 'CALL_NOT_VERIFIED')


def summary(folders):
    require(folders and len({f.resolve() for f in folders}) == len(folders), 'Need distinct physical trials')
    rows = [row for folder in folders for row in check_call(folder)]
    # A copy of a trial must not create another cold-start measurement.
    origins = [origin for folder in folders for origin in re.findall(
        r'^PetScreen t0=(\d+)$', (folder/'events.log').read_text(), re.M)]
    require(len(set(origins)) == len(origins), 'Repeated call origin')
    first = [r for r in rows if r['turn'] == 1 and r['turn_verified']]
    follow = [r for r in rows if r['turn'] > 1]
    passed = [r for r in rows if r['turn_verified'] and r['question_end_to_play'] < 2000]
    builds = sorted({r['build'] for r in rows if 'build' in r})
    d = dict(first_attempts=len(folders), first_verified=len(first), units='ms',
             followup_attempts=len(follow), followup_verified=sum(r['turn_verified'] for r in follow),
             followup_question_end_to_play_median_ms=median(follow,'question_end_to_play'),
             prefetched_before_final=sum(r.get('prefetch_before_final', False) for r in rows),
             under_2s_verified=len(passed), builds=builds,
             stable_under_2s=(builds == [102] and len(first) >= 3 and len(follow) >= 3
                               and len(passed) == len(rows) and all(r['call_verified'] for r in rows)))
    for key in ('question_end_to_play','first_pcm','asr','routing','vision','voice','write','wait',
                'prefetch_lead_over_tool','http_total','head'):
        d[key + '_median_ms'] = median(first,key)
    d['results'] = rows
    return d


if __name__ == '__main__':
    folders = [Path(n) for n in sys.argv[1:]]
    print(json.dumps(summary(folders), ensure_ascii=False, indent=2))
