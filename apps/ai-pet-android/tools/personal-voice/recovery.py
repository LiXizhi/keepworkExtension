"""Per-paired-socket opt-in for offline recognition. Never sends audio to a second endpoint."""
import asyncio

MAX_MS = 12_000
BYTES_MS = 32  # mono, 16 kHz S16LE
CAPACITY = MAX_MS * BYTES_MS
NEW_SPEECH_MS = 80  # Matches the handset's post-commit speech guard.
_DRAFT_GRACE = .52  # From commit, concurrent with local inference.
_LIVE_DRAFT_EXTRA = .08  # Once per phrase, only for words received after commit.


def engine():
    # Do not import or inspect the machine-local implementation in simulations.
    try:
        import local_asr
        return local_asr if local_asr.available() else None
    except Exception:
        return None


def private_fields(value):
    if isinstance(value, dict):
        if isinstance(value.get("type"), str) and value["type"].startswith("baifan."):
            return True
        return any(k.startswith(("baifan_", "baifan.")) or private_fields(v)
                   for k, v in value.items())
    return isinstance(value, list) and any(private_fields(v) for v in value)


class Recognition:
    def __init__(self, model, client):
        self.model = model
        self.client = client
        self.enabled = False
        self.muted = False
        self.audio = bytearray()
        self.request = self.task = self.warm = self.expiry = self.clip = self.queued = None
        self.version = self.task_version = self.last_id = self.onset_ms = 0
        self.final_drain_version = None
        self.settled = asyncio.Event()
        self.settled.set()
        self.pulse_timeout = None
        self.draft_at = None
        self.committed_at = 0

    def _settle(self):
        self.onset_ms = 0
        self.settled.set()
        if self.pulse_timeout is not None:
            self.pulse_timeout.cancel()
            self.pulse_timeout = None

    def _busy(self):
        return self.queued is not None or (self.task is not None
                                         and self.task_version == self.version and not self.task.done())

    def _invalidate(self, drain=False):
        self.draft_at = None
        current = self.task_version == self.version
        if not drain:
            self.final_drain_version = None
        self.version += 1
        self.request = self.queued = None
        self._settle()
        if self.task is not None and not self.task.done():
            discard = getattr(self.model, "discard_completed", None)
            if not drain:
                self.task.cancel()
            elif current:
                # Retire delivery immediately. The isolated worker can drain
                # one in-flight reply under its lock for at most 300 ms.
                if discard is not None:
                    discard(self.task)
                else:
                    self.task.cancel()
        if self.clip is not None:
            self.clip[:] = bytes(len(self.clip))
            self.clip = None

    def clear(self, *, drain=False):
        self._invalidate(drain)
        if self.expiry is not None:
            self.expiry.cancel()
            self.expiry = None
        self.audio[:] = bytes(len(self.audio))
        self.audio.clear()

    def listen(self, enabled):
        self.clear()
        self.enabled = enabled and not self.muted and self.model is not None
        self._prewarm()

    def _prewarm(self):
        if self.enabled and (self.warm is None or self.warm.done()):
            self.warm = asyncio.create_task(self._prepare())

    async def _prepare(self):
        try:
            await self.model.warmup()
        except Exception:
            pass  # Optional capability. Leave the original full-duplex call running.

    def control(self, kind):
        if kind in ("input_audio_mute.commit", "input_audio_unmute.commit"):
            self.muted = kind == "input_audio_mute.commit"
            self.listen(False)
        # Draft text can stall forever. Keep the current phrase and its
        # handset-authorized fallback until a final transcript or a real reset.
        elif kind == "conversation.item.input_audio_transcription.delta":
            self.draft_at = asyncio.get_running_loop().time()
        elif kind == "conversation.item.input_audio_transcription.completed":
            if self.task_version == self.version and self.task is not None and not self.task.done():
                self.final_drain_version = self.task_version
            self.clear(drain=True)
        elif kind in ("response.output_audio.started", "response.function_call_arguments.done"):
            # The cloud often starts its reply just after its final. Keep
            # only that discarded reader's original deadline. New or queued
            # work must still be cancelled and no text may be delivered.
            self.clear(drain=self.final_drain_version == self.task_version and self.queued is None)
        elif kind in ("session.update", "response.cancel", "conversation.item.create",
                      "speech_text_buffer.commit", "response.canceled", "conversation.item.created"):
            self.clear()

    def append(self, raw, voiced, *, speech=None):
        if not self.enabled:
            return
        if len(raw) not in (640, 1280):
            self.clear()
            return
        if voiced and self.request:
            # Unwritten hints must still fail immediately on resumed sound.
            self.clear()
        elif self._busy():
            if speech is None:
                speech = voiced
            if speech:
                self.onset_ms += len(raw) // BYTES_MS
                if self.onset_ms >= NEW_SPEECH_MS:
                    # forwarded() already wiped the old window. Keep the
                    # onset of the new phrase for its own later request.
                    self._invalidate(drain=True)
                elif self.pulse_timeout is None:
                    # Withhold a racing result until another frame tells us
                    # whether this is an impulse or a real interruption.
                    self.settled.clear()
                    self.pulse_timeout = asyncio.get_running_loop().call_later(.25, self.clear)
            elif self.onset_ms:
                self._settle()
        if self.expiry is not None:
            self.expiry.cancel()
        self.expiry = asyncio.get_running_loop().call_later(12, self.clear)
        excess = len(self.audio) + len(raw) - CAPACITY
        if excess > 0:
            self.audio[:excess] = bytes(excess)
            del self.audio[:excess]
            if self.request:
                seq, size, end = self.request
                end -= excess
                self.request = (seq, size, end) if size <= end else None
        self.audio.extend(raw)

    def hint(self, meta, quiet_ms):
        self.request = None
        if not self.enabled or not isinstance(meta, dict) or set(meta) != {"id", "ms"}:
            return
        seq, duration = meta["id"], meta["ms"]
        if type(seq) is not int or not self.last_id < seq <= 2**63 - 1:
            return
        self.last_id = seq
        if type(duration) is not int or not 200 <= duration <= MAX_MS or duration <= quiet_ms:
            return
        size = duration * BYTES_MS
        if size <= len(self.audio):
            self.request = (seq, size, len(self.audio))

    def forwarded(self):
        """Only after the guarded commit or the provider's own endpoint on this stream."""
        request, self.request = self.request, None
        if not request or not self.enabled or self._busy():
            return
        seq, size, end = request
        # Delayed guard release may have appended silence. Never extend the requested clip.
        if end > len(self.audio):
            return
        clip = self.audio[end-size:end]
        draft_at = self.draft_at
        self.clear(drain=True)
        self.draft_at = draft_at
        self.committed_at = asyncio.get_running_loop().time()
        self.clip = clip
        self.queued = seq
        self._start()

    def _start(self, _previous=None):
        # One running task and at most one newest eligible clip. A socket
        # backlog can deliver the entire next turn before cancellation runs.
        if self.queued is None or (self.task is not None and not self.task.done()):
            return
        seq, self.queued = self.queued, None
        self.task_version = self.version
        self.task = asyncio.create_task(self._run(self.version, seq, self.clip))
        self.task.add_done_callback(self._start)

    async def _run(self, version, seq, clip):
        try:
            if version != self.version:
                return
            pcm = bytes(clip)
            clip[:] = bytes(len(clip))
            self.clip = None
            deadline = asyncio.get_running_loop().time() + 5
            async with asyncio.timeout_at(deadline):
                text = await self.model.recognize(pcm)
                del pcm
                # A fast short-window decode can win a race with the last
                # cloud syllable. Wait only for a draft already in flight.
                # A bare committed ACK is not a draft and incurs no delay.
                while text and version == self.version and self.draft_at is not None:
                    # Re-check on wake, since words can arrive while a fast
                    # local result waits. Never slide the deadline on deltas.
                    until = self.committed_at + _DRAFT_GRACE
                    if self.draft_at >= self.committed_at:
                        until += _LIVE_DRAFT_EXTRA
                    left = until - asyncio.get_running_loop().time()
                    if left <= 0:
                        break
                    await asyncio.sleep(left)
                while self.onset_ms and version == self.version:
                    await self.settled.wait()
            if (self.enabled and version == self.version and isinstance(text, str)
                    and asyncio.get_running_loop().time() < deadline
                    and 0 < len(text.strip()) <= 1024 and not self.client.closed):
                await self.client.send_json({"type": "baifan.local_transcript",
                                             "id": seq, "text": text.strip()})
        except asyncio.CancelledError:
            # The isolated worker is torn down on cancellation to prevent a
            # late pipe reply reaching another turn. Warm its replacement
            # without a phrase while the original call is still listening.
            self._prewarm()
            raise
        except Exception:
            pass
        finally:
            if version == self.version:
                self._settle()
            clip[:] = bytes(len(clip))

    async def close(self):
        self.listen(False)
        if self.warm is not None:
            self.warm.cancel()
        await asyncio.gather(*(t for t in (self.task, self.warm) if t is not None),
                             return_exceptions=True)
