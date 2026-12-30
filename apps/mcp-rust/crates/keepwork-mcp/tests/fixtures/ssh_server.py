"""Optional loopback integration fixture. Requires test-only Paramiko, not a product dependency.

Only generated keys and files below the supplied temporary directory are used.
Exec is restricted to the real keepwork-mcp readonly service. No interactive shell.
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import threading
import time

import paramiko
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

home, binary = Path(sys.argv[1]), sys.argv[2]
home.mkdir(parents=True, exist_ok=True)
for name in ("visitor", "wrong"):
    key = Ed25519PrivateKey.generate()
    path = home / name
    path.write_bytes(key.private_bytes(serialization.Encoding.PEM,
                                     serialization.PrivateFormat.OpenSSH,
                                     serialization.NoEncryption()))
    path.chmod(0o600)
    (home / (name + ".pub")).write_bytes(key.public_key().public_bytes(
        serialization.Encoding.OpenSSH, serialization.PublicFormat.OpenSSH))
visitor = (home / "visitor.pub").read_text().split()[1]
host_key = paramiko.RSAKey.generate(2048)
(home / "docs").mkdir()
(home / "other").mkdir()
(home / "docs" / "notes.txt").write_text("synthetic shared content")
(home / "other" / "secret.txt").write_text("synthetic unshared content")
(home / "policy.json").write_text(json.dumps({"version": 1, "expiresAt": int(time.time()*1000)+600000,
    "roots": [{"id": "docs", "name": "Documents", "path": str(home / "docs")},
              {"id": "other", "name": "Other", "path": str(home / "other")}]}))
(home / "policy.json").chmod(0o600)


class ReadonlyServer(paramiko.ServerInterface):
    def get_allowed_auths(self, username):
        return "publickey"

    def check_auth_publickey(self, username, key):
        return paramiko.AUTH_SUCCESSFUL if username == "reader" and key.get_base64() == visitor else paramiko.AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        return paramiko.OPEN_SUCCEEDED if kind == "session" else paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_exec_request(self, channel, command):
        if command != b"keepwork-files-v1":
            return False
        threading.Thread(target=serve, args=(channel,), daemon=True).start()
        return True


def serve(channel):
    process = subprocess.Popen([binary, "--ssh-files-policy", str(home / "policy.json")],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        env={**os.environ, "SSH_ORIGINAL_COMMAND": "keepwork-files-v1"})
    def responses():
        try:
            for line in process.stdout:
                channel.sendall(line)
        except (OSError, EOFError):
            pass
    threading.Thread(target=responses, daemon=True).start()
    try:
        source = channel.makefile("rb")
        for line in source:
            request = json.loads(line)
            if request.get("method") == "read" and (home / "hold").exists():
                (home / "reading").touch()
                while (home / "hold").exists() and channel.active:
                    time.sleep(0.01)
            process.stdin.write(line)
            process.stdin.flush()
    except (OSError, EOFError):
        pass
    finally:
        process.kill()
        process.wait()
        channel.close()


def accept(connection):
    transport = paramiko.Transport(connection)
    transport.add_server_key(host_key)
    try:
        transport.start_server(server=ReadonlyServer())
        channels = []
        while transport.is_active():
            channel = transport.accept(timeout=0.1)
            if channel is not None:
                channels.append(channel)
            channels = [channel for channel in channels if not channel.closed]
    except (OSError, EOFError, paramiko.SSHException):
        pass
    finally:
        transport.close()


listener = socket.socket()
listener.bind(("127.0.0.1", 0))
listener.listen(8)
port = listener.getsockname()[1]
(home / "known_hosts").write_text(f"[127.0.0.1]:{port} {host_key.get_name()} {host_key.get_base64()}\n")
(home / "unknown_hosts").write_text("")
print(json.dumps({"port": port}), flush=True)
while True:
    connection, _ = listener.accept()
    threading.Thread(target=accept, args=(connection,), daemon=True).start()
