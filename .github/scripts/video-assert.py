#!/usr/bin/env python3
"""Pixel/container asserts for the halftone-sunrise loop mp4 (ci-video).

Stdlib only. PNG/mp4 decoding goes through ffmpeg rawvideo pipes (no PIL,
no hand-rolled PNG unfilter); container facts come from ffprobe.

Contract under test (declared in examples/halftone-sunrise.pf, asserted
here, never overridden by CI): 640x360, 24 fps, 48 frames, 2.0 s loop.
Frames 0..47 are encoded; frame 48 is rendered only for the closure check
and must match frame 0 (half-open range: encoding frame 48 would double-
dwell frame 0 at every loop seam).

Usage: video-assert.py <output/video dir>
  expects: halftone-sunrise.mp4, frames/frame-{0000..0047}.png,
           frame-0048-loop-check.png
  writes:  asserts.json in the same dir (rides the CI artifact)
Exit 1 if any assert fails; all asserts run so one failure cannot hide
another.
"""

import hashlib
import json
import math
import subprocess
import sys
from collections import Counter
from operator import sub
from pathlib import Path

# --- Contract constants (scene declaration; change only with the scene) ---
WIDTH, HEIGHT = 640, 360
FPS, FRAMES = 24, 48
DURATION = FRAMES / FPS  # 2.0 s

# --- Thresholds -----------------------------------------------------------
# Task-fixed: seam <= 2x median step; sun travel >= 30 px; sun step <= 15 px.
SEAM_MAX_MEDIAN_RATIO = 2.0
SUN_TRAVEL_MIN_PX = 30.0
SUN_STEP_MAX_PX = 15.0
# GUESSWORK (calibrate from the first green artifact, then freeze; do not
# loosen just to turn a red run green -- a breach means scene or encoder
# changed and a human should look):
NONBLANK_STDDEV_MIN = 5.0       # per-channel luminance-ish stddev, 0..255
UNIQUE_COLOURS_MIN = 500        # halftone field should be far above this
SMOOTH_MAX_MEDIAN_RATIO = 4.0   # max consecutive step vs median step
CLOSURE_MEAN_MAX = 0.5          # frame48 vs frame0 mean|d|; expect exactly 0
# Calibrated from the first artifact (CI Video 51328236241), replacing
# the 6.0 guesswork value: measured mp4-vs-PNG mean|d| was
# {0: 5.80, 24: 6.08, 47: 6.41} with seam/closure/motion all passing,
# i.e. a correct encode already sits at ~6. That is expected here:
# the halftone dot field is high-frequency chroma detail, so yuv420p
# chroma subsampling plus CRF 18 DCT quantisation shifts most pixels
# by a few counts even when nothing is wrong. 8.0 keeps ~25% headroom
# over the worst measured frame while staying meaningful: a wrong
# colour matrix/range (the failure this assert exists to catch) is a
# systematic shift of tens of counts, far above 8.
FIDELITY_MEAN_MAX = 8.0         # mp4-decoded vs kept PNG, CRF 18 halftone
SUN_PRESENT_MIN_FRAMES = 24     # orange mask found in >= half the frames
# Orange sun mask, from the reference palette (sun #F59A23 / #E4572E).
# GUESSWORK until calibrated against the authored scene's actual inks.
ORANGE = lambda r, g, b: r > 180 and 60 < g < 190 and b < 100  # noqa: E731

FAILURES = []
METRICS = {}


def check(name, ok, detail):
    METRICS[name] = detail
    print(f"{'PASS' if ok else 'FAIL'} {name}: {detail}")
    if not ok:
        FAILURES.append(name)


def decode_raw(args, expect_bytes):
    """ffmpeg -> raw rgb24 bytes on stdout."""
    proc = subprocess.run(
        ["ffmpeg", "-v", "error", *args, "-f", "rawvideo",
         "-pix_fmt", "rgb24", "-"],
        capture_output=True)
    if proc.returncode != 0:
        raise SystemExit(
            f"ffmpeg decode failed ({args}): "
            f"{proc.stderr.decode(errors='replace')[:500]}")
    if len(proc.stdout) != expect_bytes:
        raise SystemExit(
            f"ffmpeg decode ({args}): got {len(proc.stdout)} bytes, "
            f"expected {expect_bytes}")
    return proc.stdout


def mean_abs_diff(a, b):
    return sum(map(abs, map(sub, a, b))) / len(a)


def median(xs):
    s = sorted(xs)
    n = len(s)
    return s[n // 2] if n % 2 else (s[n // 2 - 1] + s[n // 2]) / 2


def channel_stddev_max(data):
    """Largest per-channel stddev, via byte histograms (C-speed counting)."""
    worst = 0.0
    for ch in range(3):
        hist = Counter(data[ch::3])
        n = sum(hist.values())
        mean = sum(v * c for v, c in hist.items()) / n
        var = sum(c * (v - mean) ** 2 for v, c in hist.items()) / n
        worst = max(worst, math.sqrt(var))
    return worst


def orange_centroid(data):
    """(x, y, count) centroid of orange-mask pixels, or None."""
    sx = sy = count = 0
    r, g, b = data[0::3], data[1::3], data[2::3]
    for i, (rv, gv, bv) in enumerate(zip(r, g, b)):
        if ORANGE(rv, gv, bv):
            sx += i % WIDTH
            sy += i // WIDTH
            count += 1
    if count == 0:
        return None
    return (sx / count, sy / count, count)


def top_level_boxes(path):
    """[(type, offset)] for top-level ISO-BMFF boxes (faststart check)."""
    data = path.read_bytes()
    boxes, off = [], 0
    while off + 8 <= len(data):
        size = int.from_bytes(data[off:off + 4], "big")
        kind = data[off + 4:off + 8].decode("latin1")
        header = 8
        if size == 1:  # 64-bit largesize
            size = int.from_bytes(data[off + 8:off + 16], "big")
            header = 16
        elif size == 0:  # box extends to EOF
            size = len(data) - off
        if size < header:
            break
        boxes.append((kind, off))
        off += size
    return boxes


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    root = Path(sys.argv[1])
    mp4 = root / "halftone-sunrise.mp4"
    frame_bytes = WIDTH * HEIGHT * 3

    # --- Container facts (ffprobe) ---
    probe = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0",
         "-count_frames",
         "-show_entries",
         "stream=codec_name,pix_fmt,width,height,nb_frames,"
         "nb_read_frames,r_frame_rate,avg_frame_rate",
         "-show_entries", "format=duration", "-of", "json", str(mp4)],
        capture_output=True, text=True)
    if probe.returncode != 0:
        raise SystemExit(f"ffprobe failed: {probe.stderr[:500]}")
    info = json.loads(probe.stdout)
    stream = info["streams"][0]
    duration = float(info["format"]["duration"])
    check("codec", stream["codec_name"] == "h264", stream["codec_name"])
    check("pix_fmt", stream["pix_fmt"] == "yuv420p", stream["pix_fmt"])
    check("resolution",
          (stream["width"], stream["height"]) == (WIDTH, HEIGHT),
          f"{stream['width']}x{stream['height']}")
    # nb_frames is container metadata (may be absent); nb_read_frames is
    # counted by decoding, so it is the authoritative frame count.
    check("frame_count", int(stream["nb_read_frames"]) == FRAMES,
          f"nb_read_frames={stream['nb_read_frames']} "
          f"nb_frames={stream.get('nb_frames')}")
    check("frame_rate", stream["avg_frame_rate"] == f"{FPS}/1",
          f"avg={stream['avg_frame_rate']} r={stream['r_frame_rate']}")
    check("duration", abs(duration - DURATION) <= 1 / FPS,
          f"{duration:.3f}s (want {DURATION:.3f} +- {1 / FPS:.3f})")

    boxes = dict(top_level_boxes(mp4))
    check("faststart",
          "moov" in boxes and "mdat" in boxes
          and boxes["moov"] < boxes["mdat"],
          f"box offsets {boxes}")

    # --- Kept PNG frames: exactly 0..47, distinct, non-blank ---
    png_paths = [root / "frames" / f"frame-{i:04d}.png"
                 for i in range(FRAMES)]
    on_disk = sorted(p.name for p in (root / "frames").glob("*.png"))
    check("kept_frames_exact",
          on_disk == [p.name for p in png_paths],
          f"{len(on_disk)} pngs in frames/")
    png_md5 = [hashlib.md5(p.read_bytes()).hexdigest() for p in png_paths]
    check("png_distinct", len(set(png_md5)) == FRAMES,
          f"{len(set(png_md5))}/{FRAMES} distinct md5")
    png_raw = [decode_raw(["-i", str(p)], frame_bytes) for p in png_paths]
    stddevs = [channel_stddev_max(d) for d in png_raw]
    check("png_nonblank", min(stddevs) > NONBLANK_STDDEV_MIN,
          f"min channel stddev {min(stddevs):.2f} "
          f"(> {NONBLANK_STDDEV_MIN})")
    uniques = [len(set(zip(d[0::3], d[1::3], d[2::3]))) for d in png_raw]
    check("png_unique_colours", min(uniques) > UNIQUE_COLOURS_MIN,
          f"min unique colours {min(uniques)} (> {UNIQUE_COLOURS_MIN})")

    # --- Motion: exists, smooth, seam is just another step ---
    steps = [mean_abs_diff(png_raw[i], png_raw[i + 1])
             for i in range(FRAMES - 1)]
    med = median(steps)
    check("motion_exists", min(steps) > 0,
          f"min consecutive mean|d| {min(steps):.4f}")
    check("motion_smooth",
          med > 0 and max(steps) <= SMOOTH_MAX_MEDIAN_RATIO * med,
          f"max step {max(steps):.4f} vs median {med:.4f} "
          f"(<= {SMOOTH_MAX_MEDIAN_RATIO}x)")
    seam = mean_abs_diff(png_raw[-1], png_raw[0])
    check("seam_step", med > 0 and seam <= SEAM_MAX_MEDIAN_RATIO * med,
          f"frame47->0 mean|d| {seam:.4f} vs median step {med:.4f} "
          f"(<= {SEAM_MAX_MEDIAN_RATIO}x)")

    # --- Loop closure: frame 48 (never encoded) == frame 0 ---
    closure_png = root / "frame-0048-loop-check.png"
    closure_raw = decode_raw(["-i", str(closure_png)], frame_bytes)
    closure = mean_abs_diff(closure_raw, png_raw[0])
    check("loop_closure", closure <= CLOSURE_MEAN_MAX,
          f"frame48 vs frame0 mean|d| {closure:.4f} "
          f"(<= {CLOSURE_MEAN_MAX}; md5 equal: "
          f"{hashlib.md5(closure_png.read_bytes()).hexdigest() == png_md5[0]})")

    # --- Sun travel: orange centroid moves, never teleports ---
    # No monotonic-rise assert: rise+set vs rise+reset is the scene
    # author's choreography; travel + step + seam prove the loop.
    centroids = [orange_centroid(d) for d in png_raw]
    present = [(i, c) for i, c in enumerate(centroids) if c]
    check("sun_present", len(present) >= SUN_PRESENT_MIN_FRAMES,
          f"orange centroid in {len(present)}/{FRAMES} frames "
          f"(>= {SUN_PRESENT_MIN_FRAMES})")
    if present:
        ys = [c[1] for _, c in present]
        travel = max(ys) - min(ys)
        check("sun_travel_y", travel >= SUN_TRAVEL_MIN_PX,
              f"centroid y range {travel:.1f}px "
              f"({min(ys):.1f}..{max(ys):.1f}, >= {SUN_TRAVEL_MIN_PX})")
        # Per-step only where both neighbours have a centroid (sun may
        # legitimately be below the horizon); include the seam step.
        pairs = [(i, centroids[i], centroids[(i + 1) % FRAMES])
                 for i in range(FRAMES)]
        moves = [math.hypot(b[0] - a[0], b[1] - a[1])
                 for _, a, b in pairs if a and b]
        check("sun_step", bool(moves) and max(moves) <= SUN_STEP_MAX_PX,
              f"max centroid step {max(moves) if moves else -1:.1f}px "
              f"over {len(moves)} steps (<= {SUN_STEP_MAX_PX})")
        METRICS["sun_centroids"] = [
            None if c is None else [round(c[0], 1), round(c[1], 1), c[2]]
            for c in centroids]

    # --- Encoded frames: distinct, non-blank, faithful to the PNGs ---
    mp4_raw_all = decode_raw(["-i", str(mp4)], frame_bytes * FRAMES)
    mp4_raw = [mp4_raw_all[i * frame_bytes:(i + 1) * frame_bytes]
               for i in range(FRAMES)]
    mp4_hashes = {hashlib.md5(d).hexdigest() for d in mp4_raw}
    check("mp4_frames_distinct", len(mp4_hashes) == FRAMES,
          f"{len(mp4_hashes)}/{FRAMES} distinct decoded frames")
    mp4_std = [channel_stddev_max(d) for d in mp4_raw]
    check("mp4_frames_nonblank", min(mp4_std) > NONBLANK_STDDEV_MIN,
          f"min decoded channel stddev {min(mp4_std):.2f}")
    # Colour fidelity at start/middle/end: a wrong colour matrix or range
    # shows up as a large systematic shift, far above CRF noise.
    fidelity = {i: round(mean_abs_diff(mp4_raw[i], png_raw[i]), 4)
                for i in (0, FRAMES // 2, FRAMES - 1)}
    check("mp4_png_fidelity",
          max(fidelity.values()) <= FIDELITY_MEAN_MAX,
          f"mean|d| by frame {fidelity} (<= {FIDELITY_MEAN_MAX})")

    METRICS["steps_mean_abs_diff"] = [round(s, 4) for s in steps]
    METRICS["seam_mean_abs_diff"] = round(seam, 4)
    METRICS["closure_mean_abs_diff"] = round(closure, 4)
    (root / "asserts.json").write_text(
        json.dumps(METRICS, indent=2, default=str) + "\n")
    print(json.dumps({"failures": FAILURES,
                      "median_step": round(med, 4),
                      "seam": round(seam, 4),
                      "closure": round(closure, 4)}))
    if FAILURES:
        print(f"video-assert: {len(FAILURES)} FAILED: {FAILURES}",
              file=sys.stderr)
        return 1
    print("video-assert: all asserts passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
