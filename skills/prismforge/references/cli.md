# CLI reference

Binary: `prismforge`. Desktop Studio: `prismforge-studio`
(`--features studio-desktop`). Always confirm with `--help` on the
installed version — flags evolve.

## Generators and workflow

| Command | Purpose |
|---|---|
| `list [--category X]` | 100 generator IDs by category |
| `palettes` | 50 named palettes |
| `info <design>` | design metadata, default palette |
| `generate <id> …` | render one generator example (`.pf` in examples/generators) |
| `render --design <id> …` | same, legacy spelling |
| `preview --output DIR [--quality preview]` | render all designs as previews (1 sample by default; `--quality standard` supersamples) |
| `batch --all\|--category\|--designs` | batch render + `batch.json` + metadata.csv |
| `resume --manifest batch.json` | resume interrupted batch (BLAKE3-verified skip) |
| `validate --input DIR` | technical quality validation |
| `compare --input DIR --threshold 0.90` | perceptual similarity pairs |
| `metadata --input DIR --format csv` | stock metadata export |
| `contact-sheet --input DIR --columns N --html` | contact sheet (+HTML) |
| `random --count N --profile P --seed S` | profile-driven random designs |
| `benchmark --design <id>` | measured render timing |
| `doctor` | environment/feature report |
| `serve --port 7878` | gallery at `/`, Studio at `/studio` |

Common render flags: `--resolution 3840x2160` (or preset),
`--quality preview|standard|high|ultra`, `--seed N`,
`--format jpg|png|webp|tiff|bmp`, `--palette NAME`, `--profile NAME`,
`--output DIR`, `--overwrite`, `--config file.toml`, `--dry-run`,
`--memory-limit-mb N`, `--gpu` (6 ported designs, `--features gpu`).

Config precedence: defaults < profile < TOML config < CLI.

## PrismScript

| Command | Purpose |
|---|---|
| `check file.pf` | lex/parse/typecheck, diagnostics with codes |
| `compile file.pf -o file.pfc` | bytecode; `-O0..-O3` optimizer |
| `run file.pf` | compile + render; `--param k=v` (enforced vs declared type/range; error on `.pfc`), `--backend cpu\|gpu\|jit\|auto`, `-o out.png`, `--overwrite`; animation: `--frame N`, `--frames A..B` (half-open, pattern from `-o 'frames/frame-{frame:04}.png'` or declared `export_sequence`), plain run = declared sequence |
| `export-video file.pf\|file.pfc` | animation -> H.264 MP4 via external ffmpeg (alias `export_video`; blood-port branch, unverified until CI, not in a release yet) — see below |
| `render file.pf\|file.pfc` | positional file form |
| `ir file.pf [--optimized] [-O0..-O3]` | typed register IR |
| `optimize-report file.pf [-O0..-O3]` | per-pass optimizer stats (O1 fold/simplify/copy-prop, O2 +SCCP/CSE/CFG-DCE, O3 +unroll/register compaction) |
| `tokens\|ast file.pf` | lexer/parser inspection |
| `disassemble file.pfc` | bytecode listing |
| `inspect file.pf\|file.pfc` | scene/parameter reflection |
| `params file.pf` | parameter JSON (name/type/default/range) |
| `explain E0402` | diagnostic code explanation |
| `gpu-bench file.pf` | cold (fresh context) vs warm (cached pipeline) GPU medians + reuse counters JSON (`--features gpu`) |
| `module-bench file.pf` | cold vs warm module-cache rebuild medians JSON |
| `fmt file.pf` | canonical formatting (idempotent) |
| `lint file.pf` | unused vars, expensive ops, warnings |
| `debug file.pf --pixel 640,360` | per-pixel register/variable dump |
| `profile file.pf` | timing breakdown (compile/VM/batched/JIT) |
| `emit-wgsl file.pf` | WGSL generated from IR |
| `watch file.pf` | hot-reload preview on save |
| `sweep file.pf --param scale=2,4,6` | parameter variation renders |
| `compile-dir DIR` | batch-compile `.pf` files |
| `module-bench file.pf` | cold vs warm module-cache rebuild medians (JSON) |
| `init\|build\|clean\|package` | `Prism.toml` project workflow |
| `lsp` | stdio language server on the shared compiler frontend (completion incl. import paths/definition/symbols/references/rename on resolved symbols/format/hover/signature/quick-fix code actions/semantic tokens/document links/incremental sync) |

## Video export (`export-video`)

Status: on the `blood-port` branch, unverified until CI, not
in a release yet. Renders frames `0..N-1` (half-open; frame N
≡ frame 0 for a looping scene and is never encoded — a
duplicate closing frame dwells twice at every loop) and pipes
raw frames to an external `ffmpeg`: H.264/libx264, yuv420p,
High profile, BT.709 tags, faststart, no audio. PrismForge
does not bundle ffmpeg; a build with `libx264` is required
and both are checked before rendering (missing binary/codec =
explicit error, no silent fallback codec). Install:
`apt install ffmpeg` / `brew install ffmpeg` /
`winget install ffmpeg`, or `--ffmpeg PATH` /
`$PRISMFORGE_FFMPEG`. `doctor` reports detected ffmpeg/libx264.

| Flag | Meaning |
|---|---|
| `-o, --output FILE` | output MP4 (default `<input-stem>.mp4` beside input) |
| `--fps F` | sampling + encode rate (default declared fps, else 30; `(0, 240]`) |
| `--frames N` | frames `0..N-1` (default declared; `1..=100000`) |
| `--duration SECONDS` | alternative to `--frames`; `N = round(duration * fps)` |
| `--resolution WxH` | render size (default scene; both dimensions even — odd errors, no silent crop/pad) |
| `--crf 0..51` | x264 quality (default 18; dot fields smear at 23) |
| `--preset NAME` | x264 preset `ultrafast`..`veryslow` (default `medium`) |
| `--backend cpu\|gpu\|jit\|auto` | render backend (default `cpu`) |
| `--param k=v` | repeatable; same enforcement as `run`, error on `.pfc` |
| `--ffmpeg PATH` | ffmpeg binary (else `$PRISMFORGE_FFMPEG`, else PATH) |
| `--keep-frames DIR` | also write `frame-{frame:04}.png` per frame |
| `--overwrite` | replace existing output (refused without it, pre-render) |

Validation is pre-render: `--frames` XOR `--duration`; no
`animation` declaration and no `--frames`/`--duration` errors
(loop length never guessed); `--fps`/`--frames` overrides
change the period (`frames/fps`) and are called out in the
printed effective spec. After encoding, frame N is rendered
in memory and diffed vs frame 0 — non-closure warns, does
not fail. Output is atomic (temp sibling + rename).

Manual frames+ffmpeg equivalent (scene fps F, frames N):

```bash
prismforge run scene.pf --frames 0..N \
    -o 'frames/frame-{frame:04}.png' --overwrite
ffmpeg -framerate F -start_number 0 -i frames/frame-%04d.png -an \
    -vf scale=in_range=pc:out_range=tv:out_color_matrix=bt709 \
    -c:v libx264 -pix_fmt yuv420p -profile:v high \
    -crf 18 -preset medium \
    -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
    -movflags +faststart out.mp4
```

Example: `examples/halftone-sunrise.pf` (seamless halftone
sunrise loop). Loop authoring + halftone technique:
`docs/guide.md`, `references/language.md`.

## IDE binaries (Rune + Blood, 1:1)

Both IDEs ship in the release: `prismforge-ide` (Rune) and
`prismforge-ide-blood` (Blood). Shared CLI: `--version`, `--help`,
`--smoke`, `--mcp` (stdio, 35 tools), `--list-scenes`, `--snap
<path> --scene <name> --size 1600x1000 --scale 1 --settle`,
`--tree <path> --scene <name>`, `--script <events.json> --frames N
--every M --strip <png> --dump-source <path>`. Scenes: `script
generators problems animation command ir highlight hover picker
gallery-grade`. Blood extras: `--mcp-port <port>` headless HTTP
(prints `url:`/`token:`; Rune `--mcp-port` opens the window),
`--file-dialog-probe open|save` (zenity contract). Parity matrix:
`docs/blood-ide.md`.

## Exit behaviour

Errors are explicit and non-zero: unknown design/palette/function,
type errors (with span + code), unsupported backend feature,
corrupt/old `.pfc` (verifier), overwrite refusal without
`--overwrite`. Never paper over an error by silently switching
design/backend/quality — report it.
