"""No microphone, weights, network, paired account or ML dependencies."""
import asyncio
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import local_asr as asr


class RecognitionFilter(unittest.TestCase):
    def test_unreliable_or_repetitive_text_is_not_reported(self):
        def filtered(text, **scores):
            seg = {"avg_logprob": -0.08, "no_speech_prob": 0.01, "compression_ratio": 1.1}
            return asr._accepted({"text": text, "segments": [dict(seg, **scores)]})

        self.assertEqual(filtered(" 帮我看看屏幕 "), "帮我看看屏幕")
        self.assertEqual(filtered("三加五是多少？"), "三加五是多少？")
        for text in ("", "1324", "看屏" * 8, "谢谢观看", "字幕由社区提供", "笑声",
                     "这是\n两句", "看屏幕<|endoftext|>", "长" * 129):
            self.assertFalse(filtered(text))
        for scores in ({"avg_logprob": -1.1}, {"no_speech_prob": .86},
                       {"compression_ratio": 3}, {"avg_logprob": float("nan")}):
            self.assertFalse(filtered("看看屏幕", **scores))
        self.assertFalse(asr._accepted({"text": "请看一下", "segments": []}))


# Exercise real subprocess framing, cancellation and EOF with synthetic bytes.
_CHILD = """
import os, sys, time
assert 'TEST_RELAY_SECRET' not in os.environ
assert os.environ['HF_HUB_OFFLINE'] == '1'
stdin, stdout = sys.stdin.buffer, sys.stdout.buffer
stdout.write(b'ASR1')
while header := stdin.read(4):
    clip = stdin.read(int.from_bytes(header, 'big'))
    if clip[0] == 1:
        time.sleep(15)
    elif clip[0] == 2:
        break
    elif clip[0] == 3:
        stdout.write(bytes((4,0)))
        continue
    text = ('词' + str(clip[-1])).encode()
    stdout.write(len(text).to_bytes(2, 'big') + text)
"""


class WorkerTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.marker = self.root / "opt-in"
        self.marker.write_text(str(self.root) + "\n", encoding="utf-8")
        self.marker.chmod(0o600)
        script = self.root / "test-worker.py"
        script.write_text(_CHILD, encoding="utf-8")
        (self.root / ".venv/bin").mkdir(parents=True)
        (self.root / ".venv/bin/python").symlink_to(sys.executable)
        (self.root / "model").mkdir()
        (self.root / "model/config.json").touch()
        (self.root / "model/weights.safetensors").touch()
        self.enterContext(patch.multiple(asr, _MARKER=self.marker, _SCRIPT=script, _worker=asr._Worker()))
        self.enterContext(patch.dict("os.environ", TEST_RELAY_SECRET="not-inherited"))
        self.addAsyncCleanup(asr.shutdown)

    async def test_missing_or_unsafe_opt_in(self):
        self.assertTrue(asr.available())
        self.marker.chmod(0o644)
        self.assertFalse(asr.available())
        self.marker.chmod(0o600)
        self.marker.write_text("relative/model")
        self.assertFalse(asr.available())
        self.marker.unlink()
        self.assertFalse(await asr.warmup())
        self.assertFalse(await asr.recognize(bytes(6400)))
        self.assertIsNone(asr._worker.process)

    async def test_one_worker_separate_requests_and_shutdown(self):
        self.assertTrue(all(await asyncio.gather(asr.warmup(), asr.warmup())))
        proc = asr._worker.process
        results = await asyncio.gather(*(asr.recognize(bytes([i]) * 6400) for i in (4, 8)))
        self.assertEqual(results, ["词4", "词8"])
        self.assertIs(asr._worker.process, proc)
        self.marker.unlink()
        self.assertFalse(await asr.recognize(bytes(6400)))
        self.assertIsNotNone(proc.returncode)

    async def test_invalid_pcm_never_starts_worker(self):
        for data in (None, "audio", b"", bytes(6398), bytes(6401), bytes(asr._MAX_BYTES + 2)):
            self.assertFalse(await asr.recognize(data))
        self.assertIsNone(asr._worker.process)

    async def test_abort_bad_or_hung_exchange(self):
        for value in (2, 3, 1):
            with patch.object(asr, "_INFER_SECONDS", .2):
                self.assertFalse(await asr.recognize(bytes([value]) * 6400))
            self.assertIsNone(asr._worker.process)
        self.assertEqual(await asr.recognize(bytes(6400)), "词0")

    async def test_cloud_wins_without_restarting_a_nearly_finished_worker(self):
        self.assertTrue(await asr.warmup())
        proc = asr._worker.process
        entered, release = asyncio.Event(), asyncio.Event()
        read = proc.stdout.readexactly

        async def delayed(n):
            entered.set()
            await release.wait()
            return await read(n)

        with patch.object(proc.stdout, "readexactly", delayed):
            task = asyncio.create_task(asr.recognize(bytes([5]) * 6400))
            await asyncio.wait_for(entered.wait(), 1)
            asr.discard_completed(task)
            release.set()
            self.assertFalse(await task)
        self.assertEqual(await asr.recognize(bytes([4]) * 6400), "词4")
        self.assertIs(proc, asr._worker.process)

    async def test_cloud_win_drain_is_bounded_and_still_cancelable(self):
        for cancel in (True, False):
            self.assertTrue(await asr.warmup())
            proc = asr._worker.process
            task = asyncio.create_task(asr.recognize(bytes([1]) * 6400))
            await asyncio.sleep(.01)
            asr.discard_completed(task)
            if cancel:
                task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await asyncio.wait_for(task, 1)
            self.assertIsNotNone(proc.returncode)

    async def test_cancel_drops_outstanding_reply(self):
        self.assertTrue(await asr.warmup())
        proc = asr._worker.process
        task = asyncio.create_task(asr.recognize(bytes([1]) * 6400))
        await asyncio.sleep(.02)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        self.assertIsNotNone(proc.returncode)
        self.assertEqual(await asr.recognize(bytes(6400)), "词0")
