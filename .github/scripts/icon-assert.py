#!/usr/bin/env python3
"""Pixel asserts for the icon/object pack (ci-icons).

Stdlib only. PNG decoding goes through ffmpeg rawvideo pipes (the
ci-video precedent -- no PIL); PNG header facts (size, colour type)
are parsed from the IHDR chunk directly, because ffmpeg rgb24 would
hide whether an alpha channel exists.

Contract under test: every standalone .pf in examples/icons (22) and
examples/objects (14) -- each file is an individual original design,
no shared library -- rendered by the workflow at its declared scene
resolution, plus a 64x64 render of every icon and a second render of
status-check for determinism. Declared resolution/background are read
from each .pf here, never overridden.

ALPHA HONESTY: transparent-background export is NOT supported by the
engine today (audit 23-icon-audit.md section 4: opaque RGB scene
background, RGB8 encoders, no alpha plane). So this script asserts
the opposite of transparency: PNG colour type 2 (RGB, no alpha
channel) and, for cutout designs, corners equal to the declared
opaque background colour. If colour type 6 (RGBA) ever appears, the
assert fails loudly and a human flips these asserts to
corner-alpha == 0 -- it must never silently pass as "transparent".

Cutout vs full-bleed: corner/coverage/bbox asserts are cutout
asserts (artwork on a declared background). The five landscape
object scenes (1280x720 gradient fields: data-highway,
earth-horizon, fiber-trails, server-corridor, water-ribbon) and the
glitch icon (full-frame gradient + scanlines) are full-bleed by
design -- their corners are gradient, not background, and coverage
is ~100%. For those, corner/coverage/bbox are recorded in
asserts.json but not asserted; meaningful-image, size, alpha-honesty
and distinctness still are. This split is a design decision of this
seat, flagged for the parent: applying cutout asserts to full-bleed
scenes would fail correct renders.

Usage: icon-assert.py <output/icons dir> [examples dir]
  expects: icons/*.png, objects/*.png, small/*.png (64x64 icons),
           determinism/status-check.png,
           sheets/{icons,objects}-contact-sheet.jpg
  writes:  asserts.json in the output dir (rides the CI artifact)
Exit 1 if any assert fails; every file is checked so one failure
cannot hide another.
"""

import hashlib
import json
import math
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

# --- Contract constants (pack shape; change only with the pack) ---
EXPECTED_COUNTS = {"icons": 22, "objects": 14}
SMALL_SIZE = 64
DETERMINISM_ICON = "status-check"
# Full-bleed by design (see docstring): landscape scenes are detected
# by aspect; glitch is square but paints a full-frame gradient field.
FULL_BLEED_NAMES = {"glitch"}

# --- Thresholds -----------------------------------------------------------
# Task-fixed: coverage band 2-90% for cutouts.
COVERAGE_MIN_PCT = 2.0
COVERAGE_MAX_PCT = 90.0
# GUESSWORK (calibrate from the first green artifact, then freeze; do
# not loosen just to turn a red run green -- a breach means a design
# or the encoder changed and a human should look at the sheet):
STDDEV_MIN = 5.0        # max per-channel stddev, 0..255 (ci-video value)
RANGE_MIN = 30          # max per-channel (hi-lo), 0..255
SMALL_STDDEV_MIN = 3.0  # 64px icon non-blank bar (legibility is human)
SMALL_RANGE_MIN = 20
# Corner tolerance / coverage epsilon are sized above the square
# studio objects' backdrop gradients (bg*0.86..1.05 in linear colour
# is up to ~17/255 in sRGB at the far corner) and far below any ink:
CORNER_TOL = 24         # max per-channel |corner - declared bg|
COVERAGE_EPS = 28       # pixel counts as artwork if max-channel
                        # |pixel - declared bg| exceeds this
BBOX_MARGIN_PCT = 1.0   # artwork bbox inset >= this % of each side
                        # (and >= 2px): nothing clipped at the edge

FAILURES = []
FILES = {}


def fail(name, detail):
    FAILURES.append(f"{name}: {detail}")
    print(f"FAIL {name}: {detail}")


def parse_scene(pf_path):
    """(width, height, (r, g, b)) declared in a .pf scene block."""
    text = pf_path.read_text()
    res = re.search(r"(?m)^\s*resolution\s+(\d+)\s*x\s*(\d+)\s*;", text)
    bg = re.search(r"(?m)^\s*background\s+#([0-9A-Fa-f]{6})\s*;", text)
    if not res or not bg:
        return None
    hexv = bg.group(1)
    return (int(res.group(1)), int(res.group(2)),
            tuple(int(hexv[i:i + 2], 16) for i in (0, 2, 4)))


def png_ihdr(path):
    """(width, height, bit_depth, colour_type) or None if not a PNG."""
    data = path.read_bytes()[:33]
    if len(data) < 33 or data[:8] != b"\x89PNG\r\n\x1a\n" \
            or data[12:16] != b"IHDR":
        return None
    return (int.from_bytes(data[16:20], "big"),
            int.from_bytes(data[20:24], "big"),
            data[24], data[25])


def decode_rgb(path, width, height):
    """ffmpeg -> raw rgb24 bytes, or None (failure already recorded)."""
    proc = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", str(path),
         "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
        capture_output=True)
    expect = width * height * 3
    if proc.returncode != 0 or len(proc.stdout) != expect:
        fail(path.name, f"ffmpeg decode rc={proc.returncode} "
                        f"bytes={len(proc.stdout)} expected={expect}: "
                        f"{proc.stderr.decode(errors='replace')[:300]}")
        return None
    return proc.stdout


def channel_stats(data):
    """(max per-channel stddev, max per-channel range) via histograms."""
    stddev = 0.0
    rng = 0
    for ch in range(3):
        hist = Counter(data[ch::3])
        n = sum(hist.values())
        mean = sum(v * c for v, c in hist.items()) / n
        var = sum(c * (v - mean) ** 2 for v, c in hist.items()) / n
        stddev = max(stddev, math.sqrt(var))
        rng = max(rng, max(hist) - min(hist))
    return stddev, rng


def coverage_and_bbox(data, width, height, bg):
    """(% pixels differing from bg by > COVERAGE_EPS, bbox or None).

    Bbox is (min_x, min_y, max_x, max_y) inclusive, in pixels.
    """
    br, bgc, bb = bg
    count = 0
    min_x, min_y = width, height
    max_x = max_y = -1
    for i in range(0, len(data), 3):
        if abs(data[i] - br) > COVERAGE_EPS \
                or abs(data[i + 1] - bgc) > COVERAGE_EPS \
                or abs(data[i + 2] - bb) > COVERAGE_EPS:
            count += 1
            px = i // 3
            x, y = px % width, px // width
            if x < min_x:
                min_x = x
            if x > max_x:
                max_x = x
            if y < min_y:
                min_y = y
            if y > max_y:
                max_y = y
    pct = 100.0 * count / (width * height)
    bbox = None if count == 0 else (min_x, min_y, max_x, max_y)
    return pct, bbox


def corner_diffs(data, width, height, bg):
    """Max per-channel |corner - bg| for the four corners."""
    diffs = []
    for x, y in ((0, 0), (width - 1, 0), (0, height - 1),
                 (width - 1, height - 1)):
        i = (y * width + x) * 3
        diffs.append(max(abs(data[i + c] - bg[c]) for c in range(3)))
    return diffs


def check_render(label, png, width, height, bg, full_bleed):
    """All per-file asserts for one main render. Returns md5 or None."""
    if not png.is_file() or png.stat().st_size == 0:
        fail(label, f"render missing or empty: {png}")
        FILES[label] = {"error": "missing render"}
        return None
    md5 = hashlib.md5(png.read_bytes()).hexdigest()
    ihdr = png_ihdr(png)
    if ihdr is None:
        fail(label, "not a PNG (bad signature/IHDR)")
        FILES[label] = {"md5": md5, "error": "not a PNG"}
        return md5
    pw, ph, bit_depth, colour_type = ihdr
    if (pw, ph) != (width, height):
        fail(label, f"PNG is {pw}x{ph}, scene declares {width}x{height}")
    # Alpha honesty (see docstring): RGB8 today, RGBA must fail loudly.
    if colour_type != 2 or bit_depth != 8:
        fail(label, f"PNG colour type {colour_type} bit depth {bit_depth}, "
                    f"expected type 2 (RGB, no alpha) depth 8 -- if the "
                    f"engine gained alpha export, flip the alpha asserts")
    data = decode_rgb(png, pw, ph)
    if data is None:
        FILES[label] = {"md5": md5, "error": "decode failed"}
        return md5
    stddev, rng = channel_stats(data)
    if stddev <= STDDEV_MIN or rng <= RANGE_MIN:
        fail(label, f"not a meaningful image: stddev {stddev:.2f} "
                    f"(> {STDDEV_MIN}), range {rng} (> {RANGE_MIN})")
    corners = corner_diffs(data, pw, ph, bg)
    coverage, bbox = coverage_and_bbox(data, pw, ph, bg)
    if not full_bleed:
        if max(corners) > CORNER_TOL:
            fail(label, f"corner != declared bg {bg}: diffs {corners} "
                        f"(tol {CORNER_TOL}) -- artwork touching a "
                        f"corner, or wrong background")
        if not COVERAGE_MIN_PCT <= coverage <= COVERAGE_MAX_PCT:
            fail(label, f"coverage {coverage:.2f}% outside "
                        f"{COVERAGE_MIN_PCT}-{COVERAGE_MAX_PCT}%")
        margin_x = max(2, round(pw * BBOX_MARGIN_PCT / 100.0))
        margin_y = max(2, round(ph * BBOX_MARGIN_PCT / 100.0))
        if bbox is None or bbox[0] < margin_x or bbox[1] < margin_y \
                or bbox[2] > pw - 1 - margin_x \
                or bbox[3] > ph - 1 - margin_y:
            fail(label, f"artwork bbox {bbox} not inside canvas "
                        f"margins ({margin_x}px x, {margin_y}px y)")
    FILES[label] = {
        "md5": md5,
        "size": [pw, ph],
        "declared_bg": "#%02X%02X%02X" % bg,
        "full_bleed": full_bleed,
        "stddev": round(stddev, 2),
        "range": rng,
        "coverage_pct": round(coverage, 2),
        "bbox": bbox,
        "corner_diffs": corners,
    }
    print(f"{'ok  ' if not any(f.startswith(label + ':') for f in FAILURES) else 'FAIL'} "
          f"{label}: {pw}x{ph} stddev {stddev:.1f} range {rng} "
          f"coverage {coverage:.1f}% bbox {bbox} corners {corners}"
          f"{' (full-bleed: recorded, not asserted)' if full_bleed else ''}")
    return md5


def check_small(label, png, bg):
    """64x64 icon render: exists, right size, non-blank. Legibility
    at small size is a human verdict on the artifact, not asserted."""
    if not png.is_file() or png.stat().st_size == 0:
        fail(label, f"64px render missing or empty: {png}")
        return
    ihdr = png_ihdr(png)
    if ihdr is None or ihdr[:2] != (SMALL_SIZE, SMALL_SIZE):
        fail(label, f"64px render IHDR {ihdr}, expected "
                    f"{SMALL_SIZE}x{SMALL_SIZE}")
        return
    if ihdr[3] != 2:
        fail(label, f"64px PNG colour type {ihdr[3]}, expected 2 (RGB)")
    data = decode_rgb(png, SMALL_SIZE, SMALL_SIZE)
    if data is None:
        return
    stddev, rng = channel_stats(data)
    coverage, _ = coverage_and_bbox(data, SMALL_SIZE, SMALL_SIZE, bg)
    FILES[label] = {"stddev": round(stddev, 2), "range": rng,
                    "coverage_pct": round(coverage, 2)}
    if stddev <= SMALL_STDDEV_MIN or rng <= SMALL_RANGE_MIN \
            or coverage <= 0:
        fail(label, f"64px render blank-ish: stddev {stddev:.2f} "
                    f"(> {SMALL_STDDEV_MIN}), range {rng} "
                    f"(> {SMALL_RANGE_MIN}), coverage {coverage:.2f}%")
    else:
        print(f"ok   {label}: 64x64 stddev {stddev:.1f} range {rng} "
              f"coverage {coverage:.1f}%")


def main():
    if len(sys.argv) not in (2, 3):
        raise SystemExit(__doc__)
    root = Path(sys.argv[1])
    examples = Path(sys.argv[2]) if len(sys.argv) == 3 else Path("examples")
    root.mkdir(parents=True, exist_ok=True)

    md5s = {}
    for kind in ("icons", "objects"):
        sources = sorted((examples / kind).glob("*.pf"))
        if len(sources) != EXPECTED_COUNTS[kind]:
            fail(kind, f"{len(sources)} .pf files in examples/{kind}, "
                       f"expected {EXPECTED_COUNTS[kind]} -- pack "
                       f"changed; update EXPECTED_COUNTS deliberately")
        for pf in sources:
            label = f"{kind}/{pf.stem}"
            scene = parse_scene(pf)
            if scene is None:
                fail(label, f"no declared resolution/background in {pf}")
                continue
            width, height, bg = scene
            full_bleed = width != height or pf.stem in FULL_BLEED_NAMES
            md5 = check_render(label, root / kind / f"{pf.stem}.png",
                               width, height, bg, full_bleed)
            if md5:
                md5s[label] = md5
            if kind == "icons":
                check_small(f"small/{pf.stem}",
                            root / "small" / f"{pf.stem}.png", bg)

    # Distinct designs must not render byte-identical (ci-script
    # precedent): a copy-paste file that renders another icon fails.
    if len(set(md5s.values())) != len(md5s):
        seen = {}
        for label, md5 in sorted(md5s.items()):
            if md5 in seen:
                fail("distinct", f"{label} byte-identical to {seen[md5]}")
            seen[md5] = label

    # Determinism: status-check rendered twice by the workflow.
    det = root / "determinism" / f"{DETERMINISM_ICON}.png"
    main_md5 = md5s.get(f"icons/{DETERMINISM_ICON}")
    if not det.is_file() or det.stat().st_size == 0:
        fail("determinism", f"second render missing: {det}")
    else:
        det_md5 = hashlib.md5(det.read_bytes()).hexdigest()
        FILES["determinism"] = {"icon": DETERMINISM_ICON,
                                "md5_first": main_md5,
                                "md5_second": det_md5}
        if det_md5 != main_md5:
            fail("determinism", f"{DETERMINISM_ICON} rendered twice, "
                                f"md5 {main_md5} != {det_md5}")
        else:
            print(f"ok   determinism: {DETERMINISM_ICON} md5 {det_md5} twice")

    for kind in ("icons", "objects"):
        sheet = root / "sheets" / f"{kind}-contact-sheet.jpg"
        if not sheet.is_file() or sheet.stat().st_size == 0:
            fail(f"sheets/{kind}", f"contact sheet missing or empty: {sheet}")

    report = {
        "alpha": "unsupported by engine today; asserted PNG colour "
                 "type 2 (RGB, opaque declared background), NOT "
                 "transparent -- see icon-assert.py docstring",
        "thresholds": {
            "coverage_pct_task_fixed": [COVERAGE_MIN_PCT, COVERAGE_MAX_PCT],
            "stddev_min_guesswork": STDDEV_MIN,
            "range_min_guesswork": RANGE_MIN,
            "corner_tol_guesswork": CORNER_TOL,
            "coverage_eps_guesswork": COVERAGE_EPS,
            "bbox_margin_pct_guesswork": BBOX_MARGIN_PCT,
            "small_stddev_min_guesswork": SMALL_STDDEV_MIN,
            "small_range_min_guesswork": SMALL_RANGE_MIN,
        },
        "expected_counts": EXPECTED_COUNTS,
        "files": FILES,
        "failures": FAILURES,
    }
    (root / "asserts.json").write_text(json.dumps(report, indent=2) + "\n")
    if FAILURES:
        print(f"icon-assert: {len(FAILURES)} FAILED", file=sys.stderr)
        for failure in FAILURES:
            print(f"  {failure}", file=sys.stderr)
        return 1
    print("icon-assert: all asserts passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
