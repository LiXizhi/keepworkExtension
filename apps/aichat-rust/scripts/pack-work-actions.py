"""Pack transparent 4x4 generated sheets named <character>-<group 0..24>.png.

Usage: python scripts/pack-work-actions.py source-directory
Requires Pillow, NumPy and SciPy. Each source row is one four-frame loop.
"""
import argparse
import json
from pathlib import Path

import numpy as np
from PIL import Image
from scipy import ndimage

ROOT = Path(__file__).resolve().parents[1]


def gutters(profile):
    """Locate three low-ink seams close to the nominal grid boundaries."""
    length = len(profile)
    smooth = ndimage.uniform_filter1d(profile.astype(float), 5)
    cuts = [0]
    for i in (1, 2, 3):
        expected = i * length / 4
        padding = int(length * 0.08)
        choices = np.arange(int(expected) - padding, int(expected) + padding)
        cost = smooth[choices] + 0.006 * abs(choices - expected)
        cuts.append(int(choices[np.argmin(cost)]))
    return cuts + [length]


def cutout(tile):
    alpha = np.array(tile.getchannel("A"))
    labels, n = ndimage.label(alpha > 22)
    counts = np.bincount(labels.flatten(), minlength=n + 1)
    counts[0] = 0
    if counts.max() < alpha.size * .03:
        raise ValueError("Missing character in a cell")
    keep = counts > max(14, counts.max() * .001)
    main = labels == counts.argmax()
    # Retain nearby detached accessories, discard neighboring cell fragments.
    near = ndimage.maximum_filter(main, size=max(9, int(min(tile.size) * .22)))
    keep &= np.bincount(labels[near], minlength=n + 1) > 0
    core = keep[labels]
    clean = np.where(ndimage.maximum_filter(core, size=5), alpha, 0).astype("uint8")
    tile.putalpha(Image.fromarray(clean))
    return tile.crop(tile.getbbox())


def pack(source, dest, actions, extension):
    image = Image.open(source).convert("RGBA")
    mask = np.array(image.getchannel("A")) > 48
    if mask.mean() > .96:
        raise ValueError(f"Missing transparent gutters in {source}")
    ys = gutters(mask.sum(axis=1))
    for action, top, bottom in zip(actions, ys, ys[1:]):
        xs = gutters(mask[top:bottom].sum(axis=0))
        frames = [cutout(image.crop((x1, top, x2, bottom))) for x1, x2 in zip(xs, xs[1:])]
        scale = 236 / max(max(frame.size) for frame in frames)
        strip = Image.new("RGBA", (1024, 256))
        for i, frame in enumerate(frames):
            frame = frame.resize(tuple(round(side * scale) for side in frame.size), Image.Resampling.LANCZOS)
            strip.paste(frame, (i * 256 + (256 - frame.width) // 2, 246 - frame.height))
        dest.mkdir(parents=True, exist_ok=True)
        target = dest / f"{action}.{extension}"
        pending = target.with_suffix(".part")
        if extension == "webp":
            strip.save(pending, format="WEBP", quality=93, method=5)
        else:
            strip.save(pending, format="PNG", compress_level=8)
        pending.replace(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--available", action="store_true", help="Pack only sheets present so far")
    args = parser.parse_args()
    catalog = json.loads((ROOT / "assets/work-catalog.json").read_text())
    for character, role in catalog["roles"].items():
        actions = catalog["base"] + catalog["common"] + role["actions"]
        for start in range(0, len(actions), 4):
            source = args.source / f"{character}-{start // 4}.png"
            if source.exists() or not args.available:
                group = [action["id"] for action in actions[start:start + 4]]
                extension = "png" if start < len(catalog["base"]) else "webp"
                pack(source, ROOT / "assets/work-actions" / character, group, extension)
