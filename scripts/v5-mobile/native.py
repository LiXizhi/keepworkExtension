"""Build only from live sources. No Gradle caches, signing, app launch or network."""
from pathlib import Path
import hashlib, json, os, shutil, re, subprocess, sys, tempfile

here = Path(__file__).resolve().parents[2]
repo = Path(sys.argv[1]).resolve()
vectors = here / "scripts/v5-mobile/fixtures"
scratch = Path(sys.argv[2]).resolve()
scratch.mkdir(exist_ok=True, parents=True)
os.environ.update(TMPDIR=str(scratch)+"/", CLANG_MODULE_CACHE_PATH=str(scratch/"clang-modules"))

def run(*args):
    subprocess.run(args, check=True)

def panel_file(out):
    cases = json.loads((vectors/"scenarios.json").read_text())
    panels = []
    for case in cases:
        given = case["given"]
        if "safeWidth" not in given or "side" not in given:
            continue
        e = case["steps"][0]["expect"]
        panels.append("\t".join(map(str,[given["safeWidth"],given["pet"],given["side"],e["panel"],e.get("width",0)])))
    path = out/"panels.tsv"
    path.write_text("\n".join(panels))
    return path

def entry(out):
    app = repo / "apps/ai-pet-android"
    jdk = Path(os.getenv("JAVA_HOME", app/".toolchains/jdk-17.0.21+9/Contents/Home"))/"bin"
    java = app/"cloud/src/main/java/com/keepwork/mobile"
    path = panel_file(out)
    run(jdk/"javac","-encoding","UTF-8","-d",out,java/"CompanionNavigation.java",
        java/"V5OverlayLayout.java",java/"V5Toolbar.java",
        here/"apps/ai-pet-android/cloud/src/test/java/com/keepwork/mobile/V5EntryCheck.java")
    run(jdk/"java","-cp",out,"com.keepwork.mobile.V5EntryCheck",path)

def permission(out):
    app = repo / "apps/ai-pet-android"
    jdk = Path(os.getenv("JAVA_HOME", app/".toolchains/jdk-17.0.21+9/Contents/Home"))/"bin"
    source = (app/"cloud/src/main/java/com/keepwork/mobile/CompanionActivity.java").read_text()
    methods = []
    for signature in ("private void continueVoiceRequest(", "@Override public void onRequestPermissionsResult("):
        if source.count(signature) != 1:
            raise ValueError("review updated Activity callbacks")
        start = source.index(signature)
        methods.append(source[start:source.index("\n    }",start)+6])
    template = (Path(__file__).parent/"permission.java.in").read_text()
    probe = out/"PermissionProbe.java"
    probe.write_text(template.replace("// LIVE_METHODS","\n".join(methods)))
    run(jdk/"javac","-encoding","UTF-8","-d",out,probe,app/"cloud/src/main/java/com/keepwork/mobile/V5VoiceAdmission.java")
    run(jdk/"java","-cp",out,"com.keepwork.mobile.PermissionProbe")

def admission(out):
    source = (repo/"apps/ai-pet-ios/App/RelayClientIOS.swift").read_text()
    def block(start,end):
        if source.count(start)!=1 or source.count(end)!=1:
            raise ValueError("review updated coordinator boundaries")
        return source[source.index(start):source.index(end,source.index(start))]
    login = block("    private func requireLogin(", "    func refreshLoginScope()")
    start = block("    func startVoice(plain:", "        let allowed = contextAllowed == true && !plain")
    template = (Path(__file__).parent/"admission.swift.in").read_text()
    probe = out/"Probe.swift"
    probe.write_text(template.replace("    // LIVE_LOGIN",login).replace("    // LIVE_START_PREFIX",start))
    run("swiftc","-swift-version","6","-parse-as-library",probe,"-o",out/"probe")
    run(out/"probe")

def android(out):
    app = repo / "apps/ai-pet-android"
    jdk = Path(os.getenv("JAVA_HOME", app/".toolchains/jdk-17.0.21+9/Contents/Home"))/"bin"
    api = Path(os.getenv("ANDROID_HOME",app/".toolchains/android-sdk"))/"platforms/android-35/android.jar"
    java = app/"cloud/src/main/java/com/keepwork/mobile"
    sources = sorted(java.glob("*.java"))
    # Compile-only placeholders for generated resource ids and typed config values.
    config = (app/"cloud/build.gradle.kts").read_text()
    fields = dict((name,kind) for kind,name in re.findall(r'buildConfigField\("(\w+)", "(\w+)"',config))
    defaults = {'String':'""','int':'1','boolean':'false'}
    ids = sorted(set(re.findall(r'(?<!\.)\bR\.drawable\.(\w+)', '\n'.join(f.read_text() for f in sources))))
    stub = out/"Generated.java"
    stub.write_text("package com.keepwork.mobile; class BuildConfig { static boolean DEBUG=false;\n" +
        ''.join(f'static {k} {n}={defaults[k]};\n' for n,k in fields.items()) +
        "} class R { static class drawable {" + ''.join(f'static int {n};' for n in ids) + "}}")
    tests = Path("apps/ai-pet-android/cloud/src/test/java/com/keepwork/mobile")
    run(jdk/"javac", "-encoding", "UTF-8", "-classpath",api,"-d",out,stub,*sources,
        repo/tests/"CompanionSessionTest.java", here/tests/"V5PolicyCheck.java")
    for name in ["CompanionSessionTest","V5PolicyCheck"]:
        run(jdk/"java","-cp",f"{out}:{api}","com.keepwork.mobile."+name,vectors)

def ios(out):
    app = repo/"apps/ai-pet-ios"
    core = app/"Sources/AIPetCore"
    # Reuse the real macOS test doubles and assertions through a temporary module.
    run("swiftc","-swift-version","6","-parse-as-library","-emit-library","-emit-module","-module-name","AIPetCore",
        "-emit-module-path",out/"AIPetCore.swiftmodule",*sorted(core.glob("*.swift")),"-o",out/"libAIPetCore.dylib")
    tests = app/"Tests/AIPetCoreTests"
    # Without SwiftPM the existing Presentation.swift uses Bundle.main.
    shutil.copyfile(core/"Resources/development-copy.json",out/"development-copy.json")
    run("swiftc","-swift-version","6","-parse-as-library","-I",out,"-L",out,"-lAIPetCore",
        "-Xlinker","-rpath","-Xlinker",out,*sorted(tests.glob("*.swift")),"-o",out/"core-checks")
    run(out/"core-checks")
    helpers = out/"Helpers.swift"
    helpers.write_text((tests/"CheckRunner.swift").read_text().split("@main struct CheckRunner")[0])
    runner = here/"apps/ai-pet-ios/scripts/V5PolicyCheck.swift"
    run("swiftc","-swift-version","6","-parse-as-library","-I",out,"-L",out,"-lAIPetCore",
        "-Xlinker","-rpath","-Xlinker",out,helpers,tests/"VoiceSessionTests.swift",runner,"-o",out/"check")
    run(out/"check",vectors,panel_file(out))

def inputs():
    android = repo/"apps/ai-pet-android/cloud"
    ios = repo/"apps/ai-pet-ios"
    paths = [android/"build.gradle.kts",ios/"Config/Development.xcconfig",
             android/"src/test/java/com/keepwork/mobile/CompanionSessionTest.java",
             ios/"App/RelayClientIOS.swift",ios/"Sources/AIPetCore/Resources/development-copy.json",
             *(android/"src/main/java/com/keepwork/mobile").glob("*.java"),
             *(ios/"Sources/AIPetCore").glob("*.swift"),*(ios/"Tests/AIPetCoreTests").glob("*.swift")]
    return {str(p.relative_to(repo)):hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)}

before = inputs()
print("Input SHA256",hashlib.sha256(json.dumps(before,sort_keys=True).encode()).hexdigest(),flush=True)
if len(sys.argv)>3:
    Path(sys.argv[3]).write_text(json.dumps(before,indent=2)+"\n")
failed = False
for suite in (entry, permission, admission, android, ios):
    with tempfile.TemporaryDirectory(dir=scratch) as out:
        try:
            suite(Path(out))
        except (subprocess.CalledProcessError,OSError,ValueError) as e:
            print(suite.__name__, "FAILED", getattr(e,"returncode",str(e)))
            failed = True
if before != inputs():
    print("INCONCLUSIVE source changes during tests; re-run against stable inputs")
    failed = True
sys.exit(int(failed))
