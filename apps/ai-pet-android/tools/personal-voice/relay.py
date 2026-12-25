"""Paired personal voices, pinned TLS endpoints, no Keepwork tickets or app credentials."""
import argparse
import asyncio
from collections import deque
from contextlib import asynccontextmanager, nullcontext, suppress
import ipaddress
import logging
import os
from pathlib import Path
import re
import signal
import ssl
import tempfile
import time
from aiohttp import web

import recovery
from access import Access, PORT, STATE, app_speaker, check_path, config_key
from streams import BadFrame, Doubao, ProviderFailure, race, relay_rt, relay_tts, upstream_session

RELAY_VERSION = "162.1"
SESSION_SECONDS = 3600
MAX_CONNECTIONS = 2
FISH_HEADER = "X-Baifan-Fish-Voice"


def tls_context(root=STATE):
    check_path(root, True)
    for name in ("server.crt", "server.key"):
        check_path(root / name)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(root / "server.crt", root / "server.key")
    return context


def safe_origin(request):
    try:
        addr = ipaddress.ip_address(request.remote)
    except ValueError:
        return False
    return (request.secure and addr.is_loopback
            and "Origin" not in request.headers and "Cookie" not in request.headers
            and not request.query_string and "Content-Encoding" not in request.headers)


class Window:
    """A rolling global limit protects against swapping peer addresses."""
    def __init__(self, count):
        self.limit, self.events = count, deque()

    def accept(self):
        now = time.monotonic()
        while self.events and self.events[0] < now - 60:
            self.events.popleft()
        if len(self.events) >= self.limit:
            return False
        self.events.append(now)
        return True


class VoiceRelay:
    def __init__(self, db, provider):
        self.db, self.provider = db, provider
        self.connections = set()
        self.starts = {"/rt": Window(10), "/tts": Window(30)}
        self.auth_attempts = Window(100)
        self.pair_attempts = Window(15)

    def application(self):
        app = web.Application(client_max_size=512)
        app.router.add_post("/pair", self.pair)
        for path in self.starts:
            app.router.add_get(path, self.voice, allow_head=False)
            app.router.add_get("/fish" + path, self.voice, allow_head=False)
        return app

    async def pair(self, req):
        if not safe_origin(req) or "Authorization" in req.headers or FISH_HEADER in req.headers:
            raise web.HTTPForbidden()
        if not self.pair_attempts.accept():
            raise web.HTTPTooManyRequests()
        if req.content_type != "application/json":
            raise web.HTTPBadRequest()
        try:
            async with asyncio.timeout(4):
                body = await req.json()
            if type(body) is not dict or set(body) != {"code"}:
                raise ValueError
        except (ValueError, LookupError, RecursionError, TimeoutError):
            raise web.HTTPBadRequest() from None
        token = self.db.pair(body["code"])
        if not token:
            raise web.HTTPUnauthorized()
        return web.json_response({"token": token}, headers={"Cache-Control": "no-store"})

    @asynccontextmanager
    async def provider_for(self, speaker):
        if speaker is None:
            yield self.provider
        elif isinstance(self.provider, Doubao):
            # no_replay pins the TTS URL to one speaker for this socket's lifetime.
            # Never retarget the dragon's session or keep a cache of client IDs.
            async with upstream_session(speaker) as session:
                yield Doubao(session, self.provider.key, speaker, compact_tts=self.provider.compact_tts)
        else:
            from simulated import Offline
            if not isinstance(self.provider, Offline):
                raise BadFrame()
            yield Offline(speaker)

    async def voice(self, req):
        if not safe_origin(req):
            raise web.HTTPForbidden()
        if not self.auth_attempts.accept():
            raise web.HTTPTooManyRequests()
        headers = req.headers.getall("Authorization", [])
        fingerprint = self.db.authorize(headers[0]) if len(headers) == 1 else None
        if fingerprint is None:
            raise web.HTTPUnauthorized()
        # Parse only after authentication. The header never reaches either upstream.
        route = req.path.removeprefix("/fish")
        voices = req.headers.getall(FISH_HEADER, [])
        speaker = None
        if route != req.path:
            if (len(voices) != 1 or not re.fullmatch(r"S_[A-Za-z0-9_-]{4,254}", voices[0])
                    or voices[0] == self.provider.speaker):
                raise web.HTTPBadRequest()
            speaker = voices[0]
        elif voices:
            raise web.HTTPForbidden()
        ws = web.WebSocketResponse(timeout=1, heartbeat=15, compress=False, max_msg_size=256 * 1024)
        if not ws.can_prepare(req).ok:
            raise web.HTTPBadRequest()
        if len(self.connections) >= MAX_CONNECTIONS or not self.starts[route].accept():
            raise web.HTTPTooManyRequests()

        async def monitor():
            while self.db.paired(fingerprint):
                await asyncio.sleep(0.75)

        self.connections.add(ws)
        try:
            await ws.prepare(req)
            stream = relay_rt if route == "/rt" else relay_tts
            try:
                async with asyncio.timeout(SESSION_SECONDS if stream is relay_rt else 90):
                    async with self.provider_for(speaker) as provider:
                        await race(stream(ws, provider), monitor())
            except Exception as error:
                if isinstance(error, (BadFrame, KeyError, ValueError, TypeError)):
                    reason = "请检查音色、模型和语音消息格式"
                elif stream is relay_tts and isinstance(error, ProviderFailure) and error.status == 403:
                    # A refusal before audio is not a playback timeout. Keep
                    # provider payloads private and never replay a billed POST.
                    reason = "语音服务拒绝了合成请求，请核对个人音色权限和可用额度"
                elif isinstance(error, TimeoutError):
                    reason = "个人语音会话已超时"
                else:
                    reason = "个人豆包语音不可用，请检查网络、服务开通和额度"
                # Only this documented end of an idle realtime segment can be
                # renewed. Never forward raw provider details, IDs or messages.
                event = {"type": "error", "message": reason}
                if (stream is relay_rt and isinstance(error, ProviderFailure)
                        and error.code in (45000003, "45000003")):
                    # Revocation can precede the monitor's next poll. Close
                    # without inviting a retired client to restart capture.
                    if not self.db.paired(fingerprint):
                        return ws
                    event = {"type": "error", "code": 45000003, "message": "语音服务因长时间无对话结束了连接"}
                with suppress(Exception):
                    await ws.send_json(event)
        finally:
            self.connections.discard(ws)
            with suppress(Exception):
                await ws.close()
        return ws


async def serve(db, options):
    simulate = options.command == "simulate"
    host = "127.0.0.1"
    port = options.port if simulate else PORT
    done = asyncio.Event()
    generation = db.generation()
    if getattr(options, 'trial', False):
        asyncio.get_running_loop().call_later(8 * 3600, done.set)
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, done.set)
    context = tls_context()
    speaker = app_speaker()
    async with (nullcontext() if simulate else upstream_session(speaker)) as session:
        if simulate:
            from simulated import Offline
            provider = Offline(speaker)
        else:
            provider = Doubao(session, config_key(speaker), speaker, compact_tts=options.compact_tts)
        relay = VoiceRelay(db, provider)
        runner = web.AppRunner(relay.application(), access_log=None, shutdown_timeout=1,
                               handler_cancellation=True, auto_decompress=False)
        await runner.setup()
        # Optional and strictly local. A cold model must never delay the call.
        model = None if simulate else recovery.engine()
        warm = asyncio.create_task(model.warmup()) if model else None
        try:
            await web.TCPSite(runner, host, port, ssl_context=context, backlog=16).start()
            print(f"个人语音中继已启动 {host}:{port}", flush=True)
            if simulate:
                print("离线模拟配对码", db.issue(), flush=True)
            while not done.is_set() and generation == db.generation():
                with suppress(TimeoutError):
                    await asyncio.wait_for(done.wait(), 0.75)
        finally:
            await runner.cleanup()
            if warm is not None:
                warm.cancel()
                await asyncio.gather(warm, return_exceptions=True)
                with suppress(Exception):
                    await model.shutdown()


async def check_tts(compact):
    # Explicit operator action only. A check must not open a listening socket,
    # load a pairing database, play audio or submit a backup request.
    speaker = app_speaker()
    key = config_key(speaker)
    started = time.monotonic()
    first = None

    def elapsed():
        return round((time.monotonic() - started) * 1000)

    try:
        async with asyncio.timeout(18), upstream_session(speaker, diagnose_tts=True) as session:
            provider = Doubao(session, key, speaker, compact_tts=compact)
            async with provider.speech("这是一句语音检查。") as chunks:
                async for chunk in chunks:
                    if chunk and first is None:
                        first = elapsed()
    except ProviderFailure as error:
        if first is not None:
            print("合成中断，首段毫秒", first)
        else:
            print("合成失败，HTTP", error.status or "未知", "错误码", error.synthesis_reason or "未确认")
        return False
    except TimeoutError:
        print("合成检查超时")
        return False
    if first is None:
        print("未收到音频")
        return False
    print("合成完成，首段毫秒", first, "总毫秒", elapsed())
    return True


def main():
    os.umask(0o077)
    # Prevent request targets, response bodies, authentication fields and exception
    # data from reaching any library access/debug/error log.
    logging.disable(logging.CRITICAL)
    cli = argparse.ArgumentParser()
    cli.add_argument("--version", action="version", version=RELAY_VERSION)
    cmd = cli.add_subparsers(dest="command", required=True)
    server = cmd.add_parser("serve")
    # Kept for older USB launchers. All modes now bind exclusively to loopback.
    server.add_argument("--loopback-only", action="store_true", help=argparse.SUPPRESS)
    server.add_argument("--compact-tts", action="store_true", help="独立合成优先低带宽，需本机 FFmpeg")
    server.add_argument("--trial", action="store_true", help="八小时后自动退出")
    cmd.add_parser("simulate").add_argument("--port", type=int, default=19762)
    check = cmd.add_parser("check-tts", help="向原声线服务提交一次固定短句，可能计费，不外放")
    check.add_argument("--single-request", action="store_true", required=True, help="确认提交一次合成请求")
    check.add_argument("--compact-tts", action="store_true", help="沿用低带宽合成设置")
    for name in ("code", "status", "revoke", "stop"):
        cmd.add_parser(name)
    options = cli.parse_args()
    if options.command == "check-tts":
        raise SystemExit(0 if asyncio.run(check_tts(options.compact_tts)) else 1)
    simulate = options.command == "simulate"
    with (tempfile.TemporaryDirectory() if simulate else nullcontext(STATE)) as root:
        db = Access(Path(root))
        try:
            if options.command in ("serve", "simulate"):
                with db.single_instance():
                    asyncio.run(serve(db, options))
            elif options.command == "code":
                print("一次性配对码", db.issue(), "，10 分钟内有效。新码会替换旧码。")
            elif options.command == "revoke":
                db.revoke()
                print("已撤销所有配对和未用配对码。")
            elif options.command == "stop":
                db.request_stop()
                print("已请求关闭中继并作废未用配对码。")
            else:
                print("中继运行中" if db.running() else "中继未运行", "配对设备", db.count())
        finally:
            db.close()


if __name__ == "__main__":
    try:
        main()
    except BlockingIOError:
        raise SystemExit("中继已经在运行。请使用「获取配对码」或 status。")
    except Exception as error:
        raise SystemExit(f"中继未就绪（{type(error).__name__}），请核对私有配置、证书、端口和本机地址。") from None
