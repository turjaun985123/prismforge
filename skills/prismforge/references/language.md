# PrismScript language reference (agent summary)

Authoritative docs in repo: `docs/language-reference.md`,
`docs/grammar.ebnf`, `docs/bytecode-specification.md`,
`examples/*.pf` (65 programs). This file is the working summary.

## Program skeleton

```prismscript
import "lib/helpers.pf";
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
        blend screen;
        opacity 0.9;
        let t = wave(centered_uv, scale);
        color = gradient(ocean, clamp(t + 0.5, 0.0, 1.0));
        alpha = 1.0;
    }
    effects { vignette(0.2); bloom(0.3); }
    metadata { title "Name"; keywords ["abstract"]; }
    export "name.png";
}
```

## Types and values

- `float`, `int` (true integer: truncating `/`, dividend-sign
  `%`, exact to 2^24, promotes to float), `bool`, `vec2`, `vec3`,
  `vec4`, `color` (linear RGB internally), `mat3`, `mat4`
  (column-major; `mat3_translate/rotate/scale`,
  `mat4_translate/rotate_x/y/z/scale`, `transpose`, `mat*vec`,
  `vec*mat`, `mat*mat`; multi-component swizzles `.yx/.rgb/.wzyx`).
- Hex colors `#RGB`, `#RRGGBB`, `#RRGGBBAA` are sRGB, converted to
  linear. Color arithmetic: `color+color`, `color*float`,
  `float*color`. No implicit vec→scalar, no color↔vec4.
- Member access `.x/.y/.z`, `.r/.g/.b`. Constructors `vec2(x,y)`,
  `vec2(s)`, `vec3(x,y,z)`, `rgb(r,g,b)`, `hsv(h,s,v)`.
- Type inference on `let`; annotations optional (`let x: float = …`).
- Structs: `struct T { pos: vec2, rot: float }`, literal
  `T { pos: p, rot: r }` (all fields, checked), `t.pos`, path
  assignment on `var` (`t.rot += a;`, `t.pos.x = 0.5;`). Fixed
  arrays: `[a, b, c]`, type `[color; 3]`, `a[i]` (const index
  bounds-checked, dynamic clamped), `a.len`. Arrays of structs
  and array fields OK; nested arrays no. Caps: 16 fields, len
  1..=64, 64 flattened registers, no recursive structs, no
  aggregate params/arithmetic. Lane assignment `v.x = 1.0;`,
  `c.rgb = …;`.

## Built-in coordinates

- `uv` — 0..1, origin top-left, +y down.
- `centered_uv` — aspect-correct, origin center, +y up.
- `seed`, `pi`.
- Material texture blocks: `surface_uv`, `surface_pos` (vec3),
  `surface_normal` (vec3); `uv` aliases `surface_uv`.

## Statements and control flow

`let` immutable; `var` + `= += -= *= /=`; `if/else`; bounded
`for i in a..b`; `match x { 0 => { } 1 | 2 => { } _ => { } }`
(literal patterns, `_` required, duplicates rejected);
`while cond budget N { }` only (N 1..=100000 verifiable cap,
`continue` consumes budget, unbounded while is an error);
`break`/`continue` (innermost loop, match doesn't capture);
`return` (functions; every path must return — if/else and match
need all branches, loops never count); `color = …;` `alpha = …;`
in layers. Comparisons `< <= > >= == !=`, logic `&& || !`.
Functions are typed, inlined, recursion (direct/indirect) rejected.
Named arguments: `fbm(p, octaves: 6)` — validated and reordered
for builtins, gradient/palette and user functions; unknown,
duplicate or missing-required arguments are E0601. Builtin calls
are type-checked against centralized signatures (E0402 on wrong
types, e.g. `sin(uv)`). Every layer must assign
`color` a color value.

## Backends

Full 2D on cpu/gpu/jit: layers+blend+opacity, background,
palettes, control flow, simulation fields, all builtins
(WGSL emulates the SplitMix64 hash exactly), effects/particles
as host post. 3D scenes/material textures: cpu only, explicit
error on gpu/jit, `auto` falls back. `prismforge capabilities`
prints the matrix from code.

JIT: same 2D surface, differential <=1e-4 vs VM; inline
Cranelift builtins except noise family/random/palette/field/mod
(exact VM host code).

Animation: `animation { fps 30; frames 90; }`,
`export_sequence "frames/frame-{frame:04}.png";`, inputs
time/frame/fps (time=frame/fps exact), helpers ease_*/keyframe/
pulse/loop_time/pingpong. CLI --frame/--frames A..B. .pfc v4
default compile carries animation; --format v3 fails clearly;
convert --to v4 migrates legacy files.
Seamless loops: period = frames/fps; phase =
loop_time(time, period)/period; integer cycles/loop for sin
motion; frame % k only if k | frames; wrap motion traverses
exactly one wrap width/period (speed*period == wrap); param
period synced by hand (params cannot drive frames/fps).
Frames 0..N-1 encoded; frame N ≡ frame 0, never encoded.
Video: `export-video file.pf|file.pfc` (alias export_video)
-> MP4 via external ffmpeg+libx264, not bundled (install:
apt/brew/winget ffmpeg; --ffmpeg/$PRISMFORGE_FFMPEG override;
checked pre-render, no fallback codec). Flags -o/--fps/
--frames XOR --duration/--resolution (even dims)/--crf 18/
--preset medium/--backend/--param/--ffmpeg/--keep-frames/
--overwrite; details references/cli.md. Loop-closure diff
(frame N vs 0) warned, not failed. Blood-port branch,
unverified until CI, not released yet.

Halftone: no builtin — user fn (rotate/floor/length/
smoothstep/hash2), all backends identical. p =
vec2(uv.x*aspect, uv.y); per-ink angle (navy +15°, coral
-15°, green 45°, yellow 0°); q = rotate(p, angle)*cells
(cells = dot rows/height); sample density/colour AT CELL
CENTRE rotate((floor(q)+0.5)/cells, -angle), never per
pixel. r = 0.7071*sqrt(clamp(density,0,1)) cell units,
mask = 1-smoothstep(r-aa, r+aa, dist); layer/ink light->dark
blend normal; unrotated screens: repeat_uv/repeat_id.
fract(x) = x-trunc(x) trap: use q-floor(q) (float % is
rem_euclid, safe). No resolution builtin: aa param tied to
height (~0.07 @44 rows/720p, scale 720/height), sole AA on
single-sample animation path. hash2 jitter by cell, not
time. Example examples/halftone-sunrise.pf.

## Standard library

- Math: sin cos tan atan2 abs exp log sqrt pow min max clamp
  saturate floor ceil round fract sign step smoothstep mix lerp remap
  - `step(edge, x)` — edge first. `smoothstep(e0, e1, x)`.
  - `mix(a, b, t)` works for float/vec/color.
- Vector: length distance dot normalize rotate
- Color: rgb hsv luminance gradient(palette, t)
- Noise: noise fbm(p, octaves) ridged worley curl domain_warp
  random(p, [salt]) — deterministic, thread-independent.
- SDF: sd_circle sd_box sd_ring sd_segment sdf_union
  sdf_intersection sdf_difference sdf_smooth_union(a,b,k) glow(d,w)
- Simulation: sample_field(uv)

## Layers, shapes, effects

- `layer name { blend MODE; opacity F; … }` — modes: normal
  additive screen multiply overlay soft_light difference lighten
  darken. Composite in source order over `background`.
- Shapes: `circle name { position vec2(..); radius F; fill #hex; }`,
  rect, ring, line — compiled to antialiased SDF layers.
- Effects in source order after compositing: exposure, contrast,
  saturation, vignette, bloom, grain.

## Materials, 3D, particles, simulation

```prismscript
material marble {
    base_color #EDEAE2; roughness 0.3;
    texture {
        let vein = exp(-abs(sin((surface_uv.x * 5.0
            + fbm(surface_uv * 4.0, 4) * 4.5) * 3.14159)) * 4.0);
        albedo = mix(#EDEAE2, #2E3440, vein * 0.85);
        height = vein;                 // bump normal tilt
        roughness = 0.2 + vein * 0.4;  // metallic also available
    }
}
material glass { base_color #FFFFFF; ior 1.5; transmission 1.0; }

scene "Studio" {
    resolution 1280 x 720; seed 82931;
    camera { position vec3(0.0,1.5,5.0); target vec3(0.0,0.6,0.0);
             focal_length 60.0; aperture 0.22; focus_distance 5.5; }
    environment { color #F3EBE0; intensity 0.6; }
    plane floor { position vec3(0.0,0.0,0.0); material marble; }
    sphere orb { position vec3(0.0,1.05,0.0); radius 0.55; material glass; }
    cylinder podium { position vec3(0.0,0.25,0.0); radius 1.2; height 0.5; material marble; }
    torus trim { position vec3(0.0,0.5,0.0); major_radius 1.2; minor_radius 0.03; material marble; }
    area_light key { position vec3(-3.0,5.0,3.0); color #FFF2DB; intensity 14.0; }
    render { samples 16; }
    export "studio.png";
}
```

- 3D is ray-marched SDF: soft shadows, specular, refraction
  (Snell/Fresnel/TIR, single bounce), DOF (aperture = lens radius,
  0 = pinhole; samples ≤ 64, deterministic jitter).
- `particles name { count; seed; size; opacity; steps; flow; color }`
  deterministic spawn, curl advection, additive splat.
- `simulation name { resolution; iterations; feed; kill; }`
  Gray-Scott; read with `sample_field(uv)` in a layer.

## Parameters, imports, projects

- `param` + range; override `--param scale=6.0`; reflect with
  `prismforge params`; vary with `sweep`. Overrides are enforced
  (declared type, range, finite; color `#RRGGBB`, vec2 `x,y`,
  vec3 `x,y,z`, bool `true|false`); unknown/out-of-range values
  and `--param` on `.pfc` are errors.
- `import "path.pf";` brings exported functions/consts/params/materials;
  `import "path.pf" as alias;` namespaces them (`alias.fn(...)`,
  `alias.CONST`); `import math.noise as noise;` aliases a stdlib
  namespace;
- Stdlib namespaces need no import: `noise.fbm(uv)`, `math.sin(x)`,
  `color.hsv(h,s,v)`, `sdf.sd_circle(p,r)`, `vector.length(p)`,
  `geometry.glow(d,w)`, `sampling.random(p)`,
  `animation.smoothstep(a,b,t)`, `math.noise.fbm(uv)` — same
  checking/lowering as flat names (which keep working). Unknown
  namespace/member = E0302 with valid list; wrong-namespace
  builtin (`math.fbm`) rejected. Example: `examples/namespaces.pf`. `pub` = exported, non-`pub` = private (module with no
  `pub` exports everything); `pub import` re-exports. Missing/cyclic/
  ambiguous/private imports are E1001 with original file:line.
  Content-hash module cache; `module-bench` measures cold vs warm.
- `Prism.toml` project: `init/build/clean/package`.

## Diagnostics

Coded errors E0101–E0901 with file:line:col, source snippet, caret,
suggestion (`prismforge explain E0402`). Common: unknown
variable/function (did-you-mean), type mismatch, duplicate name,
immutable assignment, recursion, color assigned non-color, invalid
hex/number/string. Fix the program; never suppress.
