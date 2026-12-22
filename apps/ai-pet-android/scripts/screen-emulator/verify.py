"""Check signatures, production inputs and per-turn behavior from local evidence."""
from collections import Counter
import json
import math
import re
import statistics
import subprocess
import sys
from zipfile import ZipFile

from cases import CARDS, PREFIXES, SCENARIOS
from paths import APP, CODE, FIXTURE_SPEAKER, JAVA, ROOT, TOOLS, VERSION, sha


def package_signer(apk, package, *, versioned=True):
    tools = TOOLS / "android-sdk/build-tools/35.0.0"
    badging = subprocess.check_output([tools / "aapt", "dump", "badging", apk], text=True)
    assert f"name='{package}'" in badging.splitlines()[0]
    if versioned:
        assert f"versionCode='{CODE}' versionName='{VERSION}'" in badging
    cert = subprocess.check_output(
        [tools / "apksigner", "verify", "--print-certs", "--verbose", apk], text=True
    )
    assert "Verified using v2 scheme (APK Signature Scheme v2): true" in cert
    signers = re.findall(r"certificate SHA-256 digest: ([0-9a-f]{64})", cert)
    assert len(signers) == 1
    return signers[0]


def hashes(path):
    return {file: digest for digest, file in (line.split("  ", 1) for line in path.read_text().splitlines())}


def release():
    """No production key or real speaker configuration is used in the fixture build."""
    folder = ROOT.parent
    sample, cards = ROOT / "offline.apk", ROOT / "cards.apk"
    production = folder / f"Baifan-{VERSION}-{CODE}-v5qa.apk"
    regular = folder / f"Baifan-{VERSION}-{CODE}-regular.apk"
    for apk in [regular, production]:
        assert sha(apk) == hashes(apk.with_suffix(".sha256"))[apk.name]
    official = package_signer(production, "com.baifan.mobile.v5qa")
    assert official == "fb60984bd3533cc6e938f39817a897d47fca64ada895398624ac5a71812a6010"
    assert package_signer(regular, "com.baifan.mobile") == official
    temporary = package_signer(sample, "com.baifan.mobile.offlineqa")
    assert temporary != official
    assert package_signer(cards, "com.baifan.lab.cards", versioned=False) == temporary
    with ZipFile(production) as original, ZipFile(sample) as test:
        lib = "lib/arm64-v8a/libkeepwork_mobile.so"
        assert original.read(lib) == test.read(lib)
        assert test.read("res/raw/baifan_voice.crt") == (ROOT / "tmp/fixture.crt").read_bytes()
        dex = b"".join(test.read(f) for f in test.namelist() if re.fullmatch(r"classes\d*\.dex", f))
        assert FIXTURE_SPEAKER.encode() in dex
        for name in ("Lab", "CardRead", "LocalVision", "VoiceSessionService", "PhoneScreenService"):
            assert f"Lcom/keepwork/mobile/{name};".encode() in dex
        assert b"PRIVATE KEY-----" not in dex
    expected = hashes(folder / "inputs.sha256")
    sources = hashes(ROOT / "sources.sha256")
    assert len(sources) == len(list(JAVA.rglob("*.java")))
    overrides = []
    for relative, digest in sources.items():
        src = APP / relative
        assert expected[relative] == digest == sha(src)
        candidate = ROOT / "tmp/java" / src.relative_to(JAVA)
        if candidate.resolve() != src.resolve():
            overrides.append(src.name)
    assert overrides == ["VoiceTicketHttp.java"], overrides
    assert expected["cloud/build.gradle.kts"] == sha(APP / "cloud/build.gradle.kts")
    return dict(
        version=VERSION, code=CODE, production_sha256=sha(production), sample_sha256=sha(sample),
        cards_sha256=sha(cards), distinct_test_signer=True, matched_arm64_jni=True,
        main_java_sources=len(sources) - 1, overridden=overrides,
    )


def at(events, stage, key):
    matches = [t for kind, item, t, _ in events if kind == stage and item == key]
    assert len(matches) == 1, (stage, key, matches)
    return matches[0]


def packets(events, samples):
    start = next(t for ev, _, t, _ in events if ev == "started")
    stop = max(t for ev, _, t, _ in events if ev == "audio-end")
    selected = [(t, n) for t, n in samples if start <= t <= stop]
    gaps = sorted(b[0] - a[0] for a, b in zip(selected, selected[1:]))
    coverage = sum(n for _, n in selected) / 32 / (stop - start)
    assert .72 <= coverage <= 1.28
    assert set(n for _, n in selected) == {640}
    return dict(
        frames=len(selected), duration_ms=stop - start, coverage=round(coverage, 4),
        p95_gap_ms=gaps[math.ceil(.95 * len(gaps)) - 1], max_gap_ms=max(gaps),
    )


def check_timing(scene, log, summary, data):
    expected = "ABCDA" if scene == "variants" else "ABCD"
    size = len(expected)
    assert summary["recognized"] == [CARDS[i] for i in expected]
    assert summary["results"] == size == len(data["turns"])
    drafts = {"normal": 0, "latency": 2, "variants": 3}[scene]
    assert log.count("SUBTITLE user partial ") == drafts * size
    assert log.count("SUBTITLE user final ") == size
    assert log.count("screen-direct-start ") == size
    assert log.count("screen-direct-play ") == (size if drafts else 0)

    def stages(name):
        matches = [int(ms) for ms in re.findall(rf"^{name} \+(\d+)ms", log, re.M)]
        assert len(matches) == size, (name, matches)
        return matches

    # Each turn must advance exactly one playback head, even with late /rt audio.
    names = ["user-final", "screen-tool", "screen-sent", "screen-audio", "screen-write", "screen-playing"]
    timeline = [stages(name) for name in names]
    marks = [m.start() for m in re.finditer(r"^screen-playing ", log, re.M)]
    events = data["events"]
    for index, (row, times) in enumerate(zip(data["turns"], zip(*timeline))):
        key = row["k"]
        assert row["card"] == expected[index]
        assert row["new_samples"] > 0
        assert times == tuple(sorted(times)), times
        final, tool, sent, audio, write, playing = times
        segment = log[marks[index - 1] if index else 0:marks[index]]
        assert segment.count("POST_START") == segment.count("screen-read-done") == 1
        assert segment.index("user-final") < segment.index("screen-tool") < segment.index("screen-sent")
        assert segment.index("screen-read-done") < segment.index("screen-sent")
        assert segment.index("screen-tool") < segment.index("screen-vision") < segment.index("screen-direct-start")
        assert segment.count("SUBTITLE user partial ") == drafts
        if drafts:
            assert segment.rindex("screen-draft") < segment.index("screen-prefetch")
            assert segment.index("screen-prefetch") < segment.index("POST_START") < segment.index("user-final")
        else:
            assert segment.index("user-final") < segment.index("POST_START")
        completed = at(events, "completed", key)
        tool_at = at(events, "tool", key)
        assert tool_at >= completed + 390
        assert at(events, "result", f"c{key}") >= tool_at
        request = at(events, "tts-request", key)
        assert request >= tool_at
        if drafts:
            direct = at(events, "tts-audio", key)
            assert direct >= request + 245
            assert direct < at(events, "audio-start", key)
            row["direct_lead_ms"] = at(events, "audio-start", key) - direct
        else:
            assert request <= at(events, "tts-no-output", key) <= at(events, "audio-start", key)
        if scene == "variants":
            row["opening"] = PREFIXES[index]
        row.update(final_to_playing_ms=playing-final, tool_to_playing_ms=playing-tool,
                   tool_to_sent_ms=sent-tool, write_to_playing_ms=playing-write)
        for block in (row["uplink"], row["playback"]):
            assert block["frames"] > 0 and set(block["packet_bytes"]) == {"640"}
    summary["pcm"] = packets(events, data["packets"])
    summary["turns"] = data["turns"]
    summary["median_final_to_playing_ms"] = statistics.median(r["final_to_playing_ms"] for r in data["turns"])


def check(scene):
    path = ROOT / f"{CODE}-controlled-{scene}"
    log = (path / "android.log").read_text()
    run = (path / "run.log").read_text()
    data = json.loads((path / "telemetry.json").read_text())
    assert f"PASS {CODE} {scene}" in run and "ERROR" not in log
    assert f"INIT build={CODE} login=true personal=true paired=true" in log
    assert "Picker Baifan Cards" in run and "TLS personal voice and read_phone_screen declaration accepted" in run
    assert log.count("session-created") == log.count("personal-route-start") == 1
    assert log.count("PREFLIGHT anonymous=true body_bytes=0 cors=true redirects=false") == 1
    assert log.count("PREFLIGHT_DONE status=204") == 1
    assert "voice=false share=false sampling=false mute=false pause=false cached=false" in log
    assert data["version"] == CODE and data["scenario"] == scene and data["vision_ms"] == 1200
    imgs = re.findall(r"^IMAGE (\S+) bytes=\d+ max_tokens=\d+", log, re.M)
    assert len(imgs) == log.count("POST_START") == log.count("REQUEST_OUT")
    events = data["events"]
    kinds = Counter(ev for ev, _, _, _ in events)
    assert kinds["unexpected-result"] == kinds["invalid-speech"] == kinds["input_audio_buffer.commit"] == 0
    assert kinds["tool"] == kinds["result"]
    for event, key, t, _ in events:
        if event == "tool":
            assert at(events, "completed", key) <= t <= at(events, "result", f"c{key}")
        if event == "tts-request":
            assert at(events, "tool", key) <= t
    summary = dict(status="PASS", source=path.name, posts=len(imgs), results=kinds["result"],
                   recognized=imgs, tts_requests=kinds["tts-request"], tts_played=log.count("screen-direct-play "))
    cards = list(CARDS.values())
    if scene in ("normal", "latency", "variants"):
        check_timing(scene, log, summary, data)
    elif scene == "changes":
        assert imgs == [cards[0], cards[1], cards[2], cards[2], cards[3], cards[3]]
        assert kinds["result"] == 4 and [r["card"] for r in data["turns"]] == ["changed", "B", "D"]
        assert log.count("screen-changed") == 2 and log.count("screen-ignore") >= 1
        assert "One draft and sensitive wording: no new POST" in run
        assert "Suspended samples, PCM and images for mute" in run
        assert "After mute: only D reached voice relay" in run
        assert "Non-prefetched turn also refused stale image" in run
        summary["cancelled_uploads"] = log.count("IMAGE_CANCELLED")
    elif scene == "interrupt":
        assert imgs == cards[:2] and kinds["result"] == 2
        assert log.count("in-cancel") == 1 and log.count("screen-playing") == 2
        assert log.index("screen-playing") < log.index("in-cancel") < log.rindex("screen-playing")
        assert "Barge-in during active playback" in run
        cut = at(events, "started", 2)
        assert at(events, "audio-start", 1) < cut < at(events, "audio-end", 1)
        summary["frames_during_interruption"] = sum(cut <= t <= at(events, "audio-start", 2) for t, _ in data["packets"])
        assert summary["frames_during_interruption"] > 0
    elif scene == "stop":
        assert imgs == cards[:1] and kinds["result"] == kinds["tts-audio"] == 1
        assert log.count("screen-direct-play") == 1 and log.count("assistant-final") == 2
        assert "Stopped while playing, no late /rt audio or caption" in run
        assert "New voice-only turn played with sharing stopped" in run
        stopped = at(events, "stopped", 1)
        assert at(events, "tts-audio", 1) < stopped < at(events, "audio-start", 1)
        assert at(events, "audio-end", 1) < at(events, "started", 2)
        summary.update(stopped_before_delayed_rt=True, late_playbacks=0, next_voice_turn_played=True)
    elif scene == "privacy":
        assert imgs == cards[:3] and kinds["result"] == 5
        assert "Hidden: no image, no POST" in run and "After stop: tool denied with no new POST" in run
        for name in ["pause", "mute"]:
            assert f"Suspended samples, PCM and images for {name}" in run
        assert "visible=false" in log[:log.index("screen-tool")]
        assert log.index("screen-tool") < log.index("assistant-final") < log.index("POST_START")
        assert log.rindex("POST_START") < log.index("COMMAND stop")
        summary.update(hidden_posts=0, after_stop_posts=0, mute_cleared=True, pause_cleared=True)
    print(path.name, "PASS", summary.get("median_final_to_playing_ms", summary["posts"]))
    return summary


if __name__ == "__main__":
    target = sys.argv[1] if len(sys.argv) > 1 else "all"
    assert target in (*SCENARIOS, "all", "apk")
    data = ROOT / "result.json"
    if target in ("apk", "all"):
        result = release()
    else:
        result = json.loads(data.read_text())
    if target != "apk":
        for scene in SCENARIOS if target == "all" else [target]:
            result[scene] = check(scene)
    data.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    print("VERIFIED", target)
