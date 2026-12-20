"""Non-networked upstream for the local Android emulator and tests only."""
import asyncio
import base64
from contextlib import asynccontextmanager
import math
from types import SimpleNamespace
import struct

from aiohttp import WSMsgType
from streams import AUDIO_EVENT, AUDIO_START, AUDIO_END, encode, parse


def tone():
    return b"".join(struct.pack("<h", int(2048 * math.sin(2 * math.pi * i / 60))) for i in range(480))


class SimulatedCall:
    def __init__(self):
        self.out = asyncio.Queue()
        self.frames = 0

    async def send_str(self, text):
        event = parse(text)
        kind = event["type"]
        if kind == "session.create":
            await self.out.put({"type": "session.created", "session": event["session"]})
        elif kind == "response.cancel":
            await self.out.put({"type": "response.canceled", "response_id": "demo"})
        elif kind == "input_audio_buffer.append":
            self.frames += 1
            if self.frames == 30:
                await self.out.put({"type": AUDIO_START, "response_id": "demo"})
                await self.out.put({"type": AUDIO_EVENT, "delta": base64.b64encode(tone() * 25).decode(),
                                    "response_id": "demo"})
                await self.out.put({"type": AUDIO_END, "response_id": "demo"})

    async def __aiter__(self):
        while True:
            yield SimpleNamespace(type=WSMsgType.TEXT, data=encode(await self.out.get()))


class Offline:
    def __init__(self, speaker):
        self.speaker = speaker

    @asynccontextmanager
    async def realtime(self):
        yield SimulatedCall()

    @asynccontextmanager
    async def speech(self, text):
        async def stream():
            data = tone()
            for _ in range(130):
                yield data
                await asyncio.sleep(0.02)
        yield stream()
