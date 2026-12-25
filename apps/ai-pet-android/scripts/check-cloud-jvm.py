#!/usr/bin/env python3
"""Exercise Android's standalone main() tests after :cloud:testDebugUnitTest."""
import json
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
tools = root / ".toolchains"
java = tools / "jdk-17.0.21+9/Contents/Home/bin/java"
build = root / "cloud/build/intermediates/javac"
fixtures = root.parents[1] / "scripts/v5-mobile/fixtures"
classpath = ":".join(str(p) for p in (
    build / "debugUnitTest/compileDebugUnitTestJavaWithJavac/classes",
    build / "debug/compileDebugJavaWithJavac/classes",
    tools / "android-sdk/platforms/android-35/android.jar"
))
tests = """
CompanionSessionTest CompanionSignalTest CompanionActionsTest ConversationTimelineTest DragonVoiceTest InlineAutoSendTest
OverlayBoundsTest PhoneScreenFramesTest PlaybackBufferTest RealtimePCMStreamTest
ScreenCadenceTest ScreenInvitationTest ScreenPreflightTest ScreenProofCheck ScreenRouteTest ScreenSpeechTest VideoBoundsTest VideoButtonTest VideoLabelTest VideoPoseTest VideoPronunciationTest VideoQuestionTest VoiceBoundaryTest VoiceRecoveryTest
VideoLeadTest VideoContextTest VideoViewportTest SessionProgressTest SpeakerBoostTest TaskReplySpeechTest V5InteractionTest
V5OverlayLayoutTest V5VoiceAdmissionTest VoiceArbiterTest VoiceSessionLimitsTest
VoicePlaybackFocusTest VoiceTransportTest VoiceUplinkTest VoiceWarmupTest
""".split()


def run():
    with tempfile.TemporaryDirectory() as d:
        # Desktop font rasterization is only available in the full JDK.
        # Keep AWT out of Android compilation and exercise the compiled reader.
        sources = root / "cloud/src/jvmTest/java/com/keepwork/mobile"
        subprocess.run([java.with_name("javac"), "-cp", classpath, "-d", d,
                        sources / "VideoLabelTest.java", sources / "VideoPoseTest.java"],
                       cwd=root, check=True)
        panels = Path(d) / "panels.tsv"
        lines = []
        for case in json.loads((fixtures / "scenarios.json").read_text()):
            given = case["given"]
            if "safeWidth" in given and "side" in given:
                expected = case["steps"][0]["expect"]
                lines.append("\t".join(map(str, (given["safeWidth"], given["pet"], given["side"],
                                              expected["panel"], expected.get("width", 0)))))
        panels.write_text("\n".join(lines))
        params = {"V5EntryCheck": panels, "V5PolicyCheck": fixtures,
                  "DragonMotionTest": root / "cloud/src/main/assets"}
        for test in tests + list(params):
            print(test, flush=True)
            subprocess.run([java, "-Djava.awt.headless=true", "-cp", d + ":" + classpath, "com.keepwork.mobile." + test]
                           + ([params[test]] if test in params else []), check=True, cwd=root)
        for name in ["companion-text", "relay-client"]:
            subprocess.run(["sh", root / f"scripts/check-{name}.sh"], cwd=root, check=True)
        print("PASS", len(tests) + len(params) + 2, "JVM checks")


if __name__ == "__main__":
    run()
