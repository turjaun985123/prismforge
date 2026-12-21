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

## Phase 4 — advanced algorithms (CI green 2026-12-21)

- 20 more generators (30 total) across luxury, cosmic, technology,
  nature, abstract, geometric, optical and particles
- Simulation scenes: galaxy/cluster particle accumulation, curl-noise
  smoke and flow-field streamlines, Gray-Scott reaction diffusion
  (900 steps) — all prepared once into grids, shading stays pure
- Fractals: Mandelbrot escape-time with orbit trap; kaleidoscope
  folded-noise mandala; hex lattice, circuit routing, voronoi glass

## Phase 5 — 3D rendering (CI green 2026-12-21)

- SDF ray-marching engine: primitives, CSG/smooth-union, domain
  repetition, soft shadows, ambient occlusion, fresnel reflection,
  emissive materials, fog, per-scene cameras
- 20 more generators (50 total): studio podium, colonnade, towers,
  corridor, chrome orbs, gold torus, crystals, perfume podium,
  metaballs, gyroid, Menger sponge, wave/ribbon surfaces, terrain,
  desert arch, icebergs, volcano, tunnel rings, neon city, ring
  sculpture

## Phase 6 — complete collection (implemented, CI pending)

- 50 more generators (100 total) across luxury, cosmic, technology,
  nature, abstract, geometric, optical, particles and architecture
- New techniques: particle streaks/trails, phyllotaxis, multigrid
  tiling, caustics iteration, neural graph, hologram globe

## Remaining phases
- Phase 7: benchmarks, optional wgpu backend, optional egui GUI,
  TIFF/EXR/16-bit export

## Known limitations

- JPEG/PNG 8-bit only; no TIFF/EXR/16-bit yet
- CPU backend only; `--backend` arrives with the GPU phase
- Contact sheet has no text labels yet
- Quality score is a technical heuristic, not an artistic judgement
