#!/usr/bin/env python3
"""Verify both Baifan debug variants. Never print local speaker IDs or read signing keys."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from zipfile import ZipFile

if not __debug__:
    raise RuntimeError("Assertions must be enabled")
root = Path(__file__).resolve().parents[1]
tool = root / ".toolchains"
bt = tool / "android-sdk/build-tools/35.0.0"
os.environ["JAVA_HOME"] = str(tool / "jdk-17.0.21+9/Contents/Home")
out = Path(sys.argv[1]).resolve()
gradle = (root / "cloud/build.gradle.kts").read_text()
code = re.search(r"versionCode = (\d+)", gradle)[1]
version = re.search(r'versionName = "([^"]+)"', gradle)[1]
local = tool / "personal-voice"
speaker = (local / "speaker.id").read_text().strip().encode()
assets = root / "cloud/src/main/assets"


def run(binary, *args):
    return subprocess.check_output([bt / binary, *args], text=True)


def verify(variant):
    qa = variant == "v5qa"
    pkg = "com.baifan.mobile" + (".v5qa" if qa else "")
    label = "白饭 V5 验收" if qa else "白饭军团"
    apk = out / f"Baifan-{version}-{code}-{variant}.apk"
    info = run("aapt", "dump", "badging", apk)
    assert f"name='{pkg}' versionCode='{code}' versionName='{version}'" in info
    assert f"application-label:'{label}'" in info and "native-code: 'arm64-v8a'" in info
    assert "sdkVersion:'26'" in info and "targetSdkVersion:'35'" in info
    signing = run("apksigner", "verify", "--verbose", "--print-certs", apk)
    assert 'Verified using v2 scheme (APK Signature Scheme v2): true' in signing
    assert re.findall(r"certificate SHA-256 digest: ([0-9a-f]+)", signing) == [
        "fb60984bd3533cc6e938f39817a897d47fca64ada895398624ac5a71812a6010"]
    run("zipalign", "-c", "-P", "16", "4", apk)
    manifest = run("aapt", "dump", "xmltree", apk, "AndroidManifest.xml")
    for name in ["MainActivity", "PhoneScreenService", "PhoneScreenActivity", "VoiceSessionService", "PetOverlayService"]:
        assert name in manifest, name
    with ZipFile(apk) as z:
        assert z.testzip() is None
        files = z.namelist()
        dex = b"".join(z.read(n) for n in files if re.fullmatch(r"classes\d*\.dex", n))
        for cls in ("AppIconManager RiceUi CompanionHome StageButton StageVoiceMeter V5Stage DragonVoice "
                    "DragonLive PhoneScreenService ScreenPreflight ScreenInput ScreenQuestion "
                    "VoiceUplink VoiceSessionService PersonalVoice").split():
            assert f"Lcom/keepwork/mobile/{cls};".encode() in dex, cls
        for marker in (b"keepwork-doubao-s2s3", b"speechrtc.keepwork.com", b"newScreenRequest", b"OPTIONS"):
            assert marker in dex
        for marker in (b"DOUBAO_SPEECH_API_KEY", b"PRIVATE KEY-----", b"cardcheck101", b"/Users/", b"MicCheck;"):
            assert marker not in dex
        assert (speaker in dex) == qa
        for path in ("res/raw/baifan_voice.crt", "res/raw/dragon_yuanqi.mp3"):
            assert (path in files) == qa
            if qa:
                assert z.read(path) == (local / path).read_bytes()
        for folder, glob in (("dragon", "*.webp"), ("dragon-sound", "*.mp3")):
            paths = list((assets / folder).glob(glob))
            assert len(paths) == 189
            for f in paths:
                assert z.read("assets/" + f.relative_to(assets).as_posix()) == f.read_bytes(), f.name
        shared = {n: hashlib.sha256(z.read(n)).digest() for n in files if n.startswith(("lib/", "assets/"))}
        # The gallery generator stamps the wall time on every build.
        manifest_file = "assets/docs/pet-manifest-v2.json"
        gallery = json.loads(z.read(manifest_file))
        gallery.pop("generatedAt")
        shared[manifest_file] = gallery
    digest = hashlib.sha256(apk.read_bytes()).hexdigest()
    apk.with_suffix(".sha256").write_text(f"{digest}  {apk.name}\n")
    print(f"PASS {pkg} {version} ({code}) {label} {digest}", flush=True)
    return shared, run("aapt", "dump", "permissions", apk).replace(pkg, "com.baifan.mobile")


assert verify("regular") == verify("v5qa"), "assets, native code or permission mismatch"
print("PASS UI, screen and voice classes, signer, 16 KiB alignment, SDK, permissions, JNI, 189 animations and sounds, voice isolation")
