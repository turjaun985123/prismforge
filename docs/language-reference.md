# PrismScript Language Reference

PrismScript (`.pf`) is PrismForge's statically typed, graphics-oriented
language. Programs compile to `.pfc` bytecode and run on a register VM
(CPU), or generate WGSL for the GPU backend.

## Program structure

```prismscript
import "lib/helpers.pf";          // functions/consts/params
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
Math: sin cos tan atan2 abs exp log sqrt pow min max clamp saturate
floor ceil round fract sign step smoothstep mix lerp remap
Vector: length distance dot normalize rotate vec2 vec3
Color: rgb hsv luminance gradient(palette, t)
Noise: noise fbm ridged worley curl domain_warp random(cell, seed)
SDF: sd_circle sd_box sd_ring sd_segment sdf_union
sdf_intersection sdf_difference sdf_smooth_union glow
Field: sample_field(uv) for simulation declarations

## Scene resources
- `particles name { count; seed; size; opacity; steps; flow; color }`
  deterministic spawn, curl-noise advection, additive splat
- `simulation name { resolution; iterations; feed; kill; }`
  Gray-Scott reaction diffusion, sampled with sample_field(uv)
- 3D: `camera`, `environment`, `plane|sphere|box|cylinder|torus`,
  `area_light|point_light`, `material` assignment; ray-marched SDF
  with soft shadows and specular

## Effects
exposure, contrast, saturation, vignette, bloom, grain — applied in
source order after compositing.

## Commands
check, compile (-O0..-O3), run (--param, --backend cpu|gpu|auto),
render (.pf/.pfc), ir [--optimized], tokens, ast, disassemble,
inspect, params, explain, fmt, lint, debug --pixel, profile,
emit-wgsl, watch, init/build/clean/package, sweep, compile-dir, lsp,
serve (gallery at /, Studio at /studio)
