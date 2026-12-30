"""Opt-in OpenSSH client test peer. Requires test-only Paramiko.

Pass a fresh temporary directory. Only its files/ subdirectory is visible to
SFTP. A PTY accepts one line and echoes it without executing anything.
"""
import json
import os
from pathlib import Path
import posixpath
import secrets
import socket
import sys
import threading

import paramiko
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


home = Path(sys.argv[1]).resolve()
home.mkdir(mode=0o700, parents=True, exist_ok=True)
if any(home.iterdir()):
    raise ValueError("fixture requires an empty directory")
os.umask(0o077)
files = home / "files"
files.mkdir()
(files / "docs").mkdir()
cwd = "/home/reader"
content = "synthetic direct content"
(files / "notes.txt").write_text(content)
password = secrets.token_urlsafe(18)


def keypair(name):
    key = Ed25519PrivateKey.generate()
    (home / name).write_bytes(key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.OpenSSH,
        serialization.NoEncryption()))
    return paramiko.Ed25519Key.from_private_key_file(str(home / name))


visitor = keypair("visitor")
wrong = keypair("wrong")
host_key = keypair("host")


class Handle(paramiko.SFTPHandle):
    def stat(self):
        stream = getattr(self, "readfile", None) or self.writefile
        return paramiko.SFTPAttributes.from_stat(os.fstat(stream.fileno()))

    def write(self, offset, data):
        if offset + len(data) > 8 * 1024 * 1024:
            return paramiko.SFTP_FAILURE
        return super().write(offset, data)


class Files(paramiko.SFTPServerInterface):
    def canonicalize(self, path):
        return posixpath.normpath(posixpath.join(cwd, path))

    def local(self, path):
        remote = self.canonicalize(path)
        if remote != cwd and not remote.startswith(cwd + "/"):
            return None
        local = files / remote[len(cwd) + 1:]
        return local if local.resolve().is_relative_to(files) else None

    def list_folder(self, path):
        target = self.local(path)
        if target is None:
            return paramiko.SFTP_PERMISSION_DENIED
        try:
            return [paramiko.SFTPAttributes.from_stat(p.lstat(), p.name)
                    for p in target.iterdir()]
        except OSError as exc:
            return paramiko.SFTPServer.convert_errno(exc.errno)

    def stat(self, path):
        target = self.local(path)
        if target is None:
            return paramiko.SFTP_PERMISSION_DENIED
        try:
            return paramiko.SFTPAttributes.from_stat(target.lstat())
        except OSError as exc:
            return paramiko.SFTPServer.convert_errno(exc.errno)

    lstat = stat

    def open(self, path, flags, attr):
        target = self.local(path)
        if target is None:
            return paramiko.SFTP_PERMISSION_DENIED
        handle = Handle(flags)
        try:
            if flags == os.O_RDONLY:
                handle.readfile = target.open("rb")
            elif flags in (os.O_WRONLY | os.O_CREAT | os.O_EXCL,
                           os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_TRUNC):
                handle.writefile = target.open("xb")
            else:
                return paramiko.SFTP_PERMISSION_DENIED
            return handle
        except OSError as exc:
            return paramiko.SFTPServer.convert_errno(exc.errno)


def echo(channel):
    try:
        channel.settimeout(60)
        channel.sendall(b"SSH fixture ready\r\n")
        line = bytearray()
        while len(line) < 4096:
            c = channel.recv(1)
            if not c or c in (b"\r", b"\n"):
                break
            line.extend(c)
        channel.sendall(b"echo: " + line + b"\r\n")
        channel.send_exit_status(0)
    except (OSError, EOFError):
        pass
    finally:
        channel.close()


class Peer(paramiko.ServerInterface):
    def get_allowed_auths(self, username):
        return "publickey,password"

    def check_auth_publickey(self, username, key):
        if username == "reader" and key == visitor:
            return paramiko.AUTH_SUCCESSFUL
        return paramiko.AUTH_FAILED

    def check_auth_password(self, username, value):
        if username == "reader" and value == password:
            return paramiko.AUTH_SUCCESSFUL
        return paramiko.AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        if kind == "session":
            return paramiko.OPEN_SUCCEEDED
        return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

    def check_channel_pty_request(self, channel, *args):
        channel.fixture_pty = True
        return True

    def check_channel_window_change_request(self, channel, *args):
        return True

    def check_channel_shell_request(self, channel):
        if not getattr(channel, "fixture_pty", False):
            return False
        threading.Thread(target=echo, args=(channel,), daemon=True).start()
        return True


def serve(connection):
    transport = paramiko.Transport(connection)
    transport.add_server_key(host_key)
    transport.set_subsystem_handler("sftp", paramiko.SFTPServer, Files)
    try:
        transport.start_server(server=Peer())
        channel = transport.accept(timeout=60)
        while channel is not None and not channel.closed and transport.is_active():
            transport.join(timeout=0.1)
    except (OSError, EOFError, paramiko.SSHException):
        pass
    finally:
        transport.close()


listener = socket.socket()
listener.bind(("127.0.0.1", 0))
listener.listen(8)
port = listener.getsockname()[1]
for name, key in (("known_hosts", host_key), ("changed_hosts", wrong)):
    (home / name).write_text(f"[127.0.0.1]:{port} {key.get_name()} {key.get_base64()}\n")
(home / "unknown_hosts").touch()
print(json.dumps({"port": port, "home": cwd, "password": password,
                  "file": cwd + "/notes.txt", "content": content}), flush=True)
while True:
    connection, _ = listener.accept()
    threading.Thread(target=serve, args=(connection,), daemon=True).start()
