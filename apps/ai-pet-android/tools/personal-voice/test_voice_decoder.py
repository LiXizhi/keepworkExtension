"""Synthetic MP3 only. Both transports stay in anonymous local pipes."""
import asyncio
from contextlib import aclosing
import subprocess
from unittest import IsolatedAsyncioTestCase
from unittest.mock import patch

import compact_tts as codec


class VoiceDecoder(IsolatedAsyncioTestCase):
    def setUp(self):
        self.path = codec.executable()
        if not self.path:
            self.skipTest("optional local FFmpeg is unavailable")
        self.mp3 = subprocess.run(
            [self.path, "-nostdin", "-loglevel", "error", "-f", "lavfi",
             "-i", "sine=frequency=330:duration=1:sample_rate=24000",
             "-ac", "1", "-b:a", "64k", "-c:a", "libmp3lame",
             "-id3v2_version", "0", "-write_xing", "0", "-f", "mp3", "pipe:1"],
            check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, cwd="/", env={"LC_ALL":"C"}, timeout=4).stdout

    async def test_pcm_before_final_and_fragmented_input(self):
        release = asyncio.Event()

        async def chunks():
            for pos in range(0, 3072, 64):
                yield self.mp3[pos:pos+64]
            await release.wait()
            yield self.mp3[3072:]

        async with asyncio.timeout(3), aclosing(codec.decode(chunks(), self.path)) as audio:
            first = await anext(audio)
            self.assertGreater(len(first), 0)
            release.set()
            raw = first + b"".join([part async for part in audio])
            self.assertTrue(47500 <= len(raw) <= 53000)
            self.assertEqual(len(raw)%2,0)
            self.assertTrue(any(raw))

    async def test_empty_bad_and_oversized(self):
        for invalid in (b"", b"noise"*2020, b"a"*1_000_001):
            async def chunks():
                yield invalid
            with self.assertRaises(codec.DecodeError):
                async with asyncio.timeout(3):
                    _ = [part async for part in codec.decode(chunks(), self.path)]

    async def test_partial_stream_and_client_stopping_do_not_leave_process(self):
        original = asyncio.create_subprocess_exec
        running = []
        async def record(*args, **opts):
            self.assertEqual(opts["cwd"],"/")
            self.assertNotIn("PATH",opts["env"])
            self.assertNotIn("HOME",opts["env"])
            self.assertEqual(opts["stderr"], asyncio.subprocess.DEVNULL)
            self.assertEqual(args[args.index("-protocol_whitelist")+1],"pipe")
            proc = await original(*args,**opts)
            running.append(proc)
            return proc

        async def bad_source():
            yield self.mp3
            raise LookupError("missing provider final")

        async def busy():
            for _ in range(70):
                yield self.mp3

        with patch("asyncio.create_subprocess_exec", record):
            async with asyncio.timeout(4):
                with self.assertRaises(LookupError):
                    _ = [p async for p in codec.decode(bad_source(),self.path)]
                async with aclosing(codec.decode(busy(),self.path)) as audio:
                    await anext(audio)
                    await asyncio.sleep(.1)
                self.assertEqual(len(running),2)
                self.assertTrue(all(p.returncode is not None for p in running))
