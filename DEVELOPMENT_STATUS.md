# Development Status

## V1 (complete, CI-verified)
100 procedural generators, 50 palettes, batch/resume/similarity,
contact sheets, metadata, SDF ray marching, formats
(JPEG/PNG/WebP/TIFF/BMP), local web GUI, wgpu GPU backend
(6 design ports, llvmpipe-verified; real-GPU verdict is the user's).

## V2 PrismScript (Milestones 1-9, CI-verified 2026-12-22)
| Milestone | State |
|---|---|
| 1 Minimum compiler | Done: lexer/parser/AST/typecheck/IR/.pfc+verifier/VM |
| 2 Procedural art language | Done: fn/var/if/for/params/palettes/effects, 10 examples |
| 3 Toolchain | Done: optimizer, disassemble, inspect, params, explain, fmt, lint, debug, profile, tokens, ast |
| 4 Layers & geometry | Done: 9 blend modes, alpha, SDF lib, shapes, 25 examples |
| 5 Simulations & materials | Done: particles, Gray-Scott, materials |
| 6 3D scene compiler | Done: camera/lights/objects, ray-marched SDF, 50 examples |
| 7 Productivity | Done: watch, Prism.toml projects, imports, sweep, compile-dir, metadata sidecars, VS Code files, LSP |
| 8 Advanced backends | Done: WGSL generation + GPU script execution (llvmpipe), measured scalar-vs-batched VM |
| 9 Studio | Done: /studio editor, /api/run, param sliders, example browser |

## Honest limits
- GPU script backend supports a subset (single layer, no
  if/for/palette/simulation yet) with clear errors, no silent fallback
  in explicit GPU mode; auto mode falls back with a message.
- Functions are inlined; recursion rejected; return inside nested
  blocks works via return slot.
- Material texture blocks are parsed but not yet shaded; materials
  shade via base_color/metallic/roughness/emissive.
- 3D is ray-marched SDF (no triangle meshes, no refraction/DOF).
- LSP is minimal (diagnostics + hover), not full-featured.
- Studio is a web page served by `prismforge serve`, not a desktop app.
- JIT backend not implemented; VM + GPU are the backends.
- Real-GPU (Vega 7) speed/appearance verdict remains the user's;
  CI GPU proof is llvmpipe software Vulkan.
