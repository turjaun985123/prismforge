# PrismForge v2.2.0

Blood IDE 1:1 gap-close: the Blood IDE (`prismforge-ide-blood`)
now matches the Rune IDE feature for feature, proven by CI scene
pixels, tree JSON, typing-sync, zenity-shim and HTTP probes
(parity matrix: `docs/blood-ide.md`).

- Custom editor: syntax highlighting, diagnostic squiggles,
  hover by byte offset, caret/selection, find, minimap, goto,
  completion at the real caret. Document truth is the tab source;
  typing syncs to the engine and re-renders.
- Native Linux file dialogs (zenity, then kdialog) with in-app
  picker fallback. `--file-dialog-probe open|save` for scripts.
- MCP over loopback HTTP from Blood: `--mcp-port <port>` headless
  (prints `url:`/`token:`, Bearer required) and palette
  `mcp-start`/`mcp-stop` in the live window.
- Gallery grade controls (exposure/contrast/saturation/vignette/
  bloom/tone/quality/resolution) change real catalog pixels via
  the new `set_grade` MCP tool.
- IR/bytecode panels backed by new `inspect_ir`,
  `optimize_report`, `bytecode_info` tools — 35 MCP tools total.
- Headless scenes `highlight hover picker gallery-grade`,
  `--tree` JSON, `--script` input replay with `--dump-source`.

Honest limits: editor monospace-cell geometry (wide glyphs
misalign), no IME composition; Blood `--mcp-port` opens no window
(Rune's does; Blood palette start is the live equivalent);
thumbnail supersampling capped at 4 samples; real-GPU/window
appearance is the user's verdict. Deferred from earlier releases,
unchanged: 2x VM goal (measured 1.22x), batch throughput, 3D
GPU/JIT/mesh.

---

# PrismForge v2.1.0

Deterministic procedural image creation in Rust — every pixel mathematically
calculated. No image models, no stock photos, no network.

**Website & live playground:** https://turjaun985123.github.io/prismforge/
(write PrismScript in your browser, rendered by the real compiler in WebAssembly)

## Highlights

- **Live MCP control for AI agents (new)** — PrismForge is a Model Context
  Protocol server (JSON-RPC 2.0, protocol 2025-03-26) with 31 tools plus
  `prismforge://source|diagnostics|preview|status` resources: open
  examples/generators/files, edit source, read diagnostics, tune
  params/seed/palette/profile/resolution/backend, render previews (PNG
  image content), export images/sequences. `prismforge mcp` serves a
  headless core over stdio; `prismforge-ide --mcp-port 8765` hosts MCP from
  the IDE window over loopback HTTP with a per-session token, sharing the
  window's document live (MCP edits appear in the editor/preview next
  frame; UI edits are visible to MCP). Connect config and the full tool
  table: README, `docs/guide.md`, `skills/prismforge/references/mcp.md`.
- **IDE design round (new)** — violet-cyan glass design system matching
  the approved concept references, verified scene-by-scene with headless
  CI screenshots; command palette includes Start/Stop MCP Server.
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
- **Two IDEs, same product (new)** — `prismforge-ide` (Rune UI) and
  `prismforge-ide-blood` (Blood language + `pkg/ui`, engine = `prismforge mcp`
  subprocess; put the CLI on PATH or set `PRISMFORGE_ENGINE`). Both ship in
  this release with the same workspaces, editor, live preview, generator
  browser, panels, timeline, command palette and MCP surface. Honest
  Blood limits: no syntax-highlight spans / diagnostic squiggles /
  hover-by-offset in `pkg/ui` yet (plain editor + Problems panel +
  signature/hover sections), editor typing syncs via shadow source,
  Linux file open/save uses an in-app picker (no native dialogs),
  MCP HTTP live control is Rune-only (`--mcp` stdio works in both),
  x86-64-v3 CPU required. Blood runtime libs: libwayland-client0,
  libxkbcommon0, libxcb1, libfreetype6, libharfbuzz0b, libfontconfig1,
  libdbus-1-3, libvulkan1 + a Vulkan driver (mesa-vulkan-drivers);
  wgpu-native is bundled in the tarball (`lib/`).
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
| `prismforge-linux-x86_64` | CLI, default features (incl. `mcp` stdio/HTTP server) |
| `prismforge-linux-x86_64-gpu-jit` | CLI with GPU + JIT backends |
| `prismforge-studio-linux-x86_64` | Native egui desktop Studio |
| `prismforge-ide-linux-x86_64` | Rune IDE (incl. `--mcp` / `--mcp-port`) |
| `prismforge-ide-blood-linux-x86_64.tar.gz` | Blood IDE bundle (binary + bundled wgpu-native; needs CLI on PATH, x86-64-v3) |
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

Agent config (stdio MCP):

```json
{
  "mcpServers": {
    "prismforge": { "command": "prismforge", "args": ["mcp"] }
  }
}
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
- MCP HTTP is single-endpoint `POST /mcp` request/response (no SSE
  stream, server notifications or batching); `screenshot_ide` is not
  available through MCP — it returns guidance to the Rune headless
  tooling (`prismforge-ide --snap out.png --scene script`). Use
  `render_preview` for the scene image.
- Refraction is single-bounce (no caustics/dispersion); material height is
  bump shading, not displacement.

MIT licensed.
