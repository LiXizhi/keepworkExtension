"""Optional one-request MP3 decoder for the paired Mac. Audio never touches disk."""
import asyncio
from contextlib import suppress
import os
from pathlib import Path
import stat

# 90 seconds at 64 kb/s including an allowance for metadata and final frames.
_MAX_INPUT = 90 * 8000 + 16384
_MAX_OUTPUT = 90 * 48000


class DecodeError(Exception):
    pass


def executable():
    # Do not take an executable name, arguments or search path from either peer.
    for prefix in (Path("/opt/homebrew"), Path("/usr/local")):
        try:
            file = (prefix / "bin/ffmpeg").resolve(strict=True)
            if not file.is_relative_to(prefix) or file.name != "ffmpeg":
                continue
            if not file.is_file() or not os.access(file, os.X_OK):
                continue
            for part in (file, *file.parents):
                meta = part.stat()
                if meta.st_uid not in (0,os.getuid()) or meta.st_mode & stat.S_IWOTH:
                    break
            else:
                return str(file)
        except (OSError, RuntimeError):
            continue
    return None


async def decode(source, path):
    """Stream in both directions and accept success only after both EOFs."""
    try:
        proc = await asyncio.create_subprocess_exec(
            path, "-nostdin", "-hide_banner", "-loglevel", "error", "-xerror",
            "-max_alloc", "16777216", "-protocol_whitelist", "pipe",
            "-threads", "1", "-f", "mp3", "-probesize", "32", "-analyzeduration", "1",
            "-i", "pipe:0", "-map", "0:a:0", "-ac", "1", "-ar", "24000",
            "-c:a", "pcm_s16le", "-f", "s16le", "-flush_packets", "1",
            "-protocol_whitelist", "pipe", "pipe:1",
            cwd="/", env={"LC_ALL":"C"}, limit=32768,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL)
    except OSError:
        raise DecodeError() from None

    async def feed():
        length = 0
        try:
            async for chunk in source:
                length += len(chunk)
                if length > _MAX_INPUT:
                    raise DecodeError()
                if chunk:
                    proc.stdin.write(chunk)
                    await proc.stdin.drain()
        finally:
            proc.stdin.close()

    writer = asyncio.create_task(feed())
    size = 0
    try:
        while data := await proc.stdout.read(12000):
            size += len(data)
            if size > _MAX_OUTPUT:
                raise DecodeError()
            yield data
        # parse_audio requires the provider's explicit successful final event.
        # A decoder reaching EOF cannot substitute for that event.
        await writer
        if await proc.wait() or size == 0 or size % 2:
            raise DecodeError()
    except (BrokenPipeError, ConnectionResetError):
        raise DecodeError() from None
    finally:
        writer.cancel()
        proc.stdin.close()
        if proc.returncode is None:
            with suppress(ProcessLookupError):
                proc.kill()
        await asyncio.gather(writer, return_exceptions=True)
        # The reader may have paused its transport at the high-water mark.
        # Drain the closed child's bounded pipe so wait() can reap it.
        async with asyncio.timeout(2):
            while await proc.stdout.read(32768):
                pass
            await proc.wait()
