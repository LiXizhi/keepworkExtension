"""Paired loopback TLS only. Both external voice services are simulated in memory."""
import asyncio
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import aiohttp

from relay import FISH_HEADER, Window
from simulated import SimulatedCall
from streams import AUDIO_START, AUDIO_EVENT, AUDIO_END, Doubao, RT_URL, TTS_CLOSED, TTS_URL
import test_relay as fixtures

FISH = "S_fish-test_3"
KEY = "test-only"


def create(speaker):
    event = fixtures.clone(fixtures.CREATE)
    event["session"]["audio"]["output"]["voice"] = speaker
    return event


class MemorySession:
    connector = None

    def __init__(self, speaker):
        self.speaker = speaker
        self.requests = []
        self.closed = asyncio.Event()
        self.call = SimulatedCall()

    @asynccontextmanager
    async def ws_connect(self, url, *, headers, **kwargs):
        self.requests.append((url, headers))
        yield self.call

    @asynccontextmanager
    async def post(self, url, *, headers, **kwargs):
        self.requests.append((url, headers))

        async def audio():
            yield b'{"event":"audio","audio":"AAE="}'
            yield json.dumps({"event": "final", "is_final": True, "reason": TTS_CLOSED}).encode()
        yield SimpleNamespace(status=200, content=audio())


class FishRelay(unittest.IsolatedAsyncioTestCase):
    @classmethod
    def setUpClass(cls):
        # Use the existing disposable certificate, temporary DB and random loopback port.
        fixtures.Relay.setUpClass()
        cls.addClassCleanup(fixtures.Relay.doClassCleanups)

    async def asyncSetUp(self):
        self.local = fixtures.Relay()
        await self.local.asyncSetUp()
        self.addAsyncCleanup(self.local.asyncTearDown)
        self.connect = self.local.connect
        self.relay = self.local.relay
        self.auth = self.local.auth
        self.headers = {**self.auth, FISH_HEADER: FISH}
        self.fish = []
        self.dragon = MemorySession(fixtures.SPEAKER)
        self.relay.provider = Doubao(self.dragon, KEY, fixtures.SPEAKER)
        self.enterContext(patch("relay.upstream_session", self.open_session))
        self.enterContext(patch("recovery.engine", return_value=None))

    @asynccontextmanager
    async def open_session(self, speaker):
        session = MemorySession(speaker)
        self.fish.append(session)
        try:
            yield session
        finally:
            session.closed.set()

    async def reject(self, path, headers, status):
        with self.assertRaises(aiohttp.WSServerHandshakeError) as exc:
            async with self.connect(path, headers):
                self.fail("Unexpected handshake")
        self.assertEqual(exc.exception.status, status)

    async def test_admission(self):
        for path in ("/fish/rt", "/fish/tts"):
            await self.reject(path, {FISH_HEADER: FISH}, 401)
            await self.reject(path, {**self.headers, "Authorization": "Bearer invalid"}, 401)
            await self.reject(path, {**self.headers, "Origin": "null"}, 403)
            await self.reject(path + "?speaker=other", self.headers, 403)
            await self.reject(path, self.auth, 400)
            await self.reject(path, [*self.headers.items(), (FISH_HEADER, FISH)], 400)
            for value in ("", fixtures.SPEAKER, "S_123", "S_" + "1" * 255, "s_fish", "S_fish/other",
                          "S_fish?alt", "S_fish, S_other", "S_fish#tag", "S_fish%0a"):
                await self.reject(path, {**self.auth, FISH_HEADER: value}, 400)
        for path in ("/rt", "/tts"):
            await self.reject(path, self.headers, 403)
        await self.reject("/fish/other", self.headers, 404)
        await self.reject("/fish/rt/" + FISH, self.headers, 404)
        async with self.local.client.post(self.local.server.make_url("/pair"), ssl=self.local.context,
                                          headers={FISH_HEADER: FISH}, json={"code": "00000000"}) as reply:
            self.assertEqual(reply.status, 403)
        self.assertEqual(self.fish, [])
        self.assertEqual(self.dragon.requests, [])

    async def test_parallel_calls(self):
        async with self.connect("/rt") as dragon, self.connect("/fish/rt", self.headers) as fish:
            for ws in (dragon, fish):
                self.assertEqual((await ws.receive_json())["type"], "gateway.ready")
            await self.reject("/fish/tts", self.headers, 429)
            for ws, voice in ((fish, FISH), (dragon, fixtures.SPEAKER)):
                await ws.send_json(create(voice))
                reply = await ws.receive_json()
                self.assertEqual(reply["type"], "session.created")
                self.assertEqual(reply["session"]["audio"]["output"]["voice"], voice)
            self.assertEqual([s.speaker for s in self.fish], [FISH])
            for session in (self.dragon, self.fish[0]):
                self.assertEqual(session.requests, [(RT_URL, {"X-Api-Key": KEY})])
        await asyncio.wait_for(self.fish[0].closed.wait(), 1)
        self.assertEqual(self.relay.provider.speaker, fixtures.SPEAKER)

    async def test_concurrent_tts_is_pinned_per_socket(self):
        other = "S_" + "x" * 254
        async with (self.connect("/fish/tts", self.headers) as first,
                    self.connect("/fish/tts", {**self.auth, FISH_HEADER: other}) as second):
            for ws in (second, first):
                await ws.send_json(fixtures.SPEAK)
                for kind in (AUDIO_START, AUDIO_EVENT, AUDIO_END):
                    self.assertEqual((await ws.receive_json())["type"], kind)
        self.assertCountEqual([s.speaker for s in self.fish], [FISH, other])
        for session in self.fish:
            await asyncio.wait_for(session.closed.wait(), 1)
            (url, headers), = session.requests
            self.assertEqual(url, TTS_URL.format(session.speaker))
            self.assertEqual(headers["X-Api-Key"], KEY)
            self.assertNotIn(FISH_HEADER, headers)
        self.assertEqual(self.dragon.requests, [])

    async def test_no_rebinding(self):
        for voice in (fixtures.SPEAKER, "S_other"):
            async with self.connect("/fish/rt", self.headers) as ws:
                await ws.receive_json()
                await ws.send_json(create(voice))
                self.assertEqual((await ws.receive_json())["type"], "error")
        async with self.connect("/fish/rt", self.headers) as ws:
            await ws.receive_json()
            await ws.send_json(create(FISH))
            self.assertEqual((await ws.receive_json())["type"], "session.created")
            await ws.send_json({"type": "session.update", "session": {"audio": create("S_other")["session"]["audio"]}})
            self.assertEqual((await ws.receive_json())["type"], "error")
        async with self.connect("/fish/tts", self.headers) as ws:
            await ws.send_json({**fixtures.SPEAK, "voice": "S_other"})
            self.assertEqual((await ws.receive_json())["type"], "error")
        self.assertEqual(self.fish[-1].requests, [])

    async def test_silence_expiry_and_reconnect_keep_fish_voice(self):
        async with self.connect("/fish/rt", self.headers) as ws:
            self.assertEqual((await ws.receive_json())["type"], "gateway.ready")
            await ws.send_json(create(FISH))
            self.assertEqual((await ws.receive_json())["type"], "session.created")
            await self.fish[0].call.out.put({"type": "error", "code": 45000003, "message": FISH})
            error = await ws.receive_json()
            self.assertEqual(error["code"], 45000003)
            self.assertNotIn(FISH, str(error))
            self.assertEqual((await ws.receive()).type, aiohttp.WSMsgType.CLOSE)
        async with self.connect("/fish/rt", self.headers) as ws:
            self.assertEqual((await ws.receive_json())["type"], "gateway.ready")
            await ws.send_json(create(FISH))
            reply = await ws.receive_json()
            self.assertEqual(reply["session"]["audio"]["output"]["voice"], FISH)
        self.assertEqual([s.speaker for s in self.fish], [FISH, FISH])
        self.assertEqual(self.dragon.requests, [])

    async def test_starts_shared_in_both_directions(self):
        self.relay.starts["/rt"] = Window(1)
        self.relay.starts["/tts"] = Window(1)
        async with self.connect("/rt"):
            await self.reject("/fish/rt", self.headers, 429)
        async with self.connect("/fish/tts", self.headers):
            await self.reject("/tts", self.auth, 429)

    async def test_revoke_closes_fish_session(self):
        async with self.connect("/fish/rt", self.headers) as ws:
            await ws.receive_json()
            self.local.db.revoke()
            await asyncio.wait_for(self.fish[0].closed.wait(), 1.5)
            self.assertEqual((await ws.receive()).type, aiohttp.WSMsgType.CLOSE)
        await self.reject("/fish/rt", self.headers, 401)

    async def test_offline_simulator(self):
        self.relay.provider = self.local.provider
        async with self.connect("/fish/rt", self.headers) as ws:
            await ws.receive_json()
            await ws.send_json(create(FISH))
            self.assertEqual((await ws.receive_json())["type"], "session.created")
        self.assertEqual(self.fish, [])
        self.assertEqual(self.local.provider.sent, [])
