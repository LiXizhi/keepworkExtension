"""Protocol adapters shared by the live relay and the in-memory simulation."""
import asyncio
import base64
import json
import re
import struct
import time
import uuid
from collections import deque
from contextlib import aclosing, asynccontextmanager
from functools import partial

import aiohttp
from aiohttp import WSMsgType
from yarl import URL

import compact_tts as codec
import recovery

RT_URL = "wss://openspeech.bytedance.com/api/v3/duplex/realtime/dialogue"
TTS_URL = "https://voice.cn-beijing.volces.com/api/v3/text-to-speech/{}/streaming"
MODEL = "1.2.6.1"
SYNTH = "doubao-seed-tts-3.0"
PCM_CHUNK = 65536
# The phone decodes whole events and can combine consecutive events during
# preroll. Keep every TTS write under 16 KiB with Base64/JSON.
TTS_PCM_CHUNK = 24 * 2 * 250
TTS_READ_BUFFER = 1024 * 1024
EVENT_LIMIT = 240 * 1024
AUDIO_EVENT = "response.output_audio.delta"
AUDIO_START = "response.output_audio.started"
AUDIO_END = "response.output_audio.done"
TTS_CLOSED = "TTS_STREAM_FINAL_REASON_CLOSED"
RT_INPUT = frozenset({
    "conversation.item.create", "response.cancel", "speech_text_buffer.commit",
    "input_audio_buffer.append", "input_audio_buffer.commit",
    "input_audio_mute.commit", "input_audio_unmute.commit", "session.update",
})


class BadFrame(Exception):
    pass


class ProviderFailure(Exception):
    def __init__(self, status=None, code=None):
        self.status = status if isinstance(status, int) else None
        self.code = code if isinstance(code, int) or (isinstance(code, str) and code.isdecimal()) else None
        self.synthesis_reason = None
        super().__init__()


def require(condition):
    if not condition:
        raise BadFrame()


def encode(obj):
    return json.dumps(obj, ensure_ascii=False, allow_nan=False, separators=(",", ":"))


def parse(text):
    item = json.loads(text)
    require(type(item) is dict)
    return item


def validate_create(event, speaker):
    require(event.get("type") == "session.create")
    require(set(event) <= {"type", "event_id", "session", "extension"})
    s = event["session"]
    require(s["model"] == MODEL and set(s) <= {"model", "audio", "instructions", "tools"})
    require(isinstance(s.get("instructions", ""), str))
    tools = s.get("tools", [])
    require(type(tools) is list and all(t.get("type") == "function" for t in tools))
    a = s["audio"]
    require(set(a) == {"input", "output"} and a["output"]["voice"] == speaker)
    for direction, rate in (("input", 16000), ("output", 24000)):
        fmt = a[direction]["format"]
        require(fmt.get("type") == "pcm" and fmt.get("sample_rate", fmt.get("rate")) == rate)
    x = event["extension"]
    require(set(x) <= {"dialog", "tts"} and set(x.get("dialog", {})) <= {"dialog_context"})
    require(x["tts"] == {"extra": {"model_id": SYNTH}})


def validate_later(event):
    kind = event.get("type")
    require(kind in RT_INPUT)
    if kind == "session.update":
        # Preserve function updates without accepting a second voice, model or extension.
        require(set(event) <= {"type", "session", "event_id"} and set(event["session"]) == {"tools"})
        require(all(t.get("type") == "function" for t in event["session"]["tools"]))
    else:
        require("session" not in event and "extension" not in event)
    if kind == "input_audio_buffer.append":
        require(isinstance(event["audio"], str) and 0 < len(event["audio"]) <= 32000)


async def race(*coros):
    """Closing either side cancels the other, including a pending TLS handshake."""
    tasks = [asyncio.create_task(coro) for coro in coros]
    try:
        done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        for task in done:
            task.result()
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)


async def send_audio(ws, data, event=None):
    # Only the realtime socket passes a provider event with its own metadata.
    chunk = PCM_CHUNK if event is not None else TTS_PCM_CHUNK
    for offset in range(0, len(data), chunk):
        frame = dict(event) if event else {"type": AUDIO_EVENT}
        frame["delta"] = base64.b64encode(data[offset:offset + chunk]).decode("ascii")
        text = encode(frame)
        require(len(text.encode("utf-8")) <= EVENT_LIMIT)
        await ws.send_str(text)


class ScreenEndpoint:
    """Guard the Android early end hint. Audio always passes through to server VAD."""

    def __init__(self):
        self.enabled = False
        self.reset()

    def reset(self):
        self.spoke = False
        self.quiet = 0
        self.pending = 0
        self.provider_stopped = False

    def received(self, kind, recovering=False):
        # A provider endpoint is not a transcript. Preserve a recent tail
        # solely for an opted-in handset's own guarded local request. Never
        # commit the same phrase upstream a second time.
        if (recovering and self.spoke and 0 < self.quiet <= 45
                and kind in ("input_audio_buffer.speech_stopped", "input_audio_buffer.committed")):
            self.provider_stopped = True
            return
        # The first recognition event can arrive after the last syllable.
        # It cannot generate a commit or flush a pending one. Keep a recent,
        # unsubmitted PCM tail for a fresh, ordered handset hint only.
        if kind == "conversation.item.input_audio_transcription.started":
            if self.pending or self.quiet > 45:
                self.reset()
            return
        if kind in ("conversation.item.input_audio_transcription.completed",
                    "input_audio_buffer.speech_started", "input_audio_buffer.speech_stopped",
                    "input_audio_buffer.committed", "response.canceled", AUDIO_START,
                    "response.function_call_arguments.done"):
            self.reset()

    def forward(self, event, now, local=None):
        kind = event["type"]
        if kind in ("session.create", "session.update"):
            self.enabled = any(t.get("name") == "read_phone_screen"
                               for t in event["session"].get("tools", []))
            self.reset()
        # A paired voice-only call needs the same verified quiet tail with
        # or without a screen declaration. Legacy calls remain pass-through.
        if not self.enabled and local is None:
            return True
        if kind == "input_audio_buffer.commit":
            if not self.spoke or self.pending:
                return False
            if self.quiet >= 15:
                return self._commit(local)
            # Only the bare Android hint is safe to reproduce. No delayed task.
            if self.quiet >= 8 and len(event) == 1:
                self.pending = now + 0.150
            return False
        if kind != "input_audio_buffer.append":
            self.reset()
            return True
        try:
            raw = base64.b64decode(event["audio"], validate=True)
        except ValueError:
            raw = b""
        if len(raw) not in (640, 1280):
            self.reset()
            if local:
                local.clear()
            return True
        # 20 ms of 16 kHz S16LE. The gate itself keeps counts only.
        voiced = False
        total_energy = 0
        for offset in range(0, len(raw), 640):
            samples = struct.unpack_from("<320h", raw, offset)
            energy = sum(s * s for s in samples)
            total_energy += energy
            if energy >= 320 * 180**2:
                self.reset()
                voiced = self.spoke = True
            elif self.spoke:
                self.quiet += 1
        if local:
            # Keep the stricter silence requirement for unwritten hints.
            # Once submitted, match the handset's sustained speech floor
            # (.14 on its -50..0 dB scale) over the actual 20/40 ms packet.
            local.append(raw, voiced, speech=total_energy >= (len(raw) // 2) * 232**2)
        return True

    def _commit(self, local):
        stopped = self.provider_stopped
        self.reset()
        if stopped and local:
            local.forwarded()
        return not stopped

    def take(self, now, local=None):
        if not self.pending:
            return False
        if now > self.pending:
            self.reset()
            return False
        if self.quiet < 15:
            return False
        return self._commit(local)


class _InputWindow:
    """One bounded pause for a stalled, established Android PCM stream."""

    # DoubaoRealtimeClient sends exactly these two fields. 640 bytes produce
    # 853 full sextets, two significant bits, and two padding characters.
    # Match the wire form so duplicate keys and extra fields cannot qualify.
    _PCM20 = re.compile(r'\{"type": ?"input_audio_buffer\.append", ?"audio": ?"[A-Za-z0-9+/]{853}[AQgw]=="\}')

    def __init__(self):
        self.start = time.monotonic()
        self.first_audio = self.last_pcm = self.origin = self.pcm_clock = None
        self.count = self.total = self.run = 0
        self.deferred = 0

    def _within_audio_time(self, now):
        # One frame may straddle the gap. Round milliseconds so a 20 ms
        # boundary does not depend on binary floating point precision.
        return (200 + self.deferred) * 20 <= round((now - self.origin) * 1000)

    async def admit(self, client, data, kind):
        now = time.monotonic()
        pcm = self._PCM20.fullmatch(data) is not None
        # A wireless stall can drain in several short batches. Track the
        # media time of this contiguous run, never crediting more than the
        # 300-frame FIFO. A control, nonstandard frame or long gap resets it.
        if self.last_pcm is not None and now - self.last_pcm > 6.05:
            self.pcm_clock = None
            self.run = 0
        if now - self.start >= 1:
            self.start, self.count, self.total = now, 0, 0
            self.origin, self.deferred = None, 0
            # 50 packets/s. A gap shorter than three seconds cannot
            # legitimately fill a 200-message window. The phone's FIFO
            # holds 300 packets. Do not bank time across longer gaps.
            if (self.run >= 25 and self.last_pcm - self.first_audio >= 1
                    and now - self.pcm_clock >= 3):
                self.origin = max(self.pcm_clock, now - 6)
        if not pcm and not self.deferred:
            self.origin = None
        if self.first_audio is None and kind == "input_audio_buffer.append":
            self.first_audio = now
        # Keep the original first-second allowance for 300 startup frames.
        initial = self.first_audio is not None and now - self.first_audio < 1
        size = len(data.encode("utf-8"))
        require(self.total + size < (832 if initial else 512) * 1024)
        if self.count >= (350 if initial else 200):
            # Check eligibility *before* sleeping. Hold just this packet,
            # in order, under the same disconnect/revocation race.
            require(pcm and self.origin is not None and not self.deferred and self._within_audio_time(now))
            await asyncio.sleep(self.start + 1.001 - now)
            now = time.monotonic()
            require(not client.closed and now - self.start >= 1)
            self.start, self.count, self.total = now, 0, 0
            self.deferred = 1
        elif self.deferred and kind == "input_audio_buffer.append":
            # A wait does not entitle the sender to another 200-frame
            # burst. Charge the 200 already sent against elapsed audio.
            require(pcm and self._within_audio_time(now))
            self.deferred += 1
        self.count += 1
        self.total += size
        self.run = self.run + 1 if pcm else 0
        self.last_pcm = now if pcm else None
        if not pcm or self.pcm_clock is None:
            self.pcm_clock = self.last_pcm
        else:
            self.pcm_clock = min(now, max(now - 6, self.pcm_clock + .020))
        return now


async def relay_rt(client, provider):
    gate = ScreenEndpoint()
    # VoiceRelay admits only paired clients. No model discovery on an offline gateway.
    local = recovery.Recognition(recovery.engine() if isinstance(provider, Doubao) else None, client)
    link = asyncio.get_running_loop().create_future()
    provider_error = None

    async def outgoing():
        first = True
        window = _InputWindow()
        async for msg in client:
            require(msg.type == WSMsgType.TEXT and link.done())
            event = parse(msg.data)
            kind = event.get("type")
            now = await window.admit(client, msg.data, kind)
            if kind == "baifan.asr.listen":
                require(set(event) == {"type", "enabled"} and type(event["enabled"]) is bool)
                local.listen(event["enabled"])
                gate.reset()
                continue
            meta = event.pop("baifan_recover", None) if kind == "input_audio_buffer.commit" else None
            require(not recovery.private_fields(event))
            if first:
                validate_create(event, provider.speaker)
                first = False
            else:
                validate_later(event)
            local.control(kind)
            if kind == "input_audio_buffer.commit":
                eligible = local.enabled and gate.spoke and not gate.pending
                local.hint(meta if eligible else None, gate.quiet * 20)
            if not gate.forward(event, now, local if local.enabled else None):
                if not gate.pending:
                    local.request = None
                continue
            # Normalize once before forwarding to avoid ambiguous JSON and duplicate keys.
            await link.result().send_str(encode(event))
            if kind == "input_audio_buffer.commit":
                local.forwarded()
            if gate.take(time.monotonic(), local):
                await link.result().send_str('{"type":"input_audio_buffer.commit"}')
                local.forwarded()

    async def incoming():
        nonlocal provider_error
        # The phone ignores ASR items already finalized or superseded by a
        # different item. Mirror that boundary only for this socket's local
        # endpoint and recovery. Never change or suppress a provider frame.
        retired = deque(maxlen=32)
        active_item = None

        def affects_input(kind, event):
            nonlocal active_item
            if not local.enabled or kind not in (
                    "conversation.item.input_audio_transcription.started",
                    "conversation.item.input_audio_transcription.delta",
                    "conversation.item.input_audio_transcription.completed"):
                return True
            final = kind.endswith(".completed")
            if final or kind.endswith(".delta"):
                # Whitespace-only events contain no new words. Keep the
                # authorized recovery alive without paying draft grace or
                # retiring this ID. An omitted final may seal a real draft.
                keys = ("text", "transcript") if final else ("delta",)
                fields = [event[key] for key in keys if event.get(key) is not None]
                if fields and all(isinstance(value, str) and not value.strip() for value in fields):
                    return False
            item = event.get("item_id")
            if isinstance(item, str) and 0 < len(item) <= 256:
                if item in retired:
                    return False
                if active_item and active_item != item:
                    retired.append(active_item)
                active_item = item
            if final and active_item:
                retired.append(active_item)
                active_item = None
            return True

        async with provider.realtime() as cloud:
            link.set_result(cloud)
            ready = {"type": "gateway.ready", "client_session_init": True}
            if local.model:
                ready["baifan_local_asr"] = True
            await client.send_json(ready)
            audio_open = False
            async for msg in cloud:
                if msg.type != WSMsgType.TEXT:
                    raise ProviderFailure()
                event = parse(msg.data)
                kind = event.get("type")
                # Only this socket's own recognizer may identify a local transcript.
                if not isinstance(kind, str) or recovery.private_fields(event):
                    continue
                if affects_input(kind, event):
                    gate.received(kind, local.enabled)
                    local.control(kind)
                if kind == "error":
                    detail = event.get("error")
                    code = event.get("code")
                    if "code" not in event and isinstance(detail, dict):
                        code = detail.get("code")
                    provider_error = ProviderFailure(code=code)
                    raise provider_error
                # The provider can start transcribing a new speaker turn without
                # closing the old response. Retire its ID in the Android state
                # machine before forwarding the new turn. Never send a vendor
                # cancel here: that could race and cancel the *next* answer.
                if kind == AUDIO_START:
                    audio_open = True
                elif kind in (AUDIO_END, "response.canceled"):
                    audio_open = False
                elif audio_open and kind == "conversation.item.input_audio_transcription.started":
                    audio_open = False
                    await client.send_json({"type": "response.canceled", "relay_barge_in": True})
                if kind in ("session.created", "session.updated"):
                    session = event.get("session", {})
                    audio = session.get("audio", {})
                    require(audio.get("output", {}).get("voice", provider.speaker) == provider.speaker)
                if len(msg.data.encode("utf-8")) <= EVENT_LIMIT:
                    await client.send_str(msg.data)
                elif kind == AUDIO_EVENT:
                    await send_audio(client, base64.b64decode(event["delta"], validate=True), event)
                else:
                    raise ProviderFailure()
    try:
        await race(outgoing(), incoming())
    except (ConnectionError, aiohttp.ClientConnectionError):
        # While the provider's context manager awaits the close handshake,
        # the next mic frame can fail first. Preserve an already decoded
        # provider error only for transport failures, never for a bad frame.
        if provider_error is not None:
            raise provider_error from None
        raise
    finally:
        await local.close()


async def relay_tts(client, provider):
    # VoiceRelay has admitted this paired socket. Only the live provider
    # offers a TLS warm-up. Never wait for it to succeed before synthesis.
    prepare = getattr(provider, "preconnect_tts", None)
    warmup = asyncio.create_task(prepare()) if prepare else None
    try:
        # Allow the phone's 13 s preconnection plus one second for transit.
        # This only covers the first text on an already paired TTS socket.
        msg = await client.receive(timeout=14)
    finally:
        if warmup is not None:
            warmup.cancel()
            await asyncio.gather(warmup, return_exceptions=True)
    if msg.type in (WSMsgType.CLOSING, WSMsgType.CLOSE, WSMsgType.CLOSED):
        return
    require(msg.type == WSMsgType.TEXT)
    event = parse(msg.data)
    require(set(event) == {"type", "text"} and event["type"] == "tts.speak")
    text = event["text"]
    require(type(text) is str and text.strip() and len(text) <= 240)

    async def synth():
        started, tail, length = False, b"", 0
        async with provider.speech(text) as source:
            async for piece in source:
                # A transport chunk may split a 16-bit PCM sample.
                length += len(piece)
                require(length <= 90 * 48000)
                data = tail + piece
                n = len(data) & ~1
                tail = data[n:]
                if n:
                    if not started:
                        await client.send_json({"type": AUDIO_START})
                        started = True
                    # Send every complete sample now, even a short first piece.
                    await send_audio(client, memoryview(data)[:n])
        if not started or tail:
            raise ProviderFailure()
        await client.send_json({"type": AUDIO_END})

    async def stop_on_close():
        # One request per socket. Cancellation and disconnect terminate synthesis immediately.
        await client.receive()

    await race(synth(), stop_on_close())


# For an explicit one-sentence check only. Never forward a provider message,
# identifier, unrecognised code or another service's HTTP 403.
_SYNTHESIS_ERRORS = {
    (403, "authorization_error"): ("voice_access_denied", "model_access_denied",
                                    "insufficient_permissions", "forbidden"),
    (402, "payment_required"): ("insufficient_credits",),
}


async def synthesis_reason(response):
    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError()
        return obj

    try:
        async with asyncio.timeout(0.5):
            try:
                await response.content.readexactly(4097)
                return None
            except asyncio.IncompleteReadError as eof:
                if len(eof.partial) > 4096:
                    return None
                entry = json.loads(eof.partial.decode("utf-8"), object_pairs_hook=unique)
        if not isinstance(entry, dict) or entry.get("event") != "error":
            return None
        error = entry.get("error")
        if not isinstance(error, dict) or not isinstance(error.get("type"), str):
            return None
        for code in _SYNTHESIS_ERRORS.get((response.status, error["type"]), ()):
            if code == error.get("code"):
                return code
    except (aiohttp.ClientError, OSError, ValueError, RecursionError):
        pass
    return None


async def no_replay(request, handler, *, speaker, diagnose_tts=False):
    # aiohttp may otherwise replay GET on dropped connections or follow a redirect
    # with custom authentication headers. Only the two fixed cloud destinations are valid.
    if str(request.url) not in {RT_URL, TTS_URL.format(speaker)}:
        raise ProviderFailure()
    try:
        response = await handler(request)
    except (aiohttp.ClientOSError, aiohttp.ServerDisconnectedError):
        raise ProviderFailure() from None
    if response.status not in (101, 200):
        failure = ProviderFailure(status=response.status)
        try:
            if diagnose_tts and response.status in (402, 403) and str(request.url) == TTS_URL.format(speaker):
                failure.synthesis_reason = await synthesis_reason(response)
        finally:
            response.close()
        raise failure
    return response


def upstream_session(speaker, *, diagnose_tts=False):
    return aiohttp.ClientSession(
        timeout=aiohttp.ClientTimeout(total=None, connect=8, sock_read=14),
        cookie_jar=aiohttp.DummyCookieJar(), trust_env=False,
        middlewares=(partial(no_replay, speaker=speaker, diagnose_tts=diagnose_tts),),
        connector=aiohttp.TCPConnector(limit=4, ttl_dns_cache=120),
        read_bufsize=TTS_READ_BUFFER,
    )


class Doubao:
    def __init__(self, session, key, speaker, *, compact_tts=False):
        self.http, self.key, self.speaker = session, key, speaker
        self.compact_tts = compact_tts

    async def preconnect_tts(self):
        # aiohttp 3.14.5: connect() only acquires a transport. Use the fixed
        # origin without a speaker, key or body. No ClientRequest.send() here.
        # The actual POST still goes through the session and no_replay.
        connector = self.http.connector
        if connector is None:
            return
        req = aiohttp.ClientRequest("POST", URL(TTS_URL).origin(),
                                    loop=asyncio.get_running_loop(), session=self.http)
        connection = await connector.connect(req, traces=[], timeout=aiohttp.ClientTimeout(connect=1.5))
        connection.release()  # No cancellation point while holding the pool slot.

    @asynccontextmanager
    async def realtime(self):
        async with self.http.ws_connect(
            RT_URL, headers={"X-Api-Key": self.key}, heartbeat=4,
            timeout=aiohttp.ClientWSTimeout(ws_close=0.8),
            max_msg_size=4 * 1024 * 1024, compress=0,
        ) as ws:
            yield ws

    @asynccontextmanager
    async def speech(self, text):
        body = {"text": text, "model_id": SYNTH, "enable_subtitle": False,
                "output_format": {"format": "pcm", "sample_rate": 24000}}
        # Decide exactly once before submission. A decoder failure, cancellation
        # or missing final must never trigger a second, billable synthesis.
        path = codec.executable() if self.compact_tts else None
        if path:
            body["output_format"] = {"format": "mp3", "sample_rate": 24000, "bit_rate": 64000}
            body["voice_settings"] = {"fidelity_boost": False}
        # Avoid a second source of buffering between PCM events. Synthesis
        # stays a single non-replayed POST on the original voice endpoint.
        headers = {"X-Api-Key": self.key, "X-Request-Id": str(uuid.uuid4()),
                   "Accept-Encoding": "identity"}
        async with self.http.post(TTS_URL.format(self.speaker), json=body, headers=headers, allow_redirects=False) as r:
            if r.status != 200:
                raise ProviderFailure()
            async with aclosing(parse_audio(r.content)) as source:
                if not path:
                    yield source
                    return
                try:
                    async with aclosing(codec.decode(source, path)) as decoded:
                        yield decoded
                except codec.DecodeError:
                    raise ProviderFailure() from None


# Only on a split JSON line. Skip escaped characters, including escaped
# quotes, when locating the outer brace. json.loads remains authoritative.
_TTS_STRUCTURE = re.compile(rb'\\.|["{}]')


async def _tts_events(content):
    """Deliver complete PCM and terminal objects before a delayed LF or HTTP EOF."""
    if not hasattr(content, "iter_any"):
        # A line iterator (e.g. the offline provider) already frames events.
        async for raw in content:
            if raw.strip():
                yield parse(raw)
        return
    pending = bytearray()
    emitted = False
    checked = depth = 0
    quoted = False
    line_size = 0
    async for chunk in content.iter_any():
        parts = chunk.split(b"\n")
        for i, part in enumerate(parts):
            terminated = i < len(parts) - 1
            # Retain StreamReader.readline's high-water bound per JSON line.
            line_size += len(part) + int(terminated)
            require(line_size <= 2 * TTS_READ_BUFFER)
            if terminated:
                line_size = 0
                checked = depth = 0
                quoted = False
            if emitted:
                require(not part.strip())
                if terminated:
                    emitted = False
                continue
            pending.extend(part)
            if terminated:
                if pending.strip():
                    yield parse(pending)
                pending.clear()
            elif part.rstrip().endswith(b"}"):
                # A transport can end several writes at nested braces.
                # Scan each byte at most once; don't reparse long Base64
                # payloads or wait for a future write after a complete event.
                for token in _TTS_STRUCTURE.finditer(pending, checked):
                    value = token[0]
                    if value == b'"':
                        quoted = not quoted
                    elif not quoted:
                        depth += (value == b"{") - (value == b"}")
                checked = len(pending)
                if not quoted and depth == 0:
                    event = parse(pending)
                    emitted = True
                    pending.clear()
                    yield event
    if pending.strip():
        yield parse(pending)


async def parse_audio(content):
    async for event in _tts_events(content):
        kind = event.get("event")
        if kind == "audio":
            yield base64.b64decode(event["audio"], validate=True)
        elif kind == "final" and event.get("is_final") is True and event.get("reason") == TTS_CLOSED:
            return
        elif kind not in ("ready", "subtitle"):
            raise ProviderFailure(code=event.get("code"))
    raise ProviderFailure()
