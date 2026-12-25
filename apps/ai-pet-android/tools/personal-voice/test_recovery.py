"""Offline protocol tests. In-memory paired socket and artificial PCM only."""
import asyncio
import base64
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace
from unittest import IsolatedAsyncioTestCase
from unittest.mock import AsyncMock, patch

from aiohttp import WSMsgType

import recovery
from streams import Doubao, relay_rt, BadFrame
from test_relay import CREATE, SPEAKER, clone

LISTEN = {"type": "baifan.asr.listen", "enabled": True}
COMMIT = {"type": "input_audio_buffer.commit"}
META = {"baifan_recover": {"id": 1, "ms": 980}}
START = {"type": "conversation.item.input_audio_transcription.started"}
FINAL = {"type": "conversation.item.input_audio_transcription.completed"}
VOICE = b"\x00\x04" * 320
QUIET = bytes(640)


def packet(raw):
    return {"type": "input_audio_buffer.append", "audio": base64.b64encode(raw).decode()}


class Socket:
    def __init__(self):
        self.messages = asyncio.Queue()
        self.sent = asyncio.Queue()
        self.closed = False

    async def send_str(self, text):
        await self.sent.put(json.loads(text))

    async def send_json(self, event):
        await self.sent.put(event)

    def feed(self, *events):
        for event in events:
            self.messages.put_nowait(event)

    async def __aiter__(self):
        while (item := await self.messages.get()) is not None:
            yield SimpleNamespace(type=WSMsgType.TEXT, data=json.dumps(item))
        self.closed = True

    async def receive(self):
        return await asyncio.wait_for(self.sent.get(), 1)


class FakeDoubao(Doubao):
    def __init__(self, socket):
        self.speaker = SPEAKER
        self.socket = socket

    @asynccontextmanager
    async def realtime(self):
        yield self.socket


class Tests(IsolatedAsyncioTestCase):
    async def start(self, available=True, listen=True, screen=True):
        self.client, self.cloud = Socket(), Socket()
        self.model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock(return_value=" 看看手机屏幕 "))
        with patch("recovery.engine", return_value=self.model if available else None):
            self.session = asyncio.create_task(relay_rt(self.client, FakeDoubao(self.cloud)))
            self.addAsyncCleanup(self.end)
            expected = {"type": "gateway.ready", "client_session_init": True}
            if available:
                expected["baifan_local_asr"] = True
            self.assertEqual(await self.client.receive(), expected)
        start = clone(CREATE)
        start["session"]["tools"] = [{"name": "read_phone_screen", "type": "function"}] if screen else []
        self.client.feed(start)
        if listen:
            self.client.feed(LISTEN)
        self.assertEqual(await self.cloud.receive(), start)

    async def end(self):
        if not self.session.done():
            self.client.feed(None)
            await asyncio.wait_for(self.session, 1)

    async def phrase(self, metadata=META, quiet=31):
        packets = [packet(VOICE)] * 18 + [packet(QUIET)] * quiet
        self.client.feed(*packets, {**COMMIT, **metadata})
        for expected in packets + ([COMMIT] if quiet >= 15 else []):
            self.assertEqual(await self.cloud.receive(), expected)

    async def test_tail_only_exact_slice_no_replay(self):
        await self.start()
        self.client.feed(packet(QUIET))
        self.assertEqual(await self.cloud.receive(), packet(QUIET))
        await self.phrase()
        self.assertEqual(await self.client.receive(),
                         {"type":"baifan.local_transcript","id":1,"text":"看看手机屏幕"})
        self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * 31)
        await self.phrase()  # duplicate request ID stripped, regular audio remains live
        self.assertEqual(self.model.recognize.await_count, 1)
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_declined_or_not_available(self):
        for available, listen in ((False, True), (True, False)):
            await self.start(available, listen)
            await self.phrase()
            await self.end()
            self.model.recognize.assert_not_called()

    async def test_not_enough_or_malformed(self):
        await self.start()
        for seq, ms in ((1, 12000), (2, 12001), (3, -1), (4, True), (5, 1.0), (6, 390), (True, 640)):
            await self.phrase({"baifan_recover":{"id":seq,"ms":ms}},quiet=20)
        self.model.recognize.assert_not_called()

    async def test_dropped_hint_and_upstream_spoof(self):
        await self.start()
        await self.phrase(quiet=1)
        self.cloud.feed({"type":"baifan.local_transcript","id":1,"text":"spoof"}, START)
        self.assertEqual(await self.client.receive(), START)
        self.assertTrue(self.cloud.sent.empty())
        self.model.recognize.assert_not_called()

    async def test_cancel_even_when_recognition_ignores_cancellation(self):
        for src,event in (("cloud",FINAL),
                          ("client",LISTEN), ("client",{**LISTEN,"enabled":False}),
                          ("client",packet(VOICE)), ("client",{"type":"input_audio_mute.commit"}),
                          ("client",None)):
            with self.subTest(src=src, kind=event and event["type"]):
                await self.start()
                entered, canceled = asyncio.Event(), asyncio.Event()
                async def slow(pcm):
                    entered.set()
                    try:
                        await asyncio.Event().wait()
                    except asyncio.CancelledError:
                        canceled.set()
                        return "expired"
                self.model.recognize.side_effect=slow
                await self.phrase()
                await asyncio.wait_for(entered.wait(),1)
                self.client.feed(packet(QUIET))
                self.assertEqual(await self.cloud.receive(),packet(QUIET))
                getattr(self,src).feed(event)
                if src=="cloud":
                    self.assertEqual(await self.client.receive(),event)
                await asyncio.wait_for(canceled.wait(),1)
                await self.end()
                self.assertTrue(self.client.sent.empty())

    async def test_fast_local_decode_does_not_overtake_a_live_cloud_draft(self):
        await self.start()
        draft = {"type": "conversation.item.input_audio_transcription.delta", "delta": "视频"}
        await self.upstream(draft)
        await self.phrase()
        await asyncio.sleep(.02)
        self.model.recognize.assert_awaited_once()
        self.assertTrue(self.client.sent.empty())
        await self.upstream({**FINAL, "text": "视频里有什么"})
        await self.end()
        self.assertTrue(self.client.sent.empty())

    async def test_post_commit_words_give_slightly_late_cloud_final_priority(self):
        await self.start()
        # Move only the recovery clock. Draining the mock socket may itself
        # take longer than the extra window on a busy machine.
        loop = asyncio.get_running_loop()
        now = loop.time()
        waits = asyncio.Queue()
        cancelled = asyncio.Event()

        async def wait_for_draft(delay):
            wake = asyncio.Event()
            waits.put_nowait((delay, wake))
            try:
                await wake.wait()
            except asyncio.CancelledError:
                cancelled.set()
                raise

        clock = SimpleNamespace(time=lambda: now, call_later=loop.call_later)
        with patch.object(recovery, "asyncio", wraps=asyncio) as runtime:
            runtime.get_running_loop.return_value = clock
            runtime.sleep = wait_for_draft
            await self.upstream({"type": "conversation.item.input_audio_transcription.delta",
                                 "delta": "吐槽这个"})
            now += .01
            await self.phrase()
            delay, wake = await asyncio.wait_for(waits.get(), 1)
            self.assertAlmostEqual(delay, recovery._DRAFT_GRACE)
            await self.upstream({"type": "input_audio_buffer.committed"})
            now += delay / 2
            await self.upstream({"type": "conversation.item.input_audio_transcription.delta",
                                 "delta": "镜头"})
            now += delay / 2 + .025
            wake.set()
            remaining, _ = await asyncio.wait_for(waits.get(), 1)
            self.assertAlmostEqual(remaining, recovery._LIVE_DRAFT_EXTRA - .025)
            self.assertGreater(remaining, 0)
            self.assertTrue(self.client.sent.empty())
            await self.upstream({**FINAL, "text": "吐槽这个镜头"})
            await asyncio.wait_for(cancelled.wait(), 1)
            await self.end()
            self.assertTrue(self.client.sent.empty())

    async def test_ack_without_draft_does_not_wait_for_the_draft_window(self):
        await self.start()
        ready = asyncio.Event()

        async def recognize(_):
            await ready.wait()
            return "吐槽一下这个镜头"

        self.model.recognize.side_effect = recognize
        with patch.object(recovery, "_DRAFT_GRACE", 10):
            await self.phrase()
            await self.upstream({"type": "input_audio_buffer.committed"})
            ready.set()
            self.assertEqual(await self.client.receive(), {
                "type": "baifan.local_transcript", "id": 1, "text": "吐槽一下这个镜头"})
            self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_ack_with_only_whitespace_still_delivers_one_local_result(self):
        await self.start()
        ready = asyncio.Event()

        async def recognize(_):
            await ready.wait()
            return "视频里有什么"

        self.model.recognize.side_effect = recognize
        with patch.object(recovery, "_DRAFT_GRACE", 10):
            await self.phrase()
            await self.upstream({"type": "input_audio_buffer.committed"})
            await self.upstream({"type": "conversation.item.input_audio_transcription.delta",
                                 "delta": "  ", "item_id": "x"})
            await self.upstream({**FINAL, "text": "\t ", "transcript": "\n", "item_id": "x"})
            ready.set()
            self.assertEqual(await self.client.receive(), {
                "type": "baifan.local_transcript", "id": 1, "text": "视频里有什么"})
            self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_partial_before_and_after_commit_does_not_destroy_the_phrase(self):
        await self.start()
        delta={"type":"conversation.item.input_audio_transcription.delta","delta":"画"}
        released=asyncio.Event()
        async def partial(pcm):
            await released.wait()
            return "看看手机屏幕"
        self.model.recognize.side_effect=partial
        for frame in (packet(VOICE),) * 18:
            self.client.feed(frame)
            self.assertEqual(await self.cloud.receive(),frame)
        self.cloud.feed(delta)
        self.assertEqual(await self.client.receive(),delta)
        self.client.feed(*[packet(QUIET)]*16,{**COMMIT,"baifan_recover":{"id":5,"ms":680}})
        for frame in [packet(QUIET)]*16+[COMMIT]:
            self.assertEqual(await self.cloud.receive(),frame)
        self.cloud.feed(delta)
        self.assertEqual(await self.client.receive(),delta)
        released.set()
        self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * 16)
        self.assertEqual((await self.client.receive())["id"],5)
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_result_waits_out_a_transient_noise_pulse(self):
        await self.start()
        hold=asyncio.Event()
        async def finish(pcm):
            await hold.wait()
            return "读一读"
        self.model.recognize.side_effect=finish
        await self.phrase()
        tap=packet(VOICE * 2)
        self.client.feed(tap)
        self.assertEqual(await self.cloud.receive(),tap)
        hold.set()
        await asyncio.sleep(0)
        self.assertTrue(self.client.sent.empty())
        self.client.feed(packet(QUIET))
        self.assertEqual(await self.cloud.receive(),packet(QUIET))
        self.assertEqual((await self.client.receive())["id"],1)
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_sustained_speech_cancels_without_losing_new_onset(self):
        await self.start()
        canceled=asyncio.Event()
        async def first(pcm):
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                canceled.set()
                return "旧句"
        self.model.recognize.side_effect=first
        await self.phrase()
        for n in range(4):
            self.client.feed(packet(VOICE))
            self.assertEqual(await self.cloud.receive(),packet(VOICE))
            await asyncio.sleep(0)
            if n < 3:
                self.assertFalse(canceled.is_set())
        await asyncio.wait_for(canceled.wait(),1)
        self.model.recognize.side_effect=None
        await self.phrase({"baifan_recover":{"id":2,"ms":1060}})
        self.assertEqual((await self.client.receive())["id"],2)
        self.model.recognize.assert_awaited_with(VOICE * 22 + QUIET * 31)
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_queued_new_frames_outlive_the_old_task_cleanup(self):
        model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock())
        buf = recovery.Recognition(model, Socket())
        self.addAsyncCleanup(buf.close)
        buf.listen(True)
        for pcm, voiced in ((VOICE, True),) * 18 + ((QUIET, False),) * 31:
            buf.append(pcm, voiced)
        buf.hint(META["baifan_recover"], 620)
        buf.forwarded()
        # A socket backlog can deliver more PCM before cancellation runs.
        for _ in range(7):
            buf.append(VOICE, True)
        await asyncio.sleep(0)
        self.assertEqual(buf.audio, VOICE * 7)
        self.assertIsNone(buf.pulse_timeout)
        self.assertTrue(buf.client.sent.empty())

    @staticmethod
    def queued_phrase(buf, seq):
        for pcm, voiced in ((VOICE, True),) * 18 + ((QUIET, False),) * 31:
            buf.append(pcm, voiced)
        buf.hint({"id": seq, "ms": 980}, 620)
        buf.forwarded()

    async def test_next_phrase_arrives_before_old_task_exits(self):
        entered = asyncio.Event()

        async def recognize(pcm):
            if not entered.is_set():
                entered.set()
                try:
                    await asyncio.Event().wait()
                except asyncio.CancelledError:
                    await asyncio.sleep(0)
                    return "晚到旧句"
            return "新问题"

        model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock(side_effect=recognize))
        buf = recovery.Recognition(model, Socket())
        self.addAsyncCleanup(buf.close)
        buf.listen(True)
        self.queued_phrase(buf, 1)
        await asyncio.wait_for(entered.wait(), 1)
        self.queued_phrase(buf, 2)
        self.assertEqual(await buf.client.receive(),
                         {"type": "baifan.local_transcript", "id": 2, "text": "新问题"})
        self.assertEqual(model.recognize.await_count, 2)
        self.assertTrue(buf.client.sent.empty())

    async def test_new_speech_drains_old_reader_but_route_change_cancels_both(self):
        for revoke in (False, True):
            with self.subTest(revoke=revoke):
                entered, release, cancelled = asyncio.Event(), asyncio.Event(), asyncio.Event()
                drained = []

                async def recognize(pcm):
                    if entered.is_set():
                        return "第二句"
                    entered.set()
                    try:
                        await release.wait()
                    except asyncio.CancelledError:
                        cancelled.set()
                    return "第一句"

                model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock(side_effect=recognize),
                                        discard_completed=drained.append)
                buf = recovery.Recognition(model, Socket())
                self.addAsyncCleanup(buf.close)
                buf.listen(True)
                self.queued_phrase(buf, 1)
                await asyncio.wait_for(entered.wait(), 1)
                first = buf.task
                self.queued_phrase(buf, 2)
                self.assertEqual(drained, [first])
                await asyncio.sleep(0)
                self.assertFalse(cancelled.is_set())
                if revoke:
                    buf.control("session.update")
                    await asyncio.wait_for(cancelled.wait(), 1)
                    await buf.close()
                    self.assertEqual(model.recognize.await_count, 1)
                    self.assertIsNone(buf.clip)
                else:
                    release.set()
                    self.assertEqual((await buf.client.receive())["id"], 2)
                self.assertTrue(buf.client.sent.empty())

    async def test_cloud_followups_keep_only_the_existing_final_drain(self):
        entered, release = asyncio.Event(), asyncio.Event()
        drains = []

        async def recognize(pcm):
            if entered.is_set():
                return "下一句"
            entered.set()
            await release.wait()
            return "迟到的旧句"

        model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock(side_effect=recognize),
                                discard_completed=drains.append)
        buf = recovery.Recognition(model, Socket())
        self.addAsyncCleanup(buf.close)
        buf.listen(True)
        self.queued_phrase(buf, 1)
        await asyncio.wait_for(entered.wait(), 1)
        reader = buf.task
        buf.control(FINAL["type"])
        for kind in ("response.function_call_arguments.done", "response.output_audio.started"):
            buf.append(QUIET, False)
            buf.control(kind)
            await asyncio.sleep(0)
            self.assertFalse(buf.audio)
            self.assertFalse(reader.done(), "follow-up killed an already draining reader")
            self.assertEqual(drains, [reader], "follow-up extended the drain timer")
        release.set()
        await asyncio.wait_for(reader, 1)
        self.assertTrue(buf.client.sent.empty())
        self.queued_phrase(buf, 2)
        self.assertEqual(await buf.client.receive(),
                         {"type": "baifan.local_transcript", "id": 2, "text": "下一句"})
        self.assertTrue(buf.client.sent.empty())

    async def test_final_drain_still_yields_to_revocation_and_unrelated_controls(self):
        cases = (("session.update", "final"), ("input_audio_mute.commit", "final"),
                 ("response.cancel", "final"), ("response.canceled", "final"),
                 ("response.function_call_arguments.done", "active"),
                 ("response.output_audio.started", "active"),
                 ("response.output_audio.started", "queued"))
        for kind, state in cases:
            with self.subTest(kind=kind, state=state):
                entered, cancelled = asyncio.Event(), asyncio.Event()
                drains = []

                async def recognize(pcm):
                    entered.set()
                    try:
                        await asyncio.Event().wait()
                    except asyncio.CancelledError:
                        cancelled.set()
                        return "迟到的旧句"

                model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock(side_effect=recognize),
                                        discard_completed=drains.append)
                buf = recovery.Recognition(model, Socket())
                self.addAsyncCleanup(buf.close)
                buf.listen(True)
                self.queued_phrase(buf, 1)
                await asyncio.wait_for(entered.wait(), 1)
                if state != "active":
                    buf.control(FINAL["type"])
                    buf.control("response.output_audio.started")
                    await asyncio.sleep(0)
                    self.assertFalse(cancelled.is_set())
                if state == "queued":
                    self.queued_phrase(buf, 2)
                    self.assertEqual(buf.queued, 2)
                buf.control(kind)
                await asyncio.wait_for(cancelled.wait(), 1)
                self.assertEqual(len(drains), 0 if state == "active" else 1)
                self.assertIsNone(buf.queued)
                self.assertIsNone(buf.clip)
                self.assertEqual(model.recognize.await_count, 1)
                self.assertTrue(buf.client.sent.empty())

    async def test_weak_noise_does_not_retire_committed_phrase(self):
        await self.start()
        release = asyncio.Event()

        async def recognize(pcm):
            await release.wait()
            return "原问题"

        self.model.recognize.side_effect = recognize
        await self.phrase()
        weak = (231).to_bytes(2, "little") * 320
        for raw in (weak, weak, weak * 2, weak * 2):
            self.client.feed(packet(raw))
            self.assertEqual(await self.cloud.receive(), packet(raw))
        release.set()
        self.assertEqual((await self.client.receive())["id"], 1)
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_weak_noise_still_drops_unwritten_hint(self):
        await self.start()
        await self.phrase({"baifan_recover": {"id": 1, "ms": 560}}, quiet=10)
        events = [packet((180).to_bytes(2, "little") * 320)] + [packet(QUIET)] * 18
        self.client.feed(*events)
        for event in events:
            self.assertEqual(await self.cloud.receive(), event)
        self.model.recognize.assert_not_called()
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())

    async def test_mute_invalidates_a_held_result(self):
        model = SimpleNamespace(warmup=AsyncMock(), recognize=AsyncMock(return_value="旧句"))
        buf = recovery.Recognition(model, Socket())
        self.addAsyncCleanup(buf.close)
        buf.listen(True)
        for pcm, voiced in ((VOICE, True),) * 18 + ((QUIET, False),) * 31:
            buf.append(pcm, voiced)
        buf.hint(META["baifan_recover"], 620)
        buf.forwarded()
        buf.append(VOICE, True)
        await asyncio.sleep(0)
        self.assertTrue(buf.client.sent.empty())
        buf.control("input_audio_mute.commit")
        await asyncio.sleep(0)
        self.assertFalse(buf.audio)
        self.assertIsNone(buf.pulse_timeout)
        self.assertTrue(buf.client.sent.empty())

    async def upstream(self, event):
        self.cloud.feed(event)
        self.assertEqual(await self.client.receive(), event)

    async def test_superseded_and_empty_finals_preserve_audio_before_commit(self):
        await self.start()
        await self.upstream({**START, "item_id": "older"})
        await self.upstream({"type": "conversation.item.input_audio_transcription.delta",
                             "item_id": "now", "delta": "读"})
        self.client.feed(*[packet(VOICE)] * 18)
        for _ in range(18):
            self.assertEqual(await self.cloud.receive(), packet(VOICE))
        await self.upstream({**FINAL, "item_id": "older", "text": "前一句"})
        await self.upstream({**FINAL, "item_id": "now", "text": ""})
        self.client.feed(*[packet(QUIET)] * 31, {**COMMIT, **META})
        for item in [packet(QUIET)] * 31 + [COMMIT]:
            self.assertEqual(await self.cloud.receive(), item)
        self.assertEqual((await self.client.receive())["id"], 1)
        self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * 31)

    async def test_repeated_and_empty_finals_do_not_cancel_in_flight(self):
        await self.start()
        old = {**FINAL, "item_id": "old", "text": "前一句"}
        await self.upstream(old)
        entered, release = asyncio.Event(), asyncio.Event()

        async def slow(pcm):
            entered.set()
            await release.wait()
            return "当前一句"

        self.model.recognize.side_effect = slow
        await self.phrase()
        await asyncio.wait_for(entered.wait(), 1)
        await self.upstream(old)
        await self.upstream({**FINAL, "item_id": "now", "text": ""})
        await self.upstream({**FINAL, "item_id": "now", "transcript": ""})
        release.set()
        self.assertEqual(await self.client.receive(),
                         {"type": "baifan.local_transcript", "id": 1, "text": "当前一句"})
        self.assertTrue(self.client.sent.empty() and self.cloud.sent.empty())

    async def test_empty_final_does_not_consume_id_or_mask_real_final(self):
        await self.start()
        entered, canceled = asyncio.Event(), asyncio.Event()

        async def slow(pcm):
            entered.set()
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                canceled.set()
                return "已失效"

        self.model.recognize.side_effect = slow
        await self.phrase()
        await asyncio.wait_for(entered.wait(), 1)
        await self.upstream({**FINAL, "item_id": "same", "text": ""})
        self.assertFalse(canceled.is_set())
        await self.upstream({**FINAL, "item_id": "same", "transcript": "有效回复"})
        await asyncio.wait_for(canceled.wait(), 1)
        self.assertTrue(self.client.sent.empty() and self.cloud.sent.empty())

    async def test_started_and_committed_do_not_invalidate(self):
        await self.start()
        hold = asyncio.Event()
        async def wait(pcm):
            await hold.wait()
            return "一"
        self.model.recognize.side_effect=wait
        await self.phrase()
        for event in (START, {"type":"input_audio_buffer.committed"}):
            self.cloud.feed(event)
            self.assertEqual(await self.client.receive(),event)
        hold.set()
        self.assertEqual((await self.client.receive())["text"],"一")

    async def test_cloud_endpoint_during_tail_preserves_recovery_without_second_commit(self):
        for pending, kind in ((False, "speech_stopped"), (False, "committed"), (True, "committed")):
            with self.subTest(pending=pending, kind=kind):
                await self.start(screen=not pending)
                first = [packet(VOICE)] * 18 + [packet(QUIET)] * 10
                self.client.feed(*first)
                if pending:
                    self.client.feed({**COMMIT, "baifan_recover": {"id": 1, "ms": 560}})
                for item in first:
                    self.assertEqual(await self.cloud.receive(), item)
                await self.upstream({"type": "input_audio_buffer." + kind})
                rest = [packet(QUIET)] * (5 if pending else 21)
                self.client.feed(*rest)
                if not pending:
                    self.client.feed({**COMMIT, **META})
                for item in rest:
                    self.assertEqual(await self.cloud.receive(), item)
                self.assertEqual((await self.client.receive())["id"], 1)
                self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * (10 if pending else 31))
                self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())
                await self.end()

    async def test_cloud_endpoint_is_not_a_handset_grant_and_final_wins(self):
        for final, metadata in ((True, META), (False, {}), (False, {"baifan_recover": {"id": 1, "ms": 620}})):
            with self.subTest(final=final, metadata=metadata):
                await self.start()
                frames = [packet(VOICE)] * 18 + [packet(QUIET)] * 31
                self.client.feed(*frames)
                for frame in frames:
                    self.assertEqual(await self.cloud.receive(), frame)
                await self.upstream({"type": "input_audio_buffer.speech_stopped"})
                await self.upstream({"type": "input_audio_buffer.committed"})
                if final:
                    await self.upstream({**FINAL, "text": "已确认"})
                self.client.feed({**COMMIT, **metadata}, packet(QUIET))
                self.assertEqual(await self.cloud.receive(), packet(QUIET))
                self.model.recognize.assert_not_called()
                self.assertTrue(self.client.sent.empty() and self.cloud.sent.empty())
                await self.end()

    async def test_private_field_not_forwarded(self):
        await self.start()
        self.client.feed({**packet(QUIET),"baifan_recover":{"id":1,"ms":1}})
        with self.assertRaises(BadFrame):
            await self.session
        self.assertTrue(self.cloud.sent.empty())

    async def test_buffer_bounded_and_cleared(self):
        buf = recovery.Recognition(SimpleNamespace(warmup=AsyncMock()),None)
        buf.listen(True)
        for _ in range(610):
            buf.append(VOICE,True)
        self.assertEqual(len(buf.audio),384000)
        buf.listen(False)
        self.assertFalse(buf.audio)
        await buf.close()

    async def test_late_started_during_tail_releases_exactly_once(self):
        await self.start()
        first=[packet(VOICE)]*18 + [packet(QUIET)]*13
        self.client.feed(*first)
        for item in first:
            self.assertEqual(await self.cloud.receive(),item)
        self.cloud.feed(START)
        self.assertEqual(await self.client.receive(),START)
        rest=[packet(QUIET)]*18
        self.client.feed(*rest,{**COMMIT,**META},COMMIT)
        for item in rest+[COMMIT]:
            self.assertEqual(await self.cloud.receive(),item)
        self.assertEqual((await self.client.receive())["id"],1)
        self.assertTrue(self.cloud.sent.empty() and self.client.sent.empty())
        self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * 31)

    async def test_reenable_does_not_use_earlier_audio(self):
        await self.start()
        self.client.feed(*[packet(VOICE)]*22,LISTEN)
        for _ in range(22):
            await self.cloud.receive()
        await self.phrase({"baifan_recover":{"id":1,"ms":1100}})
        self.model.recognize.assert_not_called()

    async def test_delayed_tail_only_uses_authorized_window(self):
        await self.start()
        await self.phrase({"baifan_recover":{"id":1,"ms":560}},quiet=10)
        self.client.feed(*[packet(QUIET)]*5)
        for expected in [packet(QUIET)]*5+[COMMIT]:
            self.assertEqual(await self.cloud.receive(),expected)
        self.assertEqual((await self.client.receive())["id"],1)
        self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * 10)

    async def test_empty_and_failure_do_not_break_stream(self):
        await self.start()
        self.model.recognize.side_effect=["  ", ValueError("offline"), "有效"]
        for k in (1,2,3):
            await self.phrase({"baifan_recover":{"id":k,"ms":980}})
            await asyncio.sleep(0)
        self.assertEqual(await self.client.receive(),{"type":"baifan.local_transcript","id":3,"text":"有效"})
        self.assertTrue(self.client.sent.empty())

    async def test_plain_voice_without_screen_tools(self):
        await self.start(screen=False)
        await self.phrase()
        self.assertEqual((await self.client.receive())["id"],1)
        self.model.recognize.assert_awaited_once_with(VOICE * 18 + QUIET * 31)

    async def test_plain_voice_after_last_screen_tool_removed(self):
        await self.start()
        await self.phrase()
        self.assertEqual((await self.client.receive())["id"],1)
        detach={"type":"session.update","session":{"tools":[]}}
        self.client.feed({**LISTEN,"enabled":False},detach,LISTEN)
        self.assertEqual(await self.cloud.receive(),detach)
        await self.phrase({"baifan_recover":{"id":2,"ms":980}})
        self.assertEqual((await self.client.receive())["id"],2)
        self.assertEqual(self.model.recognize.await_count,2)

    async def test_cloud_wins_and_model_is_ready_for_next_page(self):
        await self.start()
        entered, ready = asyncio.Event(), asyncio.Event()
        async def in_flight(pcm):
            entered.set()
            await asyncio.Event().wait()
        self.model.recognize.side_effect = in_flight
        await self.phrase()
        await asyncio.wait_for(entered.wait(), 1)
        self.model.warmup.side_effect = ready.set
        self.cloud.feed(FINAL)
        self.assertEqual(await self.client.receive(), FINAL)
        await asyncio.wait_for(ready.wait(), 1)
        self.model.recognize.side_effect = None
        await self.phrase({"baifan_recover": {"id": 2, "ms": 980}})
        self.assertEqual((await self.client.receive())["id"], 2)
        self.assertTrue(self.client.sent.empty())
