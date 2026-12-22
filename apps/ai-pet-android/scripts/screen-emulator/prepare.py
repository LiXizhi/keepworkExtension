"""Bind the temporary test build to current sources. Only the HTTP boundary changes."""
from paths import APP, CODE, JAVA, PACKAGE, ROOT, VERSION, sha
import os
import shutil
import subprocess

os.umask(0o077)
tmp = ROOT / "tmp"
assert ROOT.parent.name == f"baifan-{CODE}", "Version has not been synchronized"
assert not (APP / "build/baifan-pair.lock").exists(), "Wait for the paired app build"
assert "PASS UI" in (ROOT.parent / "apk.log").read_text(), "Wait for the verified pair"
assert (ROOT.parent / f"Baifan-{VERSION}-{CODE}-v5qa.apk").is_file()
fixtures = tmp / "java"
for folder in [fixtures / PACKAGE, tmp / "raw-res/raw"]:
    folder.mkdir(parents=True, exist_ok=True)
paths = sorted(JAVA.rglob("*.java"))
assert len(paths) > 40
for path in paths:
    target = fixtures / path.relative_to(JAVA)
    target.parent.mkdir(parents=True,exist_ok=True)
    if path.name != "VoiceTicketHttp.java":
        if not target.is_symlink():
            target.symlink_to(path)
        assert target.resolve() == path.resolve()
        continue
    java = path.read_text()
    begin = "        HttpURLConnection connection = null;"
    end = "        return configure(connection);"
    assert java.count(begin) == java.count(end) == 1
    assert not target.is_symlink()
    target.write_text(java[:java.index(begin)] + """        if (app != null && Lab.isolated(app) &&
                "https://api.keepwork.com/core/v0/gpt/chat".equals(url.toString())) {
            return configure(new LocalVision(url));
        }
        throw new IOException("Only the isolated Android test is allowed.");
""" + java[java.index(end)+len(end):])
assert {p.relative_to(fixtures) for p in fixtures.rglob("*.java")} == {p.relative_to(JAVA) for p in paths}
with (ROOT / "sources.sha256").open("w") as inventory:
    for path in paths:
        print(sha(path), path.relative_to(APP), sep="  ", file=inventory)
for name in ["cloud-jni", "extension-bridge", "cloud-gallery"]:
    content = APP / "cloud/build/generated" / name
    assert content.is_dir()
    dest = ROOT / "build/cloud/generated" / name
    shutil.copytree(content, dest, dirs_exist_ok=True)
if not (tmp / "fixture.crt").exists():
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        "-subj", "/CN=BaifanOffline", "-addext", "subjectAltName=IP:127.0.0.1",
        "-keyout", tmp / "fixture.key", "-out", tmp / "fixture.crt"], check=True, stderr=subprocess.DEVNULL)
shutil.copyfile(tmp / "fixture.crt", tmp / "raw-res/raw/baifan_voice.crt")
(tmp / "raw-res/raw/dragon_yuanqi.mp3").write_bytes(bytes(16))
if not (tmp / "debug.keystore").exists():
    subprocess.run(["keytool", "-genkeypair", "-keystore", tmp / "debug.keystore", "-storepass", "android",
        "-keypass", "android", "-alias", "androiddebugkey", "-dname", "CN=BaifanOffline",
        "-keyalg", "RSA", "-validity", "3"], check=True)
print(f"Isolated {VERSION} ({CODE}) sample, {len(paths)-1} linked Java inputs")
