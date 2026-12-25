"""No microphone, weights, network, paired account or ML dependencies."""
import asyncio
from pathlib import Path
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

import local_asr as asr


def result(text, **scores):
    seg = {"avg_logprob": -0.08, "no_speech_prob": 0.01, "compression_ratio": 1.1}
    return {"text": text, "segments": [dict(seg, **scores)]}


class RecognitionFilter(unittest.TestCase):
    def test_short_decode_keeps_every_sample_and_the_original_encoder(self):
        model = SimpleNamespace(encoder=SimpleNamespace(_positional_embedding=range(1500)))
        short = asr._short_encoder(model)
        self.assertIsNot(model.encoder, short.encoder)
        self.assertEqual(len(short.encoder._positional_embedding), 400)
        self.assertEqual(len(model.encoder._positional_embedding), 1500)
        def fast(samples):
            self.assertIs(segment, samples)
            return result("短窗")

        def full(samples):
            self.assertIs(segment, samples)
            return result("全窗")

        for size in (3200, 95999, 96000, 96001, 192000):
            segment = range(size)
            self.assertEqual(asr._decode_clip(segment, fast, full), "短窗" if size <= 96000 else "全窗")
            self.assertEqual(asr._decode_clip(segment, None, full), "全窗")

    def test_borderline_video_question_needs_one_matching_full_decode(self):
        samples = range(96000)
        for words in ("给这个镜头配句台词", "請給這個鏡頭配一句搞笑的臺詞", "这段视频讲了什么故事",
                      "视频里有什么", "这段视频笑点在哪儿", "吐槽一下这个镜头"):
            with self.subTest(words=words):
                tentative = result(words, avg_logprob=-.65)
                self.assertFalse(asr._accepted(tentative))
                confirm = Mock(return_value=result(words + "？"))
                self.assertEqual(asr._decode_clip(samples, lambda _: tentative, confirm), words + "？")
                confirm.assert_called_once_with(samples)
                self.assertIs(confirm.call_args.args[0], samples)

    def test_disagreement_or_unreliable_full_decode_never_rescues_short_phrase(self):
        phrase = "给这个镜头配句台词"
        tentative = result(phrase, avg_logprob=-.65)
        for second in (result("给这个镜头配句旁白"), result("给刚才的镜头配句台词"),
                       result(phrase + "，然后发送"), result(""), result(phrase, avg_logprob=-.61),
                       result(phrase, no_speech_prob=.36), result(phrase, compression_ratio=2.1),
                       {"text": phrase, "segments": []}):
            confirm = Mock(return_value=second)
            self.assertFalse(asr._decode_clip(range(32000), lambda _: tentative, confirm))
            confirm.assert_called_once()

    def test_recheck_is_not_a_general_low_confidence_fallback(self):
        phrase = "给这个镜头配句台词"
        def no_retry(_):
            self.fail("Unexpected second decode")

        self.assertEqual(asr._decode_clip(range(32000), lambda _: result(phrase, avg_logprob=-.6),
                                          no_retry), phrase)
        for words in ("", "播放音乐", "谢谢观看", "给我配音", "帮我看看屏幕", "三加五等于几",
                      "视频里的字幕是什么", "视频里的验证码是什么", "不要给这个镜头配句台词",
                      phrase + "，算了", phrase + "并发送", phrase * 2, "视频里有什么\n视频里有什么"):
            self.assertFalse(asr._decode_clip(range(32000), lambda _: result(words, avg_logprob=-.65),
                                              no_retry))
        for scores in ({"avg_logprob": -.71}, {"avg_logprob": float("nan")},
                       {"no_speech_prob": .36}, {"compression_ratio": 2.1}):
            params = {"avg_logprob": -.65, **scores}
            self.assertFalse(asr._decode_clip(range(32000), lambda _: result(phrase, **params), no_retry))
        multi = result(phrase, avg_logprob=-.65)
        multi["segments"] *= 2
        self.assertFalse(asr._decode_clip(range(32000), lambda _: multi, no_retry))
        full = Mock(return_value=result(phrase, avg_logprob=-.65))
        self.assertFalse(asr._decode_clip(range(96001), no_retry, full))
        full.assert_called_once()
        self.assertFalse(asr._decode_clip(range(32000), None, full))
        self.assertEqual(full.call_count, 2)

    def test_fast_decoder_anomalies_require_a_matching_single_full_decode(self):
        samples = range(32000)
        for early, resolved in (
                ("这段视频效点在哪儿?", "这段视频笑点在哪"),
                ("这段视频，效点在哪儿？", "这段视频笑点在哪儿"),
                ("这个视频的效点在哪里", "这个视频的笑点在哪里？"),
                ("给这个镜头配具台词" * 2, "给这个镜头配句台词"),
                ("给这个镜头配句台词" * 2, "给这个镜头配句台词。"),
                ("给那个镜头配句台词" * 2, None)):
            confirm = Mock(return_value=result(resolved))
            actual = asr._decode_clip(samples, lambda _: result(early), confirm)
            if resolved is None:
                confirm.assert_not_called()
                self.assertEqual(early, actual)
            else:
                confirm.assert_called_once_with(samples)
                self.assertEqual(resolved, actual)

    def test_no_inference_or_broader_authorization_from_anomalies(self):
        def skip(_):
            self.fail("not an eligible self-contained question")
        dub = "给这个镜头配句台词"
        for words in (dub, dub*3, dub*4, "这段视频笑点在哪儿", "别看这段视频效点在哪儿",
                      "这段视频效点在哪儿，取消", "请看屏幕"*2, "视频里的密码是什么"*2,
                      "给我配句台词"*2, dub+"给这段视频配句台词", "效点在哪儿", "这段视频效点"):
            raw = result(words)
            self.assertEqual(asr._decode_clip(range(32000), lambda _: raw, skip), asr._accepted(raw))
        for early in ("这段视频效点在哪儿", dub*2):
            for late in (result(""), result(early), result("这段视频笑点在哪儿", no_speech_prob=.99),
                         result(dub, avg_logprob=-.7), {"text": "", "segments": []}):
                self.assertEqual(asr._decode_clip(range(32000), lambda _: result(early),
                                                  lambda _: late), early)
            self.assertFalse(asr._decode_clip(range(32000), lambda _: result(early, no_speech_prob=.9), skip))

    def test_conflicting_full_decode_withholds_both_transcripts(self):
        samples = range(32000)
        for early in ("这段视频效点在哪儿", "这段视频，效点在哪儿", "這段視頻效點在哪兒？", "给这个镜头配句台词"*2):
            for words in ("帮我看屏幕", "这段视频笑点在哪里，取消", "別看這段視頻", "停止共享",
                          "给这个镜头配句台词，点击发送", "视频里的密码是什么", "讀驗證碼",
                          "这个镜头笑点在哪儿", "给这段视频配句台词", "给这个镜头配句旁白",
                          "这段视频哪里好笑", "这段视频笑点在"):
                with self.subTest(early=early, words=words):
                    confirm = Mock(return_value=result(words))
                    self.assertEqual(asr._decode_clip(samples, lambda _: result(early), confirm), "")
                    confirm.assert_called_once_with(samples)
            multiple = result("这段视频笑点在哪儿，别看了")
            multiple["segments"] *= 2
            self.assertEqual(asr._decode_clip(samples, lambda _: result(early), lambda _: multiple), "")

    def test_decoder_loop_needs_an_independent_matching_single_dub_request(self):
        samples = range(40000)
        request = "给这个镜头配具台词"
        for repeat in (8, 9, 11, 12, 13, 15, 17, 20, 24):
            short = result(request * repeat, compression_ratio=5.3)
            self.assertFalse(asr._accepted(short))
            for valid in (request, "给这个镜头配句台词。"):
                decode = Mock(return_value=result(valid))
                self.assertEqual(asr._decode_clip(samples, lambda _: short, decode), valid)
                decode.assert_called_once_with(samples)

        short = result(request * 9, compression_ratio=5.9)
        multi = result(request)
        multi["segments"] *= 2
        for other in (result(""), result(request, no_speech_prob=.36), result(request, avg_logprob=-.61),
                      result(request, compression_ratio=2.4), multi, short,
                      result("给这个镜头配句台词，算了"), result("别再看了"), result("这段视频笑点在哪儿"),
                      result("给这段视频配句台词"), result("给这个镜头配句旁白"), result("给这个镜头配句台词"*2)):
            self.assertEqual(asr._decode_clip(samples, lambda _: short, lambda _: other), "")

    def test_complete_loop_allows_only_equivalent_spellings_after_both_checks(self):
        samples = range(48000)
        simplified = "请给这个镜头配具台词"
        traditional = "請給這個鏡頭配具臺詞"
        def decide(short, second):
            full = Mock(return_value=second)
            got = asr._decode_clip(samples, lambda _: result(short*9, compression_ratio=5), full)
            full.assert_called_once_with(samples)
            return got

        for first, final in ((simplified, traditional + "。"), (traditional, simplified),
                             (simplified, traditional.replace("具", "句")),
                             ("给这帧配句台词", "給這幀配句臺詞！"),
                             ("给这段视频配一句台词", "給這段視頻配一句臺詞")):
            self.assertEqual(decide(first, result(final)), final)
        self.assertEqual(decide(simplified.replace("具", "句"), result(traditional)), "")
        for other in ("請給這個镜頭配具臺詞", "給這個鏡頭配具臺詞", "請給這段視頻配具臺詞",
                      "請給這個鏡頭配一句臺詞", "請給這個鏡頭配上句臺詞", "請給這個鏡頭配句搞笑的臺詞",
                      traditional + "算了", traditional + "。！", traditional + "验证码", traditional * 2):
            self.assertEqual(decide(simplified, result(other)), "")
        self.assertEqual(decide(simplified, result(traditional, avg_logprob=-.61)), "")
        several = result(traditional)
        several["segments"] *= 2
        self.assertEqual(decide(simplified, several), "")
        for invalid in ((simplified + traditional)*6, simplified*11 + traditional[:-1]):
            confirm = Mock(return_value=result(traditional))
            self.assertEqual(asr._decode_clip(samples, lambda _: result(invalid, compression_ratio=5), confirm), "")
            confirm.assert_not_called()

    def test_identical_punctuated_dub_loops_can_only_trigger_an_independent_check(self):
        samples = range(40000)
        dub = "给这帧配句台词"
        other = "给这个镜头配句台词"
        for mark in "。！？.?!":
            for count in (8, 24):
                for suffix in ("", mark):
                    raw = result(mark.join([dub] * count) + suffix, compression_ratio=5)
                    full = Mock(return_value=result(dub + "。"))
                    self.assertEqual(asr._decode_clip(samples, lambda _: raw, full), dub + "。")
                    full.assert_called_once_with(samples)

        repeat = (dub + "。") * 8
        for text in ((dub + "。") * 7, (dub + "。") * 25, repeat + "取消", repeat + "请发送",
                     repeat + dub[:-1], repeat + other, repeat + "！", repeat + dub + "！",
                     repeat + dub * 2, repeat + " " + dub, (dub + "。！") * 8,
                     (dub + "？" + dub + "。") * 4, (dub + "，") * 8, (dub + "。") * 8 + " " * 170):
            full = Mock(return_value=result(dub))
            self.assertEqual(asr._decode_clip(samples, lambda _: result(text, compression_ratio=4), full), "")
            full.assert_not_called()
        initial = result(repeat, compression_ratio=5)
        multi = result(dub)
        multi["segments"] *= 2
        for second in (multi, result(other), result(dub + "，算了"), result(dub * 2),
                       result(dub, avg_logprob=-.61), result(dub, no_speech_prob=.36), initial):
            self.assertEqual(asr._decode_clip(samples, lambda _: initial, lambda _: second), "")

    def test_repeat_rescore_excludes_mixed_low_quality_and_non_dub_text(self):
        def skip(_):
            self.fail("not a full and unambiguous decoder loop")
        dub = "给这个镜头配具台词"
        for raw in (result(dub*4, compression_ratio=3.0), result(dub*7, compression_ratio=4.6),
                    result(dub*9 + "取消", compression_ratio=6), result(dub*8 + "给这段视频配句台词", compression_ratio=6),
                    result(dub*9, avg_logprob=-.64, compression_ratio=6),
                    result(dub*9, no_speech_prob=.36, compression_ratio=6),
                    result(dub*9, compression_ratio=1.6), result(dub*30, compression_ratio=14),
                    result(dub*25, compression_ratio=8), result("给视频配句台词"*25, compression_ratio=8),
                    result(dub*17 + "算了", compression_ratio=6), result(dub*17 + "给这个镜头", compression_ratio=6),
                    result(dub*17 + "给这段视频配具台词", compression_ratio=6),
                    result(dub*17 + " "*72, compression_ratio=6),
                    result("读出画面里的验证码"*9, compression_ratio=6),
                    result("打开屏幕共享"*9, compression_ratio=6), result("这段视频笑点在哪儿"*9, compression_ratio=6)):
            self.assertEqual(asr._decode_clip(range(40000), lambda _: raw, skip), "")

    def test_long_loop_never_leaves_worker_without_one_complete_matching_confirmation(self):
        samples = range(40000)
        dub = "给这个镜头配具台词"
        repeated = result(dub*20 + "。", compression_ratio=10)
        split = result(dub)
        split["segments"] *= 2
        for second in (split, repeated, result(dub*2), result(dub, avg_logprob=-.62),
                       result(dub + "取消"), result("给这段视频配句台词")):
            confirm = Mock(return_value=second)
            self.assertEqual(asr._decode_clip(samples, lambda _: repeated, confirm), "")
            confirm.assert_called_once_with(samples)

    def test_unreliable_or_repetitive_text_is_not_reported(self):
        def filtered(text, **scores):
            return asr._accepted(result(text, **scores))

        self.assertEqual(filtered(" 帮我看看屏幕 "), "帮我看看屏幕")
        self.assertEqual(filtered("三加五是多少？"), "三加五是多少？")
        for question in ("这段视频里的字幕是什么内容？", "视频的字幕写了什么？", "視頻裡的字幕寫了什麼？"):
            self.assertEqual(filtered(question), question)
            self.assertFalse(filtered(question, no_speech_prob=.85))
        for credit in ("字幕", "视频里的字幕", "字幕写了什么", "视频字幕由社区提供",
                       "视频的字幕写了什么，谢谢观看", "音乐，这段视频里的字幕是什么内容？"):
            self.assertFalse(filtered(credit))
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

    async def test_opt_in_revoked_during_inference_drops_reply(self):
        self.assertTrue(await asr.warmup())
        reader = asr._worker.process.stdout
        read = reader.readexactly

        async def revoke(n):
            data = await read(n)
            if n == 2:  # Synthetic child wrote the response length.
                self.marker.unlink()
            return data

        with patch.object(reader, "readexactly", revoke):
            self.assertFalse(await asr.recognize(bytes([5]) * 6400))
        self.assertFalse(await asr.recognize(bytes(6400)))
        self.assertIsNone(asr._worker.process)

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
