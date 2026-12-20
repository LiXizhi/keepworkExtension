"""Route a selected USB phone to its pinned relay. No login or microphone control."""
import argparse
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import re
import shutil
import socket
import ssl
import subprocess
import sys
import time

from access import PORT, STATE, VOICE_ASSETS, check_path


HERE = Path(__file__).resolve().parent
PHONE_CERT = VOICE_ASSETS / "res/raw/baifan_voice.crt"
SOCKET = f"tcp:{PORT}"
PACKAGE = "com.baifan.mobile.v5qa"
WATCH_LOCK = STATE / "usb-watch.lock"
STOP = STATE / "usb-watch.stop"


def invoke(args):
    try:
        return subprocess.check_output(args, stderr=subprocess.DEVNULL, timeout=5, text=True).strip()
    except (subprocess.SubprocessError, OSError):
        return None


def local_voice():
    # The same public leaf as the installed build, even if local server.crt rotated.
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile=str(PHONE_CERT))
    try:
        with socket.create_connection(("127.0.0.1", PORT), timeout=2) as channel:
            with context.wrap_socket(channel, server_hostname="127.0.0.1") as link:
                return link.getpeercert(binary_form=True) == ssl.PEM_cert_to_DER_cert(PHONE_CERT.read_text())
    except OSError:
        return False


def mapped_to(listing):
    for row in (listing or "").splitlines():
        fields = row.split()
        if len(fields) >= 2 and fields[-2] == SOCKET:
            return fields[-1]
    return None


def forward(device):
    path = invoke(device + ["get-devpath"])
    if not path or not path.startswith("usb:"):
        return "等待指定手机通过 USB 连接并授权调试"
    packages = invoke(device + ["shell", "pm", "list", "packages", "--show-versioncode", PACKAGE])
    version = re.search(r"^package:" + re.escape(PACKAGE) + r" versionCode:(\d+)$", packages or "", re.M)
    if not version or int(version[1]) < 101:
        return "未找到 101 或更新的个人语音验收版"
    listing = invoke(device + ["reverse", "--list"])
    if listing is None:
        return "等待 USB 转发"
    target = mapped_to(listing)
    if target is not None:
        return "已连接" if target == SOCKET else "原端口已被占用，未改动"
    if invoke(device + ["reverse", "--no-rebind", SOCKET, SOCKET]) is not None:
        if mapped_to(invoke(device + ["reverse", "--list"])) == SOCKET:
            return "已恢复"
    return "等待 USB 转发"


@contextmanager
def relay(start):
    owned = None
    try:
        if not local_voice():
            if not start:
                raise SystemExit("中继未就绪，请检查原 Mac 上的服务和证书。")
            # The relay's existing file lock prevents replacing another instance.
            owned = subprocess.Popen([HERE / "relayctl", "serve", "--loopback-only", "--trial"])
            for _ in range(25):
                time.sleep(0.25)
                if local_voice():
                    break
                if owned.poll() is not None:
                    raise SystemExit("未能启动个人语音中继。")
            else:
                raise SystemExit("中继启动超时，请检查本机服务和证书。")
        yield
    finally:
        if owned and owned.poll() is None:
            owned.terminate()
            owned.wait(timeout=8)


def watch(device):
    deadline = time.monotonic() + 8 * 3600
    previous = None
    while time.monotonic() < deadline and not STOP.exists():
        if not local_voice():
            raise SystemExit("个人语音中继已停止或证书校验失败。")
        result = forward(device)
        if result != previous:
            print(result, flush=True)
            previous = result
        time.sleep(4)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--serial", default=os.environ.get("ANDROID_SERIAL"))
    cli.add_argument("--adb-port", type=int, default=5037)
    cli.add_argument("--watch", action="store_true", help="每 4 秒检查一次，最长 8 小时")
    cli.add_argument("--start-relay", action="store_true", help="仅在监测期间按需启动本机中继")
    cli.add_argument("--stop", action="store_true", help="结束本目录版本的监测及其启动的中继")
    args = cli.parse_args()
    if args.stop:
        check_path(STATE, True)
        STOP.touch()
        print("已请求停止自动重连。")
        return 0
    if not args.serial or not re.fullmatch(r"[A-Za-z0-9._-]+", args.serial):
        cli.error("请使用 --serial 或 ANDROID_SERIAL 指定已授权的 USB 手机。")
    if args.start_relay and not args.watch:
        cli.error("--start-relay 仅适用于 --watch。")
    if not 1 <= args.adb_port <= 65535:
        cli.error("请指定有效的 ADB 端口。")
    adb = shutil.which("adb") or str(Path.home() / "Library/Android/sdk/platform-tools/adb")
    device = [adb, "-H", "127.0.0.1", "-P", str(args.adb_port), "-s", args.serial]
    check_path(STATE, True)
    if not args.watch:
        with relay(False):
            result = forward(device)
            print(result)
            return 0 if result in ("已连接", "已恢复") else 1
    with WATCH_LOCK.open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit("已有自动重连监测，请勿重复启动。") from None
        STOP.unlink(missing_ok=True)
        with relay(args.start_relay):
            watch(device)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("已停止监测。")
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise SystemExit(f"个人语音连接失败（{type(error).__name__}），请检查本机配置和设备授权。") from None
