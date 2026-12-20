"""Offline only. The HTTPS server binds an ephemeral loopback port, never LAN."""
import asyncio
import base64
from contextlib import asynccontextmanager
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
                     ProviderFailure, TTS_CLOSED, Doubao, parse_audio, no_replay)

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
        for path, headers, status in (("/rt", {}, 401), ("/tts", {"Authorization": "Bearer invalid"}, 401),
                                     ("/tts?x=1", self.auth, 403),
                                     ("/rt", {**self.auth, "Origin": "null"}, 403),
                                     ("/rt", {**self.auth, "Cookie": "a=1"}, 403)):
            with self.assertRaises(aiohttp.WSServerHandshakeError) as exc:
                async with self.connect(path, headers):
                    self.fail()
            self.assertEqual(exc.exception.status, status)
        self.assertFalse(self.provider.arrived.is_set())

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
                self.assertLessEqual(len(chunk), 65536)
                output += chunk
            self.assertEqual(output, self.provider.payload)
            self.assertEqual(self.provider.sent, [SPEAK["text"]])

    async def test_reject_non_tts(self):
        for event in (CREATE, {**SPEAK, "voice": "other"}, {**SPEAK, "text": "x"*241}):
            async with self.connect("/tts") as ws:
                await ws.send_json(event)
                self.assertEqual((await ws.receive_json())["type"], "error")
        self.assertEqual(self.provider.sent, [])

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


class VendorProtocol(unittest.IsolatedAsyncioTestCase):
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
                self.assertFalse(kwargs["allow_redirects"])
                from types import SimpleNamespace
                yield SimpleNamespace(status=200, content=None)
        p = Doubao(Upstream(), "test", SPEAKER)
        async with p.realtime(), p.speech("你好"):
            pass


if __name__ == "__main__":
    os.umask(0o077)
    unittest.main()
