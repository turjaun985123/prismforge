---
name: prismforge
description: PrismForge — procedural image engine + PrismScript compiler. Use when generating procedural backgrounds/stock-style images, writing/compiling/rendering PrismScript (.pf) programs, using the 100 generator examples (editable PrismScript in examples/generators/), batch/metadata/contact-sheet workflows, GPU/JIT backends, Studio/LSP, or developing the PrismForge repo itself.
---

# PrismForge Skill for AI Agents

PrismForge v2.2.0 — deterministic procedural image creation engine in
Rust, plus **PrismScript**, a statically typed graphics language that
compiles `.pf` source → `.pfc` bytecode → register VM / Cranelift JIT /
WGSL GPU. Every pixel is mathematically calculated; no AI image models,
no downloaded textures, fully offline.

- Repo: https://github.com/turjaun985123/prismforge (public, main)
- Local: `~/workspace/prismforge`
- Website: https://turjaun985123.github.io/prismforge/
- Live playground: https://turjaun985123.github.io/prismforge/playground.html
  (real compiler in WebAssembly; param sliders, diagnostics, PNG download)
- Releases: https://github.com/turjaun985123/prismforge/releases/latest
  (Linux binaries: default, gpu+jit, desktop studio, Rune IDE;
  examples zip incl. 100 generator .pf; skill zip; SHA256SUMS)
- Acceptance matrix: `docs/acceptance-matrix.md` (V3 gates, measured
  evidence, honest deferrals — 2x VM goal NOT reached, measured 1.22x)

## Skill folder map — kothay ki ache

```
prismforge/
├── SKILL.md                  <- this file: overview + golden rules (read first)
├── references/
│   ├── cli.md                <- every command + flags + exit behaviour
│   ├── language.md           <- PrismScript full working reference
│   ├── generators.md         <- all 100 design IDs by category
│   ├── palettes.md           <- all 50 palette names
│   ├── examples-index.md     <- 65 example programs grouped by feature
│   ├── workflows.md          <- which tool for which job
│   ├── mcp.md                <- LIVE MCP control: transports, 35 tools, security
│   └── repo-development.md   <- CI map, laws, adding features
├── templates/                <- copy-and-edit .pf starters
│   ├── starter-2d.pf         <- minimal layer program
│   ├── marble-texture.pf     <- fbm veins
│   ├── nebula.pf             <- cosmic noise
│   ├── studio-3d.pf          <- 3D product studio
│   └── refraction.pf         <- glass/refraction scene
├── scripts/
│   ├── render-example.sh     <- check + lint + run one .pf
│   └── make-pack.sh          <- batch + validate + compare + contact sheet
└── assets/README.md          <- no bundled binaries (by design)
```

**Kivabe bebohar korbe (agent):** SKILL.md poro → kaj onujayi
reference kholo (image banale generators/palettes/workflows; code
likhle language + examples-index; repo-te kaj korle
repo-development) → template copy kore shuru koro → script diye
render/pack koro. Source of truth shobshomoy binary-r
`--help`/`list`/`palettes` ar repo `docs/` — reference purono hole
ogulo-i jitbe.

## Golden rules

1. **Deterministic**: same seed + settings = same image. Always set/record
   the seed when reproducibility matters.
2. **Never fake**: no placeholder renders, no silent CPU fallback for
   `--gpu`/`--backend gpu|jit` (errors are explicit — surface them).
3. **Repo development is CI-only**: no local cargo build/test/lint/render
   for this repo. GitHub Actions is the judge. rustfmt fixes come from the
   CI diff via `python3 ~/workspace/tools/apply_fmt.py <log>`.
   (Using a released binary to render images is fine — that is product
   use, not repo verification.)
4. **Every crate latest version** when touching Cargo.toml.
5. Never commit rendered images to git; deliver zips/artifacts in chat.

## Two ways to make images

### A. Generator examples (100 designs, 9 categories)
Luxury, cosmic, technology, nature, abstract, geometric, optical,
particles, architecture. IDs are kebab-case
(`obsidian-gold`, `emerald-aurora`, `julia-sapphire`, `crystal-cluster`…).
Each design is an editable PrismScript program in
`examples/generators/<category>/<id>.pf` (metadata block + `palette
main` + `shade` function) — no hardcoded designs in the binary. The
sources are embedded as text so the CLI works anywhere; an
`examples/generators/` directory on disk overrides/adds designs.
`prismforge run examples/generators/luxury/obsidian-gold.pf` renders
the same design as `generate obsidian-gold` (scene seed = master
seed; `--palette` swaps the `palette main` stops). To customize a
design, edit its `.pf`; to add one, copy an example and keep the
metadata block.

```bash
prismforge list [--category luxury]
prismforge palettes                 # 50 named palettes
prismforge info obsidian-gold
prismforge generate obsidian-gold --resolution 3840x2160 \
  --quality standard --seed 82931 --format jpg --output out --overwrite
prismforge preview --output out/previews --resolution 1280x720 --overwrite
prismforge batch --all --resolution 640x360 --output out/batch --overwrite
prismforge resume --manifest out/batch/batch.json
prismforge validate --input out/batch
prismforge compare --input out/batch --threshold 0.90
prismforge metadata --input out/batch --format csv
prismforge contact-sheet --input out/batch --columns 5 --html
prismforge random --count 4 --profile cinematic --seed 111222 \
  --resolution 640x360 --output out/random --overwrite
prismforge benchmark --design crystal-cluster --resolution 1280x720
prismforge doctor
```

- Quality: `preview|standard|high|ultra` (multisampling 1/4/9/16).
- Formats: jpg, png, webp, tiff, bmp. Resolutions: presets or `WxH`.
- 18 art-director profiles via `--profile` (luxury, cinematic,
  minimalist, corporate, futuristic, nature, editorial, elegant, pastel,
  vibrant, dark-premium, high-key, low-key, scientific, abstract-math,
  product-display, organic, experimental).
- Custom palette: `--palette <name>` or hex stops. Palette names must
  exist — check `prismforge palettes`; invented names fail.
- Every render writes a JSON manifest (settings, seed, BLAKE3, timing)
  and stock metadata CSV. Metadata must describe the actual image;
  never keyword-spam or claim marketplace acceptance.
- Similarity (`compare`) is perceptual hashing; near-duplicates go to
  `review/`, never auto-deleted. It does not prove originality.
- SDF/3D designs (crystal-cluster etc.) are slow at high res — warn
  before heavy renders; use preview quality first.

### B. PrismScript programs (.pf) — write your own art as code

```prismscript
scene "First Image" {
    resolution 1280 x 720;
    seed 82931;
    layer main {
        let p = uv * 12.0;
        let wave = sin(p.x) + cos(p.y);
        let t = wave * 0.25 + 0.5;
        color = mix(#041122, #00DDEE, t);
    }
    export "first.png";
}
```

```bash
prismforge check art.pf
prismforge compile art.pf -o art.pfc        # -O0..-O3 optimizer
prismforge run art.pf [--param scale=6.0] [--backend cpu|gpu|jit|auto]
prismforge export-video art.pf -o art.mp4  # animation -> MP4 via external ffmpeg (blood-port, unreleased)
prismforge render art.pfc                   # bytecode, no source needed
prismforge ir art.pf [--optimized]
prismforge tokens|ast|disassemble|inspect|params art.pf
prismforge explain E0402
prismforge fmt art.pf ; prismforge lint art.pf
prismforge debug art.pf --pixel 640,360
prismforge profile art.pf
prismforge emit-wgsl art.pf
prismforge watch art.pf                     # hot-reload preview
prismforge sweep art.pf --param scale=2,4,6 # parameter variations
prismforge compile-dir examples/
prismforge init <name> ; prismforge build|clean|package  # Prism.toml
prismforge lsp                              # stdio language server
prismforge serve --port 7878                # gallery / + Studio /studio
```

65 working examples in `examples/*.pf` — read them before writing new
programs; they cover every feature and all render in CI.

#### Icon/object examples (blood-port, unverified until CI)
Each icon/object is an individual standalone `.pf` file — no
library/pack/shared import; copy one file, it renders alone.
Creative originals inspired by the category, drawn from SDFs —
never same-to-same copies/traces of existing icon sets or artwork.
- Icons `examples/icons/` (22, 512x512): compass, location-pin,
  chevrons, target, route, map, book-guide, signpost, info,
  footsteps, faq, hand-pointer, people-guide, status-check,
  status-x, status-warning, status-info, shield, gear-warning,
  plug-disconnect, broken-link, glitch.
- Objects `examples/objects/` (14): trophy, dumbbells, paint-can,
  poker-chips, coins, rings, fiber-trails, water-ribbon,
  data-highway, server-corridor, caution-tape, glass-check,
  pawns, earth-horizon.
- Params (where declared; defaults/ranges/style meanings vary per
  file — header comment wins, `prismforge params <file>` lists):
  `style` variant (common icon template 0 line / 1 filled /
  2 colour+outline), `stroke_w` outline width, `ink` main colour,
  `bg` background; objects add e.g. `angle`, `metal_tint`.
- Render: `prismforge run examples/icons/compass.pf -o compass.png
  --overwrite`, tune with `--param style=0 --param ink=#0B5394`.
  Custom size: `run` has no `--resolution` — edit `resolution
  W x H;` in your copy (icons stay square; scale `aa` by
  declared-height/new-height) or IDE/playground/MCP
  `export_image` width/height.
- Honest limits: transparent PNG NOT supported yet — transparent
  `bg` composites over white (white background out); alpha
  coverage is computed/emitted as layer alpha, ready for alpha
  export. 3D objects are stylized approximations, not photoreal.
  Branch-only, not in a release yet.

#### Language essentials
- Structure: `import "lib.pf";` `param name: float = 4.0 range(1.0,10.0);`
  `const TAU: float = 6.2831853;` typed `fn name(p: vec2) -> float {…}`
  (inlined; recursion rejected), `material`, then one `scene`.
- Scene items: `resolution W x H;` `seed N;` `background #hex;`
  `palette name { #a, #b, #c }`, `layer name { blend …; opacity …; stmts }`,
  shapes (`circle/rect/ring/line`), 3D (`camera/environment/plane/
  sphere/box/cylinder/torus/area_light/point_light/render { samples }`),
  `particles`, `simulation`, `effects { … }`, `metadata { … }`,
  `export "file.png";`
- Types: `float int bool vec2 vec3 vec4 color mat3 mat4`
  (linear RGB inside; hex literals `#RGB #RRGGBB #RRGGBBAA` are
  sRGB, converted; matrices column-major). `int` is true integer:
  truncating `/`, dividend-sign `%`, exact to 2^24, promotes to
  float (never reverse silently); `int(x)` truncates. Swizzles
  multi-component `.yx .rgb .wzyx` (lane-checked, xyzw/rgba
  unmixed). Helpers `mat3_translate/rotate/scale`,
  `mat4_translate/rotate_x/y/z/scale`, `transpose`; `mat*vec`,
  `vec*mat`, `mat*mat` (homogeneous vec2/mat3, vec3/mat4).
  No implicit vec→scalar. `color` must be assigned a color in
  every layer. Example: `examples/vec4-matrices.pf`.
- Structs/arrays: `struct T { pos: vec2, rot: float }`,
  `T { pos: p, rot: r }` (all fields required), `t.pos`,
  `var` path assignment `t.rot += a;` / `a[i] = c;` / `v.x = 1.0;`.
  Fixed arrays `[a, b, c]`, type `[color; 3]`, `a[i]`, `a.len`;
  const index bounds-checked, dynamic index clamped. Caps: 16
  fields, len 1..=64, 64 registers flattened, no recursion, no
  nested arrays, no aggregate params/arithmetic. `pub struct`
  crosses modules (`alias.T`). Example:
  `examples/structs-arrays.pf`.
- Control flow: `match x { 0 => { } 1 | 2 => { } _ => { } }`
  (literal patterns, `_` required), `while cond budget N { }`
  only (N 1..=100000, continue consumes budget, unbounded while
  rejected), `break`/`continue` innermost loop. Return-path:
  all paths must return (loops don't count). Example:
  `examples/control-flow.pf`.
- GPU parity: full 2D (layers/blend/opacity/background,
  palettes, control flow, simulation field, all builtins with
  exact SplitMix64 hash port; effects/particles host post).
  3D/material textures = explicit error in gpu mode, fallback
  in auto. `prismforge capabilities` prints the matrix.
  Example: `examples/gpu-parity.pf`.
- JIT parity: full 2D differential vs VM <=1e-4 (every builtin,
  blends/effects/palettes/fields/particles/P2 examples). Inline
  Cranelift for common builtins incl. length/dot/normalize/
  rotate/hsv/glow/SDF; host fallback only noise family+random+
  palette/field/mod.
- Animation: `animation { fps 30; frames 90; }` +
  `export_sequence "frames/frame-{frame:04}.png";`; inputs
  `time`/`frame`/`fps`, time=frame/fps exact, bit-identical
  repeat on cpu/gpu/jit. Helpers ease_in/out/in_out/out_back,
  keyframe(t,start,end,from,to), pulse, loop_time, pingpong.
  CLI `run --frame N` / `--frames A..B` (half-open) / plain
  run = declared sequence. .pfc v4 (default compile) carries
  animation; --format v3 / convert --to v3 fail clearly.
  convert old.pfc --to v4 migrates; v3 reader retained.
  Fuzz: `prismforge fuzz --iterations N --seconds S --seed X`
  (lexer/parser/decoder/verifier/imports, JSON counts, ci-fuzz).
  Playground/
  Studio frame slider. Example `examples/animation.pf`.
  Seamless loops: period = frames/fps; phase from
  loop_time(time, period)/period, integer cycles/loop for
  sin motion, frame % k only if k | frames, wraps traverse
  exactly one wrap width/period, param period kept in sync
  by hand (params cannot drive frames/fps). Export is frames
  0..N-1 half-open; frame N ≡ frame 0 and is NEVER encoded
  (duplicate closing frame = double-dwell hitch).
  Video: `export-video file.pf|file.pfc` (alias export_video)
  -> H.264 MP4 via external ffmpeg+libx264 (not bundled;
  apt/brew/winget install ffmpeg, or --ffmpeg/$PRISMFORGE_FFMPEG;
  checked before rendering, no silent codec fallback). Flags:
  -o (default <stem>.mp4), --fps (declared else 30, (0,240]),
  --frames (declared; 1..=100000) XOR --duration (N=round(D*F)),
  --resolution WxH (scene default; both even or error),
  --crf 0..51 (18), --preset (medium), --backend (cpu),
  --param k=v (error on .pfc), --ffmpeg PATH, --keep-frames DIR,
  --overwrite. No animation decl + no --frames/--duration =
  error (never guess loop length). Post-encode loop-closure
  check: frame N rendered in memory, diffed vs frame 0,
  warned not failed. Manual: run --frames 0..N to PNGs +
  ffmpeg -framerate F -start_number 0 -i frame-%04d.png
  (BT.709 scale filter + tags; see docs/guide.md).
  Status: export-video + halftone-sunrise on blood-port
  branch, unverified until CI, not in a release yet.
- Halftone (print dots): no builtin; user fn over
  rotate/floor/length/smoothstep/hash2, cpu/gpu/jit identical.
  Aspect-correct p=vec2(uv.x*aspect, uv.y); rotate by per-ink
  angle (navy +15°, coral -15°, green 45°, yellow 0°), scale
  by cells (dot rows/height), sample density/colour AT CELL
  CENTRE rotate((floor(q)+0.5)/cells, -angle) — per-pixel
  sampling smears dots at band edges. Radius area-proportional
  r=0.7071*sqrt(clamp(density,0,1)) cell units (0.5 touch,
  0.707 merged), mask=1-smoothstep(r-aa, r+aa, dist); one
  layer/ink light->dark, blend normal. Unrotated: repeat_uv/
  repeat_id. TRAP: fract(x)=x-trunc(x), NOT x-floor(x) —
  rotated coords go negative, always q-floor(q) (float % is
  rem_euclid, safe). No resolution builtin (aspect only): aa
  is a param tied to height (~1.2px edge; 0.07 @44 rows/720p,
  scale 720/height), sole AA on single-sample animation path.
  hash2 jitter seeded by cell, never time (print must not
  boil); screens/paper/grain static. Example
  `examples/halftone-sunrise.pf` (seamless sunrise loop;
  top-level example, not generator pack).
- Textures: `texture name { path "assets/x.png"; | procedural
  checker|gradient|noise; size/cells/seed/color_a/color_b;
  color_space srgb|linear; filter nearest|linear; wrap
  clamp|repeat|mirror; }`, sample_texture(name,uv)->color,
  sample_texture4->vec4. Path assets host-mediated relative
  to entry file (no absolute/traversal, bounded); source-only
  compile rejects path textures. CPU/JIT exact, GPU explicit
  error. v4 embeds pixels. Example examples/textures.pf.
- Render graph: `render_target name;`,
  `pass name -> target|screen { depends a; mask m; .. }`,
  `pass_template blur(input) {..}` + `pass h -> b = blur(a);`,
  ping-pong targets, sample_target(name,uv)->color /
  sample_target4->vec4. Deps must be earlier-written (cycles
  rejected); CPU only, GPU/JIT explicit errors; v4 sections
  17/18, v3 rejects. Example examples/render-graph.pf.
- Geometry: sd_bezier(p,a,b,c), bezier_point(a,b,c,t),
  stroke(d,half_width), fill(d,softness),
  linear_gradient(p,a,b), radial_gradient(p,center,radius),
  repeat_uv/repeat_id(p,cells) instancing, sd_triangle,
  sd_rounded_box (ids 75-84, CPU/JIT/WGSL, v3 rejects).
  Example examples/geometry.pf.
- Builtins: `uv` (0..1, top-left origin), `centered_uv` (aspect-correct,
  center origin, +y up), `seed`, `pi`. In material textures:
  `surface_uv`, `surface_pos`, `surface_normal`.
- Statements: `let`, `var` + `= += -= *= /=`, `if/else`, bounded
  `for i in a..b`, `return`, `color =`, `alpha =`. Comparisons/logic
  yield bool/float conditions. Named args: `fbm(p, octaves: 6)`.
- Stdlib: math (sin cos tan atan2 abs exp log sqrt pow min max clamp
  saturate floor ceil round fract sign step smoothstep mix lerp remap),
  vector (length distance dot normalize rotate vec2 vec3 vec4
  mat3 mat4 mat3_*/mat4_* transpose), color
  (rgb hsv luminance gradient(palette,t)), noise (noise fbm ridged
  worley curl domain_warp random(cell,seed)), SDF (sd_circle sd_box
  sd_ring sd_segment sdf_union/intersection/difference/smooth_union
  glow), `sample_field(uv)` for simulations.
  **step(edge, x)** argument order matters — inverted step white-outs.
- Blend modes: normal additive screen multiply overlay soft_light
  difference lighten darken. Layers composite in source order over
  `background`.
- Effects (source order, after compositing): exposure, contrast,
  saturation, vignette, bloom, grain.
- Materials: `base_color emissive metallic roughness ior transmission`
  + procedural `texture {}` block (outputs `albedo/height/roughness/
  metallic`; height = bump normal tilt, not displacement).
  Refraction: ior ~1.5 + transmission, single-bounce, Fresnel, TIR.
- Camera DOF: `camera { aperture 0.22; focus_distance 5.5; }` +
  `render { samples 16; }` (max 64, deterministic jitter).
- Particles: deterministic spawn + curl advection, additive splat.
  Simulation: Gray-Scott reaction-diffusion via `sample_field(uv)`.
- Diagnostics have error codes (E0101–E0901) with spans and
  suggestions; `prismforge explain <code>`. Fix the program, never
  silence the checker.

#### Backends
- **CPU VM** (default): reference semantics.
- **JIT** (`--features jit`, `--backend jit`): Cranelift native code,
  trusted local programs only; byte-identical PNGs vs CPU on tested
  examples; rejects 3D scenes clearly. Measured marble 640×360:
  scalar VM 62.8ms, batched 27.0ms, JIT 25.4ms (CI numbers, remeasure
  before quoting elsewhere).
- **GPU** (`--features gpu`): wgpu 31 compute. Generator examples
  render via `generate <id> --gpu` (any design: its `.pf` is compiled
  and WGSL is generated from the IR; single-sample + host bloom/grade).
  PrismScript: WGSL generated from IR (`emit-wgsl`, `--backend gpu|auto`);
  unsupported features error explicitly in gpu mode, fall back in auto.
  Long-lived shared `GpuContext` + bounded pipeline cache (IR hash +
  caps + version key, clearable, stats); async API, CLI blocks at the
  boundary; failed renders keep the last-good preview.
  `gpu-bench file.pf` = cold vs warm medians + reuse counters.
  CI proof is llvmpipe (software Vulkan) — real-GPU speed/appearance
  needs the user's machine verdict; never claim it from CI.

## Developing the repo

- Rust 2024, single crate + optional features `gpu`, `jit`,
  `studio-desktop` (egui `prismforge-studio` binary; CI builds +
  headless `--smoke`; window verdict is the user's).
- Tooling: token formatter (comment-preserving, idempotent);
  LSP context completion (texture/target/blend names) +
  texture/render_target/pass symbols; Studio web+desktop
  backend selector cpu/gpu/jit/auto, last-good preview,
  compile/render timings, optimize-report.
- CI: path-filtered workflows — `ci-core` (fmt+clippy |
  tests), `ci-render` (previews | batch/formats/GUI), `ci-gpu`,
  `ci-script`, `ci-jit`, `ci-desktop-studio`, `ci-fuzz`
  (20k iterations push / 60k weekly, seed 42), plus release/pages
  workflows. Each area runs only when it changes; jobs parallel;
  cancel-in-progress. Keep new checks in the matching workflow.
- Push to main directly (established pattern); watch every triggered
  run to completion; report each verdict immediately, pass or fail.
  On red: read `--log-failed` first, fix everything in one round.
- New generator: meaningful-image test must pass (luminance stddev
  > 0.01) — fix the generator, never weaken the test.
- New PrismScript feature: lexer/parser/typecheck/IR/bytecode (version
  bump + verifier)/VM + WGSL/JIT where applicable + example in
  `examples/` + CI exercise + docs (`docs/language-reference.md`,
  `docs/grammar.ebnf`, `docs/bytecode-specification.md`) + CHANGELOG +
  DEVELOPMENT_STATUS.md. Examples must render distinct outputs (md5).
- Scripted edits: assert bounds and file size before writing (a past
  unbounded replace corrupted a file to 840k lines). Beware global
  renames clobbering design/palette IDs.
- Visual QA: download CI artifacts, actually look at new renders;
  green CI is not an art verdict — the human's eyes are final.

## Pitfalls checklist
- Invented palette/design names → check `list`/`palettes` first.
- `render` needs `--design <id>` for generators; positional file is
  for `.pf`/`.pfc`.
- `step(x, edge)` inverted → white-out. `fract()` of negatives in
  Rust-side code → use `rem_euclid`.
- Flat/uniform output → check `color` assignment, mix factor range,
  noise scale; use `debug --pixel` and `profile`.
- Slow render → SDF scene at high res/quality; drop quality, then res.
- Bytecode mismatch → recompile; verifier rejects corrupt/old `.pfc`.
