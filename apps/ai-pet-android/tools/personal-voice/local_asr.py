"""Optional offline recognition of one missed phrase. No ML imports in the relay."""
import asyncio
import os
from pathlib import Path
import re
import stat
import sys

_MARKER = Path(__file__).resolve().parents[2] / ".toolchains/personal-voice/enable-local-asr"
_SCRIPT = Path(__file__).resolve()
_START_SECONDS = 40
_INFER_SECONDS = 4
_DRAIN_SECONDS = .30
_MAX_BYTES = 12 * 16000 * 2
_READY = b"ASR1"


def _location():
    """A private, owner-written opt-in selects an isolated Python and local weights."""
    try:
        info = _MARKER.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                or info.st_mode & 0o077 or not 0 < info.st_size <= 4096):
            return None
        path = _MARKER.read_text(encoding="utf-8").strip()
        root = Path(path)
        if not root.is_absolute() or len(path.splitlines()) != 1:
            return None
        info = root.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            return None
        python = root / ".venv/bin/python"
        if (python.is_file() and os.access(python, os.X_OK)
                and (root / "model/config.json").is_file()
                and (root / "model/weights.safetensors").is_file()):
            return root
    except (OSError, ValueError):
        pass
    return None


def available():
    return _location() is not None


class _Worker:
    """Serialize jobs. An interrupted exchange must never answer a later request."""
    def __init__(self):
        self.lock = asyncio.Lock()
        self.process = self.root = None
        self.reader = self.discard = None

    def discard_completed(self, task):
        # A cloud final won. The relay has already invalidated the local
        # result. Drain only a request already on the wire, under the same
        # exclusive lock. Never let a stale reply become the next phrase.
        if task is not self.reader:
            task.cancel()
        elif self.discard is None:
            self.discard = asyncio.get_running_loop().call_later(_DRAIN_SECONDS, task.cancel)

    async def close(self):
        proc = self.process
        self.process = self.root = None
        if proc is not None:
            proc.stdin.close()
            if proc.returncode is None:
                try:
                    proc.kill()
                except ProcessLookupError:
                    pass
            await proc.wait()

    async def start(self, root):
        if self.root == root and self.process is not None and self.process.returncode is None:
            return
        await self.close()
        cache = root / "tmp"
        cache.mkdir(mode=0o700, exist_ok=True)
        # Never inherit the relay credentials. Model loading uses a local directory
        # even when a global model cache or proxy is configured on the host.
        env = {"HOME": str(root), "TMPDIR": str(cache), "XDG_CACHE_HOME": str(cache),
               "NUMBA_CACHE_DIR": str(cache / "numba"), "HF_HUB_OFFLINE": "1",
               "TRANSFORMERS_OFFLINE": "1", "HF_HUB_DISABLE_TELEMETRY": "1"}
        self.process = await asyncio.create_subprocess_exec(
            str(root / ".venv/bin/python"), "-I", "-B", "-u", str(_SCRIPT), "--worker",
            cwd=root, env=env, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL, limit=1024)
        if await self.process.stdout.readexactly(len(_READY)) != _READY:
            raise ValueError
        self.root = root

    async def request(self, pcm):
        async with self.lock:
            root = _location()
            if root is None:
                await self.close()
                return ""
            try:
                async with asyncio.timeout(_START_SECONDS):
                    await self.start(root)
                if _location() != root:
                    await self.close()
                    return ""
                if pcm is None:
                    return True
                async with asyncio.timeout(_INFER_SECONDS):
                    proc = self.process
                    proc.stdin.write(len(pcm).to_bytes(4, "big"))
                    proc.stdin.write(pcm)
                    await proc.stdin.drain()
                    self.reader = asyncio.current_task()
                    try:
                        length = int.from_bytes(await proc.stdout.readexactly(2), "big")
                        if length > 512:
                            raise ValueError
                        reply = await proc.stdout.readexactly(length)
                        if self.discard is not None or _location() != root:
                            return ""
                        return reply.decode("utf-8")
                    finally:
                        self.reader = None
                        if self.discard is not None:
                            self.discard.cancel()
                            self.discard = None
            except asyncio.CancelledError:
                await self.close()
                raise
            except (ValueError, EOFError, OSError, RuntimeError):
                await self.close()
                return ""


_worker = _Worker()


def discard_completed(task):
    _worker.discard_completed(task)


async def warmup():
    return bool(await _worker.request(None))


async def recognize(pcm: bytes) -> str:
    if not isinstance(pcm, bytes) or len(pcm) % 2 or not 6400 <= len(pcm) <= _MAX_BYTES:
        return ""
    return await _worker.request(pcm)


async def shutdown():
    async with _worker.lock:
        await _worker.close()


def _accepted(result):
    """Fail closed on low confidence, silence and common non-speech captions."""
    text = result["text"].strip()
    segments = result["segments"]
    if (not segments or not 1 <= len(text) <= 128 or not text.isprintable()
            or not re.search(r"[一-鿿]", text) or "<|" in text):
        return ""
    for seg in segments:
        if not (seg["avg_logprob"] >= -0.6 and seg["no_speech_prob"] <= 0.35
                and seg["compression_ratio"] <= 2.0):
            return ""
    compact = re.sub(r"[^一-鿿0-9A-Za-z]", "", text)
    if (re.search(r"(.{1,12})\1{3,}", compact)
            or re.search("字幕|感谢收看|感謝收看|谢谢观看|謝謝觀看|点赞订阅|點贊訂閱", compact)
            or compact in {"音乐", "音樂", "掌声", "掌聲", "笑声", "笑聲", "谢谢", "謝謝"}):
        return ""
    return text


def _serve():
    import resource
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    model = Path.cwd() / "model"
    if not (model / "config.json").is_file() or not (model / "weights.safetensors").is_file():
        return
    import mlx_whisper
    import numpy as np

    def decode(samples):
        return mlx_whisper.transcribe(
            samples, path_or_hf_repo=str(model), language="zh", temperature=0.0,
            condition_on_previous_text=False, without_timestamps=True, verbose=None)

    def answer(data):
        samples = np.frombuffer(data, dtype="<i2").astype(np.float32)
        try:
            frames = samples[:len(samples) // 320 * 320].reshape(-1, 320)
            if np.count_nonzero(frames.std(axis=1) >= 180) < 6:
                return b""
            samples /= 32768.0
            return _accepted(decode(samples)).encode("utf-8")
        finally:
            samples.fill(0)
            data[:] = bytes(len(data))

    decode(np.zeros(16000, dtype=np.float32))
    stdin, stdout = sys.stdin.buffer, sys.stdout.buffer
    stdout.write(_READY)
    while header := stdin.read(4):
        size = int.from_bytes(header, "big")
        if len(header) != 4 or size % 2 or not 6400 <= size <= _MAX_BYTES:
            return
        buf = bytearray(size)
        if stdin.readinto(buf) != size:
            return
        reply = answer(buf)
        stdout.write(len(reply).to_bytes(2, "big") + reply)
        del reply


if __name__ == "__main__" and sys.argv[1:] == ["--worker"]:
    _serve()
