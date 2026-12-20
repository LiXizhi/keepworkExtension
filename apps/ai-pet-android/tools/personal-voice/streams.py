"""Protocol adapters shared by the live relay and the in-memory simulation."""
import asyncio
import base64
import json
import time
import uuid
from contextlib import asynccontextmanager
from functools import partial

import aiohttp
from aiohttp import WSMsgType

RT_URL = "wss://openspeech.bytedance.com/api/v3/duplex/realtime/dialogue"
TTS_URL = "https://voice.cn-beijing.volces.com/api/v3/text-to-speech/{}/streaming"
MODEL = "1.2.6.1"
SYNTH = "doubao-seed-tts-3.0"
PCM_CHUNK = 65536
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
    for offset in range(0, len(data), PCM_CHUNK):
        frame = dict(event) if event else {"type": AUDIO_EVENT}
        frame["delta"] = base64.b64encode(data[offset:offset + PCM_CHUNK]).decode("ascii")
        text = encode(frame)
        require(len(text.encode("utf-8")) <= EVENT_LIMIT)
        await ws.send_str(text)


async def relay_rt(client, provider):
    link = asyncio.get_running_loop().create_future()

    async def outgoing():
        first = True
        first_audio = None
        window_start, count, total = time.monotonic(), 0, 0
        async for msg in client:
            require(msg.type == WSMsgType.TEXT and link.done())
            now = time.monotonic()
            if now - window_start >= 1:
                window_start, count, total = now, 0, 0
            count += 1
            total += len(msg.data)
            event = parse(msg.data)
            # The phone buffers up to 12 s (300 frames) before session.created.
            # Accommodate that first flush, then restore the steady-state ceiling.
            if first_audio is None and event.get("type") == "input_audio_buffer.append":
                first_audio = now
            initial = first_audio is not None and now - first_audio < 1
            require(count <= (350 if initial else 200) and total < (832 if initial else 512) * 1024)
            if first:
                validate_create(event, provider.speaker)
                first = False
            else:
                validate_later(event)
            # Normalize once before forwarding to avoid ambiguous JSON and duplicate keys.
            await link.result().send_str(encode(event))

    async def incoming():
        async with provider.realtime() as cloud:
            link.set_result(cloud)
            await client.send_json({"type": "gateway.ready", "client_session_init": True})
            audio_open = False
            async for msg in cloud:
                if msg.type != WSMsgType.TEXT:
                    raise ProviderFailure()
                event = parse(msg.data)
                kind = event.get("type")
                if kind == "error":
                    raise ProviderFailure(code=event.get("code") or event.get("error", {}).get("code"))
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
    await race(outgoing(), incoming())


async def relay_tts(client, provider):
    msg = await client.receive(timeout=8)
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
                    await send_audio(client, data[:n])
        if not started or tail:
            raise ProviderFailure()
        await client.send_json({"type": AUDIO_END})

    async def stop_on_close():
        # One request per socket. Cancellation and disconnect terminate synthesis immediately.
        await client.receive()

    await race(synth(), stop_on_close())


async def no_replay(request, handler, *, speaker):
    # aiohttp may otherwise replay GET on dropped connections or follow a redirect
    # with custom authentication headers. Only the two fixed cloud destinations are valid.
    if str(request.url) not in {RT_URL, TTS_URL.format(speaker)}:
        raise ProviderFailure()
    try:
        response = await handler(request)
    except (aiohttp.ClientOSError, aiohttp.ServerDisconnectedError):
        raise ProviderFailure() from None
    if response.status not in (101, 200):
        response.close()
        raise ProviderFailure(status=response.status)
    return response


def upstream_session(speaker):
    return aiohttp.ClientSession(
        timeout=aiohttp.ClientTimeout(total=None, connect=8, sock_read=14),
        cookie_jar=aiohttp.DummyCookieJar(), trust_env=False,
        middlewares=(partial(no_replay, speaker=speaker),),
        connector=aiohttp.TCPConnector(limit=4, ttl_dns_cache=120),
        read_bufsize=1024 * 1024,
    )


class Doubao:
    def __init__(self, session, key, speaker):
        self.http, self.key, self.speaker = session, key, speaker

    @asynccontextmanager
    async def realtime(self):
        async with self.http.ws_connect(
            RT_URL, headers={"X-Api-Key": self.key}, heartbeat=18,
            timeout=aiohttp.ClientWSTimeout(ws_close=0.8),
            max_msg_size=4 * 1024 * 1024, compress=0,
        ) as ws:
            yield ws

    @asynccontextmanager
    async def speech(self, text):
        body = {"text": text, "model_id": SYNTH, "enable_subtitle": False,
                "output_format": {"format": "pcm", "sample_rate": 24000}}
        headers = {"X-Api-Key": self.key, "X-Request-Id": str(uuid.uuid4())}
        async with self.http.post(TTS_URL.format(self.speaker), json=body, headers=headers, allow_redirects=False) as r:
            if r.status != 200:
                raise ProviderFailure()
            yield parse_audio(r.content)


async def parse_audio(content):
    async for raw in content:
        if not raw.strip():
            continue
        event = parse(raw)
        kind = event.get("event")
        if kind == "audio":
            yield base64.b64decode(event["audio"], validate=True)
        elif kind == "final" and event.get("is_final") is True and event.get("reason") == TTS_CLOSED:
            return
        elif kind not in ("ready", "subtitle"):
            raise ProviderFailure(code=event.get("code"))
    raise ProviderFailure()
