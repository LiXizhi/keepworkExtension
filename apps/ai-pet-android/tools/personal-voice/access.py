"""Local state. No cloud key, plaintext device token or raw pairing code on disk."""
from contextlib import contextmanager
import fcntl
import hashlib
import os
from pathlib import Path
import re
import secrets
import sqlite3
import stat
import time


STATE = Path.home() / ".config/baifan/voice-relay"
CONFIG = STATE.parent / "doubao-voice.env"
VOICE_ASSETS = Path(__file__).resolve().parents[2] / ".toolchains/personal-voice"
PORT = 19761
CODE_LIFETIME = 600
MAX_GUESSES = 6


def check_path(path, is_dir=False):
    s = path.lstat()
    valid = stat.S_ISDIR(s.st_mode) if is_dir else stat.S_ISREG(s.st_mode) and s.st_nlink == 1
    if not valid or s.st_uid != os.getuid() or s.st_mode & 0o077:
        raise PermissionError("请检查个人语音目录和文件的属主及权限。")


def app_speaker(path=VOICE_ASSETS / "speaker.id"):
    speaker = path.read_text().strip()
    if not re.fullmatch(r"S_[A-Za-z0-9_-]{4,254}", speaker):
        raise ValueError
    return speaker


def config_key(speaker, path=CONFIG):
    check_path(path)
    values = {}
    for line in path.read_text("utf-8-sig").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        key, sep, val = line.partition("=")
        key, val = key.strip(), val.strip()
        if not sep or key in values:
            raise ValueError
        if len(val) >= 2 and val[0] in "'\"" and val[0] == val[-1]:
            val = val[1:-1]
        values[key] = val
    key = values.get("DOUBAO_SPEECH_API_KEY", "")
    if not re.fullmatch(r"[!-~]{8,4096}", key) or values.get("DOUBAO_SPEAKER_ID") != speaker:
        raise ValueError
    return key


def digest(value):
    return hashlib.sha256(value.encode("ascii")).digest()


class Access:
    def __init__(self, root=STATE):
        check_path(root, True)
        self.root = root
        path = root / "pairings.sqlite3"
        fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
        os.close(fd)
        check_path(path)
        self.conn = sqlite3.connect(path, timeout=1, isolation_level="IMMEDIATE")
        self.conn.executescript("""
            CREATE TABLE IF NOT EXISTS devices (token BLOB PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS pair_code (
                singleton INTEGER PRIMARY KEY, code BLOB, expires INTEGER, guesses INTEGER
            );
            CREATE TABLE IF NOT EXISTS control (singleton INTEGER PRIMARY KEY, stop INTEGER);
            INSERT OR IGNORE INTO control VALUES(1,0);
        """)

    @contextmanager
    def single_instance(self):
        with (self.root / "running.lock").open("a") as f:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield

    def running(self):
        try:
            with self.single_instance():
                return False
        except BlockingIOError:
            return True

    def issue(self):
        code = f"{secrets.randbelow(100_000_000):08d}"
        with self.conn:
            self.conn.execute("REPLACE INTO pair_code VALUES (1,?,?,0)",
                              (digest(code), int(time.time()) + CODE_LIFETIME))
        return code

    def pair(self, code):
        if not isinstance(code, str) or not re.fullmatch("[0-9]{8}", code):
            return None
        with self.conn:
            self.conn.execute("BEGIN IMMEDIATE")
            row = self.conn.execute("SELECT code,expires,guesses FROM pair_code").fetchone()
            if not row or row[1] <= time.time() or row[2] >= MAX_GUESSES:
                return None
            if not secrets.compare_digest(row[0], digest(code)):
                self.conn.execute("UPDATE pair_code SET guesses=guesses+1")
                return None
            self.conn.execute("DELETE FROM pair_code")
            token = secrets.token_urlsafe(32)
            self.conn.execute("INSERT INTO devices VALUES (?)", (digest(token),))
            return token

    def count(self):
        return self.conn.execute("SELECT COUNT(*) FROM devices").fetchone()[0]

    def authorize(self, header):
        m = re.fullmatch(r"Bearer ([A-Za-z0-9_-]{43})", header)
        if m:
            fingerprint = digest(m[1])
            if self.paired(fingerprint):
                return fingerprint
        return None

    def paired(self, fingerprint):
        return bool(self.conn.execute("SELECT 1 FROM devices WHERE token=?", (fingerprint,)).fetchone())

    def revoke(self):
        with self.conn:
            self.conn.execute("DELETE FROM pair_code")
            self.conn.execute("DELETE FROM devices")

    def request_stop(self):
        with self.conn:
            self.conn.execute("UPDATE control SET stop=stop+1")
            self.conn.execute("DELETE FROM pair_code")

    def generation(self):
        return self.conn.execute("SELECT stop FROM control").fetchone()[0]

    def close(self):
        self.conn.close()
