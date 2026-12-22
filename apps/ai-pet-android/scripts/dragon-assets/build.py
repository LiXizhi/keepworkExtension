"""Rebuild or validate the Android offline animation packs using the local Feiyu sources."""

import argparse
import concurrent.futures
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parents[1] / "cloud/src/main/assets/dragon"
MANIFEST = HERE / "pack.tsv"
FISH_ASSETS = ASSETS.parent / "fish"
FISH_MANIFEST = HERE / "fish-pack.tsv"
FISH_CORE = set("""
    idle_breath idle_look drag_lift click_wave click_happy click_shy listen think
    talk_small talk_big work_busy work_wait work_error work_done sleep_loop
    tap_glass tail_splash whale_bubbles maid_curtsy coding_desk
""".split())
# The source catalog has 200 names. These files are absent from this cut.
MISSING = set("""
    roll_dumpling embarrassed_hide fold_cloth hula_hands flip_pancake
    stir_cup cut_cake flamenco
""".split())
# Opaque backdrop or unintended duplicates in the source animation.
REJECTED = {"work_sort", "summon", "reason_retrace"}
FREQUENT = set("""
    idle_breath idle_look fixhair sleepy listen curious think scratch_head
    work_think talk_small talk_big present_palms point_up count_three
    click_wave click_happy drag_lift sneak_peek shush work_wait work_done
    work_error bow_thanks hand_heart nod_agree shake_no sleep stretch
    work_busy click_tickle click_shy click_angry surprise finger_heart
    high_five proud apologize
""".split())
# Residual chroma at the start of these source videos survives the VP9 matte.
SPILL = {"gaming_tilt", "eat_ramen", "fest_red_packet", "play_cube", "eat_tanghulu",
         "fest_pumpkin_treat", "fest_lantern_wish"}
FPS = 12


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read_source(path, *args):
    # The native FFmpeg VP9 decoder does not decode WebM alpha.
    return ["ffmpeg", "-nostdin", "-hide_banner", "-c:v", "libvpx-vp9",
            "-threads", "2", "-i", str(path), *args]


def crop_for_clip(path):
    # Compute one viewport for the full clip. Re-centering each frame would
    # lose intentional motion. Ignore a detached butterfly in calendar_flip.
    offset = 206 if path.stem == "calendar_flip" else 0
    filters = f"alphaextract,crop={640-offset}:360:{offset}:0,bbox=min_val=23"
    box = read_source(path, "-vf", filters, "-f", "null", "-")
    log = subprocess.run(box, capture_output=True, text=True, check=True).stderr
    rows = re.findall(r"x1:(\d+) x2:(\d+) y1:(\d+) y2:(\d+)", log)
    if not rows:
        raise ValueError(f"Missing foreground in {path.name}")
    data = [tuple(map(int, row)) for row in rows]
    left, right, head, foot = data[0]
    x1, x2 = min(d[0] for d in data), max(d[1] for d in data)
    y1, y2 = min(d[2] for d in data), max(d[3] for d in data)
    # Fit all motion with an 8 px margin. For normal standing poses, target
    # 85% body height and a common baseline at 93% of the canvas height.
    size = max(round((foot - head + 1) / .85), x2 - x1 + 17, y2 - y1 + 17)
    x = offset + max(x2 + 9 - size, min(x1 - 8, round((left + right + 1 - size) / 2)))
    y = max(y2 + 9 - size, min(y1 - 8, round(foot + 1 - size * .93)))
    if not (0 <= x <= 640 - size and -140 <= y <= 500 - size):
        raise ValueError(f"{path.name} has an invalid viewport {(x, y, size)}")
    return x, y, size


def convert(root, action, binary, out, fish):
    key = action["id"]
    folder = root / "runs" / ("dafeiyu" if fish else "gpt")
    path = folder / f"webm/{key}.webm"
    source_hash = sha(path)
    qc = folder / f"qc/{key}.json"
    if fish and not qc.is_file():
        raise ValueError(f"Missing QC for {key}")
    if qc.exists() and json.loads(qc.read_text())["sha256"] != source_hash:
        raise ValueError(f"{key} does not match source QC file")
    x, y, size = crop_for_clip(path)
    side, quality = (192, 64) if key in FREQUENT else (176, 51)
    if fish:
        side, quality = (224, 69) if key in FISH_CORE else (192, 60)
    final = out / (key + ".webp")
    filters = (f"fps={FPS},format=rgba,pad=640:640:0:140:color=black@0,"
               f"crop={size}:{size}:{x}:{y+140}")
    decode = read_source(path, "-v", "error", "-filter_threads", "1", "-vf",
                         filters, "-an", "-threads", "1", "-f", "rawvideo", "-")
    encode = [str(binary), str(size), str(side), str(quality), str(FPS), str(final)]
    if fish and key in SPILL:
        encode.append("lantern" if key == "fest_lantern_wish" else "green")
    with subprocess.Popen(decode, stdout=subprocess.PIPE) as ffmpeg:
        process = subprocess.run(encode, stdin=ffmpeg.stdout, stdout=subprocess.PIPE)
        ffmpeg.stdout.close()
        if ffmpeg.wait() or process.returncode:
            raise RuntimeError(f"Conversion failed for {key}")
    info = json.loads(process.stdout)
    return dict(id=key, zh=action["zh"], pool=action["pool"], side=side,
                crop=f"{x},{y},{size}", frames=info["frames"],
                durationMs=info["durationMs"], bytes=final.stat().st_size,
                sha256=sha(final), sourceSHA256=source_hash)


def verify(directory, manifest, fish=False):
    with manifest.open(encoding="utf-8", newline="") as data:
        rows = list(csv.DictReader(data, delimiter="\t"))
    actual = {path.stem for path in directory.glob("*.webp")}
    ids = {row["id"] for row in rows}
    required = FISH_CORE if fish else FREQUENT
    if ids != actual or len(ids) != len(rows) or not required <= ids:
        raise ValueError(f"Unexpected assets or duplicates: {sorted(ids ^ actual)}")
    if fish:
        if len(ids) != 75:
            raise ValueError("Expected the 75 dafeiyu sources")
    elif len(ids) != 189 or ids & (MISSING | REJECTED):
        raise ValueError("Expected the 189 reviewed sources")
    if directory.resolve() == ASSETS.resolve() or fish:
        catalog = ASSETS.parent / ("fish-catalog.tsv" if fish else "dragon-catalog.tsv")
        keys = [line.split("\t")[0] for line in catalog.read_text(encoding="utf-8").splitlines()]
        if len(keys) != len(ids) or set(keys) != ids:
            raise ValueError("Android catalog does not match the WebP files")
    if len({row["sha256"] for row in rows}) != len(ids):
        raise ValueError("Duplicate WebP content")
    total = 0
    for row in rows:
        path = directory / (row["id"] + ".webp")
        if sha(path) != row["sha256"] or path.stat().st_size != int(row["bytes"]):
            raise ValueError(f"Changed or damaged animation: {path.name}")
        total += path.stat().st_size
    if total > 45 * 1024**2:
        raise ValueError("Asset size exceeds the 45 MiB pilot budget")
    print(f"{len(rows)} clips / {total:,} bytes / {total/1024**2:.2f} MiB")


def rebuild(args):
    root = args.source
    if args.fish:
        folder = root / "runs/dafeiyu"
        selected = {line.split("\t")[0] for line in
                    (ASSETS.parent / "fish-catalog.tsv").read_text(encoding="utf-8").splitlines()}
        actions = json.loads((folder / "prompts-extra.json").read_text())["actions"]
        states = json.loads((folder / "state.json").read_text())["actions"]
        items = [a for a in actions if a["id"] in selected and states[a["id"]]["status"] == "encoded"]
        count = 75
    else:
        actions = json.loads((root / "characters/gpt/actions.json").read_text())
        items = [a for a in actions if a["id"] not in MISSING | REJECTED]
        count = 189
    items.sort(key=lambda a: a["id"])
    if len(items) != count or any(not re.fullmatch("[a-z0-9_]+", a["id"]) for a in items):
        raise ValueError("Unexpected action catalog")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    # Stage all output before replacing anything in the requested directory.
    with tempfile.TemporaryDirectory(dir=args.out.parent) as temp:
        work = Path(temp)
        binary = work / "transcode"
        flags = []
        if args.libwebp:
            flags = [f"-I{args.libwebp/'include'}", f"-L{args.libwebp/'lib'}"]
        subprocess.run([os.environ.get("CC", "cc"), "-std=c11", "-O3", "-Wall",
                        "-Wextra", *flags, str(HERE / "transcode.c"), "-o", str(binary),
                        "-lwebpmux", "-lwebpdemux", "-lwebp"], check=True)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
            futures = [pool.submit(convert, root, a, binary, work, args.fish) for a in items]
            records = [f.result() for f in futures]
        manifest = work / "pack.tsv"
        with manifest.open("w", encoding="utf-8", newline="") as file:
            writer = csv.DictWriter(file, fieldnames=list(records[0]),
                                    delimiter="\t", lineterminator="\n")
            writer.writeheader()
            writer.writerows(records)
        verify(work, manifest, args.fish)
        extra = {p.stem for p in args.out.glob("*.webp")} - {r["id"] for r in records}
        if extra:
            raise ValueError(f"Destination has stale animations: {sorted(extra)}")
        args.out.mkdir(parents=True, exist_ok=True)
        args.manifest.parent.mkdir(parents=True, exist_ok=True)
        for path in work.glob("*.webp"):
            path.replace(args.out / path.name)
        args.manifest.write_bytes(manifest.read_bytes())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--source", type=Path, help="Path to Feiyu/productions/ai-pets-200")
    mode.add_argument("--verify", action="store_true", help="Check existing WebP hashes only")
    parser.add_argument("--libwebp", type=Path, help="Optional prefix for WebP headers and libraries")
    parser.add_argument("--fish", action="store_true", help="Use the dafeiyu character and catalog")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--workers", type=int, default=3)
    args = parser.parse_args()
    args.out = args.out or (FISH_ASSETS if args.fish else ASSETS)
    args.manifest = args.manifest or (FISH_MANIFEST if args.fish else MANIFEST)
    if args.verify:
        verify(args.out, args.manifest, args.fish)
    else:
        rebuild(args)


if __name__ == "__main__":
    main()
