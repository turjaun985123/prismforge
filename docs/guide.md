# PrismForge Guide

End to end: how it works, how to code, how to use. Web version:
https://turjaun985123.github.io/prismforge/docs.html (lessons open
prefilled in the playground there).

## How it works

One Rust binary, one image path: PrismScript programs compiled lexer -> parser -> typecheck/lowering
-> optimizer (-O0 identity, -O1 constant folding, -O2 + DCE on
jump-free layers, -O3 = O2 today) -> .pfc bytecode v4 (sectioned, BLAKE3 +
verifier; v3 reader retained) -> CPU VM / Cranelift JIT / WGSL GPU / WASM playground.
Deterministic: same source + seed + params = bit-identical pixels
across runs, thread counts and .pfc round-trips. Backends: CPU is
the full-language reference (incl. 3D); JIT is optional, trusted
local, rejects 3D; GPU is a single-layer 2D subset with clear
errors; auto falls back with a message. Honest limits: no meshes
(SDF ray marching), single-bounce refraction, bump not displacement,
texture programs unoptimized. GPU renders reuse a long-lived
context (instance/adapter/device/queue created once) with a
bounded pipeline cache keyed by IR hash + adapter capabilities +
compiler version; `prismforge gpu-bench file.pf` measures cold
(fresh context per render) vs warm (cached pipeline) medians and
prints the reuse counters. A failed GPU render never replaces
the last-good preview.

## The 100 generator examples

The designs are not built into the binary. Each one is a readable,
commented PrismScript program in `examples/generators/<category>/`
(9 categories, indexed by `examples/generators/index.toml`), with its
metadata in a `metadata {}` block and its default palette declared as
`palette main`. The binary embeds the same sources as text assets so
`prismforge generate obsidian-gold` works anywhere; an
`examples/generators/` directory on disk overrides or adds designs.

```sh
prismforge list                     # every design, by category
prismforge info obsidian-gold       # metadata + source path
prismforge generate obsidian-gold --seed 7 --palette royal-amethyst
prismforge run examples/generators/luxury/obsidian-gold.pf
```

`generate` and `run` agree: the scene seed is the master seed, noise
streams salt from it, particle density fields splat on the derived
particle stream, and `--palette` swaps the `palette main` stops.
Copy-space profiles drive the `copy_mode`/`copy_ratio` params in the
designs that use them. To make your own design, copy an example,
edit the `shade` function, and keep the metadata block — it becomes
listable, batchable and gallery-renderable with no Rust code.

## Icon and object examples

Status: `blood-port` branch, unverified until CI, not in a release
yet. Each icon/object is an individual, standalone `.pf` code file
— there is no icon/object library, pack format or shared import;
copy one file and it renders on its own. Every design is a creative
original inspired by its category (a compass, a trophy, a status
badge), drawn analytically from SDFs — not a same-to-same copy or
trace of any existing icon set, artwork or product.

Icons (`examples/icons/`, 22, square 512x512):
compass, location-pin, chevrons, target, route, map, book-guide,
signpost, info, footsteps, faq, hand-pointer, people-guide,
status-check, status-x, status-warning, status-info, shield,
gear-warning, plug-disconnect, broken-link, glitch.

Objects (`examples/objects/`, 14):
trophy, dumbbells, paint-can, poker-chips, coins, rings,
fiber-trails, water-ribbon, data-highway, server-corridor,
caution-tape, glass-check, pawns, earth-horizon.

Shared param vocabulary (where declared; defaults, ranges and
style meanings vary per file/family — the header comment in each
file is authoritative, `prismforge params <file>` lists them):
`style` selects the rendering variant (common icon template:
0 = line, 1 = filled silhouette, 2 = colour + outline; some
families define more), `stroke_w` is the outline/stroke width,
`ink` the main outline/silhouette colour, and `bg` the background
choice. Objects add their own params (e.g. `angle`, `metal_tint`)
in place of some of these.

```sh
prismforge run examples/icons/compass.pf -o compass.png --overwrite
prismforge run examples/icons/compass.pf --param style=0 \
    --param ink=#0B5394 --param stroke_w=0.08 -o compass-line.png
prismforge run examples/objects/trophy.pf -o trophy.png --overwrite
prismforge params examples/icons/compass.pf   # names/defaults/ranges
```

Custom size: `run` has no `--resolution` flag — edit the
`resolution W x H;` line in your copy (keep icons square; edge
softness is tuned at the declared size, so scale any `aa` param by
roughly declared-height/new-height), or export at a chosen size
from the IDE/playground or MCP `export_image` width/height.

Honest limits: transparent PNG is not supported yet — the
transparent `bg` option still composites over white, so output
has a white background today; the alpha coverage is already
computed and emitted as layer alpha, ready for alpha export when
it lands. The 3D objects are stylized procedural approximations,
not photoreal renders, and single-sample silhouettes may alias.

## How to code

### 1. Your first program

A scene, one layer, one formula. `color =` is the only required output; everything else is arithmetic on coordinates.

```prismscript
scene "First Image" {
    resolution 1280 x 720;
    layer main {
        let p = uv * 12.0;
        let wave = sin(p.x) + cos(p.y);
        let t = wave * 0.25 + 0.5;
        color = mix(#041122, #00DDEE, t);
    }
    export "first.png";
}
```

Expected: Diagonal cyan interference waves over deep navy. Change 12.0 to 3.0 and the waves widen.

### 2. Coordinates: uv and centered_uv

`uv` runs 0..1 from the top-left. `centered_uv` is aspect-correct with the origin in the middle and +y up — use it for anything radial or geometric, so circles stay circles at any resolution.

```prismscript
scene "Coordinates" {
    resolution 1280 x 720;
    layer main {
        let d = length(centered_uv);
        let rings = sin(d * 40.0) * 0.5 + 0.5;
        color = mix(#0B0620, #FF77CC, rings * exp(-d * 1.2));
    }
    export "coordinates.png";
}
```

Expected: Concentric pink rings fading from the center. `length(centered_uv)` is distance from center.

### 3. Colors and palettes

Hex literals are sRGB and converted to linear RGB internally, so `mix` blends the way light does. A `palette` is a gradient you sample with `gradient(name, t)` where t is 0..1 — the workhorse of every good-looking scene.

```prismscript
scene "Palette" {
    resolution 1280 x 720;
    seed 99;
    palette sunset { #1B0B3B, #7A1E5E, #E8546D, #FFAE65, #FFF3D6 }
    layer main {
        let t = uv.y + fbm(uv * 5.0, 5) * 0.35;
        color = gradient(sunset, clamp(t, 0.0, 1.0));
    }
    export "palette.png";
}
```

Expected: A noise-bent sunset gradient. Swap the palette stops and the whole mood changes.

### 4. Math and noise

The standard library is shader-style: sin/cos/exp/pow, clamp, smoothstep, mix, plus seeded noise — `noise`, `fbm` (fractal octaves), `ridged`, `worley`, `curl`, `domain_warp`, `random`. Noise is deterministic: same seed, same field, every machine.

Every noise builtin takes an optional trailing `salt` that selects
an independent stream from the same seed, so one design can layer
several unrelated fields: `fbm(p, 5.0, 48879.0)`, `noise(p, 4660.0)`,
`worley(p, 1234.0)`, `curl(p, 99.0)`, `domain_warp(p, 1.2, 7.0)`.
Salt 0 (or omitted) is the default stream. Pass salt positionally:
an omitted optional before it fills with 0.0, so
`fbm(p, salt: 7.0)` would also zero the octave count.
Cell helpers: `hash2(cell, [salt])` hashes integer cell coordinates
to [0, 1) (stars, tiles, per-cell variation); `voronoi(p, [salt])`
returns `vec3(f1, f2, id)` — nearest and second-nearest feature
distances plus the owning cell's id in [0, 1). `cross(a, b)` is the
vec3 cross product. `aspect` is the render width/height ratio as a
float, for aspect-correct math at any resolution. Palette
`gradient(name, t)` interpolates stops with smoothstep easing.
`smoothstep(edge0, edge1, x)` with reversed edges inverts the ramp
(`smoothstep(0.8, 0.2, x)` falls from 1 to 0), handy for falloffs.

Every builtin also has a stdlib namespace, usable qualified with
no import — `noise.fbm(uv)`, `math.sin(x)`, `color.hsv(h, s, v)`,
`sdf.sd_circle(p, r)`, `vector.length(p)`, `geometry.glow(d, w)`,
`sampling.random(p)`, `animation.smoothstep(a, b, t)`,
`math.noise.fbm(uv)` — with the same signature/type checking and
identical lowering as the flat name, which keeps working.
Namespaces: `math`, `vector`, `color`, `noise`, `sdf`, `geometry`,
`sampling`, `animation`. An unknown namespace or member is E0302
naming the valid ones (`prismforge explain E0302`); a builtin in
the wrong namespace (`math.fbm`) is rejected, not guessed.
`import math.noise as noise;` still works and means the same.
See `examples/namespaces.pf`. LSP completion groups members by
namespace (`noise.` completes its members), hover names the
qualified form, and signature help keeps the label as written.

```prismscript
scene "Marble" {
    resolution 1280 x 720;
    seed 777;
    layer main {
        let p = centered_uv * 3.0;
        let n = fbm(p, octaves: 6);
        let veins = exp(-abs(sin(p.x * 3.0 + n * 14.0)) * 6.0);
        color = mix(#160D03, #FFCE62, veins);
    }
    export "marble.png";
}
```

Expected: Gold veins in dark stone: a sine field bent by fbm noise, sharpened with exp.

### 5. Functions and parameters

`fn` defines reusable math (inlined at compile time; recursion is rejected). `param` declares a tunable knob with a range: it becomes a slider in Studio/playground and `--param name=value` on the CLI.

```prismscript
param strength: float = 1.6 range(0.0, 4.0);
fn marble(p: vec2) -> float {
    let q = domain_warp(p, strength);
    let n = fbm(q * 2.0, octaves: 6);
    return exp(-abs(sin(p.x * 3.0 + n * 14.0)) * 5.0);
}
scene "Warped Marble" {
    resolution 1280 x 720;
    seed 777;
    background #0A0603;
    palette gold { #160D03, #8A5A1E, #FFCE62, #FFF3D6 }
    layer veins {
        color = gradient(gold, marble(centered_uv * 2.0));
    }
    export "warp.png";
}
```

Expected: Domain-warped gold marble. Drag the strength slider in the playground.

Types include `vec4`, `mat3`/`mat4` (column-major) and a true
`int` (truncating `7 / 2 == 3`, remainder `-7 % 3 == -1`, exact to
2^24; `int(x)` truncates, int promotes to float, never the
reverse silently). Swizzles are multi-component (`p.yx`, `c.rgb`,
`v.wzyx`, lane-checked, xyzw/rgba unmixed). Transform helpers
build matrices — `mat3_translate(vec2)`, `mat3_rotate(angle)`,
`mat3_scale(vec2)`, `mat4_translate(vec3)`,
`mat4_rotate_x/y/z(angle)`, `mat4_scale(vec3)`, `transpose(m)` —
and `mat * vec`, `vec * mat`, `mat * mat` compose them (vec2
under mat3 / vec3 under mat4 are homogeneous points). Params can
be `int` or `vec4`. Everything lowers to the existing register
IR, so CPU/JIT/GPU and `.pfc` v3 support it unchanged. See
`examples/vec4-matrices.pf`.

Structs and fixed arrays are value types:
`struct Transform2D { position: vec2, rotation: float, scale: vec2 }`,
constructed as `Transform2D { position: p, rotation: r, scale: s }`
(all fields required), read with `t.position`, mutated through
paths on a `var` (`t.rotation += a;`). Arrays are fixed-size:
`let palette = [#FF5A5F, #FFC857, #3EC1D3];`, type `[color; 3]`,
`palette[i]` (constant index bounds-checked; dynamic index
clamped, never out of bounds), `palette.len`. Caps: 16 fields,
length 1..=64, 64 flattened registers, no recursion, no nested
arrays, no aggregate params or arithmetic. They flatten to
registers like matrices, so every backend and `.pfc` v3 support
them unchanged. See `examples/structs-arrays.pf`.

Control flow: `match cell % 4 { 0 => { ... } 1 | 2 => { ... }
_ => { ... } }` (literal patterns, `_` default required),
bounded `while t < 3.0 budget 48 { ... }` — the budget is a
verifiable iteration cap, `continue` consumes it, and unbounded
`while` does not compile — plus `break`/`continue` in `for` and
`while`. Every function path must return: `if/else` and `match`
need all branches returning, loops never count. See
`examples/control-flow.pf`.

The GPU backend now covers full 2D: every layer with blend
modes and opacity over the background, palettes, control flow
(if/for/while/match/break/continue via a pc state machine),
simulation fields, and the whole builtin set — the CPU
SplitMix64 noise hash is emulated exactly in WGSL, so noise,
fbm, ridged, worley, curl and domain warp match the CPU.
Effects and particles run as the same host post-processing on
every backend. 3D scenes and material textures are explicit
errors in `gpu` mode and fall back in `auto`. Run
`prismforge capabilities` for the matrix. CPU/GPU pixel diff
over the 2D corpus is asserted in CI on llvmpipe (max channel
diff <= 0.02). See `examples/gpu-parity.pf`.

The JIT backend matches the VM across full 2D (differential
<= 1e-4 in CI): layers/blend/effects/palettes/fields/particles
and every builtin. Common builtins are emitted inline in
Cranelift (including length/dot/normalize/rotate, hsv, glow and
the SDF shapes); only the noise family and random call the
shared VM host code so hash semantics stay exact.

Animation (deterministic): declare
`animation { fps 30; frames 90; }` and optionally
`export_sequence "frames/frame-{frame:04}.png";` in the scene.
Inside layers/functions, `time` (float seconds), `frame` (int)
and `fps` (float) are builtin inputs; `time = frame / fps`
exactly in f32 on cpu/gpu/jit, so the same source + seed +
frame is bit-identical. Without a declaration, frame 0 at the
default 30 fps applies. Helpers (also `animation.*`):
`ease_in/ease_out/ease_in_out/ease_out_back(t)` (t clamped),
`keyframe(t, start, end, from, to)` (eased in-out mix, scalar
or color/vector), `pulse(t)` (0..1, period 1s),
`loop_time(t, period)` ([0, period)), `pingpong(t, period)`
(triangle 0..1..0 over 2*period). CLI:
`run file.pf --frame N`, `run file.pf --frames START..END`
(half-open; pattern from `-o 'frames/frame-{frame:04}.png'` or
the declared export_sequence), and plain `run file.pf` renders
the declared sequence. Animation exports to `.pfc` v4 (the default `compile`
format, feature-flagged in the header); `--format v3` and
`convert --to v3` error clearly instead of dropping it.
`prismforge convert old.pfc --to v4` migrates legacy files;
v3 files still decode and render unchanged. Playground and
Studio have a frame slider.
See `examples/animation.pf`.

**Halftone screens (print-style dots).** There is no `halftone`
builtin — a dot screen is a small user function, and everything it
needs (`rotate`, `floor`, `length`, `smoothstep`, `hash2`) already
behaves identically on cpu/gpu/jit. The worked example is
`examples/halftone-sunrise.pf`: a seamless sunrise/sunset loop
built from per-ink dot screens (navy sky/hills, coral and green
bands, yellow sun rays, red dots on the sun disc) over cream
paper, with solid pine/cloud/bird/reed silhouettes on top. It is
a top-level example, not part of the 100-generator pack (fixed
ink colours and animation do not fit the generator contract).

The core pattern, in aspect-correct coordinates
(`vec2(uv.x * aspect, uv.y)`, so 1 unit = image height and dots
stay circular):

```prismscript
// Returns vec3(distance to dot centre in cell units,
//               centre.x, centre.y) so the caller samples the
// density/colour field AT THE CELL CENTRE, not per pixel.
fn screen_cell(p: vec2, cells: float, angle: float) -> vec3 {
    let q = rotate(p, angle) * cells;
    let id = vec2(floor(q.x), floor(q.y));
    let local = q - id - vec2(0.5, 0.5);       // [-0.5, 0.5]
    let centre = rotate((id + vec2(0.5, 0.5)) / cells, -angle);
    return vec3(length(local), centre.x, centre.y);
}

fn dot_mask(dist: float, density: float, aa: float) -> float {
    // Area-proportional radius (print-correct): density 1.0
    // reaches the cell corner (r = 0.707) and dots merge solid;
    // r = 0.5 is where neighbouring dots first touch.
    let r = 0.7071 * sqrt(clamp(density, 0.0, 1.0));
    return 1.0 - smoothstep(r - aa, r + aa, dist);
}
```

Rules that make or break it:

- **Sample the field at the cell centre.** Density (and any
  per-dot colour) is evaluated at `centre`, never at the pixel:
  per-pixel sampling smears dots into blobs at band boundaries,
  centre sampling keeps every dot circular with one radius.
- **One screen per ink, each at its own angle.** Classic print
  angles (e.g. navy +15°, coral −15°, green 45°, yellow 0°,
  in radians for `rotate`) interleave where bands overlap,
  which is exactly the transition-zone look. Composite one
  layer per ink, light to dark, `blend normal`, `alpha =
  dot_mask(...)`. For an unrotated screen the builtins
  `repeat_uv(p, cells)` / `repeat_id(p, cells)` do the cell
  math directly; the hand-rolled form exists for the rotation.
- **The `fract` trap:** `fract(x)` is `x - trunc(x)` (Rust
  semantics), not GLSL `x - floor(x)`, so `fract(-0.2)` is
  `-0.2`. Rotated/centred coordinates go negative — always
  write `q - floor(q)`, never bare `fract(q)`, or half the
  screen silently breaks (identically on every backend, so
  parity checks will not catch it). Float `%` is `rem_euclid`
  and is safe for wraps.
- **Dot parameters:** expose the pitch and edge softness as
  params, e.g. `param dot_rows: float = 44.0 range(8.0, 160.0);`
  (rows of dots per image height) and `param dot_aa: float =
  0.07;` (edge width in cell units). There is no resolution
  builtin (only `aspect`), so `dot_aa` cannot be pixel-exact at
  every render size: aim for roughly 1.2 px of edge
  (`aa ≈ 1.2 / cell_px`; 44 rows at 720p ⇒ ~16 px cells ⇒
  aa ≈ 0.07) and scale it by `720 / height` when exporting at
  another size. Too small shimmers in motion and can split
  cpu/gpu edge pixels; too large washes the dots out. Animation
  export is single-sample, so this in-shader `smoothstep` edge
  is the anti-aliasing — there is no supersampled sequence path.
- **Jitter is static.** Slight per-dot irregularity sells the
  print look: offset the centre / scale the radius by
  `hash2(id, salt)`. Seed it by cell only, never by `time`, or
  the print boils. Keep the screens, paper texture and `grain`
  effect static too; only the sun/clouds/birds move.
- At a hard density cliff (a horizon strip where dots merge to
  solid) put a solid layer underneath; single-cell distance is
  only exact while density is locally smooth.

**Seamless loop authoring.** The loop period is not declared
separately: it is `period = frames / fps` seconds from the
`animation` declaration. A scene loops seamlessly when every
moving element is periodic with that period:

- Drive phase from `loop_time(time, period) / period` (in
  `[0, 1)`) or `sin(2π · k · time / period)` with **integer**
  `k` cycles per loop (flaps, sways, pulses). Non-integer cycles
  jump at the seam.
- `frame % k` only loops when `k` divides `frames`. A scene can
  be time-periodic yet fail closure through raw `frame` use.
- Wrapping motion (clouds, birds) must traverse exactly one
  wrap width per period: `speed * period == wrap_width`, then
  `x = (x0 + speed * loop_time(time, period)) % wrap - margin`.
- A dwell at the wrap (e.g. the sun held below the horizon via
  `keyframe` rise/set windows) hides velocity flips; a bare
  `sin(π · phase)` reverses direction at the seam.
- If you expose `param period`, keep it in sync by hand:
  params cannot drive the literal `frames`/`fps` declaration,
  so `--param period=6` on a 300-frame/30 fps scene breaks the
  loop. `frames / fps` must equal `period` (or an integer
  multiple of it).
- **Frame `frames` ≡ frame 0, and is never encoded.** Export
  renders the half-open range `0 .. frames-1`; the next
  displayed frame after `frames-1` (at `period - 1/fps`) is
  frame 0 again, one uniform `1/fps` step across the seam.
  Encoding frame `frames` as well would show the same image
  for two frame durations — a visible hitch at every loop.
  `export-video` (below) renders frame `frames` in memory only
  to verify closure and warns if it differs from frame 0.

**Video export (`export-video`).** Renders the declared
animation and encodes an H.264 MP4 (libx264, yuv420p, High
profile, BT.709 tags, faststart, no audio track), piping raw
frames to an external `ffmpeg` — PrismForge does not bundle
ffmpeg and adds no video dependency. Status: this command and
`examples/halftone-sunrise.pf` are on the `blood-port` branch,
unverified until CI, and not in a release yet.

```bash
prismforge export-video examples/halftone-sunrise.pf -o sunrise.mp4
```

| Flag | Meaning |
|---|---|
| `-o, --output FILE` | output MP4 (default: `<input-stem>.mp4` beside the input) |
| `--fps F` | sampling + encode rate (default: declared fps, else 30; `(0, 240]`, fractional allowed) |
| `--frames N` | frames to encode, `0 .. N-1` (default: declared frames; `1..=100000`) |
| `--duration SECONDS` | alternative to `--frames`; `N = round(duration * fps)`, effective duration printed |
| `--resolution WxH` | render size (default: scene resolution; width and height must both be even for yuv420p — odd sizes error with the fix, never silently crop/pad) |
| `--crf 0..51` | x264 quality, lower = better/larger (default 18; halftone dot fields smear at x264's usual 23) |
| `--preset NAME` | x264 speed/size preset `ultrafast`..`veryslow` (default `medium`) |
| `--backend cpu\|gpu\|jit\|auto` | render backend (default `cpu`, same as `run`) |
| `--param k=v` | parameter override, repeatable (same enforcement as `run`; error on `.pfc`) |
| `--ffmpeg PATH` | ffmpeg binary (default: `$PRISMFORGE_FFMPEG`, else `PATH` lookup) |
| `--keep-frames DIR` | also write `frame-{frame:04}.png` per encoded frame (debugging/contact sheets) |
| `--overwrite` | replace an existing output (refused without it, before any rendering) |

`export_video` is accepted as an alias. Validation happens
before frame 0 renders: `--frames` and `--duration` are
mutually exclusive; a scene with no `animation` declaration
and no `--frames`/`--duration` is an error (the loop length is
never guessed); overriding `--fps`/`--frames` changes the
period and is called out in the printed effective spec
(`N frames @ F fps = T s loop, WxH, crf …, preset …, backend
…`). A compiled `.pfc` (v4) is a valid input. After encoding,
frame `N` is rendered in memory and diffed against frame 0;
the summary prints the loop-closure metric and warns (without
failing the export) when the scene is not periodic at
`T = N / F`. Output is written atomically (temp sibling +
rename), so a failed export never leaves a plausible MP4.

ffmpeg must be installed separately, in a build with
`libx264`; both are checked before rendering, and a missing
binary or codec is an explicit error, never a silent fallback
codec. Install hints: `apt install ffmpeg` (Debian/Ubuntu),
`brew install ffmpeg` (macOS), `winget install ffmpeg`
(Windows); or point `--ffmpeg` / `$PRISMFORGE_FFMPEG` at a
specific binary. `prismforge doctor` reports the detected
ffmpeg and libx264 status.

Without `export-video` (or to use your own encoder settings),
export the frames and assemble them manually — note
`-start_number 0` and that the sequence is exactly frames
`0 .. N-1`, with no duplicate closing frame:

```bash
prismforge run examples/halftone-sunrise.pf --frames 0..48 \
    -o 'frames/frame-{frame:04}.png' --overwrite
ffmpeg -framerate 24 -start_number 0 -i frames/frame-%04d.png -an \
    -vf scale=in_range=pc:out_range=tv:out_color_matrix=bt709 \
    -c:v libx264 -pix_fmt yuv420p -profile:v high \
    -crf 18 -preset medium \
    -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
    -movflags +faststart sunrise.mp4
```

(Use your scene's declared fps/frame count; the `scale` filter
and BT.709 tags matter — without them ffmpeg assumes BT.601
limited range for RGB input and colours shift.)

Calls are type-checked against centralized builtin signatures: argument types, counts and names must match (`sin(uv)` and `clamp(x: 0.5, min: 0.0)` are compile errors with the expected signature in the message). Named arguments are validated and reordered for builtins, palette sampling and your own functions — `clamp(max: 1.0, x: v, min: 0.0)`, `gradient(t: 0.5, palette: ramp)` — and duplicates or unknown names are rejected. Parameter overrides are enforced everywhere (CLI `--param`, Studio, playground): unknown names, wrong types, non-finite values and out-of-range values fail with a clear error instead of being silently accepted; color params take `#RRGGBB`, vec2/vec3 take `x,y` / `x,y,z`, bool takes `true`/`false`. `--param` with a `.pfc` file is an error (parameters are baked into bytecode). Lexer and parser errors are reported together (up to 10) instead of stopping at the first.

### 6. Textures

Declare texture resources in the scene and sample them with a
typed builtin:

```prismscript
texture checker {
    procedural checker;      // or: path "assets/checker.png";
    size 64 x 64; cells 8;
    color_a #10233F; color_b #F2C57C;
    color_space linear;      // srgb (default) | linear
    filter linear;           // nearest | linear
    wrap repeat;             // clamp | repeat | mirror
}
layer main {
    color = sample_texture(checker, uv * 3.0);   // -> color
    let rgba = sample_texture4(checker, uv);     // -> vec4
}
```

Procedural kinds: `checker`, `gradient`, `noise` (seeded).
Path textures are loaded by the host relative to the entry
`.pf` file: absolute paths and `../` escapes outside the
project tree are rejected, files are bounded (16 MiB,
4096 px per side, 16M pixels), and sRGB assets decode to
linear. Compiling from source text only (Studio/playground)
rejects path textures with a clear error; procedural textures
work everywhere. CPU and JIT sample exactly; GPU/WGSL returns
an explicit capability error (`prismforge capabilities`).
`.pfc` v4 embeds the pixels, so bytecode renders without the
asset files. See `examples/textures.pf`.

### 7. Render graph and passes

Declare named targets and passes that write them; passes run
in declaration order and may sample targets written by earlier
passes (forward/cyclic references are compile errors).
Ping-pong blur alternates two targets; `pass_template` makes
post passes reusable; `mask` multiplies a pass's alpha by a
mask target's luminance; the final pass writes `screen`, and
normal layers composite afterwards (they may sample targets).

```prismscript
render_target base;
render_target blur_a;
render_target blur_b;
pass_template blur_h(input) {
    let step = vec2(0.006, 0.0);
    color = (sample_target(input, uv - step)
        + sample_target(input, uv) * 2.0
        + sample_target(input, uv + step)) / 4.0;
}
pass draw -> base { color = #FFCE62 * glow(abs(length(centered_uv) - 0.42), 0.03); }
pass h -> blur_a = blur_h(base);
pass v -> blur_b = blur_h(blur_a);
pass composite -> screen {
    depends base, blur_b;
    color = sample_target(base, uv) + sample_target(blur_b, uv) * 1.6;
}
```

`sample_target(name, uv) -> color`,
`sample_target4(name, uv) -> vec4` (bilinear, clamped).
CPU executes the graph; GPU/JIT return explicit capability
errors. `.pfc` v4 sections 17/18 carry targets/pass info;
v3 rejects. See `examples/render-graph.pf`.

### 8. Geometry: paths, stroke/fill, gradients, instancing

`sd_bezier(p, a, b, c)` is the distance to a quadratic bezier
path (24-segment approximation, identical on CPU/JIT/GPU);
`bezier_point(a, b, c, t)` evaluates the curve. Turn any SDF
into alpha with `stroke(d, half_width)` or `fill(d, softness)`.
Gradients: `linear_gradient(p, a, b)`,
`radial_gradient(p, center, radius)` return 0..1 for palette
sampling. Instancing: `repeat_uv(p, cells)` gives centered
cell-local coordinates and `repeat_id(p, cells)` the cell id
for per-instance tint. Shapes: `sd_triangle(p, a, b, c)`,
`sd_rounded_box(p, size, radius)` join `sd_circle`/`sd_box`/
`sd_ring`/`sd_segment`. See `examples/geometry.pf`.

### 9. Layers, blending, effects

Layers composite bottom-to-top with blend modes (normal, additive, screen, multiply, overlay, soft_light, difference, lighten, darken) and opacity. `effects` post-process the finished image in source order.

```prismscript
scene "Aurora" {
    resolution 1280 x 720;
    seed 99;
    background #020614;
    layer stars {
        blend screen;
        let cell = vec2(floor(uv.x * 300.0), floor(uv.y * 170.0));
        let star = step(0.997, random(cell, seed));
        color = rgb(star, star, star);
    }
    layer curtains {
        blend additive;
        opacity 0.85;
        var glow_total = 0.0;
        for i in 0..3 {
            let offset = float(i) * 0.18;
            let wave = sin(centered_uv.x * 3.0 + offset * 9.0
                + fbm(centered_uv * 2.0 + vec2(offset), octaves: 4) * 4.0);
            glow_total += exp(-abs(centered_uv.y - 0.25 + offset - wave * 0.12) * 9.0);
        }
        color = mix(#0BFF9E, #7A4DFF, uv.x) * glow_total * 0.55;
    }
    effects { bloom(0.3); vignette(0.2); }
    export "aurora.png";
}
```

Expected: Green-violet aurora curtains over a star field, with bloom and vignette.

### 10. Shapes and signed distance fields

Declarative shapes (circle, rectangle, ring, line) compile to SDF layers. In code, sd_circle/sd_box/sd_ring/sd_segment return signed distances you combine with sdf_union/intersection/difference/smooth_union and turn into glow or masks.

```prismscript
scene "Liquid" {
    resolution 1280 x 720;
    background #050510;
    circle moon {
        position vec2(0.3, 0.25);
        radius 0.22;
        fill #FFAA33;
    }
    layer metaballs {
        blend additive;
        let p = centered_uv;
        let a = sd_circle(p - vec2(0.35, 0.0), 0.42);
        let b = sd_circle(p + vec2(0.35, 0.0), 0.42);
        let d = sdf_smooth_union(a, b, 0.35);
        color = #00DAFF * exp(-abs(d) * 6.0);
    }
    export "liquid.png";
}
```

Expected: An amber disc plus two cyan blobs melting into each other (smooth union).

### 11. Materials and procedural textures

A material has base_color, metallic, roughness, emissive, ior and transmission. A `texture {}` block is a small PrismScript program evaluated per surface point: write albedo, height (bump), roughness, metallic from surface_uv.

```prismscript
material marble {
    base_color #EDEAE2;
    roughness 0.3;
    texture {
        let n = fbm(surface_uv * vec2(7.0, 3.5), 5);
        let vein = exp(-abs(sin((surface_uv.x * 5.0 + n * 4.5) * 3.14159)) * 4.0);
        albedo = mix(#EDEAE2, #2E3440, vein * 0.85);
        height = vein;
        roughness = 0.2 + vein * 0.4;
    }
}
scene "Textured Orb" {
    resolution 800 x 450;
    camera { position vec3(0.0, 1.4, 5.0); target vec3(0.0, 0.6, 0.0); focal_length 50.0; }
    environment { color #EFE9DC; intensity 0.6; }
    plane floor { position vec3(0.0, 0.0, 0.0); material marble; }
    sphere orb { position vec3(0.0, 0.65, 0.0); radius 0.65; material marble; }
    point_light key { position vec3(-3.0, 5.0, 3.0); color #FFF2DB; intensity 12.0; }
    export "textured-orb.png";
}
```

Expected: A marble sphere on a marble floor; veins wrap the sphere and bump the light.

### 12. 3D scenes: camera, lights, glass

Declare a camera, environment, SDF objects (plane, sphere, box, cylinder, torus) and lights; the renderer ray-marches them with soft shadows. transmission + ior refracts through closed objects (Snell + Fresnel). aperture/focus_distance give depth of field.

```prismscript
material glass { base_color #DFF2FF; roughness 0.05; ior 1.5; transmission 0.95; }
material ruby { base_color #9E1B32; roughness 0.25; }
scene "Glass Sphere" {
    resolution 800 x 450;
    seed 4242;
    camera { position vec3(0.0, 1.7, 5.4); target vec3(0.0, 0.8, 0.0); focal_length 72.0; }
    environment { color #DCE9F2; intensity 0.55; }
    plane floor { position vec3(0.0, 0.0, 0.0); }
    sphere orb { position vec3(-0.35, 0.9, 0.0); radius 0.9; material glass; }
    sphere marble { position vec3(1.35, 0.42, 0.55); radius 0.42; material ruby; }
    area_light key { position vec3(-3.0, 5.0, 3.5); color #FFF2DB; intensity 14.0; }
    export "glass-sphere.png";
}
```

Expected: A refracting glass sphere beside a ruby one. Note: 3D renders on CPU; JIT/GPU reject 3D scenes clearly.

### 13. Particles and simulation

`particles` advects deterministic points through curl noise and splats them additively. `simulation` runs Gray-Scott reaction-diffusion; layers read it with sample_field(uv).

```prismscript
scene "Reaction Diffusion" {
    resolution 1280 x 720;
    seed 82931;
    simulation organic {
        type reaction_diffusion;
        resolution 320;
        iterations 1200;
        parameters { feed 0.037; kill 0.060; }
    }
    layer crystal {
        let field = sample_field(uv);
        color = mix(#041723, #36F4D1, clamp(field * 2.4, 0.0, 1.0));
    }
    particles dust {
        count 4000; seed 7; size 1.4; opacity 0.35; steps 40; flow 0.01;
        color #CFE8FF;
    }
    export "reaction.png";
}
```

Expected: Teal coral-like reaction-diffusion with drifting dust particles.

`simulation` also accepts a rectangular grid (`resolution 96 x 54;`),
custom Gray-Scott diffusion (`diffusion_a 0.16; diffusion_b 0.08;`)
and blob seeding (`seed_blobs 24;` places that many deterministic
seed blobs instead of the default noise seeding).

For particle-density designs (galaxies, smoke, fireflies), declare
a named density `field`: its `splat` block runs once on the host
with a particle seed stream derived from the scene seed, `emit(pos,
radius_cells, amount)` splats a Gaussian into the grid, and layers
read it back bilinearly with `field_sample(name, uv)`. Without an
explicit `resolution W x H;` the grid scales with the render size.

```prismscript
scene "Starfield" {
    resolution 1280 x 720;
    seed 82931;
    field stars {
        splat {
            for i in 0..4000 {
                let h = hash2(vec2(float(i), 7.0));
                emit(vec2(h, hash2(vec2(float(i), 13.0))), 1.6, 0.8);
            }
        }
    }
    layer main {
        let d = field_sample(stars, uv);
        color = mix(#02040A, #FFFFFF, clamp(d, 0.0, 1.0));
    }
    export "starfield.png";
}
```

Expected: Four thousand deterministic stars splatted once, sampled
per pixel. Up to 16 fields per scene; `emit` is only legal inside a
`splat` block and `field_sample` only outside one.

### 14. Modules and projects

`import "lib/helpers.pf";` shares exported functions/consts/params/
materials; `import "lib/helpers.pf" as helpers;` namespaces them
(`helpers.glow_band(...)`), `import math.noise as noise;` aliases a
stdlib namespace, `pub` marks exports (no `pub` anywhere = export
everything, for old helper files), `pub import` re-exports. Missing/
cyclic/ambiguous/private imports are E1001 with original file:line.
Rebuilds use a bounded content-hash module cache
(`prismforge module-bench <file>` measures cold vs warm). `prismforge init demo` creates Prism.toml +
main.pf; build/package/clean manage outputs; compile-dir, watch and
sweep cover folders, live preview and parameter combinations. The LSP
(`prismforge lsp`) runs on the shared compiler frontend (same lexer,
parser, symbols and diagnostics as the CLI): completion (including
import paths), hover, definition, references, rename on resolved
symbols (including texture/render_target/pass declarations),
context completion (texture names in `sample_texture(`,
render targets in `sample_target(`/`depends`/`mask`/`pass ->`,
blend modes after `blend`), formatting (token-based,
comment-preserving, idempotent), signature help, quick-fix
code actions, semantic tokens, document links for imports and
incremental sync. Studio (web `/studio` and desktop) has a
cpu/gpu/jit/auto backend selector with honest availability
errors, keeps the last-good preview on error, shows compile
and render timings, and an optimize-report (-O2) view.

## How to use

Install: release binaries (Linux x86_64, SHA256SUMS) or
`cargo build --release [--features gpu,jit] [--features studio-desktop]`.
`prismforge doctor` checks capabilities.

CLI: list/palettes/info, render/preview/benchmark, batch/resume/random,
validate/metadata/contact-sheet/compare, check/compile (--format v3|v4,
default v4)/convert/run/export-video (animation to MP4 via external
ffmpeg; blood-port branch, not yet released), ir/tokens/
ast/disassemble/inspect/params, explain/fmt/lint/debug, profile/bench/
optimize-report (per-pass O0-O3 statistics; O1 fold/simplify/copy-prop,
O2 + SCCP/CSE/CFG-DCE/unreachable, O3 + loop unroll/register compaction;
texture programs optimized too; `ir`/`optimize-report` also print the typed HIR/CFG summary and verifier verdict),
emit-wgsl, watch/sweep/compile-dir, fuzz (deterministic mutational
fuzzing of lexer/parser/decoder/verifier/imports, JSON counts),
init/build/clean/package,
serve/lsp/mcp/doctor. Run `prismforge <command> --help` for flags.

Workflows: wallpaper (`render --design ... --resolution 3840x2160`),
stock pack (`batch --all --variations 5` + validate + metadata +
resume), parametric series (`sweep --param ...`), embed/share via .pfc
or playground `#code=` links, web Studio via `serve` + `/studio`.

Troubleshooting: E0402 type mismatch (convert with mix/rgb/vec2),
E0301 unknown name, missing `color =`, GPU subset rejection (use cpu/
auto), JIT feature/3D limits, black image (alpha/blend/linear values,
`debug --pixel`), slow render (`profile`, fewer octaves/iterations/
samples, JIT for 2D). JIT renders cache compiled layers in a
bounded process-wide cache keyed by optimized-IR hash + target
features + compiler version, so repeat renders and
`watch --backend jit` skip Cranelift code generation with
bit-identical pixels; common math builtins are emitted inline,
the rest share the VM implementation via host calls.

FAQ: not AI generation — deterministic mathematics; renders are yours
to sell (MIT engine); use centered_uv for geometry; reproduce with
same source + seed + params; full spec in docs/language-reference.md,
docs/grammar.ebnf, docs/bytecode-specification.md; 65 examples in
examples/ (including the animated halftone-sunrise loop).

## Live MCP control (AI agents)

PrismForge is an MCP (Model Context Protocol) server: an agent can
open, edit, diagnose, render and export the live document instead of
shelling out per change. JSON-RPC 2.0, MCP protocol 2025-03-26
(2025-06-18 / 2024-11-05 clients also accepted):
`initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`,
`resources/read`, `prompts/list` (empty). HTTP is streamable-HTTP
style single-endpoint `POST /mcp` with one JSON response per
request — no SSE stream, no server-initiated notifications, no
batching. Stdio is newline-delimited JSON-RPC.

Transports:

- `prismforge mcp` — headless core over stdio (no window, CI/agent
  friendly). Options: `--example <name>`, `--root <dir>` (repeatable
  extra allowed root for file tools).
- `prismforge mcp --http-port <port>` — headless core over loopback
  HTTP; prints URL + session token (`--http-port 0` picks a free
  port).
- `prismforge-ide --mcp` — same stdio server from the IDE binary.
- `prismforge-ide-blood --mcp` — Blood IDE stdio proxy to a spawned
  `prismforge mcp`.
- `prismforge-ide-blood --mcp-port <port>` — Blood IDE headless
  loopback HTTP server (no window; prints `url:` / `token:` lines,
  `POST /mcp` + `GET /health`, Bearer required; port 0 =
  OS-assigned). The Blood palette `mcp-start`/`mcp-stop` runs the
  same server against the live window document.
- `prismforge-ide --mcp-port <port>` — the IDE window hosts MCP over
  loopback HTTP sharing the window's document: MCP edits land in the
  editor/preview on the next frame, UI edits are visible to MCP
  `get_source`/`ide_status`. Token printed to stdout and shown in
  the status bar (`MCP 127.0.0.1:<port> · token …`, click for full
  connection details). Command palette (Ctrl+P) → "Start MCP
  Server" / "Stop MCP Server" (default port 8765) works in any
  running window.

Connect an agent (stdio):

```json
{
  "mcpServers": {
    "prismforge": { "command": "prismforge", "args": ["mcp"] }
  }
}
```

Connect to the live IDE window (HTTP):

```json
{
  "mcpServers": {
    "prismforge-ide": {
      "type": "http",
      "url": "http://127.0.0.1:8765/mcp",
      "headers": { "Authorization": "Bearer <session-token>" }
    }
  }
}
```

Tools (35): `ide_status`, `list_examples`, `list_generators`
(categories + counts), `list_palettes`, `list_profiles`,
`open_example` (embedded example, generator id, or
`examples/<name>.pf`), `open_file`, `new_scene`, `get_source`,
`set_source`, `apply_patch` (exact find/replace; errors when absent
or ambiguous), `insert_text` (offset or line/column), `save_file`,
`list_params`, `set_param` (clamped to the declared range like the
IDE sliders; `null` clears), `set_seed`, `set_palette` (palette id
or custom stops; replaces the scene's `main` palette, else first
declared), `set_profile` (art-director grade after render), `set_grade`
(exposure/contrast/saturation/vignette/bloom/tone/quality/samples;
partial merge, `clear`/`grade: null` resets), `inspect_ir` (IR +
HIR + optimize report), `optimize_report` (per-level pass stats),
`bytecode_info` (sections + disassembly),
`set_resolution`, `set_backend` (cpu/gpu/jit/auto, honest
availability), `render_preview` (PNG image content + timings, frame
hash, luminance stddev, diagnostics), `get_diagnostics`,
`format_source`, `export_image` (custom size/format),
`export_sequence` (pattern/dir, frames, fps), `animation_seek`,
`animation_play`, `animation_pause`, `list_commands`, `run_command`,
`screenshot_ide`.

Resources: `prismforge://source`, `prismforge://diagnostics`,
`prismforge://preview` (last-preview metadata, last-good across
compile errors), `prismforge://status`.

Example session (tool calls): `ide_status` → `open_example
{"name":"warp"}` → `list_params` → `set_param {"name":"strength",
"value":2.4}` → `render_preview {"width":640,"height":360}` (look at
the image) → `apply_patch` to tweak a colour → `get_diagnostics` →
`export_image {"path":"output/warp.png","width":3840,"height":2160}`.

Security and honest limits:

- HTTP binds `127.0.0.1` only and requires the per-session bearer
  token (`Authorization: Bearer <token>`); non-loopback
  `Host`/`Origin` headers are rejected (DNS-rebinding defence);
  payloads are capped at 4 MiB, source at 1 MiB, renders at
  16384 px per side / 64 Mpx, sequences at 600 frames.
- File tools are confined to the working directory plus `--root`
  directories; `..` traversal and symlink escapes outside those
  roots are rejected. `open_file`/`save_file` only touch `.pf`.
- The token is shown in the IDE / printed at startup and is never
  returned by tools.
- `screenshot_ide` is not available through MCP — the window is
  rendered by Rune tooling (`prismforge-ide --snap out.png --scene
  script --size 1600x1000 --settle`); the tool returns that guidance
  as an error. Use `render_preview` for the scene image.
- Headless `animation_play` records playing state; only the live
  window advances frames. Headless `render_preview` renders the
  current frame (seek first).
- Seed/palette/profile/resolution/backend are shared render
  settings: in the live window they mirror the generator browser
  and preview controls.
- GPU/JIT backends report honestly when not compiled in
  (`--features gpu` / `--features jit`); `auto` falls back to CPU.
