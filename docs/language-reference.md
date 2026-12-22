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
`float`, `int` (float-backed), `bool`, `vec2`, `vec3`, `color`
(linear RGB internally; hex literals are sRGB and converted).
Member access: `.x/.y/.z`, `.r/.g/.b`. No implicit vec->scalar.

## Built-in coordinates
- `uv` — 0..1, origin top-left
- `centered_uv` — aspect-correct, origin center, +y up
- `seed`, `pi`

## Statements
`let` (immutable), `var` + `= += -= *= /=`, `if/else`, bounded
`for i in a..b`, `return`, `color =`, `alpha =`. Recursion rejected.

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
floor ceil round fract sign step smoothstep mix lerp remap
Vector: length distance dot normalize rotate vec2 vec3
Color: rgb hsv luminance gradient(palette, t)
Noise: noise fbm ridged worley curl domain_warp random(p, [salt])
SDF: sd_circle sd_box sd_ring sd_segment sdf_union
sdf_intersection sdf_difference sdf_smooth_union glow
Field: sample_field(uv) for simulation declarations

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
  Gray-Scott reaction diffusion, sampled with sample_field(uv)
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
and rejected for .pfc inputs, duplicate --param is an error),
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
