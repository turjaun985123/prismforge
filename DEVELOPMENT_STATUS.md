# PrismForge development status

Verification policy: GitHub Actions CI only. Nothing is claimed working
until CI is green on the exact commit and the rendered artifact has been
inspected.

## Phase 1 — functional rendering foundation (CI green 2026-12-21)

- Cargo project, Rust 2024 edition, stable toolchain
- CLI: `list`, `palettes`, `info`, `render`, `preview`, `benchmark`, `doctor`
- TOML configuration with defaults < config < CLI precedence
- Deterministic seed hierarchy (geometry / material / lighting / particle)
- Linear-RGB framebuffer, tile-band renderer, Rayon parallelism
- Multisampling with deterministic jitter (quality presets + `--samples`)
- Procedural noise library: value noise, fbm, ridged multifractal,
  domain warping, curl, Worley
- 50 palettes + custom hex palettes, smooth gradient sampling
- Multi-scale bloom, neutral/Reinhard/ACES tone mapping, grading, vignette
- Copy-space complexity control (left/right/center/top/bottom)
- JPEG/PNG atomic export, overwrite protection, dithering
- JSON manifest with BLAKE3 checksum; stock metadata CSV
- Technical quality validation (heuristic score + warnings)
- Contact sheet from previews
- Generators: obsidian-gold, emerald-aurora, sunset-mountains
- Tests: per-generator render, determinism across threads/tiles, seed
  variation, export round trip, aspect ratios, palette validity

## Phase 2 — core visual quality (CI green 2026-12-21)

- 7 more generators (10 total): rose-gold-silk, violet-nebula,
  cyberpunk-horizon, desert-dunes, liquid-chrome, golden-guilloche,
  julia-sapphire
- 18 rule-based art-director profiles (`--profile`, config
  `composition.profile`); explicit settings override profile defaults
- Visual fixes from Phase 1 inspection: sunset layer texture and wider
  pines, aurora curtain width variation

## Phase 3 — commercial workflow (CI green 2026-12-21)

- `batch` (all/category/designs x variations), durable `batch.json`
  manifest written after every item, per-item failure isolation
- `resume` with checksum-verified skipping; `random` deterministic picks
- Similarity fingerprints (aHash + dHash + histogram), `--reject-similar`
  sends near-duplicates to `review/`; `compare` pairwise report
- `validate` decoded-image quality report; `metadata` aggregate CSV;
  `contact-sheet` with optional offline HTML gallery
- CI-verified: batch 10/10, resume skipped 10 verified, validate
  0 problems, metadata 10 rows, random 4/4

## Remaining phases
- Phase 4: particle systems, fractals, reaction diffusion, geometric
  vector art (30 designs)
- Phase 5: SDF ray marching, camera, materials, product backdrops
  (50 designs)
- Phase 6: complete 100-generator collection
- Phase 7: benchmarks, optional wgpu backend, optional egui GUI,
  TIFF/EXR/16-bit export

## Known limitations

- JPEG/PNG 8-bit only; no TIFF/EXR/16-bit yet
- CPU backend only; `--backend` arrives with the GPU phase
- Contact sheet has no text labels yet
- Quality score is a technical heuristic, not an artistic judgement
