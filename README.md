# PrismForge

[![CI Core](https://github.com/turjaun985123/prismforge/actions/workflows/ci-core.yml/badge.svg)](https://github.com/turjaun985123/prismforge/actions/workflows/ci-core.yml)
[![GitHub Pages](https://github.com/turjaun985123/prismforge/actions/workflows/pages.yml/badge.svg)](https://turjaun985123.github.io/prismforge/)
[![Release](https://img.shields.io/github/v/release/turjaun985123/prismforge)](https://github.com/turjaun985123/prismforge/releases/latest)

**Website:** https://turjaun985123.github.io/prismforge/ ·
**Live playground:** https://turjaun985123.github.io/prismforge/playground.html ·
**Download:** https://github.com/turjaun985123/prismforge/releases/latest

A deterministic procedural image creation engine written in Rust. PrismForge
is a compiler + VM/JIT/GPU engine for PrismScript; the 100 designs are
editable PrismScript examples under `examples/generators/` — open one,
change a formula, re-render. No hardcoded designs in the binary.

No image-generation models, no external APIs, no downloaded textures, no
network access during rendering. The same seed and settings always produce
the same image, on any thread count and any tile size.

## Guide

End-to-end documentation — how it works, how to code PrismScript
(runnable lessons), how to use the CLI: [web guide](https://turjaun985123.github.io/prismforge/docs.html) ·
[offline copy](docs/guide.md) · [playground](https://turjaun985123.github.io/prismforge/playground.html)

## Status

**v2.2.0 — Blood IDE 1:1 gap-close** (custom editor with highlight/
squiggles/hover, native dialogs + picker fallback, HTTP MCP, gallery
grade, IR/bytecode panels; on the v2.1.0 dual IDE + live MCP control
and the v2.0.0 V3
PrismScript compiler, flagship Rune IDE, and generators-as-examples): write `.pf`
programs, compile to `.pfc` bytecode v4, render on CPU VM, Cranelift JIT
or GPU (WGSL) with full 2D parity. The 100 designs are editable
examples, not hardcoded code. See `docs/language-reference.md`,
`examples/` (64 programs + 100 generator examples),
`docs/acceptance-matrix.md` for gate-by-gate measured evidence
(11 pass, 3 deferred, 2 awaiting real-hardware verdicts — including
the unreached 2x VM goal, measured 1.22x), and
`DEVELOPMENT_STATUS.md` for the honest feature matrix.

```prismscript
scene "First Image" {
    resolution 1280 x 720;
    layer main {
        let wave = sin(uv.x * 12.0) + cos(uv.y * 9.0);
        color = mix(#041122, #00DDEE, wave * 0.25 + 0.5);
    }
    export "first.png";
}
```

    prismforge run first.pf
    prismforge compile first.pf -o first.pfc && prismforge render first.pfc
    prismforge serve   # gallery at /, Studio editor at /studio

Phases 1-7 are implemented (100 generator examples, SDF 3D, web GUI):

- CPU tile renderer with Rayon parallelism and deterministic seed hierarchy
- Linear-RGB framebuffer, multisampling, multi-scale bloom, tone mapping
  (neutral / Reinhard / ACES), exposure / contrast / saturation / vignette
- 50 professional palettes plus custom hex palettes
- Copy-space composition control that reduces local complexity
- JPEG / PNG export (atomic writes, overwrite protection, dithering)
- JSON render manifest (seed, settings, BLAKE3 checksum, quality report)
- Stock-oriented metadata CSV
- Technical quality validation with a heuristic 0-100 score
- Contact sheet generation
- TOML configuration with CLI override precedence

Generator examples (only working designs are listed by the CLI; each
is a readable `.pf` program in `examples/generators/<category>/`):

| ID | Name | Category |
| --- | --- | --- |
| `obsidian-gold` | Obsidian Gold Marble | luxury |
| `rose-gold-silk` | Rose Gold Silk | luxury |
| `emerald-aurora` | Emerald Aurora | cosmic |
| `violet-nebula` | Violet Nebula | cosmic |
| `cyberpunk-horizon` | Cyberpunk Horizon | technology |
| `sunset-mountains` | Sunset Mountain Layers | nature |
| `desert-dunes` | Desert Golden Dunes | nature |
| `liquid-chrome` | Liquid Chrome | abstract |
| `golden-guilloche` | Golden Guilloche | geometric |
| `julia-sapphire` | Julia Sapphire | optical |

100 distinct generator examples across 9 categories (abstract,
architecture, cosmic, geometric, luxury, nature, optical, particles,
technology); see `examples/generators/index.toml`. Render one by id
with `prismforge generate obsidian-gold`, or run its source directly
with `prismforge run examples/generators/luxury/obsidian-gold.pf` —
same seed, same design. Edit the `.pf` in place (or drop your own
into `examples/generators/<category>/`) and the catalog picks it up;
the embedded copy keeps a single binary working anywhere.

## Quick start

```sh
cargo build --release

./target/release/prismforge list
./target/release/prismforge palettes
./target/release/prismforge info obsidian-gold
./target/release/prismforge generate obsidian-gold --resolution 1280x720

# Phase 1 acceptance render
./target/release/prismforge render \
    --design obsidian-gold \
    --resolution 1280x720 \
    --seed 82931 \
    --output output/

# Stock-size render with copy space for text
./target/release/prismforge render \
    --design emerald-aurora \
    --resolution stock \
    --quality high \
    --seed 593023 \
    --copy-space right \
    --output output/stock/

# Previews of every design plus a contact sheet
./target/release/prismforge preview --output output/previews --overwrite

# Custom palette
./target/release/prismforge render --design obsidian-gold \
    --palette "#080808,#302619,#C89540,#FFE1A1" --output output/
```

Each render writes the image plus `<name>.manifest.json` (full provenance:
seed, settings, checksum, quality metrics) and `<name>.metadata.csv`
(title, description, keywords, categories, illustration flag).

## Resolutions

Presets: `preview` 1280x720, `fhd` 1920x1080, `qhd` 2560x1440,
`4k` 3840x2160, `stock` 4800x2700, `5k`, `6k`, `8k`, `12k`,
`square` 4000x4000, `portrait` 3600x5400, `vertical` 2700x4800,
`ultrawide` 6720x2880, or any `WxH`. Geometry is rendered at the requested
resolution, never upscaled. Composition adapts to aspect ratio; circles
stay circles.

## Configuration

`config/default.toml` shows every section. Precedence: built-in defaults,
then the config file, then explicit command-line arguments.

```sh
./target/release/prismforge render --config config/default.toml --seed 42
```

## Creative profiles

`--profile` selects a rule-based art-director profile (luxury, cinematic,
minimalist, corporate, futuristic, nature, editorial, elegant, pastel,
vibrant, dark-premium, high-key, low-key, scientific, abstract-math,
product-display, organic, experimental). A profile fills saturation,
contrast, exposure, bloom, vignette and copy-space defaults; explicit
config or CLI values always override it.

```sh
./target/release/prismforge render --design violet-nebula \
    --profile cinematic --resolution stock --output output/
```

## Batch workflow

```sh
# Every design, 5 variations each, stock size
./target/release/prismforge batch --all --variations 5 \
    --resolution stock --quality high --seed 82931 --output output/batch

# Resume after an interruption (verified items are skipped)
./target/release/prismforge resume --manifest output/batch/batch.json

# Quality, similarity, metadata and gallery
./target/release/prismforge validate --input output/batch
./target/release/prismforge compare --input output/batch
./target/release/prismforge metadata --input output/batch --format csv
./target/release/prismforge contact-sheet --input output/batch --columns 5 --html

# Deterministic random selection
./target/release/prismforge random --count 20 --profile luxury --seed 111222
```

`--reject-similar` moves near-duplicate renders to `review/` instead of
deleting them. One failed item never stops a batch.

## Quality levels

`preview` 1 sample, `standard` 4, `high` 9, `ultra` 16 samples per pixel
(deterministic jittered grid). `--samples N` overrides.

## Reproducibility

Noise and sampling are pure functions of coordinates and seed. Changing
`--threads` or `--tile-size` does not change the scene; this is covered by
tests. Seeds derive into geometry / material / lighting / particle streams
and are recorded in the manifest.

## Memory

`--memory-limit-mb` rejects renders whose estimated framebuffer + bloom +
output memory exceeds the budget, with a clear message. `--dry-run` prints
effective settings and the estimate without rendering.

## Adding a generator

Copy an example in `examples/generators/<category>/` to a new
`<id>.pf`, edit its `metadata {}` block (id, name, category,
description, default palette, title, keywords that describe the
actual image) and its `shade(u, v)` function (`u, v` in 0..1, v
downward). Use `gradient(main, t)` for the active palette; the host
swaps the `palette main` stops when `--palette` is given. Designs
that react to copy space declare `param copy_mode` / `param
copy_ratio` and a `complexity_at(p)` helper (see e.g.
`luxury/obsidian-gold.pf`). Add the id to
`examples/generators/index.toml`. A design on disk is picked up by
`list`/`generate`/`batch` immediately; shipping it in the binary
means adding its `include_str!` entry to `EMBEDDED_GENERATORS` in
`src/catalog.rs`. Every generator automatically gets the
compile + meaningful-image tests.

## Provenance and stock use

Output is computer-generated procedural artwork. The manifest records the
software, generator, seed and parameters. Classify submissions according to
the current rules of the intended marketplace; PrismForge does not claim
marketplace acceptance, and metadata never claims a render is a photograph.

## Desktop Studio

A native desktop editor for PrismScript, mirroring the web studio
(`prismforge serve`, then `/studio`): code editor with line numbers,
example browser, parameter sliders, live preview, diagnostics and PNG
export. It is behind the optional `studio-desktop` feature (off by
default, so the normal build stays GUI-free):

```sh
cargo build --release --features studio-desktop --bin prismforge-studio
./target/release/prismforge-studio            # open the window
./target/release/prismforge-studio --smoke    # headless compile+render check
```

On Linux the GUI needs X11/Wayland/OpenGL system libraries to build
and run, e.g. on Debian/Ubuntu:

```sh
sudo apt-get install libxkbcommon-dev libwayland-dev libx11-dev \
  libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev libegl1-mesa-dev
```

## PrismForge IDE (Rune)

The flagship native IDE, built on the [Rune](https://github.com/anomalyco/rune)
UI framework (pre-release, pinned to an exact dev revision in
`Cargo.toml`): multi-tab PrismScript editor with syntax highlighting,
completion, hover, signature help and inline diagnostics, live preview
with parameter sliders and animation timeline, the 100-generator
browser with engine-rendered thumbnails, 50 palettes, problems /
IR & bytecode / profile / export panels, command palette (Ctrl+P) and
PNG/JPEG/WebP/TIFF/BMP + sequence export. Behind the optional
`ide-rune` feature (off by default):

```sh
cargo build --release --features ide-rune --bin prismforge-ide
./target/release/prismforge-ide              # open the IDE window
./target/release/prismforge-ide --smoke      # headless state-machine check
./target/release/prismforge-ide --snap ide.png --scene script --settle
```

GPU/JIT preview backends light up when built with
`--features ide-rune,gpu` / `--features ide-rune,jit`; otherwise the
IDE says so honestly and keeps the last-good preview. On Linux the
runtime needs `libxkbcommon0` and `libwayland-client0` (dlopened by
Rune). The egui Desktop Studio above remains the lightweight editor;
the IDE is the full-featured one. CI renders every IDE scene to PNG
headlessly (`ci-ide.yml`) and uploads them as artifacts.


## Live MCP control (for AI agents)

PrismForge speaks the [Model Context Protocol](https://modelcontextprotocol.io)
(JSON-RPC 2.0, protocol 2025-03-26) so an agent can drive the document
live: open examples/generators/files, edit source, read diagnostics,
tune params/seed/palette/profile/grade/resolution/backend, inspect
IR/bytecode, render previews (PNG image content), and export
images/sequences — 35 tools plus
`prismforge://source|diagnostics|preview|status` resources.

```sh
prismforge mcp                        # headless core over stdio
prismforge mcp --http-port 8765       # headless core, loopback HTTP + token
prismforge-ide --mcp                  # same stdio server from the IDE binary
prismforge-ide --mcp-port 8765        # IDE window hosting live MCP control
prismforge-ide-blood --mcp            # Blood IDE: stdio proxy to the engine
prismforge-ide-blood --mcp-port 8765  # Blood IDE: headless HTTP MCP server
```

With Rune `--mcp-port` the window and the agent share one document:
MCP edits appear in the editor/preview on the next frame, UI edits are
visible to MCP `get_source`/`ide_status`. The command palette
(Ctrl+P → "Start MCP Server", default port 8765) does the same from a
running window; the status bar shows `MCP 127.0.0.1:<port> · token …`.
Blood `--mcp-port` is a dedicated headless HTTP loop (prints `url:` /
`token:` lines); its palette `mcp-start`/`mcp-stop` runs the same
server against the live window document. See `docs/blood-ide.md`.

Agent config (stdio):

```json
{
  "mcpServers": {
    "prismforge": { "command": "prismforge", "args": ["mcp"] }
  }
}
```

Agent config (live IDE window over HTTP; token from the IDE status
bar / stdout at startup):

```json
{
  "mcpServers": {
    "prismforge-ide": {
      "type": "http",
      "url": "http://127.0.0.1:8765/mcp",
      "headers": { "Authorization": "Bearer <session-token>" }
    }
  }
}
```

Security: HTTP binds `127.0.0.1` only, requires the per-session
bearer token, rejects non-loopback `Host`/`Origin` headers, and caps
payloads (4 MiB). File tools (`open_file`, `save_file`,
`export_image`, `export_sequence`) are confined to the working
directory plus any `--root <dir>` directories — traversal and symlink
escapes are rejected. Source is capped at 1 MiB. Honest limits: the
HTTP transport is single-endpoint `POST /mcp` request/response (no
SSE stream, no server notifications, no batching); `screenshot_ide`
is not available through MCP (use the Rune headless tooling
`prismforge-ide --snap out.png --scene script`); headless
`animation_play` records state while the live window advances frames.
Full tool table and example session: [docs/guide.md](docs/guide.md)
and the agent skill reference `skills/prismforge/references/mcp.md`.

## Development

Verification runs in GitHub Actions CI: `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings`, `cargo test --release`,
release build, preview renders and a 4K render, uploaded as artifacts.

## License

MIT. Third-party crates are used under their own licenses (see Cargo.lock).

## For AI agents

A comprehensive agent skill (generators, PrismScript, backends, repo/CI
rules, pitfalls) lives at [`skills/prismforge/SKILL.md`](skills/prismforge/SKILL.md)
— raw: https://raw.githubusercontent.com/turjaun985123/prismforge/main/skills/prismforge/SKILL.md
