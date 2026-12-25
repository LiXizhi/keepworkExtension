"""Real Android storage and history UI, synthetic calls and an isolated, pinned Mac stand-in."""
import asyncio
import json
import tempfile
from pathlib import Path
from hashlib import sha256
import re
import ssl
import threading
import time
import xml.etree.ElementTree as ET

from aiohttp import web

import avd
from paths import ROOT, CODE, APP as ANDROID_ROOT

APP = "com.baifan.mobile.offlineqa"
DEVICE = "00000000-0000-4000-8000-000000001360"
OUT = ROOT / f"{CODE}-controlled-archive"


def note(*args):
    print(*args, flush=True)
    with (OUT / "run.log").open("a") as log:
        print(*args, file=log)


def stage(name):
    result = avd.sh(f"am start -W -f 0x18000000 -n {APP}/com.keepwork.mobile.ArchiveLab --es stage {name}")
    assert "Status: ok" in result
    until = time.monotonic() + 60
    while time.monotonic() < until:
        logs = avd.sh("logcat -d -v raw -s BaifanArchive:I").splitlines()
        for row in logs:
            if row.startswith("FAIL "):
                raise AssertionError((name, row))
        if "PASS " + name in logs:
            note("PASS", name)
            return
        time.sleep(.25)
    raise RuntimeError("ArchiveLab timeout: " + name)


def restart():
    avd.sh(f"am force-stop {APP}")
    assert not avd.sh(f"pidof {APP} || true")


def find(pred):
    for _ in range(5):
        time.sleep(.35)
        raw = avd.call("exec-out", "uiautomator", "dump", "--compressed", "/dev/tty")
        xml = re.search(rb"<hierarchy\b.*?</hierarchy>", raw, re.S)
        if xml:
            for n in ET.fromstring(xml[0]).iter("node"):
                if n.get("package") == APP and n.get("enabled") == "true" and pred(n):
                    return n
    raise AssertionError("Missing history UI element")


def tap(label):
    n = find(lambda n: label in (n.get("text"), n.get("content-desc")) and n.get("clickable") == "true")
    assert APP in avd.sh("dumpsys window | grep mCurrentFocus")
    x, y, right, bottom = map(int, re.findall(r"\d+", n.get("bounds")))
    avd.sh(f"input tap {(x + right) // 2} {(y + bottom) // 2}")
    note("Tapped", label)


def history_ui():
    assert "Status: ok" in avd.sh(
        f"am start -W -n {APP}/com.keepwork.mobile.MainActivity --ez openCompanionStage true")
    tap("更多")
    tap("历史记录")
    tap("更早")
    tap("较新")
    tap("搜索记录")
    find(lambda n: n.get("class") == "android.widget.EditText" and n.get("focused") == "true")
    avd.sh("input text riceqa000")
    find(lambda n: n.get("text") == "riceqa000 档案测试" and n.get("class") == "android.widget.TextView")
    note("PASS native pagination and oldest result after cold start")


class Mac:
    def __init__(self, directory):
        self.directory = directory
        self.enabled = False
        self.probes = self.posts = 0
        self.failed, self.finished = threading.Event(), threading.Event()
        self.records = {}
        self.accepted = []
        self.error = None

    async def handle(self, request):
        try:
            assert request.headers.get("Authorization") == "Bearer SyntheticOfflineOnlyArchivePair"
            if request.method == "GET":
                self.probes += 1
                return web.json_response(dict(deviceId=DEVICE, voiceArchive=True))
            assert self.enabled and request.method == "POST" and self.probes > self.posts
            self.posts += 1
            body = await request.json()
            assert body["deviceId"] == DEVICE and set(body) == {"deviceId", "messages"}
            assert 1 <= len(body["messages"]) <= 32
            ids = []
            for row in body["messages"]:
                assert set(row) == {"conversationId", "callId", "id", "seq", "timeMs", "role", "speaker", "text"}
                assert row["role"] == "gpt" and row["timeMs"] > 0 and row["seq"] > 0
                assert all(re.fullmatch("[0-9a-f]{64}", row[k]) for k in ("conversationId", "callId"))
                key = "{conversationId}:{callId}:{seq}".format(**row)
                assert row["id"] == sha256(key.encode()).hexdigest()
                match = re.fullmatch(r"riceqaSend(\d{3}) 档案测试", row["text"])
                assert match and int(match[1]) < 136
                assert row["speaker"] == ("user" if int(match[1]) % 2 == 0 else "assistant")
                assert self.records.setdefault(row["id"], row) == row
                ids.append(row["id"])
            # Use a fresh instance of the production writer each time, and lose
            # the first receipt *after* the data is already durable on the Mac.
            writer = await asyncio.create_subprocess_exec(
                "node", "-e", """
                    const {createVoiceArchive} = require('./src/voiceArchive.cjs');
                    const fs = require('node:fs');
                    const write = createVoiceArchive({configPath: process.argv[1], deviceId: process.argv[2]});
                    write(JSON.parse(fs.readFileSync(0, 'utf8'))).then(r => process.stdout.write(JSON.stringify(r)));
                """, str(self.directory / "mobile-relay.json"), DEVICE, cwd=ANDROID_ROOT.parent / "mobile-relay",
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
            stdout, _ = await writer.communicate(json.dumps(body).encode())
            assert writer.returncode == 0
            receipt = json.loads(stdout)
            assert receipt == dict(deviceId=DEVICE, accepted=ids)
            if self.posts == 1:
                self.failed.set()
                return web.json_response({"error": "offline"}, status=503)
            self.accepted.extend(ids)
            if len(self.accepted) >= 136:
                self.finished.set()
            return web.json_response(receipt)
        except Exception as e:
            self.error = e
            self.failed.set()
            self.finished.set()
            return web.json_response({}, status=400)

    def check(self):
        if self.error:
            raise self.error
        assert len(self.accepted) == len(set(self.accepted)) == len(self.records) == 136
        rows = [self.records[k] for k in self.accepted]
        assert [r["text"] for r in rows] == [f"riceqaSend{i:03d} 档案测试" for i in range(136)]
        assert len({r["callId"] for r in rows}) == len({r["conversationId"] for r in rows}) == 1
        assert self.posts >= 6
        files = sorted(self.directory.glob("voice-archive/*/*/*.json"))
        assert [row for file in files for row in json.loads(file.read_text())] == rows
        note("PASS production Mac files after lost receipt", len(files), "files,", len(rows), "messages")
        note("PASS pinned Mac, failed first POST, retried, unique receipts", len(rows), "POSTs", self.posts)


def drive(mac):
    assert "null" in avd.sh("dumpsys media_projection | head -6")
    assert b"Success" in avd.call("install", "-r", ROOT / "offline.apk")
    assert f"versionCode={CODE} " in avd.sh(f"dumpsys package {APP} | grep versionCode=")
    assert "Success" in avd.sh("pm clear " + APP)
    avd.sh("input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard; logcat -c")
    try:
        stage("seed")
        restart()
        history_ui()
        restart()
        stage("clear")
        restart()
        stage("clearAgain")
        restart()
        stage("restart")
        stage("pair")
        restart()
        stage("before")
        assert not mac.error and not mac.posts
        mac.enabled = True
        stage("enable")
        assert mac.failed.wait(20), "No automatic upload"
        if mac.error:
            raise mac.error
        restart()
        stage("retry")
        assert mac.finished.wait(30), "No delivery after retry"
        mac.enabled = False
        stage("disable")
        time.sleep(1)
        mac.check()
        note(avd.sh("logcat -d -v raw -s BaifanArchive:I"))
        note("PASS", CODE, "archive")
    finally:
        restart()
        avd.sh("pm clear " + APP)


async def main():
    avd.verify()
    OUT.mkdir()
    directory = tempfile.TemporaryDirectory(dir=ROOT / "tmp")
    mac = Mac(Path(directory.name))
    server = web.Application()
    server.router.add_route("*", "/v1/voice-archive", mac.handle)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(ROOT / "tmp/fixture.crt", ROOT / "tmp/fixture.key")
    runner = web.AppRunner(server, access_log=None)
    await runner.setup()
    try:
        await web.TCPSite(runner, "127.0.0.1", 0, ssl_context=tls).start()
        avd.call("reverse", "--no-rebind", "tcp:19762", f"tcp:{runner.addresses[0][1]}")
        try:
            await asyncio.to_thread(drive, mac)
        finally:
            avd.call("reverse", "--remove", "tcp:19762")
    finally:
        await runner.cleanup()
        directory.cleanup()


if __name__ == "__main__":
    asyncio.run(main())
