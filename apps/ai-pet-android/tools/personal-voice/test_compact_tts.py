"""No sockets, credentials or programs. Exercise the real relay with fake MP3 and PCM."""
import asyncio
import base64
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, patch

from aiohttp import WSMsgType
from multidict import CIMultiDict

from relay import VoiceRelay
from streams import (AUDIO_START, AUDIO_EVENT, AUDIO_END, SYNTH, TTS_CLOSED,
                     TTS_URL, Doubao, ProviderFailure, relay_tts)


_PATH = "/offline/decoder"
_SPEAKER = "S_offline"
_PCM = b"\x00\x01" * 7500


class Upstream:
    connector = None

    def __init__(self, audio=b"encoded", *, final=True, stall=False):
        self.audio, self.final, self.stall = audio, final, stall
        self.posts = []
        self.closed = asyncio.Event()

    @asynccontextmanager
    async def post(self, url, *, json, headers, allow_redirects):
        self.posts.append((url, json, headers, allow_redirects))
        try:
            yield SimpleNamespace(status=200, content=self.content())
        finally:
            self.closed.set()

    async def content(self):
        yield json.dumps({"event": "audio", "audio": base64.b64encode(self.audio).decode()}).encode()
        if self.stall:
            await asyncio.Event().wait()
        if self.final:
            yield json.dumps({"event": "final", "is_final": True, "reason": TTS_CLOSED}).encode()


class Phone:
    def __init__(self):
        self.events = []
        self.samples = bytearray()
        self.heard = asyncio.Event()
        self.disconnected = asyncio.Event()

    async def receive(self, timeout=None):
        if timeout is not None:
            return SimpleNamespace(type=WSMsgType.TEXT, data='{"type":"tts.speak","text":"你好"}')
        await self.disconnected.wait()
        return SimpleNamespace(type=WSMsgType.CLOSE)

    async def send_json(self, data):
        self.events.append(data["type"])

    async def send_str(self, raw):
        data = json.loads(raw)
        pcm = base64.b64decode(data["delta"], validate=True)
        if not pcm or len(pcm) % 2 or len(pcm) > 12000:
            raise AssertionError("invalid phone PCM packet")
        self.samples.extend(pcm)
        self.events.append(data["type"])
        self.heard.set()


class CompactSpeech(unittest.IsolatedAsyncioTestCase):
    async def decode(self, source, path):
        self.assertEqual(path, _PATH)
        try:
            async for block in source:
                self.assertEqual(block, b"encoded")
                yield _PCM[:1]
                yield _PCM[1:]
        finally:
            self.decoder_closed.set()

    def setUp(self):
        self.decoder_closed = asyncio.Event()
        self.executable = self.enterContext(patch("compact_tts.executable", return_value=_PATH))
        self.enterContext(patch("compact_tts.decode", side_effect=self.decode))

    def check_post(self, upstream, *, compact, speaker=_SPEAKER):
        self.assertEqual(len(upstream.posts), 1)
        url, body, headers, redirects = upstream.posts[0]
        self.assertEqual(url, TTS_URL.format(speaker))
        self.assertFalse(redirects)
        self.assertEqual(headers["X-Api-Key"], "offline")
        self.assertEqual(body["text"], "你好")
        self.assertEqual(body["model_id"], SYNTH)
        if compact:
            self.assertEqual(body["output_format"], {"format": "mp3", "sample_rate": 24000, "bit_rate": 64000})
            self.assertIs(body["voice_settings"]["fidelity_boost"], False)
        else:
            self.assertEqual(body["output_format"], {"format": "pcm", "sample_rate": 24000})
        self.assertTrue(upstream.closed.is_set())

    async def test_pcm_by_default_and_when_decoder_unavailable(self):
        for options in ({}, {"compact_tts": True}):
            phone, upstream = Phone(), Upstream(_PCM)
            self.executable.return_value = None
            await relay_tts(phone, Doubao(upstream, "offline", _SPEAKER, **options))
            if not options:
                self.executable.assert_not_called()
            else:
                self.executable.assert_called()
            self.check_post(upstream, compact=False)
            self.assertEqual(phone.samples, _PCM)
            self.assertEqual(phone.events, [AUDIO_START, AUDIO_EVENT, AUDIO_EVENT, AUDIO_END])

    async def test_compact_per_socket_with_original_voice_and_pcm_contract(self):
        dragon, fish = Upstream(), Upstream()
        relay = VoiceRelay(None, Doubao(dragon, "offline", _SPEAKER, compact_tts=True))

        @asynccontextmanager
        async def upstream_session(speaker):
            self.assertEqual(speaker, "S_fish")
            yield fish

        async def speak(speaker):
            phone = Phone()
            async with relay.provider_for(speaker) as provider:
                await relay_tts(phone, provider)
            self.assertEqual(phone.samples, _PCM)
            self.assertEqual(phone.events, [AUDIO_START, AUDIO_EVENT, AUDIO_EVENT, AUDIO_END])

        with patch("relay.upstream_session", upstream_session):
            await asyncio.gather(speak(None), speak("S_fish"))
        self.check_post(dragon, compact=True)
        self.check_post(fish, compact=True, speaker="S_fish")

    async def test_missing_final_is_not_success_or_retried(self):
        phone, upstream = Phone(), Upstream(final=False)
        with self.assertRaises(ProviderFailure):
            await relay_tts(phone, Doubao(upstream, "offline", _SPEAKER, compact_tts=True))
        self.check_post(upstream, compact=True)
        self.assertEqual(phone.samples, _PCM)
        self.assertNotIn(AUDIO_END, phone.events)

    async def test_decoder_failure_never_reposts_or_forwards_encoded_audio(self):
        from compact_tts import DecodeError

        async def reject(source, path):
            async for block in source:
                raise DecodeError()
            yield b""

        phone, upstream = Phone(), Upstream()
        with patch("compact_tts.decode", reject), self.assertRaises(ProviderFailure):
            await relay_tts(phone, Doubao(upstream, "offline", _SPEAKER, compact_tts=True))
        self.check_post(upstream, compact=True)
        self.assertFalse(phone.events)

    async def test_disconnect_during_pcm_write_closes_decoder(self):
        phone, upstream = Phone(), Upstream(stall=True)

        async def blocked_write(raw):
            await Phone.send_str(phone, raw)
            phone.disconnected.set()
            await asyncio.Event().wait()

        phone.send_str = blocked_write
        provider = Doubao(upstream, "offline", _SPEAKER, compact_tts=True)
        await asyncio.wait_for(relay_tts(phone, provider), 1)
        self.assertTrue(self.decoder_closed.is_set())
        self.check_post(upstream, compact=True)
        self.assertEqual(phone.events, [AUDIO_START, AUDIO_EVENT])

    async def test_revoke_while_waiting_for_final(self):
        phone, upstream = Phone(), Upstream(stall=True)
        phone.can_prepare = lambda req: SimpleNamespace(ok=True)
        phone.prepare, phone.close = AsyncMock(), AsyncMock()
        req = SimpleNamespace(remote="127.0.0.1", secure=True, query_string="", path="/tts",
                              headers=CIMultiDict({"Authorization": "Bearer offline"}))
        db = SimpleNamespace(authorize=lambda header: "offline",
                             paired=lambda key: not phone.heard.is_set())
        relay = VoiceRelay(db, Doubao(upstream, "offline", _SPEAKER, compact_tts=True))
        with patch("relay.web.WebSocketResponse", return_value=phone):
            await asyncio.wait_for(relay.voice(req), 2)
        self.assertTrue(self.decoder_closed.is_set())
        self.check_post(upstream, compact=True)
        self.assertEqual(phone.samples, _PCM)
        self.assertNotIn(AUDIO_END, phone.events)
        phone.close.assert_awaited_once()
