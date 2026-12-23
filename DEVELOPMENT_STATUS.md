# Development Status

## v2.2.0 — Blood IDE 1:1 gap-close

Blood IDE parity complete: custom editor (highlight/squiggles/
hover), native zenity/kdialog dialogs + picker fallback, MCP HTTP
(headless `--mcp-port` + palette start/stop), gallery grade via
`set_grade`, IR/bytecode panels via `inspect_ir`/
`optimize_report`/`bytecode_info` (35 MCP tools), scenes
highlight/hover/picker/gallery-grade, `--tree`, `--script`
typing-sync. Evidence: ci-blood + ci-mcp probes, parity matrix in
docs/blood-ide.md. Real-window/real-GPU verdicts remain the
user's. Detail: CHANGELOG 2.2.0.

## v2.1.0 released (2026-12-23)

Live MCP control (31 tools, stdio `prismforge mcp` /
`prismforge-ide --mcp`, loopback HTTP `--mcp-port` with
per-session token sharing the IDE window's document) and the IDE
design round (violet-cyan glass system matching the approved
concept references, headless CI scene PNGs) ship on top of
v2.0.0. `screenshot_ide` is guidance-only through MCP (Rune
`--snap` tooling); real-window/real-GPU verdicts remain the
user's. Detail: CHANGELOG 2.1.0.

## v2.0.0 released (2026-12-23)

V3 compiler upgrade (PR1-5, P1, P2, P3), Rune IDE
(`prismforge-ide`, feature `ide-rune`) and the
generators-are-examples migration ship as 2.0.0.
Gate-by-gate evidence: `docs/acceptance-matrix.md`
(11 pass, 3 deferred — 2x VM goal measured 1.22x, batch
perf ~18 min CI for 100 examples at 640x360 standard,
3D GPU/JIT/mesh — 2 awaiting real-GPU/window user
verdicts).

## Documentation guide
`site/docs.html` (GitHub Pages) teaches end to end: architecture/
pipeline/determinism/backends/limits, 10 CI-compile-checked
PrismScript lessons opening prefilled in the playground
(`#code=` hash), CLI reference/workflows/troubleshooting/FAQ.
Offline mirror: `docs/guide.md`.

## V3 compiler upgrade sprint (complete in v2.0.0)

### V3 P3 complete; perf remainder + 3D deferred honestly
Slices 1-6 landed: bytecode v4, fuzzing, textures, render
graph, geometry, tooling. Slice 7 (predecoded instructions /
superinstructions / register-liveness allocation / portable
SIMD) is deferred: same-CPU before/after measurement is not
available in this sprint and the VM hot loop already uses
stack registers, id dispatch and backward-branch budget
accounting; measured state remains PR2 geomean 1.22x +
optimizer ~1.0-1.19x same-runner O0->O3 (ci-script
51085309872: stress 1.01x, aurora 1.19x, marble 1.06x) —
short of the 2x goal, not claimed otherwise. 3D GPU/JIT/mesh
remains V3.x per plan: CPU 3D yes, GPU/JIT explicit errors.

### V3 P3 slice 6: tooling (done, CI green)
All 8 workflows green on 0dec60a (core 51086129558, script
51086129545, fuzz 51086129427, gpu 51086129569, jit
51086129563, render 51086129454, desktop 51086129806, pages
51086129852).
Token formatter (idempotent/comment-preserving), LSP context
completion + texture/target/pass symbols, Studio backend
selector + stage timings + optimize-report (web+desktop),
last-good preview. Fuzz lexer OOM root-caused/fixed; CI fuzz
20,000 iterations green (seed 42).

### V3 P3 slice 5: expanded 2D geometry (done, CI green)
Builtins 75-84: sd_bezier/bezier_point/stroke/fill/
linear+radial gradients/repeat_uv+repeat_id instancing/
sd_triangle/sd_rounded_box; CPU/JIT/WGSL; v4 geometry
feature, v3 rejects. Example examples/geometry.pf.

### V3 P3 slice 4: render graph/passes (in progress)
Named render targets, pass decls with depends/mask,
pass_template reusable post passes, ping-pong blur,
sample_target/sample_target4, cycle/forward rejection,
CPU execution, GPU/JIT explicit errors, v4 opcode 31 +
sections 17/18, v3 rejects. Example
examples/render-graph.pf.

### V3 P3 slice 3: texture resources (landed)
texture decls (path assets host-mediated/bounded/no
traversal, procedural checker/gradient/noise), color-space/
filter/wrap, typed sample_texture/sample_texture4, CPU+JIT
exact sampler, GPU explicit error, v4 section 16 embedded
pixels, v3 rejects. Example examples/textures.pf.

### V3 P3 slice 2: fuzzing (landed)
Deterministic mutational fuzzer over lexer/parser/decoder/
verifier/imports, example corpus seeds, re-signed decoder
mutations, accepted-input re-encode/render invariants,
`prismforge fuzz` JSON report, bounded ci-fuzz workflow
(push paths + weekly + dispatch). Iteration counts are in
the CI log of each run.

### V3 P3 slice 1: bytecode v4 (landed)
Sectioned .pfc v4 default compile (header feature/target/
version/payload, typed constants, string/function/module
tables, debug source map, resources, explicit limits);
animation encodes; v3 reader + `convert` + `--format v3`;
decoder count-before-allocation validation and verifier
definite-initialization/argc/CFG hardening. Spec:
docs/bytecode-specification.md.

### V3 P2 slice 6: deterministic animation (landed)
animation/export_sequence decls; time/frame/fps inputs exact
frame/fps on VM/WGSL/JIT; easing/keyframe/pulse/loop_time/
pingpong helpers lowered to existing IR; CLI --frame/--frames
(half-open)/declared sequence; .pfc v3 export errors clearly
(encode_checked, compile-dir skips+reports); playground +
Studio frame sliders. Example examples/animation.pf, CI
sequence distinct + repeat-identical.

### V3 P2 slice 5: JIT 2D parity (landed)
Inline Cranelift: length/distance/dot/normalize/rotate/hsv/
luminance/round/glow/SDF shapes/smooth-union. Host fallback
only noise family + random + palette/field/mod (exact VM code).
Differential <=1e-4: every builtin, blends, effects, palettes,
fields, particles, P2 examples.

### V3 P2 slice 4: full 2D GPU parity (landed)
WGSL: multi-layer blend/opacity/background, pc state machine
control flow, palettes, simulation field buffer, exact
SplitMix64 noise port (u64 emulated), all builtins, host
effects/particles post. 3D/material textures explicit GPU
error, auto fallback. `prismforge capabilities` matrix from
code. CPU/GPU corpus diff asserted on llvmpipe (<=0.02).
Example `examples/gpu-parity.pf`.

### V3 P2 slice 3: control flow (landed)
`match` (literal patterns, multi-pattern arms, required `_`),
bounded `while cond budget N` (verifiable cap, continue
consumes budget, unbounded rejected), `break`/`continue`,
return-path checks (all paths return; loops don't count).
Existing jump IR only; O0-O3 equivalence + `.pfc` roundtrip
asserted. Example `examples/control-flow.pf`.

### V3 P2 slice 2: structs + fixed arrays (landed)
`struct` declarations/literals/field access, fixed arrays
(literals, `[T; n]` types, const bounds-checked + dynamic
clamped indexing, `.len`), path assignment incl. nested and
lane assignment, value semantics, module export/qualified
structs, LSP symbols. Caps: 16 fields, len 1..=64, 64
flattened registers, no recursion/nested arrays/aggregate
params/arithmetic. Flattened to existing register IR:
VM/JIT/WGSL/`.pfc` v3 unchanged, roundtrip + O0-O3 identical
asserted. Example `examples/structs-arrays.pf`.

### V3 P2 slice 1: vec4/matrices/swizzles/int (landed)
`vec4` + constructors, column-major `mat3`/`mat4` with transform
helpers (`mat3_translate/rotate/scale`,
`mat4_translate/rotate_x/y/z/scale`, `transpose`) and typed
matrix algebra, multi-component xyzw/rgba swizzles, true `int`
(truncating `/`, dividend-sign `%`, exact to 2^24, float
promotion only), checked annotations, int/vec4 params. All
lowered to existing register IR (aggregates flatten to
consecutive `[f32;4]` registers): VM/JIT/WGSL/`.pfc` v3
unchanged, roundtrip + O0-O3 identical asserted. Limits:
vec2/vec3 `length` keeps legacy xy form (vec4 is full 4-lane);
matrix params rejected; `mat4(s)` diagonal keeps w=1.
Example `examples/vec4-matrices.pf`.

### V3 P1 slice 5: stdlib namespaces (landed)
Qualified builtin access (`noise.fbm`, `math.sin`, `color.hsv`,
`sdf.sd_circle`, `vector.*`, `geometry.*`, `sampling.*`,
`animation.*`, `math.noise.fbm`) with no import, in addition to
flat names; identical checking/lowering (flat-vs-qualified IR
hash asserted), E0302 unknown namespace/member diagnostics in
single-file and module compilation, LSP completion grouped by
namespace + member completion + hover/signature labels,
`examples/namespaces.pf`. Limits: namespaces are builtin-only
(no user namespaces beyond module aliases); `animation` is
easing helpers only (no time/frame inputs yet).

### V3 P1 slice 4: GPU context/pipeline cache (landed)
Long-lived `GpuContext` (instance/adapter/device/queue once) +
bounded clearable pipeline cache keyed by IR hash + adapter caps
+ compiler/wgpu version, stats counters, async API with CLI
blocking at the boundary, last-good preview preserved across
device-loss/pipeline errors, `gpu-bench` cold/warm medians with
CI counter assertions (llvmpipe). Measured (ci-gpu run
51043374548, commit 9686977, llvmpipe LLVM 22.1.2 Vulkan Cpu,
examples/first.pf 320x180, median of 5): cold (fresh
context+pipeline per render) 24.579 ms, warm (shared context,
cached pipeline) 0.648 ms, 37.90x; warm adapter/device requests
unchanged and pipeline hits 5/5 asserted in CI. llvmpipe is
software Vulkan — real-GPU numbers are the user's machine.

### V3 P1 slice 3: typed HIR/CFG (landed)
Shared CFG (blocks/edges/dominators) + typed HIR (inferred
register types, layer + texture streams) + verifier (structural
hard errors, definite-assignment warnings), surfaced in
`ir`/`optimize-report`. Backends keep consuming the same Instr
stream — documented lowering boundary, no rewrite.

### V3 P1 slice 2: module graph + incremental cache (landed)
Namespaces/aliases/`pub` visibility/re-exports, E1001 diagnostics
with original file:line, bounded content-hash cache (parsed
modules + compiled program), `module-bench` cold/warm medians: 13-module project (12 libs x
60 functions) cold median 2.621 ms, warm median 0.395 ms,
6.63x speedup (85% lower warm rebuild, target >=30%), CI
ci-script run 51037826057, median of 7, same runner. Limits:
imported scenes dropped; palettes are scene-local (not exported);
single-file `script::compile` (playground/serve/wasm) does not
resolve imports — file-based compile does; LSP symbol resolution
still single-document (diagnostics are module-aware).

### V3 P1 slice 1: shared frontend (landed)
`src/compiler/` (source/lexer/diagnostics/symbols/types/frontend)
is the one semantic frontend for compiler + LSP; the LSP's private
scanner is deleted. Resolved-symbol definition/references/rename
(shadowing-aware), multi-diagnostics with codes + quick fixes,
semantic tokens, document links, import-path completion and
incremental sync. Limits: LSP resolution is still single-document
(imported symbols are not followed into other files yet — module
graph is P1 slice 2); positions are character-based (ASCII
assumption documented in `src/lsp.rs`).
PR1 (baselines and correctness locks) landed first: `prismforge
bench` corpus + JSON stage timings, determinism hash locks across
runs/thread counts/bytecode roundtrip, and documented+tested
O0/O1/O2/O3 semantics (O1 folding only, O2 DCE only without
jumps, O3 == O2 today, texture programs unoptimized). The V2 VM
baseline medians from the PR1 CI bench run are recorded below;
the V3 goal is >=2x median CPU VM throughput on representative
2D scripts versus this baseline, same machine class, plus no
per-pixel heap allocation in the VM hot path (PR2).

### V2 VM baseline (PR1 CI, commit d1b3685, run 51017772029)
`prismforge bench --resolution 256x144 --iterations 5 --warmup 1`
-O2, AMD EPYC 9V74 80-Core Processor, linux x86_64, rustc 1.100.1 (20ddd0171 2026-11-25),
threads=4, no optional features. Medians of 5.

| entry | instrs | max regs | render median ms | p95 ms | px/s | pixel hash (16) |
|---|---:|---:|---:|---:|---:|---|
| tiny | 13 | 12 | 0.936 | 0.943 | 39386593 | `67e84bb4d8716a07` |
| stress | 472 | 464 | 91.643 | 106.808 | 402255 | `565e29272c92f452` |
| first | 16 | 15 | 1.440 | 1.564 | 25604854 | `50cd6ccbee6c81b5` |
| energy | 23 | 22 | 2.041 | 2.068 | 18062133 | `918ee095677bbfc7` |
| warp | 24 | 22 | 6.986 | 7.094 | 5276627 | `0572fee8005577f3` |
| aurora | 71 | 49 | 12.007 | 12.241 | 3070245 | `bc081a924c9b949f` |
| nebula | 37 | 19 | 13.197 | 13.207 | 2793333 | `4264ae0a45e6818f` |
| marble | 21 | 20 | 3.155 | 3.164 | 11684233 | `2da4e7ca11ba8236` |
| glass-sphere | 36 | 20 | 14.403 | 16.011 | 2559397 | `2627f9f2ad3de2da` |
| textured-marble | 88 | 51 | 28.057 | 28.639 | 1313889 | `b1e206211468bafd` |

JIT stages (ci-jit run 51017771902, 160x90, median of 3): compile
0.219-6.555 ms by entry; JIT render faster than VM on every 2D
entry (e.g. stress 34.561 vs 37.220 ms, aurora 4.540 vs 4.913 ms);
3D entries unavailable (JIT rejects 3D scenes). GPU stages
(ci-gpu run 51017771888, llvmpipe, 160x90): first call 29.9-57.3
ms, repeat call ~29.6-31.4 ms for the 4 supported entries (tiny,
first, energy, marble) because the runtime recreates instance/
adapter/device/pipeline per call; other entries unavailable with
named WGSL limits. These are CI-machine numbers, not a speed
claim for any other machine.

### PR2 VM allocation removal
Worker-local scratch + stack register buffer (<=64 registers,
heap fallback), stack builtin arguments with id dispatch,
backward-branch budget accounting, hoisted layer metadata.
Before/after (same-CPU pair, AMD EPYC 7763, 256x144, -O2,
threads=4, median of 5; baseline ab0dbbe run 51021584330 vs
PR2 ad55791 run 51021600826). Pixel hashes bit-identical on
all 10 entries.

| entry | baseline ms | PR2 ms | speedup |
|---|---:|---:|---:|
| tiny | 1.237 | 0.971 | 1.27x |
| stress | 124.119 | 84.962 | 1.46x |
| first | 1.838 | 1.357 | 1.35x |
| energy | 2.594 | 1.835 | 1.41x |
| warp | 8.655 | 7.961 | 1.09x |
| aurora | 16.213 | 12.039 | 1.35x |
| nebula | 16.664 | 15.234 | 1.09x |
| marble | 4.012 | 3.304 | 1.21x |
| glass-sphere | 17.777 | 17.514 | 1.02x |
| textured-marble | 34.986 | 33.411 | 1.05x |

Geomean 1.22x overall, 1.27x on the 2D entries. Honest read:
allocation removal alone does not reach the V3 2x goal; the
remaining gap is the P2 work (predecoded instructions,
superinstructions, register liveness, SIMD) plus the PR4 CFG
optimizer. 3D entries gain least because ray marching and
texture evaluation dominate over VM allocation. CI runner CPUs
vary between runs (EPYC 7763/9V45/9V74 observed), so only
same-CPU pairs are compared; cross-CPU pairs are discarded.
Allocation evidence is the counting-allocator test in
`src/script.rs` (steady-state allocations independent of pixel
count, stack and heap scratch paths).

### PR3 JIT callback cleanup + cache + differential
No `Vec` in the JIT callback path (stack host-call arguments,
stack register file <=64 registers); common math builtins inline
in Cranelift IR or as direct scalar host calls (exact Rust `f32`
semantics, pow not approximated), complex builtins keep the
shared VM host fallback. Bounded LRU compile cache (capacity 8)
keyed by optimized-IR hash + target features + compiler/Cranelift
version, clearable with hit/miss/eviction stats; `render_jit`,
`run --backend jit` and `watch --backend jit` reuse it. Cache
hit/miss pixels bit-identical (asserted). Differential tests now
cover every builtin, all blend modes, effects, params, nested
branches/loops, odd/square resolutions; tolerance 1e-4, measured
max diff vs VM 0.0 on every bench corpus entry.

Measured (ci-jit run 51025485615, commit e77f415, AMD EPYC 9V74,
160x90, -O2, threads=4, median of 3; bench JSON `jit.compile` /
`jit.cached_compile` / `jit.render` vs `render_vm`):

| entry | VM ms | JIT compile ms | cached compile ms | JIT render ms |
|---|---:|---:|---:|---:|
| tiny | 0.334 | 0.266 | 0.0011 | 0.181 |
| stress | 26.435 | 7.645 | 0.0096 | 21.294 |
| first | 0.467 | 0.343 | 0.0012 | 0.247 |
| energy | 0.637 | 0.448 | 0.0014 | 0.346 |
| warp | 2.729 | 0.463 | 0.0017 | 2.507 |
| aurora | 3.792 | 1.304 | 0.0028 | 2.695 |
| nebula | 4.879 | 0.706 | 0.0023 | 4.496 |
| marble | 1.124 | 0.463 | 0.0014 | 0.901 |

Cache hits cut repeat compile cost by ~240-800x on these entries
(hash + lookup only). JIT render is faster than the VM on every
2D entry in this run (1.08x-1.89x). No same-CPU before/after
pair exists for the inlining change itself (the PR1 JIT bench ran
on a Xeon 6975P-C), so no inlining speedup is claimed from
cross-CPU numbers. 3D entries remain JIT-unavailable.

### PR4 CFG optimizer + distinct O-levels
CFG/basic-block optimizer with per-pass verifier rollback. O0
identity/validation; O1 copy-prop + constant folding +
algebraic simplification (exact identities only) + branch
simplification; O2 + SCCP (executable edges), unreachable-block
elimination, CSE, branch-aware CFG-liveness DCE, texture
programs included; O3 + small constant-loop unrolling (<=8
trips) and register compaction. `optimize-report` CLI +
`ir --optimized -O`. O0-O3 bit-identical pixels asserted on
branch/loop/palette/param/texture/example corpus and in CI
bench (O0 vs O3 hash equality per entry).

Measured same-runner O0 vs O3 (ci-script run 51027915396,
256x144, median of 5, threads=4): tiny 13->11 instrs,
0.780->0.725 ms (1.07x); stress 472->306, 63.482->60.844 ms
(1.04x, optimize 5.745 ms); first 16->16, 1.182->1.085 ms
(1.09x); aurora 71->118 (unrolling grows code), 9.346->8.505 ms
(1.10x); marble 21->19, 2.706->2.696 ms (1.00x). Honest read vs
the V3 2x goal: the optimizer alone is ~1.0-1.1x on this corpus;
combined with PR2's 1.22x geomean the VM is still short of 2x —
the remaining gap is the P2 work (predecoded instructions,
superinstructions, register liveness allocation, SIMD), not
more folding. Optimize cost is small except stress (SCCP/CSE
over 472 instrs).

### PR5 typed frontend contracts
Centralized builtin signature table (53 builtins: param names,
types, optionality, return) drives typechecker + LSP; valid and
invalid call tests cover every builtin with table-coverage
assertions. Named arguments validated/reordered (builtins,
gradient/palette, user functions; E0601 on unknown/duplicate/
missing/too-many). Param overrides enforced in compile_with for
CLI/Studio/playground/serve/wasm (type/range/finite, color/vec/
bool/int formats; duplicate --param and --param on .pfc are CLI
errors). SourceMap binary-search diagnostics; lexer/parser
multi-error recovery (<=10). Indexed function lookup; scoped
environments replace var-map cloning on inline (shadowing tested).
Breaking by design: previously-accepted wrong-type builtin calls
now fail; random param renamed seed->p, hsv params h/s/v.
Type errors remain single-diagnostic (recovery is lexer/parser).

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
