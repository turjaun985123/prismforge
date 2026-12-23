# PrismForge acceptance-gate matrix

Gate source: V3 Compiler Upgrade Plan §10 (correctness suite, CI
matrix, V3 release acceptance), plus the two programs that ship
in the same release (Rune IDE, generators-are-examples).
Evidence is measured CI output only; anything not proven is
marked DEFERRED or USER VERDICT, never rounded up to pass.

**Summary: 11 PASS, 3 DEFERRED, 2 USER VERDICT (16 gates) + Blood IDE row below.**

## V3 release acceptance (plan §10)

| # | Gate | Status | Measured evidence |
|---|---|---|---|
| 1 | O0/O1/O2/O3 distinct documented semantics + equivalence tests | PASS | CFG optimizer, distinct levels, O0-O3 bit-identical pixel equivalence asserted in tests (PR4); `optimize-report` exposes per-pass stats |
| 2 | CPU VM: no per-pixel heap allocation in standard path | PASS | Worker-local register scratch, stack builtin args, id dispatch (PR2); allocation-free hot loop by construction + tests |
| 3 | Every V3 2D feature: CPU implementation + declared GPU/JIT status | PASS | Full 2D GPU (WGSL) + JIT parity (P2 slices 4-5); `prismforge capabilities` matrix generated from code; unsupported shapes return explicit capability errors, never silent fallback |
| 4 | GPU warm renders reuse device + pipeline resources | PASS | Long-lived `GpuContext`, bounded pipeline cache keyed by IR hash + adapter capabilities + compiler version (P1 slice 4); `gpu-bench` cold vs warm medians |
| 5 | Module imports: correct file-level diagnostics + incremental rebuilds | PASS | Module graph, namespaces/aliases, cycle detection, content-hash incremental cache; diagnostics remapped to original file/line (P1 slices 1-2) |
| 6 | `.pfc` v4 verifier + v3 compatibility + fuzz coverage | PASS | Sectioned v4 default, v3 reader + `convert` + `--format v3`, count-before-allocation decoder validation, definite-initialization verifier (P3 slice 1); deterministic fuzz 20,000 CI iterations, seed 42, 1,642 accepted (P3 slices 2/6) |
| 7 | LSP and CLI use the same compiler semantics | PASS | Shared lexer/parser/symbol/type frontend (P1 slice 1); LSP symbols/completion for textures, render targets, passes (P3 slice 6) |
| 8 | Benchmark report demonstrates target improvements (2x VM) | DEFERRED | Measured PR2 geomean **1.22x** + optimizer ~1.0-1.19x same-runner (ci-script 51085309872: stress 1.01x, aurora 1.19x, marble 1.06x). The 2x goal is **not reached and not claimed**. Predecoded instructions / superinstructions / SIMD deferred to V3.x |

## Correctness suite + CI matrix (plan §10)

| # | Gate | Status | Measured evidence |
|---|---|---|---|
| 9 | Correctness suite: lexer/parser goldens, builtin type checks, module graph, bytecode round-trip + verifier fuzz, optimizer equivalence, CPU/JIT/GPU differential, determinism, golden outputs, LSP integration | PASS | Enforced by ci-core, ci-script, ci-fuzz, ci-gpu, ci-jit on every relevant push; animation sequence 12/12 distinct frames + repeat-identical frame 7 (ci-script); CPU/GPU corpus diff <= 0.02 on llvmpipe; JIT differential <= 1e-4 |
| 10 | CI matrix: default CPU, GPU llvmpipe, JIT differential, WASM, Studio headless + LSP, scheduled fuzz/bench | PASS | 9 workflows (core, script, fuzz, gpu, jit, render, studio, ide, pages) + release; WASM smoke-tested in Node on every Pages deploy; fuzz weekly schedule + bounded per-push |

## Shipped in the same release

| # | Gate | Status | Measured evidence |
|---|---|---|---|
| 11 | Generators are examples: 100 built-ins removed, editable `.pf` library | PASS | `examples/generators/<category>/<id>.pf` x100 + `index.toml` CI-checked, embedded text pack + disk discovery, `generate <id>` renders example source; fidelity vs old built-ins mean \|delta luminance\| **0.0076**; gallery + playground presets generated from the same sources in CI |
| 12 | Rune IDE (`prismforge-ide`, feature `ide-rune`) | PASS (headless) | CI green run 51133977416 (Rune rev d1ead15f pinned); `--smoke` preview 640x360, 100 generator examples, 50 palettes; headless scenes script/generators/problems/animation/command/ir rendered to PNG in CI |

## Deferred / awaiting verdict — stated plainly

| # | Item | Status | Reality |
|---|---|---|---|
| 13 | Batch throughput of generator examples | DEFERRED | Batch-all 100 examples at 640x360 standard quality takes ~18 min in CI — interpreted `.pf` examples are slower than the old native generators. Preview quality is the fast path; VM perf remainder (gate 8) is the fix, deferred to V3.x |
| 14 | 3D GPU/JIT parity + mesh pipeline | DEFERRED | Per plan §7: 2D parity first. CPU SDF 3D works; GPU/JIT reject 3D/material-texture scenes with explicit capability errors. Mesh import/rasterization is separate V3.x work |
| 15 | Real-GPU speed/appearance | USER VERDICT | CI GPU proof is llvmpipe (software Vulkan). Real hardware (user's Vega 7) speed and appearance are unmeasured until the user runs it |
| 16 | IDE/Studio real-window interaction | USER VERDICT | IDE proven headless (scenes, scripted input, smoke); egui Studio headless-smoke-tested. Window interaction on a real display is the user's verdict |

| 17 | Blood IDE (`prismforge-ide-blood`, Blood 0.0.19) | PASS (headless) | 1:1 with Rune per docs/blood-ide.md parity matrix: custom editor (highlight/squiggles/hover), native zenity/kdialog dialogs + picker fallback, MCP HTTP, gallery grade via `set_grade`, IR/bytecode panels via `inspect_ir`/`bytecode_info`. Asserted in ci-blood (scene pixels, tree JSON, typing-sync, zenity shim, HTTP probe) + ci-mcp (IR/grade probes); dual-asset fresh-download smoke in release workflow |

## v2.2.0 Blood gap-close

All Blood parity rows are Yes with CI evidence (docs/blood-ide.md
matrix). MCP tool count is 35 (`inspect_ir`, `optimize_report`,
`bytecode_info`, `set_grade` added). Deferred items 8/13/14 and
user-verdict items 15/16 above are unchanged and not claimed.
