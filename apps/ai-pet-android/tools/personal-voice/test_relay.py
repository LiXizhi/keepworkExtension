"""Offline only. The HTTPS server binds an ephemeral loopback port, never LAN."""
import asyncio
import base64
from contextlib import asynccontextmanager
from functools import partial
import json
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import unittest
from unittest.mock import AsyncMock, patch

import aiohttp
from aiohttp import WSMsgType
from aiohttp.test_utils import TestServer

from access import Access, MAX_GUESSES, app_speaker, config_key
from relay import VoiceRelay, tls_context, Window, safe_origin
from simulated import Offline, SimulatedCall
from streams import (AUDIO_START, AUDIO_EVENT, AUDIO_END, MODEL, SYNTH, RT_URL, TTS_URL,
                     BadFrame, ProviderFailure, TTS_CLOSED, Doubao, encode, parse_audio,
                     no_replay, relay_rt, relay_tts)

SPEAKER = "S_offline"
CREATE = {
    "type": "session.create",
    "session": {
        "model": MODEL, "instructions": "工作区对话",
        "tools": [{"type": "function", "name": "mac_agent_task"}],
        "audio": {"input": {"format": {"type": "pcm", "sample_rate": 16000}},
                  "output": {"format": {"type": "pcm", "sample_rate": 24000}, "voice": SPEAKER}}},
    "extension": {"tts": {"extra": {"model_id": SYNTH}},
                  "dialog": {"dialog_context": [{"role": "user", "text": "我叫简"},
                                                 {"role": "assistant", "text": "你好，简"}]}}}
SPEAK = {"type": "tts.speak", "text": "图纸已完成。"}
AUDIO = {"type": "input_audio_buffer.append", "audio": base64.b64encode(bytes(1280)).decode()}


def clone(value):
    return json.loads(json.dumps(value))


class Local(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.db = Access(self.root)

    def tearDown(self):
        self.db.close()
        self.tmp.cleanup()

    def test_local_private_config(self):
        conf = self.root / "private.env"
        conf.write_text("DOUBAO_SPEECH_API_KEY=offline-test\nDOUBAO_SPEAKER_ID=" + SPEAKER)
        conf.chmod(0o600)
        speaker = self.root / "speaker.id"
        speaker.write_text(SPEAKER + "\n")
        self.assertEqual(config_key(app_speaker(speaker), conf), "offline-test")
        speaker.write_text("S_invalid/other")
        with self.assertRaises(ValueError):
            app_speaker(speaker)
        with self.assertRaises(ValueError):
            config_key("S_other", conf)
        conf.chmod(0o644)
        with self.assertRaises(PermissionError):
            config_key(SPEAKER, conf)

    def test_only_secure_loopback(self):
        from types import SimpleNamespace
        request = SimpleNamespace(remote="127.0.0.1", secure=True, headers={}, query_string="")
        self.assertTrue(safe_origin(request))
        request.secure = False
        self.assertFalse(safe_origin(request))
        request.secure, request.remote = True, "192.168.1.50"
        self.assertFalse(safe_origin(request))

    def test_pairing_expiry_and_lockout(self):
        code = self.db.issue()
        with patch("access.time.time", return_value=2**40):
            self.assertIsNone(self.db.pair(code))
        code = self.db.issue()
        for _ in range(MAX_GUESSES):
            self.assertIsNone(self.db.pair("88888888" if code != "88888888" else "11111111"))
        self.assertIsNone(self.db.pair(code))

    def test_survives_restart_no_plaintext(self):
        pin = self.db.issue()
        token = self.db.pair(pin)
        self.assertRegex(token, "^[A-Za-z0-9_-]{43}$")
        self.assertIsNone(self.db.pair(pin))
        self.assertNotIn(token.encode(), (self.root / "pairings.sqlite3").read_bytes())
        other = Access(self.root)
        self.addCleanup(other.close)
        self.assertTrue(other.authorize("Bearer " + token))
        with self.db.single_instance():
            self.assertTrue(other.running())
        self.assertFalse(other.running())
        other.revoke()
        self.assertIsNone(self.db.authorize("Bearer " + token))
        before = self.db.generation()
        other.request_stop()
        self.assertNotEqual(self.db.generation(), before)

    def test_limits(self):
        budget = Window(2)
        with patch("relay.time.monotonic", return_value=1):
            self.assertTrue(budget.accept() and budget.accept())
            self.assertFalse(budget.accept())
        with patch("relay.time.monotonic", return_value=66):
            self.assertTrue(budget.accept())


class FakeProvider(Offline):
    def __init__(self):
        super().__init__(SPEAKER)
        self.gone = asyncio.Event()
        self.arrived = asyncio.Event()
        self.sent = []
        self.behavior = ""
        self.payload = b"ac" * 142000

    @asynccontextmanager
    async def realtime(self):
        class Cloud(SimulatedCall):
            async def send_str(inner, value):
                obj = json.loads(value)
                self.sent.append(obj)
                if isinstance(self.behavior, dict) and obj["type"] == "input_audio_buffer.append":
                    await inner.out.put(self.behavior)
                if self.behavior == "barge" and obj["type"] == "input_audio_buffer.append":
                    for event in [{"type": AUDIO_START, "response_id": "first"},
                                  {"type": "conversation.item.input_audio_transcription.started"},
                                  {"type": AUDIO_START, "response_id": "second"}, {"type": AUDIO_END},
                                  {"type": "conversation.item.input_audio_transcription.started"}]:
                        await inner.out.put(event)
                if self.behavior == "big" and obj["type"] == "input_audio_buffer.append":
                    await inner.out.put({"type": AUDIO_EVENT, "response_id": "beta",
                                         "delta": base64.b64encode(self.payload).decode()})
                await super().send_str(value)
        self.arrived.set()
        try:
            if self.behavior == "delay":
                await asyncio.Event().wait()
            yield Cloud()
        finally:
            self.gone.set()

    @asynccontextmanager
    async def speech(self, text):
        async def audio():
            if self.behavior == "error":
                raise RuntimeError("do-not-send-this-secret")
            yield self.payload[:3333]
            if self.behavior == "slow":
                await asyncio.Event().wait()
            yield self.payload[3333:]
        self.sent.append(text)
        self.arrived.set()
        try:
            yield audio()
        finally:
            self.gone.set()


class RealtimeBurst(unittest.IsolatedAsyncioTestCase):
    """Synthetic 20 ms packets and virtual delivery times, with no socket or recording."""

    @staticmethod
    def pcm(i):
        return {"type": "input_audio_buffer.append",
                "audio": base64.b64encode(i.to_bytes(2, "little") + bytes(638)).decode()}

    def stalled(self, gap=4.275, burst=214):
        # The last frame before the stall is at 2 s. Frames captured during
        # the stall arrive together. New capture continues during any wait.
        events = [(0., CREATE)] + [(i/50, self.pcm(i)) for i in range(1, 101)]
        events.extend((2 + gap, self.pcm(i+101)) for i in range(burst))
        events.extend((2 + gap + i/50, self.pcm(i+100+burst)) for i in range(1, 52))
        return events

    async def transmit(self, events, wait=None):
        from types import SimpleNamespace
        ready = asyncio.Event()
        self.provider = FakeProvider()
        self.now, self.delays = 0., []

        async def sleep(seconds):
            self.delays.append((len(self.provider.sent), seconds))
            if wait:
                await wait(phone)
            self.now += seconds

        class Phone:
            closed = False

            async def send_json(inner, event):
                ready.set()

            async def send_str(inner, text):
                pass

            async def __aiter__(inner):
                await ready.wait()
                for at, event in events:
                    self.now = max(at, self.now)
                    data = event if isinstance(event, str) else encode(event)
                    yield SimpleNamespace(type=WSMsgType.TEXT, data=data)

        phone = Phone()
        with patch("streams.time", SimpleNamespace(monotonic=lambda: self.now)), \
                patch("streams.asyncio.sleep", sleep):
            await relay_rt(phone, self.provider)

    async def test_resume_pcm_once_in_order(self):
        for gap, burst in ((3.020, 152), (4.275, 214), (6., 300)):
            with self.subTest(gap=gap):
                events = self.stalled(gap, burst)
                await self.transmit(events)
                self.assertEqual(self.provider.sent, [event for _, event in events])
                self.assertEqual(len(self.delays), 1)
                count, wait = self.delays[0]
                self.assertEqual(count, 101 + 200)
                self.assertGreaterEqual(wait, 1 - (201 - min(burst, 201))/50 - .00001)
                self.assertLessEqual(wait, 1.01)

    async def test_fragmented_stall_keeps_the_source_clock(self):
        # A few buffered frames sneak through before the main batch.
        # Neither individual pause reaches 3 s, yet the backlog is real.
        events = self.stalled()
        for i in range(101, 112):
            events[i] = (4.0, events[i][1])
        await self.transmit(events)
        self.assertEqual(self.provider.sent, [event for _, event in events])
        self.assertEqual(len(self.delays), 1)

    async def test_fragmented_flood_cannot_reuse_the_clock(self):
        events = self.stalled(3.45, 230)
        for i in range(101, 112):
            events[i] = (4.0, events[i][1])
        with self.assertRaises(BadFrame):
            await self.transmit(events)
        self.assertFalse(self.delays)

    async def test_steady_flood_controls_and_nonstandard_frames_are_not_delayed(self):
        bad = dict(self.pcm(1), audio="!" * 856)
        duplicate = encode(self.pcm(1)).replace("{", '{"audio":"bad",')
        for event in (bad, duplicate, AUDIO, {**self.pcm(1), "extra": 0},
                      {"type": "response.cancel"}, {"type": "baifan.asr.listen", "enabled": False}):
            for index in (101, 225, 301):
                events = self.stalled()
                events[index] = (events[index][0], event)
                with self.assertRaises(BadFrame):
                    await self.transmit(events)
                self.assertFalse(self.delays)
        for gap in (.02, 2., 3.4, 9.):
            with self.assertRaises(BadFrame):
                await self.transmit(self.stalled(gap, 201))
            self.assertFalse(self.delays)

    async def test_wait_does_not_buy_another_burst(self):
        with self.assertRaises(BadFrame):
            await self.transmit(self.stalled(4.275, 300))
        self.assertEqual(len(self.delays), 1)
        self.assertLessEqual(len(self.provider.sent), 101 + 265)

    async def test_startup_allowance_only_once_and_never_from_first_audio_gap(self):
        events = [(0., CREATE)] + [(0., AUDIO)] * 349
        await self.transmit(events)
        self.assertEqual(len(self.provider.sent), 350)
        with self.assertRaises(BadFrame):
            await self.transmit(events + [(0., AUDIO)])
        with self.assertRaises(BadFrame):
            await self.transmit([(0., CREATE), (.1, self.pcm(0))] + [(4.4, self.pcm(1))] * 201)
        self.assertFalse(self.delays)

    async def test_utf8_budget_is_strict(self):
        controls = [(2., {"type": "conversation.item.create", "text": "话" * 60000})] * 3
        with self.assertRaises(BadFrame):
            await self.transmit([(0., CREATE), (.1, self.pcm(0))] + controls)
        self.assertEqual(len(self.provider.sent), 4)
        self.assertFalse(self.delays)

    async def test_control_after_pause_does_not_use_audio_time_or_overtake(self):
        events = self.stalled()
        events.insert(309, (6.275, {"type": "response.cancel"}))
        await self.transmit(events)
        self.assertEqual(self.provider.sent, [event for _, event in events])
        self.assertEqual(len(self.delays), 1)

    async def test_disconnect_during_backpressure(self):
        async def disconnect(phone):
            phone.closed = True

        with self.assertRaises(BadFrame):
            await self.transmit(self.stalled(), disconnect)
        self.assertEqual(len(self.provider.sent), 101 + 200)

    async def test_cancel_during_backpressure(self):
        waiting = asyncio.Event()

        async def block(phone):
            waiting.set()
            await asyncio.Event().wait()

        session = asyncio.create_task(self.transmit(self.stalled(), block))
        try:
            await asyncio.wait_for(waiting.wait(), 1)
        finally:
            session.cancel()
            await asyncio.gather(session, return_exceptions=True)
        self.assertTrue(session.cancelled())
        self.assertTrue(self.provider.gone.is_set())
        self.assertEqual(len(self.provider.sent), 101 + 200)


class Relay(unittest.IsolatedAsyncioTestCase):
    @classmethod
    def setUpClass(cls):
        # Use a throwaway identity for loopback TLS. Never touch the operator's
        # certificate, private key, speech configuration or pairing database.
        certs = tempfile.TemporaryDirectory()
        cls.addClassCleanup(certs.cleanup)
        cls.certs = Path(certs.name)
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                        "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
                        "-keyout", "server.key", "-out", "server.crt"],
                       cwd=cls.certs, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        for name in ("server.crt", "server.key"):
            (cls.certs / name).chmod(0o600)

    async def asyncSetUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.db = Access(Path(self.root.name))
        self.provider = FakeProvider()
        self.relay = VoiceRelay(self.db, self.provider)
        self.server = TestServer(self.relay.application(), host="127.0.0.1",
                                 handler_cancellation=True, access_log=None)
        await self.server.start_server(ssl=tls_context(self.certs))
        self.context = ssl.create_default_context(cafile=self.certs / "server.crt")
        self.client = aiohttp.ClientSession(trust_env=False, timeout=aiohttp.ClientTimeout(total=4))
        self.auth = {"Authorization": "Bearer " + self.db.pair(self.db.issue())}

    async def asyncTearDown(self):
        await self.client.close()
        await self.server.close()
        self.db.close()
        self.root.cleanup()

    def connect(self, path, headers=None):
        return self.client.ws_connect(self.server.make_url(path),
                                      headers=self.auth if headers is None else headers,
                                      ssl=self.context, timeout=aiohttp.ClientWSTimeout(ws_close=1, ws_receive=2))

    async def test_pair(self):
        code = self.db.issue()
        for origin, expected in [({"Origin": "https://example.org"}, 403), ({}, 200), ({}, 401)]:
            async with self.client.post(self.server.make_url("/pair"), headers=origin, ssl=self.context,
                                        json={"code": code}) as reply:
                self.assertEqual(reply.status, expected)
                if expected == 200:
                    token = (await reply.json())["token"]
                    self.assertTrue(self.db.authorize("Bearer " + token))
                    self.assertEqual(reply.headers["Cache-Control"], "no-store")

    async def test_unauthenticated(self):
        self.provider.preconnect_tts = AsyncMock()
        for path, headers, status in (("/rt", {}, 401), ("/tts", {"Authorization": "Bearer invalid"}, 401),
                                     ("/tts?x=1", self.auth, 403),
                                     ("/rt", {**self.auth, "Origin": "null"}, 403),
                                     ("/rt", {**self.auth, "Cookie": "a=1"}, 403)):
            with self.assertRaises(aiohttp.WSServerHandshakeError) as exc:
                async with self.connect(path, headers):
                    self.fail()
            self.assertEqual(exc.exception.status, status)
        self.assertFalse(self.provider.arrived.is_set())
        self.provider.preconnect_tts.assert_not_awaited()

    async def test_tts_preconnect_only_after_admission(self):
        self.provider.preconnect_tts = AsyncMock()
        async with self.connect("/rt"), self.connect("/rt"):
            with self.assertRaises(aiohttp.WSServerHandshakeError) as exc:
                async with self.connect("/tts"):
                    self.fail()
            self.assertEqual(exc.exception.status, 429)
        self.provider.preconnect_tts.assert_not_awaited()

    async def test_single_check_from_loopback_to_operator(self):
        import relay
        from aiohttp import web
        from io import StringIO
        from contextlib import redirect_stdout
        calls = []

        async def refused(req):
            calls.append(req.method)
            await req.read()
            reply = web.StreamResponse(status=403, headers={"Content-Type":"application/json"})
            await reply.prepare(req)
            await reply.write(b'{"event":"error","error":{"type":"authorization_error",')
            await reply.write(b'"code":"model_access_denied","message":"private","request_id":"private"}}')
            await reply.write_eof()
            return reply

        app = web.Application()
        app.router.add_post("/tts/" + SPEAKER, refused)
        server = TestServer(app, host="127.0.0.1", access_log=None)
        await server.start_server(ssl=tls_context(self.certs))
        self.addAsyncCleanup(server.close)
        loopback = str(server.make_url("/tts/")) + "{}"
        connector = aiohttp.TCPConnector(ssl=self.context)
        self.addAsyncCleanup(connector.close)
        original = connector.connect

        async def connect(req, *args, **kwargs):
            self.assertEqual(str(req.url), loopback.format(SPEAKER))
            return await original(req, *args, **kwargs)

        output = StringIO()
        with patch("streams.TTS_URL", loopback), patch.object(connector, "connect", connect), \
                patch("streams.aiohttp.TCPConnector", return_value=connector), \
                patch.object(relay, "app_speaker", return_value=SPEAKER), \
                patch.object(relay, "config_key", return_value="local-dummy"), redirect_stdout(output):
            self.assertFalse(await relay.check_tts(False))
        self.assertEqual(calls, ["POST"])
        self.assertEqual(output.getvalue(), "合成失败，HTTP 403 错误码 model_access_denied\n")

    async def test_tts_tls_only_then_reuse_for_validated_post(self):
        # A real TLS handshake to an ephemeral loopback listener. Check bytes
        # at the server, not just a mock of the application HTTP client.
        accepted = asyncio.Queue()
        server = await asyncio.start_server(lambda r,w: accepted.put_nowait((r,w)),
                                            "127.0.0.1", 0, ssl=tls_context(self.certs))
        self.addCleanup(server.close)
        port = server.sockets[0].getsockname()[1]
        url = f"https://127.0.0.1:{port}/tts/{{}}/streaming"
        connector = aiohttp.TCPConnector(ssl=self.context, limit=4)
        connect = connector.connect

        async def local_only(req, *args, **kwargs):
            self.assertEqual((req.url.scheme, req.url.host, req.url.port), ("https","127.0.0.1",port))
            return await connect(req, *args, **kwargs)

        with patch("streams.TTS_URL", url), patch.object(connector, "connect", local_only):
            async with aiohttp.ClientSession(connector=connector, trust_env=False,
                    middlewares=(partial(no_replay, speaker=SPEAKER),)) as upstream:
                self.relay.provider = Doubao(upstream, "offline-only", SPEAKER)
                async with self.connect("/tts") as ws:
                    reader, writer = await asyncio.wait_for(accepted.get(), 1)
                    self.addCleanup(writer.close)
                    with self.assertRaises(TimeoutError):
                        await asyncio.wait_for(reader.read(1), 0.05)
                    await ws.send_json(SPEAK)
                    headers = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 1)
                    self.assertTrue(headers.startswith(b"POST /tts/S_offline/streaming HTTP/1.1\r\n"))
                    self.assertIn(b"X-Api-Key: offline-only\r\n", headers)
                    length = int(headers.split(b"Content-Length: ")[1].split(b"\r\n")[0])
                    body = await asyncio.wait_for(reader.readexactly(length), 1)
                    self.assertEqual(json.loads(body)["text"], SPEAK["text"])
                    data = b'{"event":"audio","audio":"AAE="}\n' + json.dumps(
                        {"event":"final","is_final":True,"reason":TTS_CLOSED}).encode()
                    writer.write(f"HTTP/1.1 200 OK\r\nContent-Length: {len(data)}\r\n\r\n".encode() + data)
                    await writer.drain()
                    for kind in (AUDIO_START, AUDIO_EVENT, AUDIO_END):
                        self.assertEqual((await ws.receive_json())["type"], kind)
                    self.assertTrue(accepted.empty())

    async def test_tts_incomplete_tls_cancelled_on_input_or_disconnect(self):
        for event in (None, CREATE, SPEAK):
            started, stopped = asyncio.Event(), asyncio.Event()

            async def slow():
                started.set()
                try:
                    await asyncio.Event().wait()
                finally:
                    stopped.set()

            self.provider.preconnect_tts = slow
            async with self.connect("/tts") as ws:
                await asyncio.wait_for(started.wait(), 1)
                if event:
                    await ws.send_json(event)
                    self.assertEqual((await ws.receive_json())["type"],
                                     AUDIO_START if event is SPEAK else "error")
            await asyncio.wait_for(stopped.wait(), 1)
        self.assertEqual(self.provider.sent, [SPEAK["text"]])

    async def test_failed_preconnect_does_not_retry_or_prevent_tts(self):
        self.provider.preconnect_tts = AsyncMock(side_effect=TimeoutError())
        async with self.connect("/tts") as ws:
            await asyncio.sleep(0.03)
            await ws.send_json(SPEAK)
            self.assertEqual((await ws.receive_json())["type"], AUDIO_START)
        self.provider.preconnect_tts.assert_awaited_once()
        self.assertEqual(self.provider.sent, [SPEAK["text"]])

    async def test_realtime_conversation_and_interrupt(self):
        async with self.connect("/rt") as ws:
            self.assertEqual(await ws.receive_json(), {"type": "gateway.ready", "client_session_init": True})
            await ws.send_json(CREATE)
            self.assertEqual((await ws.receive_json())["type"], "session.created")
            tool = {"type": "conversation.item.create", "items": [{"role": "tool", "call_id": "demo"}]}
            frames = [tool, AUDIO, {"type": "response.cancel"}]
            for value in frames:
                await ws.send_json(value)
            self.assertEqual((await ws.receive_json())["type"], "response.canceled")
            self.assertEqual(self.provider.sent, [CREATE, *frames])
        await asyncio.wait_for(self.provider.gone.wait(), 1)

    async def test_screen_hint_preserves_pcm_and_commits_after_quiet(self):
        start = clone(CREATE)
        start["session"]["tools"] = [{"type": "function", "name": "read_phone_screen"}]
        voice = {**AUDIO, "audio": base64.b64encode(b"\x00\x04" * 320).decode()}
        quiet = [AUDIO] * 4  # Four 40 ms frames per group.
        commit = {"type": "input_audio_buffer.commit"}
        stop = {"type": "response.cancel"}
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(start)
            self.assertEqual((await ws.receive_json())["type"], "session.created")
            for event in [voice, *quiet, commit, *quiet, commit, stop]:
                await ws.send_json(event)
            self.assertEqual((await ws.receive_json())["type"], "response.canceled")
        self.assertEqual(self.provider.sent, [start, voice, *quiet, *quiet, commit, stop])

    async def test_screen_hint_dropped_on_resumed_speech_and_detach(self):
        attach = {"type": "session.update", "session": {
            "tools": [{"type": "function", "name": "read_phone_screen"}]}}
        detach = {"type": "session.update", "session": {"tools": []}}
        voice = {**AUDIO, "audio": base64.b64encode(b"\x00\x04" * 320).decode()}
        quiet = [AUDIO] * 4
        commit = {"type": "input_audio_buffer.commit"}
        stop = {"type": "response.cancel"}
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(CREATE)
            self.assertEqual((await ws.receive_json())["type"], "session.created")
            for event in [attach, voice, *quiet, commit, voice, *quiet, commit,
                          detach, *quiet, commit, stop]:
                await ws.send_json(event)
            self.assertEqual((await ws.receive_json())["type"], "response.canceled")
        # The regular voice call's own commit after detach is passed through.
        self.assertEqual(self.provider.sent, [CREATE, attach, voice, *quiet, voice, *quiet,
                                              detach, *quiet, commit, stop])

    async def test_voice_barge_in_during_and_after_generation(self):
        self.provider.behavior = "barge"
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(CREATE)
            await ws.receive_json()
            await ws.send_json(AUDIO)
            events = [await ws.receive_json() for _ in range(6)]
            start = "conversation.item.input_audio_transcription.started"
            self.assertEqual([e["type"] for e in events],
                             [AUDIO_START, "response.canceled", start, AUDIO_START, AUDIO_END, start])
            self.assertTrue(events[1]["relay_barge_in"])
            self.assertEqual(events[3]["response_id"], "second")
            self.assertEqual(self.provider.sent, [CREATE, AUDIO])

    async def test_initial_mic_buffer_release(self):
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(CREATE)
            await ws.receive_json()
            for _ in range(300):
                await ws.send_json(AUDIO)
            await ws.send_json({"type": "response.cancel"})
            for kind in [AUDIO_START, AUDIO_EVENT, AUDIO_END, "response.canceled"]:
                self.assertEqual((await ws.receive_json())["type"], kind)
            self.assertEqual(len(self.provider.sent), 302)

    async def test_long_realtime_frame_split(self):
        self.provider.behavior = "big"
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(CREATE)
            await ws.receive_json()
            await ws.send_json(AUDIO)
            data = b""
            while len(data) < len(self.provider.payload):
                line = await ws.receive_str()
                self.assertLess(len(line), 256 * 1024)
                evt = json.loads(line)
                self.assertEqual(evt["response_id"], "beta")
                data += base64.b64decode(evt["delta"])
            self.assertEqual(data, self.provider.payload)

    async def test_invalid_session_binding(self):
        wrong = clone(CREATE)
        wrong["session"]["audio"]["output"]["voice"] = "someone-else"
        wrong_model = clone(CREATE)
        wrong_model["session"]["model"] = "other"
        wrong_tts = clone(CREATE)
        wrong_tts["extension"]["tts"]["extra"]["model_id"] = "tts-2"
        for event in (wrong, wrong_model, wrong_tts, AUDIO):
            async with self.connect("/rt") as ws:
                await ws.receive_json()
                await ws.send_json(event)
                self.assertEqual((await ws.receive_json())["type"], "error")
        self.assertEqual(self.provider.sent, [])

    async def test_cannot_switch_model(self):
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(CREATE)
            await ws.receive_json()
            await ws.send_json({"type": "session.update", "session": {"model": "other"}})
            self.assertEqual((await ws.receive_json())["type"], "error")
            self.assertEqual(self.provider.sent, [CREATE])

    async def test_tts(self):
        async with self.connect("/tts") as ws:
            await ws.send_json(SPEAK)
            self.assertEqual((await ws.receive_json())["type"], AUDIO_START)
            output = b""
            while True:
                line = await ws.receive_str()
                self.assertLess(len(line.encode()), 256 * 1024)
                item = json.loads(line)
                if item["type"] == AUDIO_END:
                    break
                self.assertEqual(item["type"], AUDIO_EVENT)
                chunk = base64.b64decode(item["delta"])
                self.assertFalse(len(chunk) % 2)
                self.assertLessEqual(len(chunk), 12000)
                output += chunk
            self.assertEqual(output, self.provider.payload)
            self.assertEqual(self.provider.sent, [SPEAK["text"]])

    async def test_tts_forbidden_is_distinct_and_never_replays(self):
        for status in (403, 503, None):
            calls = []
            @asynccontextmanager
            async def denied(text):
                calls.append(text)
                raise ProviderFailure(status=status, code="private")
                yield  # pragma: no cover

            with patch.object(self.provider, "speech", denied):
                async with self.connect("/tts") as ws:
                    await ws.send_json(SPEAK)
                    event = await ws.receive_json()
                    self.assertEqual(set(event), {"type", "message"})
                    self.assertEqual(event["type"], "error")
                    self.assertEqual("拒绝" in event["message"], status == 403)
                    self.assertNotIn("private", event["message"])
                    self.assertNotIn(SPEAK["text"], event["message"])
                    self.assertEqual(calls, [SPEAK["text"]])

    async def test_reject_non_tts(self):
        for event in (CREATE, {**SPEAK, "voice": "other"}, {**SPEAK, "text": "x"*241}):
            async with self.connect("/tts") as ws:
                await ws.send_json(event)
                self.assertEqual((await ws.receive_json())["type"], "error")
        self.assertEqual(self.provider.sent, [])

    async def test_only_realtime_silence_expiry_is_identified(self):
        for details, expired in (
                ({"code": 45000003}, True),
                ({"error": {"code": "45000003", "message": "private"}}, True),
                ({"code": 42000020}, False),
                ({"code": "45000003x"}, False),
                ({"code": 55000001, "error": {"code": 45000003}}, False),
                ({}, False)):
            with self.subTest(details=details):
                self.provider.behavior = {"type": "error", "message": "private", **details}
                async with self.connect("/rt") as ws:
                    await ws.receive_json()
                    await ws.send_json(CREATE)
                    self.assertEqual((await ws.receive_json())["type"], "session.created")
                    await ws.send_json(AUDIO)
                    result = await ws.receive_json()
                    self.assertEqual(result["type"], "error")  # Legacy clients still stop.
                    self.assertEqual(result.get("code"), 45000003 if expired else None)
                    self.assertNotIn("private", str(result))
                    self.assertNotIn("error", result)
                    self.assertEqual((await ws.receive()).type, WSMsgType.CLOSE)

    async def test_silence_expiry_survives_audio_write_during_close(self):
        closing = asyncio.Event()

        class ClosingCall(SimulatedCall):
            async def send_str(self, value):
                if closing.is_set():
                    raise ConnectionResetError()
                await super().send_str(value)

        @asynccontextmanager
        async def realtime():
            try:
                yield cloud
            finally:
                closing.set()
                await asyncio.sleep(2)  # canceled when the next write fails

        self.provider.realtime = realtime
        for frame, expected in ((AUDIO, 45000003), ({"type": "bad.frame"}, None)):
            with self.subTest(expected=expected):
                closing.clear()
                cloud = ClosingCall()
                async with self.connect("/rt") as ws:
                    await ws.receive_json()
                    await ws.send_json(CREATE)
                    self.assertEqual((await ws.receive_json())["type"], "session.created")
                    await cloud.out.put({"type": "error", "code": 45000003})
                    await asyncio.wait_for(closing.wait(), 1)
                    await ws.send_json(frame)
                    response = await asyncio.wait_for(ws.receive_json(), 3)
                    self.assertEqual(response["type"], "error")
                    self.assertEqual(response.get("code"), expected)
                    self.assertEqual((await ws.receive()).type, WSMsgType.CLOSE)

    async def test_silence_expiry_after_revoke_does_not_offer_renewal(self):
        self.provider.behavior = {"type": "error", "code": 45000003}
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            await ws.send_json(CREATE)
            self.assertEqual((await ws.receive_json())["type"], "session.created")
            self.db.revoke()
            await ws.send_json(AUDIO)
            self.assertEqual((await ws.receive()).type, WSMsgType.CLOSE)

    async def test_no_provider_secrets_forwarded(self):
        self.provider.behavior = "error"
        async with self.connect("/tts") as ws:
            await ws.send_json(SPEAK)
            item = await ws.receive_json()
            self.assertEqual(item["type"], "error")
            self.assertNotIn("do-not-send", str(item))

    async def test_cancel_while_connecting(self):
        self.provider.behavior = "delay"
        async with self.connect("/rt"):
            await asyncio.wait_for(self.provider.arrived.wait(), 2)
        await asyncio.wait_for(self.provider.gone.wait(), 1)

    async def test_cancel_on_first_audio(self):
        self.provider.behavior = "slow"
        async with self.connect("/tts") as ws:
            await ws.send_json(SPEAK)
            await ws.receive_json()
            self.assertEqual((await ws.receive_json())["type"], AUDIO_EVENT)
        await asyncio.wait_for(self.provider.gone.wait(), 1)

    async def test_revoke(self):
        async with self.connect("/rt") as ws:
            await ws.receive_json()
            self.db.revoke()
            await asyncio.wait_for(self.provider.gone.wait(), 1.4)
            self.assertEqual((await ws.receive()).type, WSMsgType.CLOSE)


class ScreenEndpointTest(unittest.TestCase):
    def setUp(self):
        from streams import ScreenEndpoint
        self.gate = ScreenEndpoint()
        self.commit = {"type": "input_audio_buffer.commit"}
        self.screen = {"type":"session.update", "session":{"tools":[
            {"type":"function", "name":"read_phone_screen"}]}}
        self.gate.forward(self.screen, 0)
        self.chunk = lambda value: {**AUDIO, "audio":base64.b64encode(
            int(value).to_bytes(2, "little", signed=True) * 320).decode()}

    def tail(self, n=9):
        self.assertTrue(self.gate.forward(self.chunk(-181), 0))
        for _ in range(n):
            self.assertTrue(self.gate.forward(self.chunk(160), 0))

    def test_continue_speaking(self):
        self.tail()
        self.assertFalse(self.gate.forward(self.commit, 1))
        self.tail(15)
        self.assertFalse(self.gate.take(1.12))

    def test_commit_once_on_quiet(self):
        self.tail()
        self.assertFalse(self.gate.forward(self.commit, 1))
        for j in range(1,7):
            t = 1+j*.02
            self.assertTrue(self.gate.forward(self.chunk(0), t))
            self.assertEqual(bool(self.gate.take(t)), j==6)
        self.assertFalse(self.gate.take(1.13))
        self.tail(15)
        self.assertTrue(self.gate.forward(self.commit, 2))

    def test_expiry_and_boundaries(self):
        for kind in ("timeout", "conversation.item.input_audio_transcription.started",
                     "conversation.item.input_audio_transcription.completed", "response.canceled",
                     "input_audio_mute.commit", "input_audio_unmute.commit", "response.cancel"):
            self.tail()
            self.assertFalse(self.gate.forward(self.commit, 1))
            if kind.endswith(".commit") or kind == "response.cancel":
                self.gate.forward({"type":kind}, 1.01)
            elif kind != "timeout":
                self.gate.received(kind)
            for _ in range(8):
                self.gate.forward(self.chunk(0), 1.12)
            self.assertFalse(self.gate.take(1.16 if kind == "timeout" else 1.12))

    def test_no_commit_without_android_hint_after_reply(self):
        self.gate.received(AUDIO_END)
        for n in range(180):
            self.assertTrue(self.gate.forward(self.chunk(0 if n<105 else 950), n*.02))
            self.assertFalse(self.gate.take(n*.02))
        for n in range(21):
            self.gate.forward(self.chunk(0), 3.6+n*.02)
            self.assertFalse(self.gate.take(3.6+n*.02))

    def test_no_synthetic_turn_after_mute_or_new_asr(self):
        for boundary in ("input_audio_mute.commit", "conversation.item.input_audio_transcription.started",
                         "conversation.item.input_audio_transcription.completed"):
            self.gate.received(AUDIO_END)
            for i in range(180):
                self.gate.forward(self.chunk(0 if i<105 else 950), i*.02)
            if boundary.startswith('input_audio_mute'):
                self.gate.forward({'type':boundary},3.6)
            else:
                self.gate.received(boundary)
            for i in range(30):
                self.gate.forward(self.chunk(0), 3.62+i*.02)
                self.assertFalse(self.gate.take(3.62+i*.02))

    def test_late_asr_start_keeps_unsent_tail_only(self):
        for _ in range(80):
            self.gate.forward(self.chunk(900), 0)
        for _ in range(13):
            self.gate.forward(self.chunk(0), 0)
        self.gate.received("conversation.item.input_audio_transcription.started")
        for _ in range(18):
            self.gate.forward(self.chunk(0), 0)
            self.assertFalse(self.gate.take(0))
        self.assertTrue(self.gate.forward(self.commit, 1))
        self.gate.received("input_audio_buffer.committed")
        self.gate.received("conversation.item.input_audio_transcription.started")
        self.assertFalse(self.gate.forward(self.commit, 2))

    def test_late_start_after_hint_cannot_flush_an_old_hint(self):
        self.tail(10)
        self.assertFalse(self.gate.forward(self.commit, 1))
        self.gate.received("conversation.item.input_audio_transcription.started")
        for _ in range(20):
            self.gate.forward(self.chunk(0), 1.05)
            self.assertFalse(self.gate.take(1.05))
        self.assertFalse(self.gate.forward(self.commit, 1.1))

    def test_only_with_screen(self):
        self.gate.forward(CREATE, 0)
        self.assertTrue(self.gate.forward(self.commit, 0))
        self.gate.forward({**self.screen,"type":"session.create"}, 0)
        self.assertFalse(self.gate.forward(self.commit, 0))
        self.gate.forward({"type":"session.update","session":{"tools":[]}}, 1)
        self.assertTrue(self.gate.forward(self.commit, 1))


class SynthesisCheck(unittest.IsolatedAsyncioTestCase):
    async def test_one_request_without_pairing_or_playback(self):
        import relay
        from types import SimpleNamespace
        for outcome in ("ok", "empty", "rejected", "interrupted"):
            calls = []
            @asynccontextmanager
            async def upstream(speaker, *, diagnose_tts):
                self.assertTrue(diagnose_tts)
                self.assertEqual(speaker, SPEAKER)
                yield None
            @asynccontextmanager
            async def speech(text):
                calls.append(text)
                if outcome == "rejected":
                    error = ProviderFailure(status=403)
                    error.synthesis_reason = "voice_access_denied"
                    raise error
                async def data():
                    if outcome != "empty":
                        yield b"\0\0"
                    if outcome == "interrupted":
                        raise ProviderFailure()
                yield data()
            with patch.object(relay,"app_speaker",return_value=SPEAKER), \
                    patch.object(relay,"config_key",return_value="test-only"), \
                    patch.object(relay,"upstream_session",upstream), \
                    patch.object(relay,"Doubao",return_value=SimpleNamespace(speech=speech)), \
                    patch.object(relay,"Access",side_effect=AssertionError()), \
                    patch("builtins.print") as output:
                success = await relay.check_tts(True)
            self.assertEqual(success, outcome == "ok")
            self.assertEqual(len(calls),1)
            self.assertNotIn(SPEAKER,repr(output.call_args_list))
            self.assertNotIn(calls[0],repr(output.call_args_list))
            if outcome == "rejected":
                self.assertIn("voice_access_denied",repr(output.call_args_list))

    async def test_read_only_documented_errors(self):
        from types import SimpleNamespace
        cases = [(403, "authorization_error", name) for name in (
            "voice_access_denied", "model_access_denied", "insufficient_permissions", "forbidden")]
        cases.append((402, "payment_required", "insufficient_credits"))
        for status, kind, code in cases:
            event = {"event": "error", "error": {"code": code, "type": kind, "message": "private",
                                                  "request_id": "private", "param": "private"}}
            for enabled in (False, True):
                read = AsyncMock(side_effect=asyncio.IncompleteReadError(encode(event).encode(), 4097))
                closed = []
                reply = SimpleNamespace(status=status, content=SimpleNamespace(readexactly=read),
                                        close=lambda: closed.append(True))
                post = AsyncMock(return_value=reply)
                with self.assertRaises(ProviderFailure) as exc:
                    await no_replay(SimpleNamespace(url=TTS_URL.format(SPEAKER)), post,
                                    speaker=SPEAKER, diagnose_tts=enabled)
                self.assertEqual(exc.exception.status, status)
                self.assertEqual(exc.exception.synthesis_reason, code if enabled else None)
                self.assertNotIn("private", repr(vars(exc.exception)))
                self.assertIsNone(exc.exception.code)
                self.assertEqual(post.await_count, 1)
                self.assertEqual(read.await_count, int(enabled))
                self.assertEqual(closed, [True])

    async def test_refuse_ambiguous_error_bodies(self):
        import streams
        from types import SimpleNamespace
        inner = {"code": "voice_access_denied", "type": "authorization_error"}
        for body in (b"x", b"{}", b"[]", b"x"*4097, b"\xff",
                     b'{"event":"error","error":{"type":"authorization_error","code":"x","code":"forbidden"}}',
                     encode({"event":"audio","error":inner}).encode(),
                     encode({"event":"error","error":dict(inner,type="payment_required")}).encode(),
                     encode({"event":"error","error":dict(inner,code=["forbidden"])}).encode(),
                     encode({"event":"error","error":dict(inner,code="unrecognized_secret")}).encode()):
            read = AsyncMock(side_effect=asyncio.IncompleteReadError(body,4097))
            self.assertIsNone(await streams.synthesis_reason(SimpleNamespace(
                status=403, content=SimpleNamespace(readexactly=read))))
        for url,status in [(RT_URL,403),(TTS_URL.format(SPEAKER),302),(TTS_URL.format(SPEAKER),500)]:
            read = AsyncMock()
            reply = SimpleNamespace(status=status, content=SimpleNamespace(readexactly=read),close=lambda: None)
            with self.assertRaises(ProviderFailure) as exc:
                await no_replay(SimpleNamespace(url=url),AsyncMock(return_value=reply),speaker=SPEAKER,
                                diagnose_tts=True)
            read.assert_not_awaited()
            self.assertIsNone(exc.exception.synthesis_reason)

    async def test_body_cancellation_closes_and_propagates(self):
        from types import SimpleNamespace
        for cause in (asyncio.CancelledError(), TimeoutError(), aiohttp.ClientPayloadError("private")):
            closed = []
            reply = SimpleNamespace(status=403, content=SimpleNamespace(readexactly=AsyncMock(side_effect=cause)),
                                    close=lambda: closed.append(True))
            cancelled = isinstance(cause, asyncio.CancelledError)
            with self.assertRaises(asyncio.CancelledError if cancelled else ProviderFailure) as exc:
                await no_replay(SimpleNamespace(url=TTS_URL.format(SPEAKER)),AsyncMock(return_value=reply),
                                speaker=SPEAKER,diagnose_tts=True)
            self.assertEqual(closed, [True])
            if not cancelled:
                self.assertIsNone(exc.exception.synthesis_reason)
                self.assertEqual(exc.exception.status,403)


class VendorProtocol(unittest.IsolatedAsyncioTestCase):
    async def tts_chunks(self, pieces, *, disconnect_at=None):
        from types import SimpleNamespace
        chunks, events = [], []
        receives = []
        disconnect, closed = asyncio.Event(), asyncio.Event()

        @asynccontextmanager
        async def speech(text):
            self.assertEqual(text, SPEAK["text"])
            async def source():
                for piece in pieces:
                    yield piece
            try:
                yield source()
            finally:
                closed.set()

        async def receive(timeout=None):
            receives.append(timeout)
            if timeout is not None:
                return SimpleNamespace(type=WSMsgType.TEXT, data=encode(SPEAK))
            await disconnect.wait()
            return SimpleNamespace(type=WSMsgType.CLOSE)

        async def send_json(item):
            events.append(item["type"])

        async def send_str(data):
            self.assertLess(len(data.encode("utf-8")), 16384)
            item = json.loads(data)
            events.append(item["type"])
            chunks.append(base64.b64decode(item["delta"], validate=True))
            if len(chunks) == disconnect_at:
                disconnect.set()
                await asyncio.Event().wait()  # Disconnect during this write.

        client = SimpleNamespace(receive=receive, send_json=send_json, send_str=send_str)
        await asyncio.wait_for(relay_tts(client, SimpleNamespace(speech=speech)), 1)
        self.assertEqual(receives, [14, None])  # first text, then disconnect only
        self.assertTrue(closed.is_set())
        self.assertEqual(events, [AUDIO_START] + [AUDIO_EVENT] * len(chunks)
                         + ([] if disconnect_at else [AUDIO_END]))
        return chunks

    async def test_tts_bounds_every_pcm_block_without_waiting_for_more(self):
        raw = bytes(range(251)) * 400
        for sizes, expected in (
                ([90000, 10000], [12000] * 7 + [6000, 10000]),
                ([12000, 15362], [12000, 12000, 3362]),
                ([15360, 15362], [12000, 3360, 12000, 3362]),
                ([7680, 7682], [7680, 7682]),
                ([2, 96000], [2] + [12000] * 8),
                ([0, 1, 15362, 1], [12000, 3362, 2])):
            with self.subTest(sizes=sizes):
                pieces, offset = [], 0
                for n in sizes:
                    pieces.append(raw[offset:offset+n])
                    offset += n
                chunks = await self.tts_chunks(pieces)
                self.assertEqual(list(map(len, chunks)), expected)
                self.assertEqual(b"".join(chunks), raw[:offset])

    async def test_tts_disconnect_aborts_first_or_later_write(self):
        for count in (1, 3):
            chunks = await self.tts_chunks([bytes(60000)], disconnect_at=count)
            self.assertEqual(list(map(len, chunks)), [12000] * count)

    async def test_tts_total_limit_and_sample_alignment_survive_splitting(self):
        limit = 90 * 48000
        chunks = await self.tts_chunks([bytes(limit)])
        self.assertEqual(list(map(len, chunks)), [12000] * 360)
        with self.assertRaises(BadFrame):
            await self.tts_chunks([bytes(2), bytes(limit)])
        with self.assertRaises(ProviderFailure):
            await self.tts_chunks([bytes(24001)])

    async def test_receive_timeout_cancels_tls(self):
        from types import SimpleNamespace
        started, cancelled = asyncio.Event(), asyncio.Event()

        async def pending():
            started.set()
            try:
                await asyncio.Event().wait()
            finally:
                cancelled.set()

        async def receive(timeout):
            self.assertEqual(timeout, 14)
            await asyncio.wait_for(started.wait(), 0.2)
            raise TimeoutError()

        with self.assertRaises(TimeoutError):
            await relay_tts(SimpleNamespace(receive=receive), SimpleNamespace(preconnect_tts=pending))
        self.assertTrue(cancelled.is_set())

    async def test_redirect_retry_denied(self):
        from types import SimpleNamespace
        req = SimpleNamespace(url=RT_URL)
        handler = AsyncMock(side_effect=aiohttp.ServerDisconnectedError())
        with self.assertRaises(ProviderFailure):
            await no_replay(req, handler, speaker=SPEAKER)
        self.assertEqual(handler.await_count, 1)
        with self.assertRaises(ProviderFailure):
            await no_replay(req, AsyncMock(return_value=SimpleNamespace(status=302, close=lambda: None)),
                            speaker=SPEAKER)
        with self.assertRaises(ProviderFailure):
            await no_replay(SimpleNamespace(url=RT_URL + ".other"), AsyncMock(), speaker=SPEAKER)
        with self.assertRaises(ProviderFailure):
            await no_replay(SimpleNamespace(url=TTS_URL.format("S_other")), AsyncMock(), speaker=SPEAKER)

    async def test_jsonl(self):
        async def body(reason):
            yield b'{"event":"ready"}\n'
            yield b'{"event":"audio","audio":"AAE="}\n'
            yield json.dumps({"event": "final", "is_final": True, "reason": reason}).encode()
        self.assertEqual([x async for x in parse_audio(body(TTS_CLOSED))], [bytes([0,1])])
        with self.assertRaises(ProviderFailure):
            _ = [x async for x in parse_audio(body("error"))]

    async def test_complete_pcm_does_not_wait_for_next_transport_write(self):
        from aiohttp.base_protocol import BaseProtocol
        # Exercise the HTTP reader used by Doubao.speech. Hold the newline
        # until the phone would already have needed this block of PCM.
        protocol = BaseProtocol(asyncio.get_running_loop())
        protocol.connection_made(asyncio.Transport())
        content = aiohttp.StreamReader(protocol, 1024 * 1024)
        audio = parse_audio(content)
        content.feed_data(b'{"event":"ready"}\n{"event":"audio","audio":"AA')
        content.feed_data(b'E="}')
        self.assertEqual(await asyncio.wait_for(anext(audio), .3), b'\x00\x01')
        content.feed_data(b'\r\n{"event":"audio","audio":"AgM="}  ')
        self.assertEqual(await asyncio.wait_for(anext(audio), .3), b'\x02\x03')
        content.feed_data(b'\n' + encode({"event":"final", "is_final":True, "reason":TTS_CLOSED}).encode())
        content.feed_eof()
        self.assertEqual([item async for item in audio], [])

    async def test_complete_tts_close_does_not_wait_for_http_eof_or_newline(self):
        from types import SimpleNamespace

        async def chunks():
            yield b'{"event":"audio","audio":"AAE="}\n'
            yield encode({"event":"final","is_final":True,"reason":TTS_CLOSED}).encode()
            self.fail("a complete provider close should finish the handset stream")

        audio = parse_audio(SimpleNamespace(iter_any=chunks))
        self.assertEqual([item async for item in audio], [b'\x00\x01'])

    async def test_audio_precedes_delimiter_after_split_metadata(self):
        from types import SimpleNamespace

        async def chunks():
            yield b'{"event":"audio","audio":"AAE=","meta":{"index":1}'
            yield b'}'
            self.assertTrue(delivered, "complete audio waited for a later newline")
            yield b'\n' + encode({"event":"final","is_final":True,"reason":TTS_CLOSED}).encode()

        delivered = False
        audio = parse_audio(SimpleNamespace(iter_any=chunks))
        self.assertEqual(await anext(audio), b'\x00\x01')
        delivered = True
        self.assertEqual([item async for item in audio], [])

    async def test_nested_split_metadata_does_not_hold_first_pcm_or_final(self):
        from types import SimpleNamespace

        async def chunks():
            # Quotes, braces in a string and several nested endings before
            # the actual event must not delay delivery until the next LF.
            yield b'{"event":"audio","audio":"AAE=","meta":{"note":"x\\\"}'
            yield b'{","more":{"index":1}'
            yield b'}'
            yield b'}'
            self.assertTrue(delivered, "first PCM blocked by split metadata")
            yield b'\n{"event":"final","is_final":true,"meta":{"extra":{}'
            yield b'}'
            yield b',"reason":"' + TTS_CLOSED.encode() + b'"}'
            self.fail("terminal event blocked by split metadata")

        delivered = False
        audio = parse_audio(SimpleNamespace(iter_any=chunks))
        self.assertEqual(await anext(audio), b'\x00\x01')
        delivered = True
        self.assertEqual([item async for item in audio], [])

    async def test_tts_line_limits_and_final_survive_early_delivery(self):
        from types import SimpleNamespace

        def chunks(*data):
            async def read():
                for block in data:
                    yield block
            return SimpleNamespace(iter_any=read)

        first = b'{"event":"audio","audio":"AAE="}'
        last = encode({"event":"final","is_final":True,"reason":TTS_CLOSED}).encode()
        # Nested data can end a write on a brace too. Never release any
        # samples until the full object and its Base64 have been checked.
        nested = [b'{"event":"audio","meta":{"index":1}', b',"audio":"AgM="}\n']
        audio = parse_audio(chunks(*nested, first, b'\n\n' + first + b'\r\n', last))
        self.assertEqual([piece async for piece in audio], [b'\x02\x03', b'\x00\x01', b'\x00\x01'])
        with self.assertRaises(ProviderFailure):
            _ = [piece async for piece in parse_audio(chunks(first))]
        for tail in (first, b' ' * (2 * 1024 * 1024 - len(first))):
            with self.subTest(size=len(tail)), self.assertRaises(BadFrame):
                _ = [piece async for piece in parse_audio(chunks(first, tail, b'\n' + last))]

    async def test_upstream_contract(self):
        class Upstream:
            @asynccontextmanager
            async def ws_connect(inner, url, **kwargs):
                self.assertEqual(url, RT_URL)
                self.assertEqual(kwargs["headers"], {"X-Api-Key": "test"})
                yield None

            @asynccontextmanager
            async def post(inner, url, **kwargs):
                self.assertEqual(url, TTS_URL.format(SPEAKER))
                self.assertTrue(url.endswith("/" + SPEAKER + "/streaming"))
                self.assertEqual(kwargs["json"]["output_format"], {"format": "pcm", "sample_rate": 24000})
                self.assertEqual(kwargs["json"]["model_id"], SYNTH)
                self.assertEqual(kwargs["headers"]["X-Api-Key"], "test")
                self.assertEqual(kwargs["headers"]["Accept-Encoding"], "identity")
                self.assertFalse(kwargs["allow_redirects"])
                from types import SimpleNamespace
                yield SimpleNamespace(status=200, content=None)
        p = Doubao(Upstream(), "test", SPEAKER)
        async with p.realtime(), p.speech("你好"):
            pass


if __name__ == "__main__":
    os.umask(0o077)
    unittest.main()
