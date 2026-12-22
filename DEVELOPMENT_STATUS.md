# Development Status

## V3 compiler upgrade sprint (in progress)
PR1 (baselines and correctness locks) landed first: `prismforge
bench` corpus + JSON stage timings, determinism hash locks across
runs/thread counts/bytecode roundtrip, and documented+tested
O0/O1/O2/O3 semantics (O1 folding only, O2 DCE only without
jumps, O3 == O2 today, texture programs unoptimized). The V2 VM
baseline medians from the PR1 CI bench run are recorded below;
the V3 goal is >=2x median CPU VM throughput on representative
2D scripts versus this baseline, same machine class, plus no
per-pixel heap allocation in the VM hot path (PR2).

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
| 7 Productivity | Done: watch, Prism.toml projects, imports, sweep, compile-dir, metadata sidecars, VS Code files, full LSP (completion/definition/symbols/references/rename/formatting/signature help) |
| 8 Advanced backends | Done: WGSL generation + GPU script execution (llvmpipe), measured scalar-vs-batched VM |
| 9 Studio | Done: /studio editor, /api/run, param sliders, example browser; desktop app `prismforge-studio` (`--features studio-desktop`, eframe/egui) mirroring it, headless `--smoke` CI-verified |

## Honest limits
- GPU script backend supports a subset (single layer, no
  if/for/palette/simulation yet) with clear errors, no silent fallback
  in explicit GPU mode; auto mode falls back with a message.
- Functions are inlined; recursion rejected; return inside nested
  blocks works via return slot.
- Material textures shade per surface point (albedo/height bump/
  roughness/metallic outputs, surface_uv/surface_pos/surface_normal
  inputs); bump is a normal tilt from finite-differenced height,
  not displacement, and sphere UVs have a seam at the back.
- Refraction (ior/transmission) bends rays through closed SDF
  objects with Snell at entry/exit and Fresnel blending; it is a
  single-bounce approximation: no caustics, no dispersion, no
  absorption beyond a base-color tint, transmissive objects dim
  shadows instead of focusing light, and open surfaces (plane)
  never exit so they stay opaque.
- Depth of field (camera aperture/focus_distance, render samples)
  is jittered lens sampling, deterministic per pixel; sample count
  is the quality knob (default 16 when aperture > 0).
- 3D is ray-marched SDF (no triangle meshes).
- Studio exists both as a web page served by `prismforge serve`
  (`/studio`) and as a native desktop app (`prismforge-studio`,
  feature `studio-desktop`, off by default, eframe/egui glow backend).
  CI builds it and runs its headless `--smoke` check (example load,
  compile, preview render, parameter extraction) plus unit tests, but
  CI has no display: actual window interaction, layout and appearance
  verdicts are the user's, on a real machine. PNG export writes to a
  typed path (no native file dialog).
- JIT backend (`--features jit`, explicit `--backend jit`):
  Cranelift native code per layer, trusted local programs only.
  All layer IR is supported (builtins/palette/field via host
  callbacks sharing the VM implementation; particles/effects
  host-side as on CPU). 3D scenes with objects are rejected with
  a clear error. Off by default; without the feature the flag
  explains the rebuild.
- Real-GPU (Vega 7) speed/appearance verdict remains the user's;
  CI GPU proof is llvmpipe software Vulkan.
