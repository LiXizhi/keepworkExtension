"""Inspect the transparent, row-major 16 fps work atlases with Pillow.

--record updates the build's digest list only after every present atlas passes.
--complete additionally requires all 900 catalogue entries to be present.
"""
import argparse
import hashlib
import json
from pathlib import Path

from PIL import Image

APP = Path(__file__).resolve().parents[1]
ROOT = APP / "assets/work-scenes"
PINS = APP / "scripts/work-scene-digests.json"


def inspect(path):
    with Image.open(path) as atlas:
        if (atlas.format, atlas.size, atlas.mode, atlas.n_frames) != ("WEBP", (3072, 2048), "RGBA", 1):
            raise ValueError(f"{path}: expected one static 3072 × 2048 RGBA WebP")
        poses = set()
        for index in range(96):
            x, y = (index % 12) * 256, (index // 12) * 256
            frame = atlas.crop((x, y, x + 256, y + 256))
            alpha = frame.getchannel("A")
            histogram = alpha.histogram()
            area = frame.width * frame.height
            if sum(histogram[:9]) < area * .02 or sum(histogram[128:]) < area * .015:
                raise ValueError(f"{path}: frame {index + 1} has no cutout")
            # Composite to ignore invisible RGB when checking uniqueness.
            visible = Image.new("RGB", frame.size, "#e8e4dc")
            visible.paste(frame, mask=alpha)
            poses.add(hashlib.sha256(visible.tobytes()).digest())
        if len(poses) != 96:
            raise ValueError(f"{path}: only {len(poses)} visibly distinct frames")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", action="store_true")
    parser.add_argument("--complete", action="store_true")
    args = parser.parse_args()
    catalog = json.loads((APP / "assets/work-catalog.json").read_text())
    allowed = {f"{role}/{action['id']}.webp" for role, spec in catalog["roles"].items()
               for action in catalog["base"] + catalog["common"] + spec["actions"]}
    pins = json.loads(PINS.read_text())
    actual = {}
    seen = set()
    for path in sorted(ROOT.glob("*/*.webp")):
        key = path.relative_to(ROOT).as_posix()
        if key not in allowed or path.is_symlink() or path.parent.is_symlink():
            raise ValueError(f"Unexpected scene: {key}")
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        if digest in seen:
            raise ValueError(f"Shared artwork between different scenes: {key}")
        seen.add(digest)
        if digest != pins.get(key):
            inspect(path)
        actual[key] = digest
    if args.complete and set(actual) != allowed:
        raise ValueError(f"Missing {len(allowed - set(actual))} catalogue scenes")
    if args.record:
        if set(pins) - set(actual):
            raise ValueError("Previously verified scenes are missing")
        temp = PINS.with_suffix(".tmp")
        temp.write_text(json.dumps(actual, indent=2) + "\n")
        temp.replace(PINS)
    elif pins != actual:
        raise ValueError("Review new artwork and run with --record to pin the inspected bytes")
    print(f"{len(actual)} / {len(allowed)} scenes; {len(actual) * 96} frames")


if __name__ == "__main__":
    main()
