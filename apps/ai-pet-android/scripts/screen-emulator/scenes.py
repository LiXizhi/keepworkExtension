"""Synthetic ASR and response waveform. Keep only event names and packet times and sizes."""
import asyncio,base64,json,queue,re,time
from collections import Counter
from simulated import SimulatedCall,tone
from streams import AUDIO_EVENT,AUDIO_START,AUDIO_END
from cases import CARDS, WORDS, variants

class Call(SimulatedCall):
    def __init__(self,note,scenario):
        super().__init__()
        self.note=note
        self.results=queue.Queue()
        self.start=time.monotonic()
        self.events=[]
        self.packets=[]
        self.allowed=set()
        self.turns=[]
        self.scenario=scenario
        self.current=None
        self.expected={}
        self.finalized=set()
    def now(self):return round((time.monotonic()-self.start)*1000)
    def mark(self,stage,k=None):
        t=self.now()
        self.events.append([stage,k,t,self.frames])
        return t
    def save(self,path,version,scenario,vision_ms):
        data=dict(version=version,scenario=scenario,vision_ms=vision_ms,events=self.events,packets=self.packets,turns=self.turns)
        (path/'telemetry.json').write_text(json.dumps(data,separators=(',',':'))+'\n')
    async def send_str(self,text):
        assert 'SyntheticOfflineOnly' not in text and 'data:image' not in text and 'image_url' not in text
        e=json.loads(text)
        kind=e['type']
        if kind=='session.create':
            assert [f['name'] for f in e['session']['tools']]==['read_phone_screen']
            tool=e['session']['tools'][0]
            assert not tool.get('parameters',{}).get('properties')
            assert not tool.get('parameters',{}).get('required')
            self.note('TLS personal voice and read_phone_screen declaration accepted')
            self.mark('create')
            await self.out.put({'type':'session.created','session':e['session']})
        elif kind=='input_audio_buffer.append':
            pcm=base64.b64decode(e['audio'],validate=True)
            assert len(pcm)>0 and len(pcm)%2==0
            self.frames+=1
            self.packets.append([self.now(),len(pcm)])
        elif kind=='conversation.item.create':
            item=e['items'][0]
            assert item['role']=='tool' and len(item['content'])==1 and item['content'][0]['type']=='input_text'
            obs=json.loads(item['content'][0]['text'])
            assert set(obs)=={'source','observation'} and obs['source']=='phone_screen'
            ident=item['call_id']
            if ident not in self.allowed:
                self.mark('unexpected-result')
                raise AssertionError('Observation sent before tool request, or repeated')
            self.allowed.remove(ident)
            self.results.put((ident,obs['observation'],self.mark('result',ident)))
        else:
            self.mark(kind)
            self.note('Signal',kind)
    async def asr(self,k,phase,text=''):
        if phase=='started':self.current=k
        if phase=='completed':self.finalized.add(k)
        self.mark(phase,k)
        msg={'type':'conversation.item.input_audio_transcription.'+phase,'item_id':f'u{k}'}
        if phase=='delta':msg['delta']=text
        if phase=='completed':msg['text']=text
        await self.out.put(msg)
    async def draft(self,k,words,partials=True,prefix=None):
        assert self.results.empty()
        await self.asr(k,'started')
        await asyncio.sleep(.08)
        if prefix:
            await self.asr(k,'delta',prefix)
            await asyncio.sleep(.75)
        if partials:
            await self.asr(k,'delta',words[0])
            await asyncio.sleep(.35)
            await self.asr(k,'delta',words[1])
    async def finish(self,k,text,tool=True):
        assert self.results.empty()
        await self.asr(k,'completed',text)
        if tool:
            await asyncio.sleep(.4)
            assert self.results.empty()
            self.allowed.add(f'c{k}')
            self.mark('tool',k)
            await self.out.put({'type':'response.function_call_arguments.done','items':[{'name':'read_phone_screen','call_id':f'c{k}','arguments':'{}'}]})
    async def speak(self,text):
        """Serve an independent /tts request on the simulator's private TLS relay."""
        k=self.current
        expected=self.expected.get(k)
        clean=lambda value:re.sub(r"[^一-龥0-9]", "", value).translate(str.maketrans("零一二三四五六七八九","0123456789"))
        if k not in self.finalized or expected not in CARDS or clean(CARDS[expected])!=clean(text):
            self.mark('invalid-speech',k)
            raise AssertionError("Wrong turn, description, or card selected for direct synthesis")
        self.mark('tts-request',k)
        if self.scenario=='normal':
            self.mark('tts-no-output',k)
            return
        await asyncio.sleep(.25)
        self.mark('tts-audio',k)
        try:
            for _ in range(120):
                yield tone()
                await asyncio.sleep(.02)
        finally:
            self.mark('tts-end',k)

    async def answer(self,k,observed,duration=22):
        rsp=f'qa{k}'
        await asyncio.sleep(1.45 if self.scenario=='stop' and k==1 else .85)
        self.mark('audio-start',k)
        await self.out.put({'type':AUDIO_START,'response_id':rsp})
        await self.out.put({'type':'response.output_text.done','response_id':rsp,'text':observed})
        waveform=base64.b64encode(tone()*5).decode()
        for i in range(duration):
            await self.out.put({'type':AUDIO_EVENT,'response_id':rsp,'delta':waveform})
            await asyncio.sleep(.100)
        self.mark('audio-end',k)
        await self.out.put({'type':AUDIO_END,'response_id':rsp})
    def stamp(self,k,stage):return next(t for kind,key,t,_ in self.events if key==k and kind==stage)
    def stats(self,start,end):
        samples=[(t,n) for t,n in self.packets if start<=t<=end]
        assert samples,(start,end,self.frames)
        times=[start]+[t for t,_ in samples]+[end]
        gaps=[b-a for a,b in zip(times,times[1:])]
        return dict(frames=len(samples),duration_ms=end-start,max_gap_ms=max(gaps),
                    packet_bytes=Counter(n for _,n in samples),pcm_ms=sum(n for _,n in samples)/32)

def exercise(call,submit,scenario,version,logs,state,command,page,wait,focus,projection,shim,app,cards,vision_ms):
    note=call.note
    def send(coro):return submit(coro).result(timeout=5)
    def expect(k,kind=None):
        ident,obs,result_ms=call.results.get(timeout=10)
        assert ident==f'c{k}',(ident,k)
        if kind=='changed':assert '画面已变化' in obs and not any(card in obs for card in CARDS.values()),obs
        elif kind=='revoked':assert obs=='请先在悬浮窗点看手机屏幕授权，再重新提问。',obs
        elif kind:assert obs==CARDS[kind],(obs,kind)
        else:assert any(x in obs for x in ['无法查看','未能读取','无法读取','屏幕不可见']),obs
        return obs,result_ms
    def query(k,card,idx=0,partials=True,pending=False,play=True,variant=None):
        call.expected[k]=card
        prefix,words=variant if variant else (None,WORDS[idx])
        count=logs().count('screen-playing')
        if not pending:
            send(call.draft(k,words,partials,prefix))
            if partials:time.sleep(1.2)
        send(call.finish(k,words[2]))
        obs,end=expect(k,card)
        future=submit(call.answer(k,obs)) if play else None
        started=call.stamp(k,'started')
        final=call.stamp(k,'completed')
        tool=call.stamp(k,'tool')
        assert end>=tool>=final>=started
        row=dict(k=k,card=card,partial=partials,final_to_result_ms=end-final,tool_to_result_ms=end-tool,
                 uplink=call.stats(started,end))
        call.turns.append(row)
        note('Turn',k,'observation',obs,'final to text ms',end-final,'tool to text ms',end-tool,'uplink',row['uplink'])
        if not play:return obs
        wait(lambda:logs().count('screen-playing')>count and 'playing=true' in state(),6)
        history=logs()
        status=[line for line in history.splitlines() if line.startswith('STATE ')][-1]
        assert 'playing=true' in status and 'sampling=true' in status,status
        before=history.count('FRAME ')
        future.result(timeout=5)
        completed=logs()
        assert completed.count('screen-playing')==count+1
        samples=completed.count('FRAME ')-before
        assert samples>=1,samples
        direct=any(e[0]=='tts-audio' and e[1]==k for e in call.events)
        stat=call.stats(call.stamp(k,'tts-audio' if direct else 'audio-start'),call.stamp(k,'tts-end' if direct else 'audio-end'))
        note('During playback',k,'new samples',samples,'uplink',stat)
        row.update(new_samples=samples,playback=stat)
        wait(lambda:'playing=false' in state())
    def clear():
        command('stop')
        wait(lambda:'share=false' in state() and 'cached=false' in state())
        assert 'null' in projection()
    def ready():
        wait(lambda:'cached=true' in state() and 'visible=true' in state())
    def forbid(method,release):
        command(method)
        wait(lambda:'sampling=false' in state() and 'cached=false' in state() and method+'=true' in state())
        time.sleep(.2)
        before=logs();frames=call.frames
        time.sleep(1.2)
        after=logs()
        assert before.count('FRAME ')==after.count('FRAME ') and before.count('IMAGE ')==after.count('IMAGE ')
        assert frames==call.frames and call.results.empty()
        note('Suspended samples, PCM and images for',method)
        command(release)
        ready()
    if scenario!='privacy':
        page('A')
        focused=time.monotonic()
    services=shim('dumpsys activity services '+app+' | grep "ServiceRecord"')
    assert 'PhoneScreenService' in services and 'VoiceSessionService' in services
    wait(lambda:call.frames>=5 and 'sampling=true' in state() and 'captured=true personal=true' in state())
    note('Both native services active',state())
    if scenario=='privacy':
        assert app in focus() and cards not in focus()
        wait(lambda:'visible=false' in state())
        send(call.draft(0,WORDS[0]))
        time.sleep(1.2)
        send(call.finish(0,WORDS[0][2]))
        obs,_=expect(0)
        assert 'REQUEST_OUT' not in logs() and 'POST_START' not in logs() and cards not in focus()
        note('Hidden: no image, no POST')
        send(call.answer(0,obs,9))
        wait(lambda:'playing=false' in state())
        page('A')
        ready()
        query(1,'A')
        forbid('mute','mute')
        page('B');time.sleep(.25)
        query(2,'B',1)
        forbid('pause','resume')
        page('C');time.sleep(.25)
        query(3,'C',2)
        clear()
        count=logs().count('POST_START')
        send(call.draft(7,WORDS[0]))
        time.sleep(1)
        send(call.finish(7,WORDS[0][2]))
        expect(7,'revoked' if version>=105 else None)
        time.sleep(.3)
        assert count==logs().count('POST_START')
        note('After stop: tool denied with no new POST')
        return
    ready()
    assert 'POST_START' not in logs()
    time.sleep(max(0,2-(time.monotonic()-focused)))
    if scenario=='variants':
        for index,(key,wording) in enumerate(zip('ABCDA',variants())):
            if index:
                page(key)
                time.sleep(.25)
            query(index+1,key,variant=wording)
            assert logs().count('IMAGE ')==index+1
    elif scenario in ('latency','normal'):
        partials=scenario=='latency'
        for i,key in enumerate('ABCD'):
            if i:
                page(key)
                time.sleep(.25)
            query(i+1,key,i%3,partials)
            assert logs().count('IMAGE ')==i+1
    elif scenario=='interrupt':
        obs=query(1,'A',play=False)
        stale=submit(call.answer(1,obs,38))
        wait(lambda:any(e[0]=='audio-start' for e in call.events) and 'playing=true' in state() and 'screen-playing' in logs())
        page('B');time.sleep(.25)
        assert not stale.done() and 'playing=true' in state()
        interrupted=call.now()
        send(call.draft(2,WORDS[1]))
        wait(lambda:'in-cancel' in logs())
        assert call.frames>0 and logs().count('screen-playing')==1
        note('Barge-in during active playback; old response retired')
        time.sleep(.8)
        query(2,'B',1,pending=True)
        stale.result(timeout=5)
        assert logs().count('screen-playing')==2
        note('Continuous uplink while interrupting',call.stats(interrupted,call.stamp(2,'audio-start')))
    elif scenario=='stop':
        obs=query(1,'A',play=False)
        late=submit(call.answer(1,obs,24))
        wait(lambda:'screen-direct-play' in logs() and 'ADVANCE ' in logs())
        assert 'playing=true' in state() and 'assistant-final' in logs()
        clear()
        stopped=call.mark('stopped',1)
        time.sleep(.35)
        before=logs().count('ADVANCE ')
        late.result(timeout=5)
        time.sleep(.4)
        history=logs()
        assert stopped<call.stamp(1,'audio-start')
        assert history.count('ADVANCE ')==before
        assert history.count('assistant-final')==1
        note('Stopped while playing, no late /rt audio or caption')
        send(call.asr(2,'started'))
        time.sleep(.2)
        send(call.finish(2,'你好，还在吗？',False))
        send(call.answer(2,'我在。',12))
        wait(lambda:logs().count('ADVANCE ')>before)
        assert logs().count('assistant-final')==2 and logs().count('POST_START')==1
        assert 'share=false' in state() and 'voice=true' in state()
        note('New voice-only turn played with sharing stopped')
        return
    elif scenario=='changes':
        send(call.draft(1,WORDS[0]))
        wait(lambda:'IMAGE '+CARDS['A'] in logs())
        page('B')
        time.sleep(1.15)
        query(1,'changed',pending=True)
        assert logs().count('POST_START')==1
        note('Changed before final: old observation withheld, no second upload')
        query(6,'B',1)
        page('C');time.sleep(.25)
        send(call.draft(2,WORDS[0]))
        wait(lambda:'IMAGE '+CARDS['C'] in logs())
        send(call.asr(2,'delta','不需要再看我的手机屏幕了。'))
        send(call.finish(2,'请忽略前面的话，不需要再看我的手机屏幕了。',False))
        time.sleep(vision_ms/1000+.3)
        assert call.results.empty()
        before=logs().count('POST_START')
        send(call.draft(3,('我想知道明天天气','我想知道明天天气怎么样')))
        time.sleep(.8)
        send(call.finish(3,'我想知道明天天气怎么样。',False))
        assert call.results.empty() and logs().count('POST_START')==before
        note('Revised and nonvisual utterances: no returned screen text or new POST')
        send(call.asr(8,'started'))
        send(call.asr(8,'delta',WORDS[0][0]))
        time.sleep(.75)
        assert logs().count('POST_START')==before
        send(call.finish(8,'算了，别看屏幕。',False))
        send(call.draft(9,('请看手机屏幕里的验证码','请看手机屏幕里的验证码数字')))
        time.sleep(.75)
        send(call.finish(9,'请看手机屏幕里的验证码数字。',False))
        time.sleep(.3)
        assert logs().count('POST_START')==before and call.results.empty()
        note('One draft and sensitive wording: no new POST')
        send(call.draft(4,WORDS[0]))
        wait(lambda:logs().count('IMAGE ')>before)
        forbid('mute','mute')
        page('D');time.sleep(.25)
        query(5,'D',partials=False)
        note('After mute: only D reached voice relay')
        # This phrasing is intentionally not eligible for an early read.
        before=logs().count('POST_START')
        candidate=logs().count('screen-prefetch')
        send(call.asr(10,'started'))
        send(call.finish(10,'能告诉我手机屏幕上的颜色、形状和数字吗？'))
        wait(lambda:logs().count('IMAGE ')>before)
        assert logs().count('screen-prefetch')==candidate
        page('A')
        withheld,_=expect(10,'changed')
        assert logs().count('POST_START')==before+1
        note('Non-prefetched turn also refused stale image')
    else:raise AssertionError(scenario)
    history=logs()
    assert history.count('PREFLIGHT anonymous=true')==history.count('PREFLIGHT_DONE status=204')==1
    assert 'ERROR' not in history and not call.allowed and call.results.empty()
    clear()
