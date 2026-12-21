# PrismForge development status

Verification policy: GitHub Actions CI only. Nothing is claimed working
until CI is green on the exact commit and the rendered artifact has been
inspected.

## Phase 1 — functional rendering foundation (implemented, CI pending)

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

## Remaining phases

- Phase 2: 7 more generators (10 total), adaptive composition profiles,
  art-director rules
- Phase 3: batch generation, resume/recovery, similarity detection,
  HTML gallery
- Phase 4: particle systems, fractals, reaction diffusion, geometric
  vector art (30 designs)
- Phase 5: SDF ray marching, camera, materials, product backdrops
  (50 designs)
- Phase 6: complete 100-generator collection
- Phase 7: benchmarks, optional wgpu backend, optional egui GUI,
  TIFF/EXR/16-bit export

## Known limitations (Phase 1)

- JPEG/PNG 8-bit only; no TIFF/EXR/16-bit yet
- CPU backend only; `--backend` arrives with the GPU phase
- No batch/resume/similarity yet (Phase 3)
- Contact sheet has no text labels yet
- Quality score is a technical heuristic, not an artistic judgement
