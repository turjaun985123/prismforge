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
| `run file.pf` | compile + render; `--param k=v` (enforced vs declared type/range; error on `.pfc`), `--backend cpu\|gpu\|jit\|auto`, `-o out.png`, `--overwrite` |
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

## Exit behaviour

Errors are explicit and non-zero: unknown design/palette/function,
type errors (with span + code), unsupported backend feature,
corrupt/old `.pfc` (verifier), overwrite refusal without
`--overwrite`. Never paper over an error by silently switching
design/backend/quality — report it.
