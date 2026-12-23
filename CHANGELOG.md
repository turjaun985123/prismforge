# Changelog

## v2.2.0 — Blood IDE 1:1 gap-close

- **Custom Blood editor** (`editor_custom.blood`): PrismScript
  syntax highlighting, diagnostic squiggles, hover by byte offset,
  caret/selection, find highlights, minimap/goto/completion at the
  real caret. `Tab.source` is the document truth (typing sync
  proven by the `--script --dump-source` CI probe against live
  engine `get_source`).
- **Native file dialogs**: zenity (`--file-selection`, `--save`)
  then kdialog, spawn-polled per UI turn, in-app picker fallback
  overlay. `--file-dialog-probe open|save` headless contract.
- **Blood MCP HTTP**: `--mcp-port <port>` headless loopback server
  (`url:`/`token:` lines, `POST /mcp`, `GET /health`, Bearer;
  port 0 = OS-assigned) plus palette `mcp-start`/`mcp-stop` in the
  live window. Forwards serialised through the engine job queue.
- **Gallery grade**: exposure/contrast/saturation/vignette/bloom/
  tone/quality/resolution applied to catalog thumbnails + detail
  via the new MCP `set_grade` tool.
- **IR/bytecode panels**: new MCP tools `inspect_ir`,
  `optimize_report`, `bytecode_info` (35 tools total); panels show
  IR/HIR/inspect/optimize/disassembly from real engine results.
- **Headless parity**: scenes `highlight hover picker
  gallery-grade` join the existing six; `--tree` JSON element
  tree; `--script` tap/type/key replay with strip PNG.
- Honest limits: custom-editor monospace-cell geometry + no IME
  composition; Blood `--mcp-port` is headless (palette is the
  live-window path); thumbnail supersampling capped at 4 samples;
  real-window/real-GPU verdicts remain the user's.

## v2.1.0 — dual IDE (Rune + Blood), live MCP, halftone/video, icons/objects

- **Blood IDE 1:1 port** (`ide-blood/`, Blood 0.0.19 + `pkg/ui`): engine
  spawn/pump over `prismforge mcp`, real preview/catalog/thumbnail pixels,
  editor/find/minimap/completion/signature/hover sections, shortcuts,
  in-app file picker, `--smoke`/`--mcp`/`--list-scenes`/`--snap` CLI parity.
  Ships beside the Rune IDE in the same release. Honest limits in
  RELEASE_NOTES / docs/blood-ide.md (highlight spans, squiggles,
  hover-offset, native Linux dialogs, MCP HTTP are Rune-only today).

- **Icon/object examples**: 22 icons in `examples/icons/`
  (compass, location-pin, chevrons, target, route, map,
  book-guide, signpost, info, footsteps, faq, hand-pointer,
  people-guide, status-check, status-x, status-warning,
  status-info, shield, gear-warning, plug-disconnect,
  broken-link, glitch) and 14 objects in `examples/objects/`
  (trophy, dumbbells, paint-can, poker-chips, coins, rings,
  fiber-trails, water-ribbon, data-highway, server-corridor,
  caution-tape, glass-check, pawns, earth-horizon). Each is an
  individual standalone `.pf` code file — no library, pack or
  shared import — and a creative original inspired by its
  category, not a same-to-same copy/trace of existing icon sets
  or artwork. Shared params where declared: `style`, `stroke_w`,
  `ink`, `bg` (defaults/ranges per file; `prismforge params
  <file>`); render with `prismforge run examples/icons/compass.pf
  -o compass.png --overwrite`. Custom size by editing the scene
  `resolution W x H;` (`run` has no `--resolution`) or via
  IDE/playground/MCP export. Honest limits: transparent PNG is
  not supported yet — transparent `bg` still composites over
  white (alpha coverage is computed and emitted as layer alpha,
  ready for alpha export); 3D objects are stylized procedural
  approximations, not photoreal.

- **`examples/halftone-sunrise.pf`**: seamless sunrise/sunset
  loop in pure PrismScript — per-ink halftone dot screens
  (cell-centre density sampling, per-ink screen angles,
  area-proportional dot radius, static `hash2` jitter) over
  cream paper with solid pine/cloud/bird/reed silhouettes.
  No new builtin: the screen is a user function over
  `rotate`/`floor`/`length`/`smoothstep`/`hash2`, identical on
  cpu/gpu/jit. Top-level example, not part of the
  100-generator pack. Technique + seamless-loop authoring
  rules (period = frames/fps, integer cycles, frame N ≡
  frame 0, never encode a duplicate closing frame) documented
  in `docs/guide.md` and `docs/language-reference.md`.
- **`prismforge export-video`** (alias `export_video`): renders
  an animated scene's frames `0..N-1` and encodes H.264 MP4
  (libx264, yuv420p, High profile, BT.709, faststart, no
  audio) by piping raw frames to an external `ffmpeg` —
  not bundled, no new dependency; ffmpeg + libx264 are
  checked before rendering with install hints
  (apt/brew/winget) and no silent codec fallback. Flags:
  `-o/--output`, `--fps`, `--frames` XOR `--duration`,
  `--resolution` (even dimensions required), `--crf`
  (default 18), `--preset` (default `medium`), `--backend`,
  `--param`, `--ffmpeg` (else `$PRISMFORGE_FFMPEG`, else
  PATH), `--keep-frames`, `--overwrite`. Validation is
  pre-render (no animation declaration + no
  `--frames`/`--duration` errors instead of guessing a loop
  length); output is atomic; a post-encode loop-closure check
  diffs frame N against frame 0 and warns on non-closure.
  Manual frames+ffmpeg equivalent documented in the guide.
- **Docs/skill**: guide, language reference and agent skill
  (SKILL.md + cli/language/examples-index references) updated
  for halftone, loop authoring and `export-video`; example
  count corrected to 65.

## 2.1.0 — Live MCP control + IDE design round (2026-12-23)

- **Live MCP control for AI agents**: PrismForge is a Model Context
  Protocol server (JSON-RPC 2.0, protocol 2025-03-26; 2025-06-18 /
  2024-11-05 clients also accepted) with 31 tools plus
  `prismforge://source|diagnostics|preview|status` resources. An
  agent can open examples/generators/files, edit source, read
  diagnostics, tune params/seed/palette/profile/resolution/backend,
  render previews (PNG image content) and export images/sequences
  without shelling out per change. Transports: `prismforge mcp`
  (headless core over stdio), `prismforge mcp --http-port <port>`
  (headless core, loopback HTTP + per-session token),
  `prismforge-ide --mcp` (same stdio server from the IDE binary),
  and `prismforge-ide --mcp-port <port>` — the IDE window hosts MCP
  over loopback HTTP sharing the window's document: MCP edits appear
  in the editor/preview on the next frame, UI edits are visible to
  MCP. Command palette (Ctrl+P → "Start MCP Server", default port
  8765) does the same from a running window; the status bar shows
  `MCP 127.0.0.1:<port> · token …`. Security: HTTP binds 127.0.0.1
  only, requires the per-session bearer token, rejects non-loopback
  Host/Origin, caps payloads (4 MiB) and source (1 MiB); file tools
  are confined to the working directory plus `--root` directories
  (traversal/symlink escapes rejected). Honest limits: HTTP is
  single-endpoint `POST /mcp` request/response (no SSE stream,
  server notifications or batching); `screenshot_ide` is not
  available through MCP and returns guidance to the Rune headless
  tooling (`prismforge-ide --snap out.png --scene script`); headless
  `animation_play` records state while the live window advances
  frames. Connect config and the full tool table: README,
  `docs/guide.md`, `skills/prismforge/references/mcp.md`.
- **IDE design round**: violet-cyan glass design system matching
  the approved concept references, with critique/polish rounds;
  every scene verified headlessly in CI (`ci-ide.yml` PNG
  artifacts; the site screenshot is rendered by CI at deploy time,
  never committed). Real-window and real-GPU verdicts remain the
  user's. The top-bar version chip now reads the crate version
  (`env!("CARGO_PKG_VERSION")`) so it cannot drift from the release.
- **Docs/skill**: README, site, guide and agent skill refreshed for
  MCP + design round; tool count corrected to the verified 31
  (`tool_definitions()`), previously misstated as 32.
- **Release proof**: the release workflow now smokes MCP headlessly
  on both the packaged and the fresh-downloaded binaries
  (initialize, `tools/list` count, `open_example` +
  `render_preview`) alongside IDE `--version`/`--smoke`.

## 2.0.0 — V3 PrismScript + Rune IDE + generators are examples (2026-12-23)

The V3 compiler upgrade (PR1-5, P1, P2, P3 — detail sections
below), the flagship Rune IDE, and the generator migration ship
together as 2.0.0. Acceptance evidence per V3 plan gate:
`docs/acceptance-matrix.md` (11 pass, 3 deferred, 2 awaiting
real-hardware/user verdicts).

- **V3 compiler**: allocation-free VM hot path (worker-local
  register scratch, stack builtin arguments, id dispatch);
  CFG optimizer with distinct -O0/-O1/-O2/-O3 semantics and
  O-level equivalence tests; typed frontend (centralized builtin
  signatures, named arguments, enforced parameter types/ranges);
  shared compiler/LSP frontend; module graph with namespaces,
  aliases, cycle detection and incremental content-hash cache;
  typed HIR/CFG with verifier; stdlib namespaces; vec4/mat3/
  mat4/swizzles/true int; structs + fixed arrays; `match`,
  bounded `while`, break/continue; full 2D GPU (WGSL) and JIT
  (Cranelift) parity with a declared capability matrix; GPU
  context + pipeline cache; deterministic animation
  (time/frame/fps, frame sequences); `.pfc` bytecode v4 with
  verifier, v3 reader and `convert`; deterministic mutational
  fuzzing (20,000 CI iterations, seed 42); texture resources;
  render graph/passes; expanded 2D geometry; token formatter;
  LSP/Studio tooling upgrades.
- **Rune IDE** (`prismforge-ide`, feature `ide-rune`, Rune rev
  d1ead15f pinned): multi-tab editor, completion/hover/inline
  diagnostics, live preview + parameter sliders, animation
  timeline, 100-generator browser, problems/IR/profile/export
  panels, command palette. Headless scenes verified in CI
  (run 51133977416); real-window verdict is the user's.
- **Generators are examples**: the 100 built-in designs were
  removed from the binary as code; each is now an editable
  PrismScript program in `examples/generators/<category>/<id>.pf`
  (embedded text pack + on-disk discovery, `index.toml` checked
  in CI). `generate <id>` renders the example source. Fidelity
  vs the old built-ins: mean |delta luminance| 0.0076.
- **Honest limits / deferred**: the 2x VM throughput goal is
  NOT reached — measured PR2 geomean 1.22x plus optimizer
  ~1.0-1.19x same-runner; batch rendering of all 100 generator
  examples at 640x360 standard quality takes ~18 min in CI
  (VM-interpreted examples are slower than the old native
  generators); 3D GPU/JIT/mesh deferred to V3.x (CPU 3D works,
  GPU/JIT return explicit capability errors); GPU proof in CI
  is llvmpipe software Vulkan — real-GPU and IDE/Studio window
  behaviour await user verdicts on real hardware.

### 2.0.0 detail (V3 slices, in landing order below)

### V3 P3 slice 6: tooling

- Formatter is token-based (replaces line trimming): canonical
  spacing/indentation from the lexer token stream, comments
  preserved (trailing/own-line), one blank line preserved,
  idempotent and render-identical (tested on shipped examples).
- LSP: texture/render_target/pass/pass_template are resolved
  symbols (definition/references/rename/semantic tokens);
  context completion offers texture names in `sample_texture(`,
  render targets in `sample_target(`/`depends`/`mask`/`pass ->`
  (plus `screen`), blend modes after `blend`; new keywords in
  completion/semantic highlighting.
- Studio (web + desktop): backend selector cpu/gpu/jit/auto
  with honest availability errors, last-good preview kept on
  any error, per-stage compile/render timings, optimize-report
  (-O2) in Studio.
- Fuzz-found fix: lexer misread UTF-8 lead bytes as Latin-1
  letters; U+FFFD looped forever pushing empty idents (24 GiB
  OOM). Real char decoding + regression test. CI fuzz now
  completes 20,000 iterations (4,000/target, 1,642 accepted,
  2.6 s, seed 42).

### V3 P3 slice 5: expanded 2D geometry

- New builtins (ids 75-84, FEATURE_GEOMETRY, v3 rejects):
  `sd_bezier(p,a,b,c)` quadratic bezier path distance
  (24-segment deterministic approximation, same all backends),
  `bezier_point(a,b,c,t)`, `stroke(d,half_width)` and
  `fill(d,softness)` alpha masks, `linear_gradient(p,a,b)`,
  `radial_gradient(p,center,radius)`, instancing
  `repeat_uv(p,cells)`/`repeat_id(p,cells)`,
  `sd_triangle(p,a,b,c)`, `sd_rounded_box(p,size,radius)`.
  CPU/JIT (host builtin) exact; WGSL ports included.
  Namespaces: geometry (+ sdf for sd_*). Example
  `examples/geometry.pf`.

### V3 P3 slice 4: render graph/passes

- `render_target name;`, `pass name -> target|screen { .. }`
  with `depends`/`mask`/`blend`/`opacity`, reusable
  `pass_template blur(input) { .. }` instantiated as
  `pass h -> b = blur(a);`, ping-pong buffers by alternating
  targets. Typed `sample_target(name, uv) -> color` /
  `sample_target4(name, uv) -> vec4` (bilinear clamp).
- Dependency validation: deps/masks/samples must reference
  earlier-written targets (cycles/forward refs rejected),
  undeclared/reserved targets rejected, screen pass required;
  normal layers composite after the graph. CPU executes;
  GPU/JIT explicit capability errors (matrix updated).
- `.pfc` v4 opcode 31 + sections 17 (targets) / 18 (pass
  info); older v4 files without them still decode; v3
  rejects. Example `examples/render-graph.pf` (ping-pong
  blur glow with mask).

### V3 P3 slice 3: texture resources

- `texture name { path "assets/x.png"; color_space srgb|linear;
  filter nearest|linear; wrap clamp|repeat|mirror; }` or
  `procedural checker|gradient|noise; size W x H; cells N;
  seed S; color_a/color_b`. Typed sampling:
  `sample_texture(name, uv) -> color`,
  `sample_texture4(name, uv) -> vec4`.
- Host-mediated asset loading relative to the entry source:
  absolute paths and traversal outside the project tree
  rejected, 16 MiB / 4096px / 16M-pixel bounds, sRGB decoded
  to linear. Plain source compile (Studio/playground) rejects
  path textures clearly; procedural textures work everywhere.
- CPU VM + JIT (host sampler, exact) support; GPU/WGSL
  explicit capability error. `.pfc` v4 section 16 embeds
  declarations + linear pixels (bytecode renders without
  assets); v3 rejects. Example `examples/textures.pf`; CI
  generates an asset with PrismForge itself and samples it.

### V3 P3 slice 2: fuzzing

- Deterministic hand-rolled mutational fuzzer (`src/fuzz.rs`,
  no new deps): lexer, parser/compiler, `.pfc` v3+v4 decoder
  (half the mutations re-signed so they reach section/verifier
  logic), IR verifier (direct instruction mutation), import
  resolver (mutated entry/helper on disk). Corpus seeds are
  the shipped examples. Accepted inputs must re-encode,
  re-decode and (when cheap) render; panics/hangs fail.
- `prismforge fuzz --iterations N --seconds S --seed X`
  prints a JSON report with per-target executed counts.
  Bounded CI job `.github/workflows/ci-fuzz.yml` (relevant
  pushes, weekly schedule, manual dispatch).

### V3 P3 slice 1: bytecode v4

- `.pfc` v4 is the default `compile` format: 32-byte header
  (magic, format/compiler/language versions, feature flags,
  target requirements, payload length), sectioned payload
  (meta, typed constants, string table, palettes/params/
  effects/metadata, resources, scene3d, layers, function and
  module tables, debug source map, explicit limits,
  animation), BLAKE3 trailer. Stable opcode IDs (1-29 keep v3
  meanings, 13 reserved, 30/31 reserved for texture/target
  sampling); builtin IDs append-only.
- Animation/time/frame/fps and helper builtins now export and
  render from bytecode. `--format v3` writes legacy files;
  v3 reader retained; `prismforge convert old.pfc --to v4`
  migrates, unsafe v4->v3 downgrades fail clearly.
- Decoder/verifier hardening: counts validated against caps
  and remaining bytes before allocation, overflow/truncation
  safe, unknown feature/target/section rejection, register
  bounds, definite-initialization dataflow, jump/CFG validity,
  builtin ID/argc, member/comparison codes, resource
  cross-checks, source-map bounds.

### V3 P2 slice 6: deterministic animation

- `animation { fps 30; frames 90; }` + `export_sequence
  "frames/frame-{frame:04}.png";` scene declarations;
  `time`/`frame`/`fps` builtin inputs with time = frame/fps
  exactly in f32 on VM/WGSL/JIT. Same source + seed + frame
  is bit-identical (tested); distinct frames differ.
- Helpers: ease_in/ease_out/ease_in_out/ease_out_back,
  keyframe(t,start,end,from,to), pulse, loop_time, pingpong
  (animation namespace; compiler-lowered to existing IR).
- CLI `run --frame N`, `run --frames START..END` (half-open),
  declared-sequence render, pattern validation, parent dirs.
- `.pfc` v3 export of animation/time inputs errors clearly
  (`encode_checked`); compile-dir reports skipped. Bytecode
  v4 will carry animation. Non-animated .pfc bytes unchanged.
- Playground frame slider (pf_render_frame WASM export) and
  Studio frame slider (/api/run?frame=N). Example
  `examples/animation.pf`; CI renders the 12-frame sequence
  (distinct hashes + repeat-identical frame 7).

### V3 P2 slice 5: JIT 2D parity

- Cranelift inline emission for the remaining common builtins:
  length, distance, dot (4 lanes), normalize, rotate, hsv,
  luminance, round (half away from zero), glow, sd_circle,
  sd_box, sd_ring, sd_segment, sdf_smooth_union. Only the
  noise family (noise/fbm/ridged/worley/curl/domain_warp/
  random — exact hash semantics), palette/field sampling and
  mod still call the shared VM host implementation.
- Differential vs VM (<=1e-4) over every builtin, all blend
  modes, effects, palettes, simulation fields, particles and
  the P2 examples (vec4-matrices, structs-arrays, control-flow,
  gpu-parity, nebula).

### V3 P2 slice 4: full 2D GPU parity

- WGSL emitter rewritten: all layers with blend modes/opacity
  over the background, arbitrary control flow via a pc state
  machine (same 1M instruction budget), palettes as generated
  sampler functions, simulation field as a storage buffer
  (host-computed), surface inputs as layer defaults.
- Exact CPU noise port: SplitMix64 u64 hash emulated with
  (lo, hi) u32 pairs — hash01 bit-identical; value noise,
  fbm, ridged, worley, curl, domain warp, random ported with
  the same formulas/seed offsets. Remaining builtins added
  (rotate, sd_box/ring/segment, sdf_smooth_union) and edge
  semantics matched (sign, fract, round, smoothstep,
  normalize, pow, vec3(s)).
- Effects/particles run as shared host post-processing after
  GPU dispatch, identical to CPU/JIT. 3D scenes/material
  textures are explicit errors in gpu mode (auto falls back).
- `prismforge capabilities` prints the backend matrix from
  the single table in code; docs table mirrors it.
- CPU/GPU diff test over the 2D corpus on llvmpipe (max
  channel diff <= 0.02, measured max printed). Example
  `examples/gpu-parity.pf`.

### V3 P2 slice 3: match, bounded while, break/continue

- `match` statement on int/float/bool with literal patterns,
  multi-pattern arms (`1 | 2 => { ... }`), required `_`
  default, duplicate-pattern rejection.
- `while cond budget N { ... }` — the only while form; budget
  1..=100000 is a verifiable iteration cap (`continue`
  consumes it); unbounded while is a compile error.
- `break`/`continue` in `for`/`while` (innermost loop; match
  does not capture them); outside-loop use rejected.
- Return-path checks: every function path must return
  (if/else + match all branches; loops never count); `return`
  outside a function rejected.
- Lowers to existing jump instructions: VM/JIT/WGSL CFG and
  `.pfc` v3 unchanged; O0-O3 equivalence asserted on the
  example. Example `examples/control-flow.pf`.

### V3 P2 slice 2: structs + fixed arrays

- `struct Name { field: type, ... }` declarations (`pub struct`
  exports across modules, `alias.Name` qualified), struct
  literals with all-fields-required checking, field access,
  path assignment on `var` (`t.rotation += a;`,
  `rig.points[1].y = 0.25;`), lane assignment (`v.x = 1.0;`,
  `c.rgb = ...`).
- Fixed arrays: `[a, b, c]` literals, `[color; 4]` types,
  indexing (constant bounds-checked; dynamic clamped, lowered
  to compare/select — no per-pixel allocation), `.len`, arrays
  of structs, array fields. Caps: 16 fields, length 1..=64,
  64 flattened registers, no recursive structs, no nested
  arrays, no aggregate params/arithmetic.
- Value semantics (copies never alias); aggregates flatten to
  consecutive registers and lower to existing instructions:
  VM/JIT/WGSL and `.pfc` v3 unchanged (roundtrip + O0-O3
  identical tests). LSP struct symbols/completion.
  Example `examples/structs-arrays.pf`.

### V3 P2 slice 1: vec4, matrices, swizzles, true int

- `vec4` type + constructors (`vec4(s)`, `vec4(x,y,z,w)`,
  `vec4(vec3,w)`, `vec4(color,a)`, `vec4(vec2,vec2)`,
  `vec4(vec2,z,w)`); full 4-lane `length`/`distance`/`normalize`/
  `dot` (vec2/vec3 length keeps legacy xy form).
- `mat3`/`mat4` column-major: identity/diagonal/column/scalar
  constructors, `mat3_translate/rotate/scale`,
  `mat4_translate/rotate_x/y/z/scale`, `transpose`, typed
  `mat*vec` / `vec*mat` / `mat*mat` / columnwise `+`/`-` /
  scalar broadcast; column access `.x/.y/.z/.w`.
- Multi-component swizzles xyzw/rgba (lane-checked, unmixed;
  `c.rgb` is a color).
- True `int`: truncating division, dividend-sign remainder,
  exact to 2^24, promotion to float only, `int(x)`/`trunc(x)`,
  int loop counters, int/vec4 params with enforced overrides,
  checked type annotations on let/var/const/fn.
- Everything lowers to existing register instructions: VM, JIT,
  WGSL and `.pfc` v3 encoding unchanged (roundtrip + O0-O3
  pixel-identical tests). Example `examples/vec4-matrices.pf`.

### V3 P1 slice 5: stdlib namespaces

- Namespace-qualified builtin access with no import:
  `noise.fbm`, `math.sin`, `color.hsv`, `sdf.sd_circle`,
  `vector.length`, `geometry.glow`, `sampling.random`,
  `animation.smoothstep`, `math.noise.fbm` — in addition to flat
  names, with identical signature/type checking and identical IR
  lowering (asserted flat-vs-qualified). Namespaces: math,
  vector, color, noise, sdf, geometry, sampling, animation;
  every builtin resolves through its primary namespace (tested
  against the signature table). Special-cased builtins
  (`color.gradient`, `sampling.sample_field`, `vector.vec2`)
  work qualified; named arguments too.
- Unknown namespace/member is E0302 naming the valid
  namespaces/members (`prismforge explain E0302`), in both
  single-file and module-graph compilation; a builtin in the
  wrong namespace (`math.fbm`) is rejected, not guessed. LSP
  quick fixes suggest typo corrections for namespaces/members.
  `import math.noise as noise;` keeps working.
- LSP completion groups by namespace: namespace items, qualified
  `namespace.member` items with signatures, and member
  completion after `noise.`; hover lists namespace members and
  names each builtin's qualified form; signature help keeps the
  qualified label as written. Example: `examples/namespaces.pf`.
  `.pfc` v3 unchanged.

### V3 P1 slice 4: GPU context + pipeline cache

- `src/gpu.rs` rewritten around a long-lived `GpuContext`:
  instance/adapter/device/queue are created once and reused
  (previously recreated per render). Bounded LRU pipeline cache
  (capacity 8, clearable) keyed by IR hash (script program hash /
  design-shader hash) + adapter capabilities + compiler/wgpu
  version, with hit/miss/eviction stats and process-wide
  context/adapter/device request counters (`gpu_stats()`).
- Async API (`GpuContext::render_*_async`, `render_gpu_async`,
  `render_script_gpu_async`, `shared_context()`); the CLI blocks
  at its boundary. Validation error scopes surface shader/
  pipeline errors instead of caching bad pipelines; device-loss
  drops the shared context so the next render recreates it, and
  failed renders never replace the last-good preview
  (`last_good_preview()`).
- New `prismforge gpu-bench <file.pf>`: cold (fresh context +
  pipeline per render) vs warm (shared context, cached pipeline)
  medians as JSON with reuse counters; CI (llvmpipe) asserts warm
  renders re-request neither adapter nor device and hit the
  pipeline cache every time. Measured on llvmpipe (ci-gpu run
  51043374548, first.pf 320x180, median of 5): cold 24.579 ms,
  warm 0.648 ms (37.90x). Bench GPU stage now measures the
  shared-context path. `.pfc` v3 unchanged.

### V3 P1 slice 3: typed HIR/CFG + verifier

- `src/compiler/cfg.rs`: shared control-flow graph over register
  IR (basic blocks, successor/predecessor edges, reachability,
  immediate dominators). `src/compiler/hir.rs`: typed HIR view —
  every register gets an inferred type (float/vec2/vec3/color/
  bool) via fixpoint over the CFG, for layer and material
  texture streams.
- HIR/CFG verifier: jump targets, register bounds, builtin
  ids/arity, palette indices and output stores are hard errors;
  possibly-undefined reads (definite-assignment must-analysis)
  and unreachable blocks are reported. It runs in
  `optimize-report`/`ir` output and as a debug assertion after
  optimization; optimizer output verifies at O0-O3 (tested), and
  hand-corrupted IR is rejected (tested).
- Backend boundary documented: CPU VM, WGSL emitter and Cranelift
  JIT all consume the same `Instr` stream the HIR describes;
  the typed HIR + verifier is their shared contract. No backend
  rewrite for its own sake; `.pfc` v3 unchanged.

### V3 P1 slice 2: module graph + incremental cache

- Real modules (`src/compiler/modules.rs`): `import "lib/x.pf";`
  (unqualified), `import "lib/x.pf" as x;` (namespaced
  `x.fn(...)` / `x.CONST`), `import math.noise as noise;`
  (stdlib namespace alias), dotted file imports
  (`import lib.helpers;`), `pub import` re-exports, and
  `pub fn/const/param/material` visibility — non-`pub`
  declarations are private (a module with no `pub` at all still
  exports everything, so pre-module helper files keep working).
  Module files may omit the scene; imported scenes are dropped
  (modules export declarations, not scenes).
- E1001 diagnostics with original file:line for missing files,
  cycles (full chain), duplicate exports, ambiguous unqualified
  imports, private access and unknown aliases/members; compiler
  diagnostics inside imported modules are remapped to their
  original file and line. Imported params keep their display
  names and `--param` overrides work through imports
  (`--param gain=...`, `--param alias.gain=...`).
- Content-hash incremental cache (bounded LRU by entries+bytes,
  clearable): parsed modules keyed by canonical path +
  BLAKE3(content) + compiler version, plus a compiled-program
  level keyed by the transitive graph hash + overrides. Hits are
  byte-identical bytecode/pixels to misses (tested); a leaf
  change re-parses only the leaf and reports dependents as the
  recompiled set. CLI compile paths share one process cache
  (watch/build/compile-dir/sweep benefit;
  `PRISMFORGE_NO_MODULE_CACHE=1` disables); new
  `prismforge module-bench <file>` prints cold vs warm rebuild
  medians as JSON (CI-measured, 13 modules: cold 2.621 ms ->
  warm 0.395 ms median of 7, 6.63x). LSP diagnostics for file-backed documents
  compile through the module graph.
- Example: `examples/module-alias.pf` (+ `pub` in
  `examples/lib/helpers.pf`). `.pfc` v3 unchanged.

### V3 P1 slice 1: shared compiler/LSP frontend

- New `src/compiler/` shared frontend: `source` (SourceFile/
  SourceManager over the compiler SourceMap), `lexer` (the exact
  compiler token stream, with a recovering variant for tooling),
  `diagnostics` (structured multi-diagnostics with codes, spans
  and did-you-mean quick fixes parsed from the compiler's own
  rendering), `symbols` (scope-resolved symbol table: shadowing
  locals/parameters resolve to the innermost declaration),
  `types` (keywords/type names/builtin variables + the centralized
  builtin signature table) and `frontend::analyze` (one analysis
  pipeline for CLI and LSP). `script.rs` remains the public
  compile facade; `.pfc` v3 unchanged.
- LSP rewritten on the shared frontend (its private scanner is
  deleted): definition/references/rename operate on resolved
  symbol ids, diagnostics publish the compiler's full
  multi-diagnostic list with error codes, and new capabilities
  land: quick-fix code actions, semantic tokens, document links
  for imports, import-path completion (sibling `.pf` files),
  swizzle completion after `.`, and incremental document sync
  (change = 2, full-document changes still accepted).
- LSP JSON-RPC integration tests (`tests/lsp_integration.rs`,
  in-memory `serve_lsp_io` sessions) plus unit tests for symbol
  resolution/shadowing, diagnostics and quick fixes; the CI LSP
  smoke now also covers code actions, semantic tokens, document
  links and an incremental edit.

### V3 sprint PR5: typed frontend contracts

- Centralized builtin signatures (parameter names/types/optionality/
  return type for all 53 builtins) now drive the typechecker and
  the LSP (completion/hover/signature help read the same table).
  Wrong argument types are compile errors (`sin(uv)`,
  `dot(uv, vec3(1.0))`, incompatible `mix` endpoints); every
  builtin has valid+invalid type-check tests with coverage
  asserted against the table. `random` parameters are named
  `(p, [salt])` and `hsv` is `(h, s, v)` (previously the LSP
  showed `seed` and `r, g, b`).
- Named arguments are validated and reordered for builtins,
  `gradient`/`palette` and user functions; unknown names,
  duplicates, missing required arguments and too many positional
  arguments are E0601 diagnostics naming the expected signature.
  An omitted optional parameter before a provided one is 0.0.
- Parameter overrides are enforced in `compile_with` (CLI
  `--param`, Studio, playground, serve, wasm): unknown names,
  wrong types, non-finite and out-of-range values fail clearly;
  color `#RRGGBB`, vec2 `x,y`, vec3 `x,y,z`, bool `true|false`,
  int must be integral. Duplicate params/functions, unknown
  declared types, inverted ranges and default/type mismatches
  are errors. Duplicate `--param` and `--param` on `.pfc` are
  CLI errors instead of being silently ignored.
- `SourceMap` precomputes line starts (binary-search diagnostics,
  no rescan per error); lexer and parser recover and report up
  to 10 diagnostics at once. Function lookup is indexed by name;
  function inlining and loop variables use scoped environments
  instead of cloning the variable map (inner bindings shadow
  without clobbering outer ones). `.pfc` v3 unchanged.

### V3 sprint PR4: CFG optimizer + distinct O-levels

- CFG/basic-block optimizer over register IR with a pass verifier
  (bytecode verifier after every pass; a failing pass rolls back
  instead of miscompiling). Distinct levels: O0 identity/
  validation; O1 copy propagation + constant folding (scalar and
  vector) + typed algebraic simplification (exact identities
  only, no reassociation/approximate math) + branch
  simplification; O2 adds sparse conditional constant
  propagation with executable-edge tracking, unreachable-block
  elimination, CSE and branch-aware CFG-liveness DCE; O3 adds
  small constant-trip-count loop unrolling (<=8 trips) and
  register compaction. Material texture programs are optimized
  too. This replaces the PR1-locked V2 semantics (O2 DCE skipped
  jump layers, O3 == O2, textures untouched); the lock test now
  asserts the new distinct semantics.
- New `prismforge optimize-report [-O0..-O3]` per-pass statistics;
  `ir --optimized [-O level]` prints the same report summary.
- O0/O1/O2/O3 bit-identical pixel equivalence asserted on a
  corpus incl. branch/loop/palette/param/texture/example
  programs; SCCP/CSE/copy-prop/algebraic/unreachable/unroll/
  compaction each have targeted tests. `.pfc` v3 unchanged.

### V3 sprint PR3: JIT callback cleanup, cache, differential

- No `Vec` anywhere in the JIT callback path: host-call argument
  emission uses a fixed-size stack array, `pf_builtin` already
  used stack arguments, and the per-row register file is a fixed
  stack buffer (<=64 registers) or one heap buffer per row task,
  never a per-pixel allocation.
- Common math builtins are emitted inline in Cranelift IR
  (abs/sqrt/floor/ceil/fract/sign/clamp/saturate/min/max/step/
  smoothstep/mix/lerp, vec2/vec3/rgb constructors, SDF
  union/intersection/difference) with VM-exact NaN semantics, or
  as direct scalar host calls with exact Rust `f32` semantics
  (sin/cos/tan/exp/log/pow/atan2; pow is not approximated).
  Noise/fbm/worley/curl/domain_warp/random, SDF shapes, hsv,
  length/dot/normalize/distance/rotate, glow, palette/field
  sampling and `mod` keep the shared VM host-call fallback.
- Bounded LRU JIT compile cache keyed by optimized-IR hash
  (`script::program_ir_hash`, canonical `.pfc` encoding) +
  target features + compiler/Cranelift version; clearable, with
  hit/miss/eviction stats. `render_jit`, `run --backend jit` and
  the new `watch --backend jit` reuse it across repeated renders;
  a hit renders bit-identical pixels to a miss (asserted).
- `prismforge bench` JSON gains `jit.cached_compile` (cache-hit
  compile median) beside uncached `jit.compile` and `jit.render`.
- JIT-vs-VM differential tests expanded to every builtin in the
  table (incl. palette/gradient/sample_field with simulation),
  all 9 blend modes, effects, parameter overrides, nested
  branches/loops, and odd/square resolutions. Documented
  tolerance: 1e-4 max channel difference.
- `.pfc` format v3 unchanged; no new dependencies.

### documentation guide

- `site/docs.html`: end-to-end guide on GitHub Pages — how it works
  (architecture, 100 generators, PrismScript pipeline, determinism,
  backend choice, honest limits), how to code (10 compile-checked
  lessons from first program to materials/3D/particles/simulation,
  plus modules/projects; each opens prefilled in the playground via
  `#code=` hash), how to use (install, CLI reference, workflows,
  troubleshooting, FAQ). Sticky TOC, copy buttons, dark prismatic
  design with SVG icons. Linked from site nav, playground and
  README; offline mirror at `docs/guide.md`. CI validates anchors
  and compiles every lesson before deploy.

### V3 sprint PR2: VM allocation removal

- Worker-local reusable register scratch (`VmScratch`, one per
  rayon task via `map_init`, reused across pixels/layers/texture
  evaluations); common register counts (<=64) run on a fixed-size
  stack buffer, larger programs on a heap buffer grown once per
  render task. Stack usage is never program-controlled. Registers
  are zero-filled before each run, preserving exact semantics.
- Builtin calls use fixed-size stack arguments `[[f32; 4]; 4]`
  plus `argc` and dispatch by bytecode builtin id; no `Vec` and
  no name string match per pixel in `CallBuiltin` or palette
  sampling. The JIT host callback uses the same stack-argument
  path (full JIT cache/inlining remains PR3).
- Instruction-budget accounting moved to backward branches: the
  1,000,000-instruction hard cap is retained (total executed
  stays within cap + one loop body), straight-line code pays no
  per-instruction check.
- Per-layer metadata hoisted out of the pixel loop: blend mode
  parsed to an enum once per render, opacity/background/seed
  resolved once.
- Allocation evidence: test-only counting allocator proves
  steady-state VM allocations do not scale with pixel count
  (~zero per pixel, stack and heap scratch paths). Pixels are
  bit-identical to the PR1 golden hashes where math is unchanged
  (verified against the PR1 CI bench corpus hashes).
- `.pfc` format v3 unchanged; no new dependencies.

### V3 sprint PR1: baselines and correctness locks

- `prismforge bench`: fixed benchmark corpus (embedded tiny +
  generated stress + examples first/energy/warp/aurora/nebula/
  marble/glass-sphere/textured-marble) with per-stage timings
  (load/import, lex, parse, typecheck/lower, optimize, encode,
  decode+verify, VM render; JIT compile vs render and GPU first
  call vs repeat call when those features are compiled in).
  Warmup + repeated iterations, median + p95 + samples, `--json`
  / `--output` machine-readable report with environment metadata
  (CPU/OS/arch/rustc/features/threads/resolution/opt level).
  Every timed VM render is hash-checked against the setup frame,
  so different output is never benchmarked silently. Hand-rolled
  harness, no new dependency. CI runs the corpus at small
  resolution and uploads/prints the JSON (report-only, no timing
  gate).
- Determinism locks: representative 2D and 3D-texture scripts
  render bit-identical hashes across repeated runs, rayon pool
  sizes 1/2/4, scalar vs parallel VM, fresh compile vs `.pfc`
  decode. `script::framebuffer_hash`, `render_with_threads`,
  `compile_timed`, `instruction_count`, `max_registers` added.
- O-level semantics documented and locked by tests: O0 identity;
  O1 scalar constant folding in place (count unchanged, nothing
  folds across jumps); O2 adds dead-instruction elimination only
  for jump-free layers; O3 currently identical to O2; material
  texture programs not optimized yet. Pixel equivalence across
  O0-O3 asserted on the lock corpus.
- Bugfix found by the O-level locks: constant folding kept a
  mutable register's stale constant after `x += <non-constant>`,
  so a later `x + c` could miscompile at O1+. The destination's
  constant knowledge is now dropped whenever an arithmetic
  instruction does not fold.

## 1.1.0 — V2 honest limits closed (2026-12-22)

- Desktop Studio: native `prismforge-studio` app behind the optional
  `studio-desktop` feature (eframe/egui 0.38.1, glow/X11/Wayland, off
  by default), mirroring the web studio — code editor with line
  numbers, example browser (embedded examples plus `examples/*.pf` on
  disk), Compile & Render at 640x360 preview, parameter sliders from
  `ParamInfo` with override recompile, diagnostics panel, PNG export
  to a typed path, backend/status line. `--smoke` / `--version` /
  `--help` run headlessly before any window opens. CI: ci-studio.yml
  (build, clippy, state unit tests, smoke assertion). Window
  interaction is not CI-verified (no display); that verdict is the
  user's.

- JIT backend: optional `jit` feature (Cranelift 0.139) compiles
  each layer's verified register IR to native code; explicit
  `--backend jit`, trusted local programs only. Arithmetic/logic/
  control flow inline, builtins/palette/field sampling via host
  callbacks reusing the VM implementation, per-pixel instruction
  budget as in the VM. 3D scenes rejected with a clear error;
  without the feature the flag says to rebuild with
  `--features jit`. `profile` reports measured scalar VM vs
  batched VM vs JIT times plus JIT compile time. CI: ci-jit.yml
  (JIT-vs-VM pixel agreement tests, benchmark report, CPU/JIT
  example renders)

- Material texture shading: `texture {}` blocks compile to a
  register program evaluated per surface point with `surface_uv`
  (plane: world XZ; sphere: spherical 0..1; box/cylinder/torus:
  dominant-axis projection), `surface_pos` and `surface_normal`
  inputs; `albedo =`, `height =` (bump via finite-difference normal
  tilt), `roughness =` and `metallic =` outputs
- Refraction: material `ior`/`transmission`; Snell entry/exit
  through closed SDF objects, Fresnel blending, total-internal-
  reflection fallback, transmissive shadow dimming
- Depth of field: camera `aperture`/`focus_distance` and
  `render { samples N; }`; deterministic jittered lens sampling
  (default 16 samples when aperture > 0)
- `.pfc` format v3 (camera aperture/focus/samples, material
  ior/transmission + texture programs; older files rejected by
  version check, verifier checks texture programs too)
- Examples: glass-sphere, textured-marble, dof-studio (54 total)

- Full PrismScript LSP (`prismforge lsp`, stdio JSON-RPC): document
  tracking with diagnostics, hover with builtin/user signatures,
  completion (keywords, builtins, user symbols), go-to-definition,
  document symbols, references, rename, formatting, and signature
  help; unknown methods return JSON-RPC -32601

## 1.0.0 — PrismForge V2 Milestone 9 (Studio) + full V2 plan

- PrismForge Studio at /studio: code editor, live compile/render
  via POST /api/run (PNG preview or JSON diagnostics), parameter
  sliders from reflection, example browser
- Full V2 plan milestones 1-9 implemented and CI-verified;
  see DEVELOPMENT_STATUS.md for the honest section matrix

## 0.16.0 — PrismForge V2 Milestone 8 (advanced backends)

- WGSL code generation from IR (emit-wgsl) and GPU execution of
  compiled PrismScript via wgpu (--backend gpu), auto fallback
  with explicit message, clear unsupported-construct errors
- Batched row-parallel VM measured against scalar VM in profile
  (no unmeasured speedup claims)

## 0.15.0 — PrismForge V2 Milestone 7 (productivity tools)

- watch mode with debounce and last-good-preview preservation
- Prism.toml projects: init/build/clean/package
- import modules with cycle detection, parameter sweep,
  compile-dir batch compilation, metadata sidecar JSON on render
- VS Code extension files (grammar, snippets, language config)
- Minimal LSP server over stdio (diagnostics + hover)

## 0.14.0 — PrismForge V2 Milestones 5+6 (simulations, materials, 3D)

- Particle systems: deterministic spawn, curl-noise advection,
  additive splat draw, bounded counts
- Gray-Scott reaction-diffusion simulation declaration sampled
  in layers via sample_field(uv)
- Material declarations (base_color/metallic/roughness/emissive)
- 3D scene compiler: camera, environment, plane/sphere/box/
  cylinder/torus, area/point lights, ray-marched SDF rendering
  with soft shadows, specular, fog
- 50 working examples total

## 0.12.0 — PrismForge V2 Milestone 4 (layers and geometry)

- Multiple layers with 9 blend modes + opacity + per-pixel alpha,
  background declaration, duplicate-layer validation
- SDF library (sd_circle/box/ring/segment, union/intersection/
  difference/smooth-union) and vector shapes (circle, rectangle,
  ring, line) compiled to antialiased SDF layers
- 25 working examples, all compiled and rendered in CI

## 0.11.0 — PrismForge V2 Milestone 3 (professional toolchain)

- Optimizer: constant folding + dead-code elimination, -O0..-O3,
  ir --optimized with instruction counts
- Commands: tokens, ast, disassemble, inspect, params (JSON
  reflection), explain <code>, fmt, lint, debug --pixel, profile,
  emit-wgsl
- Diagnostics carry error codes (E0101..E0901)

## 0.10.0 — PrismForge V2 Milestone 2 (procedural art language)

- Custom functions (typed, inlined, recursion rejected), var/assignment
  ops, if/else, bounded for loops, comparisons and logical operators
- param declarations with ranges + --param overrides, const, imports
- palette declarations + gradient sampling, background, effects block
  (exposure/contrast/saturation/vignette/bloom/grain)
- Wider stdlib: tan/atan2/step/lerp/remap/luminance/rgb/hsv/vec3,
  worley/ridged/curl/domain_warp/random, SDF functions
- Bytecode format v2 with jumps, layers, palettes, params, effects
- 10 working examples, all compiled and rendered in CI

## 0.9.0 — PrismForge V2 Milestone 1 (PrismScript)

- Real compiler: lexer, parser, AST, static type checking, typed
  register IR, portable .pfc bytecode with verifier, register VM
- Commands: check, compile, run, ir; render accepts .pf/.pfc
- Five example programs in examples/

## 0.8.0 — GPU backend

- Optional wgpu compute backend (`--features gpu`, `--gpu` flag)
- Six designs ported to WGSL: obsidian-gold, emerald-aurora,
  julia-sapphire, mandelbrot-gold, golden-guilloche, liquid-chrome
- Non-ported designs error clearly; no silent CPU fallback

## 0.7.0 — Phase 7

- WebP, TIFF and BMP export formats
- Local web GUI gallery (`prismforge serve`)
- SDF and phyllotaxis performance work

## 0.6.0 — Phase 6

- Fifty new generators completing the 100-design collection

## 0.5.0 — Phase 5

- SDF ray-marching 3D engine with soft shadows, AO, fresnel, fog
- Twenty 3D generators (50 total): architecture, product backdrops,
  sculpture, terrain and futuristic scenes

## 0.4.0 — Phase 4

- Twenty new generators (30 total): particle galaxy/cluster/flow/smoke,
  Gray-Scott reaction diffusion, Mandelbrot, kaleidoscope, hex grid,
  circuit traces, wireframe terrain, ocean, forest mist, canyon strata,
  bauhaus, star pattern, stained glass, foil, facets, pearl, fluid ink

## 0.3.0 — Phase 3

- Batch generation with durable manifest, failure isolation and
  checksum-verified resume
- Similarity detection (aHash/dHash/histogram) with review directory
- validate / metadata / contact-sheet / compare / random commands
- Offline HTML gallery generation

## 0.2.0 — Phase 2

- Seven new generators (10 total) across luxury, cosmic, technology,
  nature, abstract, geometric and optical categories
- 18 art-director creative profiles with override precedence
- Phase 1 visual fixes: sunset texture/pines, aurora curtain variation

## 0.1.0 — Phase 1

- Core deterministic CPU renderer: linear RGB, tile bands, Rayon,
  multisampling, bloom, tone mapping, grading, vignette
- Noise library: value noise, fbm, ridged, domain warp, curl, Worley
- 50 palettes + custom hex palettes
- Generators: Obsidian Gold Marble, Emerald Aurora, Sunset Mountain Layers
- CLI: list, palettes, info, render, preview, benchmark, doctor
- TOML config, copy-space control, memory budget, dry run
- Atomic JPEG/PNG export, JSON manifest with BLAKE3, metadata CSV
- Quality validation and contact sheets
- GitHub Actions CI: fmt, clippy, tests, build, preview + 4K renders
