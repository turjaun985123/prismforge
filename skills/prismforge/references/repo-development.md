# Developing the PrismForge repo (agent rules)

Repo: `~/workspace/prismforge`, public
github.com/turjaun985123/prismforge, branch `main` (push directly —
established pattern; ask only before irreversible ops).

## Laws
1. **No local builds/linters/tests/renders.** GitHub Actions CI is the
   only judge, every stack. Formatting: apply CI rustfmt diff with
   `python3 ~/workspace/tools/apply_fmt.py <logfile>`
   (`gh run view <id> --log-failed > log` first).
2. **Every crate latest version** (crates.io API check on changes).
3. Push once, push whole per slice; CI fixes in one consolidated
   round; watch every triggered run to the end; **report every
   verdict immediately**, pass or fail, with run IDs.
4. Never weaken tests/checks, no `continue-on-error`, no skipping
   jobs to go green. Claim only CI-proven work; name honest limits.
5. Never commit rendered images; CI artifacts + chat zips only.
6. Scripted edits: assert slice bounds + file size before writing.
   Beware global renames clobbering design/palette IDs.
7. Confess fast when you break something; fix in the same report.

## CI map (individual, path-filtered, parallel)
- `ci-core.yml` — fmt+clippy | tests (always)
- `ci-render.yml` — 100 previews+4K | batch/formats/GUI/benchmarks
- `ci-gpu.yml` — wgpu ports on llvmpipe (gpu.rs/Cargo changes)
- `ci-script.yml` — examples compile+render, md5-distinct
- `ci-jit.yml` — Cranelift JIT build + CPU-vs-JIT equality
- `ci-desktop-studio.yml` — egui build + headless smoke
- release/pages workflows — tag release, GitHub Pages + playground
New checks go in the matching workflow; keep path filters tight so
unrelated areas don't burn CI time/cost.

## Adding a generator
Implement in the right `src/generators*.rs`, register info
(id/name/category/description/default palette), meaningful-image
test must pass (luminance stddev > 0.01, mean > 0.005 at 320×180) —
fix the generator, never the test. Visual QA from CI artifact;
contact sheet review; human verdict final.

## Adding a PrismScript feature
Lexer → parser → AST/spans → typecheck → IR → bytecode (version
bump + verifier rules) → VM → WGSL/JIT parity or explicit
unsupported error → example in `examples/` (distinct md5) → CI
exercise → docs (language-reference, grammar.ebnf,
bytecode-specification) → CHANGELOG + DEVELOPMENT_STATUS.md →
version bump when milestone-worthy.

## Architecture map
- `src/engine.rs` framebuffer/renderer/registry, `src/color.rs`
  palettes/tonemapping, `src/noise.rs`, `src/sdf.rs` ray marching,
  `src/generators*.rs` 100 designs, `src/batch.rs`,
  `src/similarity.rs`, `src/export.rs`, `src/serve.rs` gallery/Studio,
  `src/gpu.rs` wgpu ports, `src/script.rs` PrismScript compiler+VM
  facade, `src/compiler/` shared frontend (source/lexer/
  diagnostics/symbols/types/modules/hir/cfg) used by compiler +
  `src/lsp.rs`,
  `examples/*.pf`, `docs/`, `editors/`
  VS Code grammar, `skills/prismforge/` this skill (repo copy).

## Honest-limit ledger (keep current in DEVELOPMENT_STATUS.md)
Real-GPU (Vega 7) and desktop-window verdicts are the user's;
refraction single-bounce; bump ≠ displacement; JIT builtins are
host callbacks; LSP resolution is single-document (shared
frontend, resolved symbols; imported files not followed yet).
Never claim past
the evidence.
