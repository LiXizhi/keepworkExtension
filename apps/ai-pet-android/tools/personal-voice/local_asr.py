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
    # Subtitle credits are a frequent silence hallucination. Only exempt a
    # complete, explicit question. The phone still checks the live grant,
    # question grammar and speech ticket before any visual request.
    if "字幕" in compact and not re.fullmatch(
            r"(?:[请請](?:看一下|看看)?)?(?:[这這][段个個条條]?)?(?:短)?(?:视频|視頻|一[帧幀])"
            r"(?:里|裡|裏|中)?(?:[上下]方)?的?(?:英文|英语|英語)?字幕"
            r"(?:[写寫](?:着|著|了|的)?|是)(?:什么|什麼|啥)(?:字|内容|內容)?[呢呀啊]?", compact):
        return ""
    if (re.search(r"(.{1,12})\1{3,}", compact)
            or re.search("感谢收看|感謝收看|谢谢观看|謝謝觀看|点赞订阅|點贊訂閱", compact)
            or compact in {"音乐", "音樂", "掌声", "掌聲", "笑声", "笑聲", "谢谢", "謝謝"}):
        return ""
    return text


def _short_encoder(original):
    # Share read-only weights, not the cached model's choice of context.
    from copy import copy
    short = copy(original)
    encoder = copy(original.encoder)
    positions = encoder._positional_embedding
    if short is original or encoder is original.encoder or len(positions) != 1500:
        raise ValueError("Unsupported encoder")
    encoder._positional_embedding = positions[:400]
    short.encoder = encoder
    return short


def _short_decoder():
    # Only the isolated opt-in worker imports MLX. Probe the optional fast
    # path on silence before accepting audio, since model APIs can vary.
    import mlx.core as mx
    from mlx_whisper.audio import log_mel_spectrogram, pad_or_trim
    from mlx_whisper.decoding import decode, DecodingOptions
    from mlx_whisper.transcribe import ModelHolder
    short = _short_encoder(ModelHolder.model)
    options = DecodingOptions(language="zh", temperature=0., without_timestamps=True)

    def infer(samples):
        # The same 10 ms frames as transcribe(), with only its synthetic
        # padding reduced from 30 s to 8 s. Keep the last STFT window intact.
        mel = log_mel_spectrogram(samples, n_mels=short.dims.n_mels, padding=1600)
        mel = pad_or_trim(mel[:len(samples) // 160], 800, axis=-2).astype(mx.float16)
        result = decode(short, mel, options)
        return {"text": result.text, "segments": [vars(result)]}

    return infer


# Only reconsider a few self-contained video questions. No invitation,
# captions, arbitrary names, numbers, commands or free-form chat. Android
# remains responsible for the live grant and the exact question grammar.
_VIEW = r"(?:(?:[这這][段条條个個])?(?:短)?(?:视频|視頻)|[这這](?:一?[个個])?(?:镜头|鏡頭)|[这這]一?[帧幀])"
_VIDEO_TURN = re.compile(
    rf"([请請]?(?:[给給]{_VIEW}配上?一?[句段](?:(?:搞笑|幽默)的?)?(?:[台臺][词詞]|旁白)"
    rf"|吐槽(?:一下)?{_VIEW}"
    rf"|{_VIEW}(?:[里裡裏中]?有什[么麼]|[讲講]了什[么麼]故事|的?笑[点點]在哪[儿兒里裡裏])))"
    r"[。！？.?!]?")

# Re-score two short-window artifacts only after the normal filter passes.
# Never insert a question, a video anchor or a missing verb. The full pass
# must hear one question about exactly the same target on the same samples.
_PUNCHLINE = re.compile(rf"([请請]?{_VIEW}的?)[，, ]?效[点點]在哪[儿兒里裡裏]?[。！？.?!]?")
_DUB_REQUEST = rf"([请請]?[给給]{_VIEW}配上?一?[句具](?:(?:搞笑|幽默)的?)?[台臺][词詞])"
_DOUBLE_DUB = re.compile(_DUB_REQUEST + r"\1[。！？.?!]?")
_DUB_LOOP = re.compile(_DUB_REQUEST + r"\1{7,23}[。！？.?!]?")
# Some decodes place the same sentence delimiter between all copies.
# Count the complete first and last requests plus 6..22 middle copies.
# Match the whole stream; stripping punctuation could merge fragments.
_DELIMITED_DUB_LOOP = re.compile(_DUB_REQUEST + r"([。！？.?!])(?:\1\2){6,22}\1\2?")
_DUB_CONFIRM = re.compile(_DUB_REQUEST + r"[。！？.?!]?")
_DUB_SCRIPT = str.maketrans("請給這個視頻鏡頭幀臺詞", "请给这个视频镜头帧台词")


def _match_dub(request):
    return re.escape(request).replace("具", "[句具]")


def _confirm_loop(initial, samples, full):
    # A padded, short utterance can fill the decoder with exact copies.
    # The rejected text is never delivered, even if the second pass fails.
    # Only its target and wording constrain the independent full decode.
    # Permit up to 24 exact copies as evidence for a second pass only.
    # Bound the input before stripping; _accepted still caps delivered text.
    raw = initial["text"]
    if len(raw) > 224:
        return ""
    raw = raw.strip(" ")
    loop = _DUB_LOOP.fullmatch(raw) or _DELIMITED_DUB_LOOP.fullmatch(raw)
    if not loop:
        return ""
    confirmation = full(samples)
    if len(confirmation["segments"]) != 1:
        return ""
    checked = _accepted(confirmation)
    # Validate each complete utterance in its own spelling before comparing.
    # Never fold a mixed loop, a cut-off clause or the text sent to the phone.
    single = _DUB_CONFIRM.fullmatch(checked)
    if not single:
        return ""
    expected = _match_dub(loop[1].translate(_DUB_SCRIPT))
    return checked if re.fullmatch(expected, single[1].translate(_DUB_SCRIPT)) else ""


def _check_video_wording(text, samples, full):
    typo = _PUNCHLINE.fullmatch(text)
    repeated = _DOUBLE_DUB.fullmatch(text)
    if not typo and not repeated:
        return text
    confirmation = full(samples)
    checked = _accepted(confirmation)
    # An inconclusive second pass cannot supply new words. A credible
    # disagreement (including a cancellation) vetoes the short result too:
    # the handset may recognize a homophone in that original text.
    if not checked or checked == text:
        return text
    if len(confirmation["segments"]) != 1:
        return ""
    if typo:
        expected = re.escape(typo[1]) + r"[，, ]?笑[点點]在哪[儿兒里裡裏]?"
    else:
        expected = _match_dub(repeated[1])
    return checked if re.fullmatch(expected + r"[。！？.?!]?", checked) else ""


def _decode_clip(samples, short, full):
    if short is None or len(samples) > 6 * 16000:
        return _accepted(full(samples))
    initial = short(samples)
    text = _accepted(initial)
    if len(initial["segments"]) != 1:
        return text
    if text:
        return _check_video_wording(text, samples, full)
    seg = initial["segments"][0]
    if (-.60 <= seg["avg_logprob"] <= 0 and 0 <= seg["no_speech_prob"] <= .35
            and seg["compression_ratio"] > 2.0):
        return _confirm_loop(initial, samples, full)
    # A narrow miss on the word score alone can be a padding artifact.
    # Never lower the threshold for a result leaving this worker.
    if not (-.70 <= seg["avg_logprob"] < -.60 and 0 <= seg["no_speech_prob"] <= .35
            and 0 < seg["compression_ratio"] <= 2.0):
        return ""
    proposal = _VIDEO_TURN.fullmatch(initial["text"].strip(" "))
    if not proposal:
        return ""
    # One full-context pass on the same samples within the original
    # request timeout. Ignore only a single terminal punctuation mark.
    checked = _accepted(full(samples))
    match = _VIDEO_TURN.fullmatch(checked)
    return checked if match and match[1] == proposal[1] else ""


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
            return _decode_clip(samples, short, decode).encode("utf-8")
        finally:
            samples.fill(0)
            data[:] = bytes(len(data))

    decode(np.zeros(16000, dtype=np.float32))
    try:
        short = _short_decoder()
        short(np.zeros(16000, dtype=np.float32))
    except Exception:
        short = None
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
