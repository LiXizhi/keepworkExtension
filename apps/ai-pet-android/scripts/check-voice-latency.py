#!/usr/bin/env python3
"""Recompute a silence-only click-to-first-write ledger without touching a device."""
import argparse
import csv
import hashlib
import io
import math
import re
from collections import Counter
from datetime import datetime
from pathlib import Path
from statistics import median

ARCHIVE = Path(__file__).resolve().parents[1] / "docs" / "voice-startup-20261215.csv"
ARCHIVE_SHA = "49b45dd4400f2fb6e40643359270e38a613b0f0af8c0b5da624263f5ec9caa8b"
VERSION = "0.2.232-silence"
EXPERIMENT = "0.2.231-silence"
RETEST = "0.2.239-voice-silence"
RETEST_ARCHIVE = ARCHIVE.with_name("voice-startup-0.2.239.csv")
RETEST_SHA = "a194082adce5acb6f170a00aebe473e7b2082315d520927496ed71a0bb9bf400"
VERIFIED = {VERSION: ARCHIVE_SHA, EXPERIMENT: ARCHIVE_SHA, RETEST: RETEST_SHA}
COLD, DOCK = "应用冷启动", "悬浮入口"
TARGETS = {COLD: 500, DOCK: 200}
WARM = ("warm-ready warm-pending warm-expired warm-network warm-ineligible "
        "warm-rejected warm-failed warm-empty").split()
STAGES = ("call-dispatch foreground-ready ticket-engine ticket-https ticket-post ticket-written "
          "ticket-response ticket-parsed ws-warm-hit ws-replace "
          "ws-upgrade-start ws-upgrade-done gateway-ready gateway-dispatch create-written "
          "session-created session-updated player-ready mic-prepare mic-prepared mic-activate").split()
EXTRA = STAGES + ["ticket-stream"] + WARM + [
    "ws-tls-start", "ws-upgrade-written", "ws-upgrade-status", "player-prepare"]


def quantiles(values):
    values = sorted(values)
    return median(values), values[math.ceil(len(values) * 0.95) - 1]


def meets(times, budget):
    if len(times) < 30:
        return False
    p50, p95 = quantiles(times)
    return p50 <= budget and p95 <= 1000


def optional_diagnostics(row):
    # A malformed optional stage only invalidates its own diagnostic. Retain
    # the attempt, the original timings, and the independent diagnostic.
    def ordered(*keys):
        times = [int(row[k]) for k in keys if row.get(k) not in ("", None)]
        return times == sorted(times)

    def stage(name, *chains):
        if row.get(name) in ("", None):
            return
        try:
            row[name] = int(row[name])
            if not 0 <= row[name] <= row["qa-ended"] or not all(ordered(*chain.split()) for chain in chains):
                raise ValueError
        except ValueError:
            row[name] = ""
            row.setdefault("_warnings", []).append(name)

    stage("ticket-stream", "ticket-start ticket-engine ticket-https ticket-post ticket-stream "
          "ticket-written ticket-response ticket-parsed ticket-ready qa-ended")
    stage("ws-tls-start", "ws-tcp ws-tls-start ws-tls")
    stage("player-prepare", "ticket-ready player-prepare player-ready")
    # Keep the other half of Upgrade if just one new timestamp is malformed.
    # Ticket and TLS can finish in either order before the Upgrade.
    for name in ("ws-upgrade-written", "ws-upgrade-status"):
        stage(name, f"ticket-ready {name}", f"ws-tls ws-warm-hit ws-upgrade-start {name} ws-upgrade-done socket-open")
    if not ordered("ws-upgrade-written", "ws-upgrade-status"):
        row["ws-upgrade-written"] = row["ws-upgrade-status"] = ""
        row.setdefault("_warnings", []).append("ws-upgrade-written after ws-upgrade-status")

    # Attach runs alongside the ticket request. A ready/pending candidate
    # can still expire, be replaced or go unused before Upgrade.
    warm = [name for name in WARM if row.get(name) not in ("", None)]
    if warm:
        name = warm[0]
        try:
            row[name] = int(row[name])
            hit = row.get("ws-warm-hit") not in ("", None)
            if (len(warm) != 1 or not ordered("ticket-start", name, "ws-warm-hit", "qa-ended")
                    or (hit and name not in ("warm-ready", "warm-pending"))):
                raise ValueError
        except ValueError:
            for key in warm:
                row[key] = ""
            row.setdefault("_warnings", []).append("warm state")
    return row


def validate(raw):
    row = raw.copy()
    row.pop("_warnings", None)
    if any(row.get(k) for k in ("qa-synthetic-input", "capture-signal", "user-final",
                                "assistant-final", "playback-frame")):
        raise ValueError("unexpected audio or synthetic fixture marker")
    if row["status"] == "invalid":
        if not row["exclusion"].strip():
            raise ValueError("missing exclusion reason")
        return row
    if row["exclusion"] or row["verified_released_at_poll"] != "True":
        raise ValueError("ambiguous exclusion or release")
    if row["status"] not in ("ok", "failure", "timeout"):
        raise ValueError("unknown status")

    def ordered(keys):
        previous = 0
        for key in keys.split():
            row[key] = int(raw[key])
            if row[key] < previous:
                raise ValueError(f"out of order: {key}")
            previous = row[key]

    ordered("ticket-start qa-only qa-ended")
    if row["status"] != "ok":
        if row["uplink-frame"] or row["qa-silence"]:
            raise ValueError("failure with a recorded first write")
        if row["capture-frame"] or row["qa-erased"]:
            ordered("ticket-ready mic-start capture-frame qa-erased qa-ended")
        return optional_diagnostics(row)
    if any(row.get(k) for k in ("ticket-failed", "ticket-timeout", "mic-timeout", "startup-timeout")):
        raise ValueError("failure marker in successful trial")
    ordered("ticket-start ticket-ready mic-start capture-frame qa-erased uplink-frame qa-silence qa-ended")
    ordered("ticket-ready socket-open session-ready audio-ready uplink-frame")
    # Prewarmed DNS/TCP/TLS may complete before ticket-start, even before the tap.
    ordered("ws-dns ws-tcp ws-tls socket-open")
    for name in STAGES:
        if raw.get(name):
            ordered(name + " qa-ended")
    if raw.get("ws-warm-hit") and raw.get("ws-replace"):
        raise ValueError("cannot consume and replace the same preconnection")
    if raw.get("ticket-engine") and raw.get("ticket-https"):
        raise ValueError("multiple transports for a single ticket request")
    # Each chain is causal. Do not serialize network callbacks with UI dispatch,
    # or playback preparation with the independently arriving session.
    if raw.get("ws-replace"):
        ordered("ticket-ready ws-replace ws-dns")
    for chain in ("call-dispatch foreground-ready ticket-start ticket-engine ticket-https ticket-post "
                  "ticket-written ticket-response ticket-parsed ticket-ready",
                  "ticket-ready mic-prepare mic-prepared mic-activate mic-start",
                  "ticket-ready ws-warm-hit ws-upgrade-start socket-open",
                  "ws-tls ws-warm-hit ws-upgrade-start ws-upgrade-done socket-open",
                  "ws-upgrade-done gateway-ready gateway-dispatch session-ready",
                  "socket-open gateway-dispatch session-ready", "ticket-ready player-ready"):
        ordered(" ".join(name for name in chain.split() if raw.get(name)))
    return optional_diagnostics(row)


def read_ledger(data, version):
    if not version.endswith("-silence"):
        raise ValueError("expected a silence-only build")
    reader = csv.DictReader(io.StringIO(data.decode("utf-8-sig")), strict=True)
    if not reader.fieldnames or len(set(reader.fieldnames)) != len(reader.fieldnames):
        raise ValueError("missing or duplicate header")
    groups = {path: [] for path in TARGETS}
    times, apks = set(), set()
    for line, raw in enumerate(reader, 2):
        if raw["version"] != version:
            continue
        try:
            if None in raw or None in raw.values():
                raise ValueError("unexpected field count")
            path = raw["path"]
            if version == EXPERIMENT and path == "首版冷启动":
                path = COLD
            if path not in groups or not re.fullmatch("[0-9a-f]{64}", raw["sha256"]):
                raise ValueError("unexpected path or APK digest")
            stamp = datetime.fromisoformat(raw["time_jst"])
            if stamp in times:
                raise ValueError("duplicate trial timestamp")
            times.add(stamp)
            apks.add(raw["sha256"])
            groups[path].append(validate(raw))
        except ValueError as error:
            raise ValueError(f"line {line}: {error}") from error
    if len(apks) != 1:
        raise ValueError("missing version or mixed APK digests")
    return groups


def segments(r):
    join = max(r["ticket-ready"], r["ws-tls"])
    return dict(r, join=join, parallel=join - r["ticket-start"],
                ticket=r["ticket-ready"] - r["ticket-start"],
                tcp=r["ws-tcp"] - r["ws-dns"], tls=r["ws-tls"] - r["ws-tcp"],
                upgrade=r["socket-open"] - join,
                session=r["session-ready"] - r["socket-open"],
                audio=r["audio-ready"] - r["session-ready"],
                write=r["uplink-frame"] - r["audio-ready"],
                post=r["uplink-frame"] - join,
                upgrade_and_session=r["session-ready"] - join,
                admitted_to_mic=r["mic-start"] - r["ticket-ready"],
                mic_overlap=max(0, r["mic-start"] - join),
                admitted_to_capture=r["capture-frame"] - r["ticket-ready"],
                # Arithmetic only. Set the TLS branch delay beyond the ticket
                # to zero and hold all downstream durations constant.
                without_tls_wait=r["uplink-frame"] - (join - r["ticket-ready"]))


def diagnostics(row):
    join = max(row["ticket-ready"], row["ws-tls"])
    result = {"write-after-both": row["uplink-frame"] - max(row["audio-ready"], row["qa-erased"])}
    # The Rust core accepts the first created or updated event. Later updates
    # belong to the live session and cannot be a start acknowledgement.
    arrivals = [row[k] for k in ("session-created", "session-updated")
                if isinstance(row.get(k), int) and row[k] <= row["session-ready"]]
    row = dict(row, acknowledgement=min(arrivals, default=None))
    for name, start, end in (
        ("service-promotion", "call-dispatch", "foreground-ready"),
        ("before-ticket", "foreground-ready", "ticket-start"),
        ("ticket-preparation", "ticket-start", "ticket-post"),
        ("ticket-http", "ticket-post", "ticket-response"),
        ("ticket-submit", "ticket-post", "ticket-written"),
        # These are API boundaries. A buffered implementation may send data
        # later, so neither duration is evidence of server receipt.
        ("ticket-open-stream", "ticket-post", "ticket-stream"),
        ("ticket-write-close", "ticket-stream", "ticket-written"),
        ("ticket-await-response", "ticket-written", "ticket-response"),
        ("ticket-read-parse", "ticket-response", "ticket-parsed"),
        ("ticket-main-queue", "ticket-parsed", "ticket-ready"),
        ("ticket-body-and-dispatch", "ticket-response", "ticket-ready"),
        ("replacement-to-tls", "ws-replace", "ws-tls"),
        # Only a winning standby TCP connection reports a separate TLS start.
        ("tls-standby", "ws-tcp", "ws-tls-start"),
        ("tls-handshake", "ws-tls-start", "ws-tls"),
        ("upgrade-io", "ws-upgrade-start", "ws-upgrade-done"),
        ("upgrade-write", "ws-upgrade-start", "ws-upgrade-written"),
        ("upgrade-await-status", "ws-upgrade-written", "ws-upgrade-status"),
        ("upgrade-headers", "ws-upgrade-status", "ws-upgrade-done"),
        ("upgrade-queue", "ws-upgrade-done", "socket-open"),
        ("gateway-wait", "ws-upgrade-done", "gateway-ready"),
        ("gateway-queue", "gateway-ready", "gateway-dispatch"),
        ("create-dispatch", "gateway-dispatch", "create-written"),
        ("session-reply", "create-written", "acknowledgement"),
        ("session-dispatch", "acknowledgement", "session-ready"),
        ("mic-allocation", "mic-prepare", "mic-prepared"),
        ("mic-dispatch", "mic-prepared", "mic-activate"),
        ("mic-starting", "mic-activate", "mic-start"),
        ("player-dispatch", "ticket-ready", "player-prepare"),
        ("player-initialize", "player-prepare", "player-ready"),
    ):
        # A server may initialize the session itself. Only compare recorded
        # endpoints in sequence, never fill in missing intervals with zero.
        if isinstance(row.get(start), int) and isinstance(row.get(end), int) and row[end] >= row[start]:
            result[name] = row[end] - row[start]
    if isinstance(row.get("ws-upgrade-start"), int):
        result["before-upgrade"] = row["ws-upgrade-start"] - join
    if isinstance(row.get("player-ready"), int):
        result["player-after-session"] = max(0, row["player-ready"] - row["session-ready"])
    return result


def attempts(rows):
    # Preserve all valid attempts in the denominator. A missing write misses
    # every finite deadline; never substitute the time of failure.
    return [r["uplink-frame"] if r["status"] == "ok" else math.inf
            for r in rows if r["status"] != "invalid"]


def warm_counts(rows):
    counts = {}
    for row in rows:
        if row["status"] == "invalid":
            continue
        name = next((k for k in WARM if isinstance(row.get(k), int)), None)
        if name:
            outcome = next((k for k in ("ws-warm-hit", "ws-replace")
                            if row.get(k) not in (None, "")), "neither")
            counts.setdefault(name, Counter())[outcome] += 1
    return counts


def report(path, rows):
    status = Counter(r["status"] for r in rows)
    completed = [segments(r) for r in rows if r["status"] == "ok"]
    times = attempts(rows)
    print(f"\n{path}  ok={len(completed)}/{len(times)}  failed={status['failure']}  "
          f"timeout={status['timeout']}  excluded={status['invalid']}")
    for r in rows:
        if r["status"] != "ok":
            print(r["time_jst"], r["status"], r["exclusion"])
        if r.get("_warnings"):
            print(r["time_jst"], "WARNING: ignoring malformed diagnostics, attempt retained:",
                  ", ".join(r["_warnings"]))
    warm_attempts = warm_counts(rows)
    if warm_attempts:
        seen = sum(sum(counts.values()) for counts in warm_attempts.values())
        print(f"Warm state at attach, recorded on {seen}/{len(times)} attempts (including failures)")
        for name, counts in sorted(warm_attempts.items()):
            print(name, "ws-warm-hit / ws-replace / neither",
                  counts["ws-warm-hit"], counts["ws-replace"], counts["neither"])
    if not completed:
        return False
    print("Successful trials, ms              P50        P95")
    for key in ("ticket-start", "ticket", "ticket-ready", "ws-dns", "tcp", "tls", "ws-tls",
                "parallel", "join", "upgrade", "session", "upgrade_and_session",
                "audio", "write", "post", "admitted_to_mic", "mic_overlap", "admitted_to_capture", "capture-frame",
                "uplink-frame"):
        p50, p95 = quantiles(r[key] for r in completed)
        print(f"{key:28} {p50:9g} {p95:10g}")
    last = Counter("ticket" if r["ticket-ready"] > r["ws-tls"] else
                   "tls" if r["ticket-ready"] < r["ws-tls"] else "tie" for r in completed)
    print("Last branch", dict(last))
    if any(isinstance(r.get(k), int) for r in completed for k in EXTRA):
        for name in ("ticket-engine", "ticket-https"):
            values = [r["ticket"] for r in completed if isinstance(r.get(name), int)]
            if values:
                print(name, "successful ticket ms (P50, P95)", quantiles(values), "n =", len(values))
        warm = [r for r in completed if isinstance(r.get("ws-warm-hit"), int)]
        print("Successful trials with warm handover (TLS at 0 ms / later) and replacement",
              sum(r["ws-tls"] == 0 for r in warm), sum(r["ws-tls"] > 0 for r in warm),
              sum(isinstance(r.get("ws-replace"), int) for r in completed))
        details = [diagnostics(r) for r in completed]
        print("Overlapping intervals, ms          P50        P95    n")
        for key in sorted(set().union(*details)):
            values = [detail[key] for detail in details if key in detail]
            p50, p95 = quantiles(values)
            print(f"{key:28} {p50:9g} {p95:10g} {len(values):4}")
    print("Arithmetic only, removing TLS wait beyond ticket, ms (P50, P95)",
          quantiles(r["without_tls_wait"] for r in completed))
    print("Slower than 3000 ms")
    keys = "ticket-start ticket ws-dns tcp tls join upgrade session audio write capture-frame uplink-frame".split()
    print("JST", *keys, sep="\t")
    for r in completed:
        if r["uplink-frame"] > 3000:
            print(r["time_jst"], *(r[k] for k in keys), sep="\t")
    p50, p95 = quantiles(times)
    passed = meets(times, TARGETS[path])
    print(f"All attempts  P50={p50:g}/{TARGETS[path]}  P95={p95:g}/1000  "
          f"within 1 s={sum(t <= 1000 for t in times)}/{len(times)}  numeric criteria met={passed}")
    return passed


def self_test():
    retest = RETEST_ARCHIVE.read_bytes()
    assert hashlib.sha256(retest).hexdigest() == VERIFIED[RETEST]
    retry = read_ledger(retest, RETEST)
    for path, n, p50, missing in ((COLD, 30, 6073.5, 5), (DOCK, 32, 3836, 2)):
        values = attempts(retry[path])
        assert len(retry[path]) == n and len(values) == 30
        assert values.count(math.inf) == missing and quantiles(values) == (p50, math.inf)
        assert min(values) > 1000 and not meets(values, TARGETS[path])
        assert not warm_counts(retry[path])  # Missing instrumentation is not a miss.
    data = ARCHIVE.read_bytes()
    assert hashlib.sha256(data).hexdigest() == ARCHIVE_SHA
    rows = read_ledger(data, VERSION)
    experiment = attempts(read_ledger(data, EXPERIMENT)[COLD])
    assert len(experiment) == 30 and experiment.count(math.inf) == 6
    assert quantiles(experiment)[1] == math.inf
    cold = [r for r in rows[COLD] if r["status"] == "ok"]
    dock = [r for r in rows[DOCK] if r["status"] == "ok"]
    assert [len(rows[COLD]), len(rows[DOCK])] == [30, 31]
    assert len(attempts(rows[DOCK])) == len(attempts(rows[COLD])) == 30
    assert quantiles([r["uplink-frame"] for r in cold]) == (1969.5, 4310)
    assert quantiles([r["uplink-frame"] for r in dock]) == (1663.5, 4668)
    assert [sum(r["uplink-frame"] > 3000 for r in group) for group in (cold, dock)] == [5, 4]
    for row in cold + dock:
        parts = segments(row)
        path = ("ticket-start", "parallel", "upgrade", "session", "audio", "write")
        assert sum(parts[k] for k in path) == row["uplink-frame"]
    assert quantiles(segments(r)["without_tls_wait"] for r in cold) == (1702.5, 3068)
    assert quantiles(segments(r)["without_tls_wait"] for r in dock) == (966, 3868)
    assert quantiles(segments(r)["upgrade_and_session"] for r in cold) == (347.5, 1080)
    assert quantiles(segments(r)["upgrade_and_session"] for r in dock) == (339, 1698)
    assert segments(cold[9])["parallel"] == 4085
    assert segments(dock[2])["parallel"] == 4127
    assert segments(dock[8])["upgrade"] == 2742
    assert meets([200] * 28 + [1000, 1001], 200)
    assert not meets([200] * 28 + [1001, 1001], 200)
    assert not meets([200] * 28 + [1001, math.inf], 200)
    assert not meets([200] * 29, 200)
    assert not meets([200] * 15 + [201] * 15, 200)
    assert not meets([500] * 15 + [501] * 15, 500)
    raw = next(csv.DictReader(data.decode("utf-8-sig").splitlines()))
    warm = dict(raw, **{"ws-dns": "0", "ws-tcp": "0", "ws-tls": "0"})
    assert segments(validate(warm))["join"] == int(raw["ticket-ready"])
    # A network callback can arrive before the main thread processes socket-open.
    trace = dict(warm, **{
        "call-dispatch": "8", "foreground-ready": "41", "ticket-post": "360",
        "ticket-response": "1850", "ws-warm-hit": "1880", "ws-replace": "",
        "ws-upgrade-start": "1881", "ws-upgrade-done": "2000",
        "gateway-ready": "2002", "gateway-dispatch": "2600",
        "create-written": "2610", "session-created": "2880", "player-ready": "2200",
    })
    detail = diagnostics(validate(trace))
    assert detail["ticket-http"] == 1490 and detail["upgrade-io"] == 119
    assert detail["gateway-queue"] == 598 and detail["session-reply"] == 270
    assert detail["upgrade-queue"] == 584 and detail["player-after-session"] == 0
    assert detail["write-after-both"] == 6
    http = diagnostics(validate({**trace, "ticket-engine": "356", "ticket-written": "410",
                                 "ticket-parsed": "1860"}))
    assert http["ticket-submit"] == 50 and http["ticket-await-response"] == 1440
    assert http["ticket-read-parse"] == 10 and http["ticket-main-queue"] == 19
    assert "ticket-open-stream" not in http and "ticket-write-close" not in http
    streamed = validate({**trace, "ticket-stream": "405", "ticket-written": "410", "warm-ready": "400"})
    detail = diagnostics(streamed)
    assert detail["ticket-open-stream"] == 45 and detail["ticket-write-close"] == 5
    assert detail["ticket-submit"] == 50 and detail["ticket-await-response"] == 1440
    assert attempts([streamed]) == attempts([validate(trace)])
    parallel = dict(trace, **{"mic-prepare": "1888", "mic-prepared": "1950", "mic-activate": "1969",
                               "session-updated": "2870", "session-created": ""})
    detail = diagnostics(validate(parallel))
    assert detail["mic-allocation"] == 62 and detail["mic-dispatch"] == 19 and detail["mic-starting"] == 9
    assert detail["session-reply"] == 260 and detail["session-dispatch"] == 21
    both = dict(trace, **{"session-updated": "2900"})
    assert diagnostics(validate(both))["session-reply"] == 270
    assert quantiles(segments(r)["admitted_to_mic"] for r in cold) == (85.5, 104)
    assert quantiles(segments(r)["admitted_to_mic"] for r in dock) == (95, 166)
    assert [sum(segments(r)["mic_overlap"] > 0 for r in group) for group in (cold, dock)] == [20, 3]
    fallback = dict(trace, **{"ws-warm-hit": "", "ws-replace": "1881", "ws-dns": "1881",
                             "ws-tcp": "1882", "ws-tls": "1898", "ws-upgrade-start": "1900",
                             "session-created": "", "create-written": ""})
    detail = diagnostics(validate(fallback))
    assert "session-reply" not in detail and detail["replacement-to-tls"] == 17
    assert attempts([validate(fallback)]) == [int(raw["uplink-frame"])]
    split = {**fallback, "ws-tls-start": "1892", "ws-upgrade-written": "1903",
             "ws-upgrade-status": "1992", "player-prepare": "1890"}
    expected = {"tls-standby": 10, "tls-handshake": 6, "upgrade-write": 3,
                "upgrade-await-status": 89, "upgrade-headers": 8,
                "player-dispatch": 11, "player-initialize": 310}
    assert expected.keys().isdisjoint(detail)
    assert expected.items() <= diagnostics(validate(split)).items()
    # A zero timestamp can be genuine when a candidate connected before the tap.
    assert diagnostics(validate({**trace, "ws-tls-start": "0"}))["tls-standby"] == 0
    late = validate({**split, "player-prepare": "2893", "player-ready": "2990"})
    assert diagnostics(late)["player-initialize"] == 97
    for missing, retained in (("ws-upgrade-written", "upgrade-headers"),
                              ("ws-upgrade-status", "upgrade-write")):
        detail = diagnostics(validate({**split, missing: ""}))
        assert "upgrade-await-status" not in detail and detail[retained] == expected[retained]
    for name, bad in (("ws-tls-start", "1881"), ("ws-tls-start", "1899"),
                      ("ws-upgrade-written", "1899"), ("ws-upgrade-status", "2001"),
                      ("ws-upgrade-status", "bad"), ("player-prepare", "1878"),
                      ("player-prepare", "2201")):
        warned = validate({**split, name: bad})
        assert warned["_warnings"] == [name] and warned[name] == ""
        assert attempts([warned]) == attempts([validate(fallback)])
        assert diagnostics(warned) == diagnostics(validate({**split, name: ""}))
    reversed_upgrade = validate({**split, "ws-upgrade-status": "1902"})
    assert reversed_upgrade["_warnings"] and attempts([reversed_upgrade]) == attempts([validate(fallback)])
    assert "upgrade-await-status" not in diagnostics(reversed_upgrade)
    assert diagnostics(reversed_upgrade)["upgrade-io"] == 100
    misses = [validate({**trace, "ws-warm-hit": "", name: "376"})
              for name in WARM if name not in ("warm-ready", "warm-pending")]
    replaced = validate({**fallback, "warm-pending": "352"})
    timeout = validate({**raw, "status": "timeout", "uplink-frame": "", "qa-silence": "",
                        "warm-ready": "354", "ticket-stream": "380"})
    invalid = validate({**raw, "status": "invalid", "exclusion": "missed tap", "warm-ready": "355"})
    sample = [streamed, replaced, timeout, invalid, validate(trace)] + misses
    counts = warm_counts(sample)
    assert counts["warm-ready"] == {"ws-warm-hit": 1, "neither": 1}
    assert counts["warm-pending"] == {"ws-replace": 1}
    assert all(counts[k] == {"neither": 1} for k in WARM if k not in ("warm-ready", "warm-pending"))
    assert not warm_counts([validate(trace), invalid])
    assert len(attempts(sample)) == len(sample) - 1 and attempts(sample).count(math.inf) == 1
    for change in ({"ticket-stream": "359"}, {"ticket-stream": "411", "ticket-written": "410"},
                   {"ticket-stream": "bad"}, {"warm-pending": "1881"}, {"warm-ready": "348"},
                   {"warm-expired": "350"}, {"warm-ready": "377", "warm-pending": "377"},
                   {"warm-rejected": "355", "ticket-stream": "-1"}):
        warned = validate({**trace, **change})
        assert warned["_warnings"] and not warm_counts([warned])
        assert "ticket-open-stream" not in diagnostics(warned)
        assert attempts([warned]) == attempts([streamed])
    partial = validate({**trace, "warm-ready": "352", "ticket-stream": "300"})
    assert partial["_warnings"] == ["ticket-stream"] and warm_counts([partial])["warm-ready"]["ws-warm-hit"] == 1
    partial = validate({**trace, "warm-ready": "bad", "ticket-stream": "376"})
    assert partial["_warnings"] == ["warm state"] and diagnostics(partial)["ticket-open-stream"] == 16
    for change in ({"ws-upgrade-start": "1820"}, {"gateway-dispatch": "1999"},
                   {"ws-replace": "1879"}, {"ticket-post": "1851"}, {"player-ready": "-1"},
                   {"mic-prepare": "1000"}, {"mic-prepared": "2000"}, {"mic-activate": "1979"},
                   {"ticket-written": "1851"}, {"ticket-parsed": "1849"},
                   {"ticket-engine": "356", "ticket-https": "358"}):
        try:
            validate({**trace, **change})
        except ValueError:
            continue
        raise AssertionError(change)
    for change in ({"qa-erased": ""}, {"ws-tls": "9999"}, {"qa-synthetic-input": "0"},
                   {"qa-silence": ""}, {"verified_released_at_poll": "False"}, {"status": "invalid"}):
        try:
            validate({**raw, **change})
        except ValueError:
            continue
        raise AssertionError(change)
    print("PASS historical stages, ticket stream, standby TLS, Upgrade I/O, parallel player, warm handover and replacement, "
          "invalid rows, failure and thresholds")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path, nargs="?", help="defaults to the selected version's archived ledger")
    parser.add_argument("--version", default=VERSION)
    parser.add_argument("--check", action="store_true", help="fail on missed thresholds or unverified data")
    parser.add_argument("--self-test", action="store_true", help="offline regression tests")
    args = parser.parse_args()
    if args.self_test:
        if not __debug__ or args.check:
            parser.error("run --self-test separately without -O")
        self_test()
        return 0
    try:
        archive = RETEST_ARCHIVE if args.version == RETEST else ARCHIVE
        data = (args.csv or archive).read_bytes()
        groups = read_ledger(data, args.version)
    except (KeyError, OSError, ValueError, csv.Error) as error:
        parser.error(str(error))
    digest = hashlib.sha256(data).hexdigest()
    verified = digest == VERIFIED.get(args.version)
    print("Archived silence-only measurements" if verified else
          "UNVERIFIED INPUT — diagnostic arithmetic only, ineligible for device validation")
    print(args.version, "CSV SHA-256", digest)
    passed = [report(path, rows) for path, rows in groups.items()]
    return int(args.check and not (verified and all(passed)))


if __name__ == "__main__":
    raise SystemExit(main())
