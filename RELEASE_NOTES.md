# PrismForge v2.0.0

Deterministic procedural image creation in Rust — every pixel mathematically
calculated. No image models, no stock photos, no network.

**Website & live playground:** https://turjaun985123.github.io/prismforge/
(write PrismScript in your browser, rendered by the real compiler in WebAssembly)

## Highlights

- **V3 PrismScript compiler** — allocation-free VM hot path, CFG optimizer
  with distinct -O0..-O3, typed frontend (builtin signatures, named
  arguments, enforced parameter ranges), real modules with incremental
  cache, typed HIR/CFG, vec4/matrices/true int, structs + fixed arrays,
  `match` + bounded `while`, stdlib namespaces, deterministic animation
  with frame sequences, texture resources, render graph/passes, expanded
  2D geometry, and `.pfc` bytecode v4 (verifier, v3 reader, `convert`,
  deterministic fuzzing in CI).
- **Full 2D backend parity** — CPU VM (reference), Cranelift JIT and
  GPU/WGSL all run the 2D language; `prismforge capabilities` prints the
  declared support matrix. GPU warm renders reuse device + pipeline cache.
- **Generators are examples** — the 100 designs are no longer hardcoded:
  each is an editable PrismScript program in
  `examples/generators/<category>/<id>.pf`. `prismforge generate <id>`
  renders that source; edit the `.pf`, re-render. Fidelity vs the old
  built-ins: mean |delta luminance| 0.0076.
- **PrismForge IDE** (`prismforge-ide`, Rune UI) — multi-tab editor with
  completion/hover/inline diagnostics, live preview + parameter sliders,
  animation timeline, generator browser, problems/IR/profile/export
  panels, command palette. Plus web Studio, egui desktop Studio, full LSP.
- **Acceptance matrix** — `docs/acceptance-matrix.md` maps every V3 plan
  release gate to measured evidence: 11 pass, 3 deferred, 2 awaiting
  real-hardware/user verdicts.

## Downloads (Linux x86_64)

| Asset | Contents |
|---|---|
| `prismforge-linux-x86_64` | CLI, default features |
| `prismforge-linux-x86_64-gpu-jit` | CLI with GPU + JIT backends |
| `prismforge-studio-linux-x86_64` | Native egui desktop Studio |
| `prismforge-ide-linux-x86_64` | Flagship Rune IDE |
| `prismforge-examples.zip` | All examples incl. 100 generator .pf + index, docs |
| `prismforge-skill.zip` | AI-agent skill (skills/prismforge) |
| `SHA256SUMS` | Checksums for all assets |

```bash
chmod +x prismforge-linux-x86_64
./prismforge-linux-x86_64 --version
./prismforge-linux-x86_64 list
./prismforge-linux-x86_64 generate obsidian-gold --resolution 3840x2160
./prismforge-linux-x86_64 run examples/generators/luxury/obsidian-gold.pf
./prismforge-ide-linux-x86_64 --smoke   # headless check, then run without args for the window
```

Or build from source: `cargo build --release`
(add `--features gpu,jit` / `studio-desktop` / `ide-rune` as needed).

## Honest limits

- The V3 plan's 2x VM throughput goal is **not reached**: measured
  1.22x geomean (PR2) plus optimizer ~1.0-1.19x same-runner. Not claimed
  otherwise.
- Batch-rendering all 100 generator examples at 640x360 standard quality
  takes ~18 min in CI — interpreted examples are slower than the old
  native generators. Preview quality is the fast path.
- 3D is CPU SDF ray marching; 3D GPU/JIT and mesh import are deferred
  (GPU/JIT return explicit capability errors, never silent fallback).
- GPU proof in CI runs on llvmpipe (software Vulkan); real-GPU speed and
  appearance, and IDE/Studio window interaction, need a real-hardware
  verdict.
- Refraction is single-bounce (no caustics/dispersion); material height is
  bump shading, not displacement.

MIT licensed.
