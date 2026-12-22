# PrismForge v1.1.0

Deterministic procedural image creation in Rust — every pixel mathematically
calculated. No image models, no stock photos, no network.

**Website & live playground:** https://turjaun985123.github.io/prismforge/
(write PrismScript in your browser, rendered by the real compiler in WebAssembly)

## Highlights

- **100 procedural generators** — luxury materials, cosmic scenes, nature,
  abstract fluid art, SDF ray-marched 3D, particles, reaction-diffusion.
  Deterministic by seed; batch rendering with resume, similarity detection,
  manifests and stock metadata.
- **PrismScript** — a real programming language for images: lexer, parser,
  static types, optimizer, portable `.pfc` bytecode with verifier, layers and
  blend modes, palettes, materials with texture shading, 3D scenes with
  refraction and depth of field, particles and simulations.
- **Four backends** — row-parallel register VM, Cranelift JIT
  (`--backend jit`, byte-identical output), GPU via generated WGSL
  (`--backend gpu`, wgpu), and WebAssembly in the playground.
- **Tools** — web Studio (`prismforge serve`), native egui desktop Studio
  (`prismforge-studio`), full LSP (completion, definition, rename, formatting),
  formatter, linter, pixel debugger, profiler, watch mode, Prism.toml projects.
- **54 example programs** in `examples/`, all compiled and rendered in CI.

## Downloads (Linux x86_64)

| Asset | Contents |
|---|---|
| `prismforge-linux-x86_64` | CLI, default features |
| `prismforge-linux-x86_64-gpu-jit` | CLI with GPU + JIT backends |
| `prismforge-studio-linux-x86_64` | Native desktop Studio |
| `prismforge-examples.zip` | Examples, docs, README, changelog, license |
| `SHA256SUMS` | Checksums for all assets |

```bash
chmod +x prismforge-linux-x86_64
./prismforge-linux-x86_64 list
./prismforge-linux-x86_64 render --design obsidian-gold --resolution 3840x2160
./prismforge-linux-x86_64 run examples/nebula.pf   # from the examples zip
```

Or build from source: `cargo build --release`
(add `--features gpu,jit` / `--features studio-desktop` as needed).

## Honest limits

- GPU proof in CI runs on llvmpipe (software Vulkan); real-GPU speed and
  appearance on your hardware are yours to judge.
- Desktop Studio is CI-built and headless-smoke-tested; window interaction
  needs a real display verdict.
- Refraction is single-bounce (no caustics/dispersion); material height is
  bump shading, not displacement; JIT builtins are host calls.

MIT licensed.
