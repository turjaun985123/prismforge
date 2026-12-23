# PrismScript Language Reference

PrismScript (`.pf`) is PrismForge's statically typed, graphics-oriented
language. Programs compile to `.pfc` bytecode and run on a register VM
(CPU), generate WGSL for the GPU backend, or — with the optional
`jit` cargo feature and explicit `--backend jit` — compile each
layer to native machine code with Cranelift. The JIT is for
trusted local programs only; it supports all layer IR (builtins,
palettes and simulation fields via host callbacks sharing the VM
implementation) and rejects 3D scenes with a clear error.

## Program structure

```prismscript
import "lib/helpers.pf";          // exported functions/consts/params/materials
param scale: float = 4.0 range(1.0, 10.0);
const TAU: float = 6.2831853;
fn wave(p: vec2, f: float) -> float { return sin(p.x * f); }
material gold { base_color #D9A84A; metallic 1.0; roughness 0.2; }

scene "Name" {
    resolution 1280 x 720;
    seed 82931;
    background #050510;
    palette ocean { #041122, #0A5C7A, #00DDEE }
    layer main {
        blend screen;        // normal|additive|screen|multiply|overlay|soft_light|difference|lighten|darken
        opacity 0.9;
        let t = wave(centered_uv, scale);
        color = gradient(ocean, clamp(t + 0.5, 0.0, 1.0));
        alpha = 1.0;
    }
    circle sun { position vec2(0.4, 0.3); radius 0.3; fill #FFAA33; }
    effects { vignette(0.2); bloom(0.3); }
    metadata { title "Name"; keywords ["abstract"]; }
    export "name.png";
}
```

## Modules
`import "lib/helpers.pf";` brings exported declarations in
unqualified; `import "lib/helpers.pf" as helpers;` namespaces
them (`helpers.glow_band(uv, 6.0)`, `helpers.GAIN`);
`import lib.helpers;` is the dotted file form;
`import math.noise as noise;` aliases a stdlib namespace
(`noise.fbm(uv)`). `pub fn/const/param/material` are exported,
other declarations are private to their module — except that a
module with no `pub` at all exports everything (compatibility
with pre-module helper files). `pub import` re-exports.
Missing files, cycles, duplicate/ambiguous exports and private
access are E1001 errors naming the original file and line;
diagnostics inside imported modules point at their own file.
Module files may omit the scene; imported scenes are dropped.
Palettes stay scene-local. Compilation caches parsed modules and
compiled programs by content hash (bounded, clearable;
`PRISMFORGE_NO_MODULE_CACHE=1` disables;
`prismforge module-bench <file>` measures cold vs warm rebuilds).
`--param` overrides work through imports by original name or
`alias.name`.

## Types
`float`, `int`, `bool`, `vec2`, `vec3`, `vec4`, `color` (linear
RGB internally; hex literals are sRGB and converted), `mat3`,
`mat4` (column-major, like WGSL). Type annotations on
`let`/`var`/`const`/`param`/`fn` are checked
(`let m: mat3 = mat3_rotate(0.5);`).

`int` is a true integer type: `7 / 2 == 3`, `-7 / 2 == -3`
(truncation toward zero), `-7 % 3 == -1` (remainder keeps the
dividend's sign), exact for |value| <= 2^24 (f32 storage bound;
larger integer literals are float literals, and assigning one to
an `int` is a type error). `int(x)` truncates, `float(i)`
promotes; int promotes to float in mixed arithmetic, float never
silently becomes int. `for i in 0..8` gives an int counter.
Params may be `int` (range-checked, `--param n=7`) or `vec4`
(`--param tint=0.2,0.8,1.0,0.85`); matrix params are rejected.

Swizzles: `.x/.y/.z/.w` and `.r/.g/.b/.a`, multi-component
(`p.yx`, `c.rgb` -> color, `v.wzyx` -> vec4), lane-checked,
xyzw/rgba never mixed. `vec4` forms: `vec4(s)`, `vec4(x,y,z,w)`,
`vec4(vec3, w)`, `vec4(color, a)`, `vec4(vec2, vec2)`,
`vec4(vec2, z, w)`. `length`/`distance`/`normalize`/`dot` cover
vec4 fully (`length`/`distance` on vec3/vec4 measure all lanes; vec2 keeps xy).

Matrices: `mat3()`/`mat4()` identity, `mat3(s)` diagonal
(`mat4(s)` keeps w = 1), column constructors
`mat3(c0, c1, c2)`, scalar lists column-major, helpers
`mat3_translate(vec2)`, `mat3_rotate(angle)`, `mat3_scale(vec2)`,
`mat4_translate(vec3)`, `mat4_rotate_x/y/z(angle)`,
`mat4_scale(vec3)`, `transpose(m)`. Algebra: `mat * vec`
(vec2 under mat3 and vec3 under mat4 are homogeneous points;
`mat4 * vec3` divides by w), `vec * mat`, `mat * mat`,
columnwise `mat + mat` / `mat - mat`, scalar broadcast.
Matrix `.x/.y/.z/.w` reads a column. All of it lowers to the
existing register IR, so VM/JIT/WGSL and `.pfc` v3 all support
it unchanged. See `examples/vec4-matrices.pf`.

Structs and fixed arrays: `struct Transform2D { position: vec2,
rotation: float, scale: vec2 }` declares a value type;
`Transform2D { position: p, rotation: r, scale: s }` constructs
it (every field required, checked), `t.position` reads a field,
and `var` values support path assignment (`t.rotation += a;`,
`t.position.x = 0.5;`). Fixed arrays: `[#FF0000, #00FF00]`
literal, `[color; 4]` type, `colors[i]` indexing, `colors.len`.
Constant indices are bounds-checked at compile time; dynamic
indices are clamped to range (never out-of-bounds, no per-pixel
allocation). Arrays of structs and structs with array fields
work; nested arrays do not. Caps: 16 fields, array length
1..=64, flattened width 64 registers, no recursive structs.
Structs/arrays pass to and return from functions and cross
module boundaries (`pub struct`, `alias.Transform2D`); params
cannot be aggregates. No struct/array arithmetic. Lane
assignment works too (`v.x = 1.0;`, `c.rgb = rgb(...)`).
Aggregates flatten to consecutive registers and lower to
existing instructions, so VM/JIT/WGSL and `.pfc` v3 support
them unchanged. See `examples/structs-arrays.pf`.

## Textures

`texture name { path "assets/x.png"; }` or
`texture name { procedural checker|gradient|noise; size W x H;
cells N; seed S; color_a #...; color_b #...; }`, with
`color_space srgb|linear`, `filter nearest|linear`,
`wrap clamp|repeat|mirror`. Sample with
`sample_texture(name, uv) -> color` or
`sample_texture4(name, uv) -> vec4`. Path assets load
host-mediated relative to the entry source (no absolute
paths, no traversal outside the project tree, bounded size/
dimensions, sRGB decoded to linear); source-only compile
rejects them clearly. CPU/JIT exact; GPU explicit error.
`.pfc` v4 embeds pixels; v3 rejects textures.

## Render graph

`render_target name;` (max 32, `screen` reserved),
`pass name -> target|screen { depends a, b; mask m; blend ..;
opacity ..; statements }`, reusable
`pass_template blur(input) { .. }` instantiated as
`pass h -> b = blur(a);`. Passes execute in declaration
order; dependencies/masks/samples must reference
earlier-written targets (cycles/forward refs rejected); a
graph needs a `screen` pass; normal layers composite last.
Sample with `sample_target(name, uv) -> color` /
`sample_target4(name, uv) -> vec4` (bilinear clamp). CPU
only; GPU/JIT explicit errors. v4 sections 17/18; v3 rejects.

## Geometry builtins

`sd_bezier(p,a,b,c)`, `bezier_point(a,b,c,t)`,
`stroke(d,half_width)`, `fill(d,softness)`,
`linear_gradient(p,a,b)`, `radial_gradient(p,center,radius)`,
`repeat_uv(p,cells)`, `repeat_id(p,cells)`,
`sd_triangle(p,a,b,c)`, `sd_rounded_box(p,size,radius)`
(ids 75-84; CPU/JIT/WGSL; v4 geometry feature, v3 rejects).

## Built-in coordinates
- `uv` — 0..1, origin top-left
- `centered_uv` — aspect-correct, origin center, +y up
- `seed`, `pi`

## Statements
`let` (immutable), `var` + `= += -= *= /=`, `if/else`, bounded
`for i in a..b`, `return`, `color =`, `alpha =`. Recursion rejected.
`match x { 0 => { ... } 1 | 2 => { ... } _ => { ... } }` on an
int/float/bool scrutinee with literal patterns (default `_`
required, duplicates rejected). `while cond budget N { ... }`
is the only while form: the budget (1..=100000) is a verifiable
iteration cap — `continue` consumes it too — and unbounded
`while` is a compile error. `break`/`continue` work in `for`
and `while` (innermost loop; `match` does not capture them).
Return-path check: every function path must return (`if/else`
and `match` need all branches; loops never count), and `return`
outside a function is an error. See `examples/control-flow.pf`.

Backend capability matrix (`prismforge capabilities` prints it
from the same table in code):

| feature | cpu (VM) | gpu (WGSL) | jit |
| --- | --- | --- | --- |
| 2D layers + blend + opacity | yes | yes | yes |
| background | yes | yes | yes |
| all builtins incl. noise family | yes | yes (exact hash port) | yes |
| palettes | yes | yes | yes |
| if/for/while/match/break/continue | yes | yes | yes |
| vec4/mat/struct/array/int | yes | yes | yes |
| simulation fields | yes | yes (host field) | yes |
| effects + particles | yes | yes (host post) | yes (host post) |
| 3D scenes / material textures | yes | explicit error | explicit error |

GPU mode errors explicitly on unsupported programs; `auto`
falls back to CPU. CPU/GPU diff over the 2D corpus is asserted
in CI (llvmpipe, max channel diff <= 0.02; the SplitMix64 hash
is emulated exactly in WGSL, so noise matches bit-for-bit in
the hash). See `examples/gpu-parity.pf`.

JIT parity: differential vs VM <= 1e-4 over every builtin,
blend modes, effects, palettes, simulation fields, particles
and the P2 examples. Inline in Cranelift: arithmetic/control
flow plus common builtins (length/distance/dot/normalize/
rotate/hsv/luminance/round/glow/SDF shapes/smooth-union and
the earlier math set); host fallback (exact VM code) only for
noise/fbm/ridged/worley/curl/domain_warp/random, palette and
field sampling, and `mod`.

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
the declared sequence. Animation exports to `.pfc` v4 (the
default `compile` format, feature-flagged in the header);
`--format v3` and `convert --to v3` error clearly instead of
dropping it. Playground and Studio have a frame slider.
See `examples/animation.pf`.

Halftone screens: no builtin — a dot screen is a user function
over `rotate`/`floor`/`length`/`smoothstep`/`hash2`, identical
on cpu/gpu/jit. Work in aspect-correct coordinates
(`vec2(uv.x * aspect, uv.y)`), rotate by the ink's screen
angle, scale by the dot pitch (`cells` = rows per image
height), and sample the density/colour field **at the cell
centre** (`rotate((floor(q) + 0.5) / cells, -angle)`), never
per pixel, so dots stay circular with one radius per dot.
Radius is area-proportional, `r = 0.7071 * sqrt(clamp(density,
0, 1))` in cell units (0.5 = dots touch, 0.707 = merged
solid), edged with `1 - smoothstep(r - aa, r + aa, dist)`.
One layer per ink at its own angle (e.g. navy +15°, coral
−15°, green 45°, yellow 0°), light to dark, `blend normal`,
alpha = dot mask; unrotated screens can use
`repeat_uv`/`repeat_id` directly. Traps: `fract(x)` is
`x - trunc(x)`, not `x - floor(x)` — rotated coordinates go
negative, so write `q - floor(q)` (float `%` is `rem_euclid`
and safe); there is no resolution builtin (only `aspect`), so
the edge width `aa` is a param tied to render height
(~1.2 px of edge, e.g. aa ≈ 0.07 at 44 rows/720p, scaled by
`720 / height`) and is the only anti-aliasing on the
single-sample animation path; per-dot `hash2` jitter must be
seeded by cell, not time, or the print boils. Worked example:
`examples/halftone-sunrise.pf` (per-ink screens over cream
paper, solid silhouettes, seamless sunrise/sunset loop; a
top-level example, not a generator-pack design).

Seamless loops: the period is `period = frames / fps` from
the declaration. Every moving element must be periodic with
it: phase from `loop_time(time, period) / period`, integer
cycles per loop for `sin(2π · k · time / period)` motion,
`frame % k` only when `k` divides `frames`, wrapping motion
traversing exactly one wrap width per period
(`speed * period == wrap_width`). A `param period` must be
kept in sync by hand — params cannot drive the literal
`frames`/`fps`. Export renders frames `0 .. frames-1`
(half-open); frame `frames` ≡ frame 0 for a periodic scene
and is never encoded (a duplicate closing frame would dwell
for two frame durations at every loop).

Video export: `prismforge export-video file.pf|file.pfc`
(alias `export_video`) renders frames `0 .. N-1` and encodes
H.264 MP4 (libx264, yuv420p, High profile, BT.709, faststart,
no audio) by piping raw frames to an external `ffmpeg` —
not bundled, no new dependency; a build with `libx264` is
required and checked before rendering (`apt install ffmpeg` /
`brew install ffmpeg` / `winget install ffmpeg`, or
`--ffmpeg PATH` / `$PRISMFORGE_FFMPEG`). Flags: `-o/--output`
(default `<input-stem>.mp4` beside the input), `--fps`
(default declared, else 30; `(0, 240]`), `--frames` (default
declared; `1..=100000`), `--duration` (alternative;
`N = round(duration * fps)`), `--resolution WxH` (default
scene; both dimensions even, odd errors), `--crf 0..51`
(default 18), `--preset` (x264 preset, default `medium`),
`--backend cpu|gpu|jit|auto` (default `cpu`), `--param k=v`
(repeatable; error on `.pfc`), `--ffmpeg PATH`,
`--keep-frames DIR` (also write `frame-{frame:04}.png` per
frame), `--overwrite`. `--frames`/`--duration` are mutually
exclusive; no `animation` declaration and no
`--frames`/`--duration` is an error (loop length never
guessed). After encoding, frame `N` is rendered in memory,
diffed against frame 0, and non-closure is warned about, not
failed. Manual equivalent: `run file.pf --frames 0..N -o
'frames/frame-{frame:04}.png'` then `ffmpeg -framerate F
-start_number 0 -i frames/frame-%04d.png -an -vf
scale=in_range=pc:out_range=tv:out_color_matrix=bt709 -c:v
libx264 -pix_fmt yuv420p -profile:v high -crf 18 -preset
medium -colorspace bt709 -color_primaries bt709 -color_trc
bt709 -movflags +faststart out.mp4`. Status: `export-video`
and `examples/halftone-sunrise.pf` are on the `blood-port`
branch, unverified until CI, not in a release yet.

## Standard library (all typed, CPU + most on GPU)
Every builtin has a centralized signature (parameter names/types,
optionality, return type) used by the typechecker and the LSP:
wrong argument types/counts are E0402/E0601 compile errors naming
the expected signature. Named arguments are validated and
reordered for builtins, `gradient`/`palette` and user functions
(`clamp(max: 1.0, x: v, min: 0.0)`, `fbm(p, octaves: 6)`);
unknown/duplicate names and missing required arguments are E0601.
An omitted optional parameter before a provided one is filled
with 0.0. `mix`/`lerp` endpoints must be compatible (float
promotes); `dot`/`distance` operands must be the same vector
type. Parameter names: `random(p, [salt])`, `hsv(h, s, v)`,
`sample_field(p)`.
Math: sin cos tan atan2 abs exp log sqrt pow min max clamp saturate
floor ceil round fract sign step smoothstep mix lerp remap int trunc
Vector: length distance dot normalize rotate cross vec2 vec3 vec4 mat3
mat4 mat3_translate/rotate/scale mat4_translate/rotate_x/rotate_y/
rotate_z/scale transpose
Color: rgb hsv luminance gradient(palette, t) — stops interpolate
with smoothstep easing
Noise: noise(p, [salt]) fbm(p, [octaves], [salt])
ridged(p, [octaves], [salt]) worley(p, [salt]) curl(p, [salt])
domain_warp(p, strength, [salt]) random(p, [salt]) hash2(cell, [salt])
voronoi(p, [salt]) -> vec3(f1, f2, id). Salt selects an independent
noise stream from the scene seed (0/omitted = default stream); pass
it positionally, since an omitted optional before it fills with 0.0.
SDF: sd_circle sd_box sd_ring sd_segment sdf_union
sdf_intersection sdf_difference sdf_smooth_union glow
Field: sample_field(uv) for simulation declarations;
field_sample(name, uv) for named density fields (below).
Built-in variables: uv, centered_uv, seed, time, frame, fps, aspect
(render width/height).

Namespaces (qualified access, no import needed; flat names keep
working, identical lowering): `math.*` (sin/cos/.../mix/remap),
`vector.*` (vec2/vec3/length/dot/distance/normalize/rotate),
`color.*` (rgb/hsv/luminance/gradient/palette), `noise.*`
(noise/fbm/worley/ridged/curl/domain_warp), `sdf.*` (sd_circle/
sd_box/sd_ring/sd_segment/sdf_union/sdf_smooth_union/
sdf_intersection/sdf_difference), `geometry.*` (rotate/glow/
domain_warp), `sampling.*` (random/sample_field), `animation.*`
(step/smoothstep/mix/lerp); `math.noise.fbm` also resolves.
Unknown namespace/member: E0302 with the valid list.

## Scene resources
- `particles name { count; seed; size; opacity; steps; flow; color }`
  deterministic spawn, curl-noise advection, additive splat
- `simulation name { resolution; iterations; feed; kill; }`
  Gray-Scott reaction diffusion, sampled with sample_field(uv).
  Extended form: `resolution W x H;` (rectangular grid),
  `diffusion_a`/`diffusion_b`, `seed_blobs N` (deterministic blob
  seeding instead of noise seeding)
- `field name { [resolution W x H;] splat { statements } }`
  named density field (max 16): the splat block runs once on the
  host with a particle seed stream derived from the scene seed;
  `emit(pos, radius_cells, amount);` splats a Gaussian; layers read
  it bilinearly with `field_sample(name, uv)`. Default grid scales
  with render size. `emit` outside a splat block and
  `field_sample` inside one are compile errors
- 3D: `camera`, `environment`, `plane|sphere|box|cylinder|torus`,
  `area_light|point_light`, `material` assignment; ray-marched SDF
  with soft shadows and specular
- Materials: `base_color`, `emissive`, `metallic`, `roughness`,
  `ior` (1..3, glass ~1.5), `transmission` (0..1; refraction
  through closed objects, Fresnel-blended), and a procedural
  `texture {}` block evaluated per surface point:

  ```prismscript
  material marble {
      base_color #EDEAE2; roughness 0.3;
      texture {
          let vein = exp(-abs(sin((surface_uv.x * 5.0
              + fbm(surface_uv * 4.0, 4) * 4.5) * 3.14159)) * 4.0);
          albedo = mix(#EDEAE2, #2E3440, vein * 0.85);
          height = vein;              // bump (normal tilt)
          roughness = 0.2 + vein * 0.4;
          // metallic = ...;          // also available
      }
  }
  ```

  Texture inputs: `surface_uv` (plane: world XZ units; sphere:
  spherical 0..1 with a back seam; box/cylinder/torus:
  dominant-axis projection of local position), `surface_pos`
  (vec3 world), `surface_normal` (vec3); `uv` aliases
  `surface_uv`. Outputs: `albedo = color;`, `height = float;`,
  `roughness = float;`, `metallic = float;` (at least one
  required). User functions, consts, params and palettes are in
  scope, same as layers.
- Camera depth of field: `camera { aperture 0.22;
  focus_distance 5.5; }` plus `render { samples 16; }`
  (aperture is lens radius in world units, 0 = pinhole;
  focus_distance 0 = distance to target; samples default 16 when
  aperture > 0, max 64; deterministic per-pixel jitter)

## Effects
exposure, contrast, saturation, vignette, bloom, grain — applied in
source order after compositing.

## Commands
check, compile (-O0..-O3), run (--param, --backend cpu|gpu|jit|auto;
--param overrides are enforced against declared type/range/finite
and rejected for .pfc inputs, duplicate --param is an error;
--frame N / --frames A..B for animation), export-video
(animation to MP4 via external ffmpeg; blood-port branch, not
yet released — see Animation above),
render (.pf/.pfc), ir [--optimized] [-O0..-O3], optimize-report
[-O0..-O3] (per-pass stats: O1 copy-prop/fold/simplify/branch-simplify,
O2 + SCCP/unreachable/CSE/CFG-DCE incl. texture programs, O3 + small
loop unroll/register compaction; O0 identity/validation; typed HIR/CFG summary + verifier verdict in ir/optimize-report), tokens, ast, disassemble,
inspect, params, explain, fmt, lint, debug --pixel, profile,
emit-wgsl, watch, init/build/clean/package, sweep, compile-dir, lsp
(shared compiler frontend: resolved-symbol definition/references/
rename, multi-diagnostics with codes + quick fixes, semantic
tokens, document links, import-path completion, incremental sync),
serve (gallery at /, Studio at /studio)
