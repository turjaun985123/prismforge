# PrismForge IDE on Blood — the Blood port

Status at writing (2026-12-23, branch `blood-port`, HEAD `8e41239`):
**spike code and CI are in the tree; nothing Blood-shaped is shipped, in
the release, or verified green.** The shipping IDE is still the Rune
IDE (`prismforge-ide`, feature `ide-rune`, `anomalyco/rune` rev
`d1ead15f3bc5b04f7cc8b942195f633b4c113b1c`), beside the egui Studio and the
CLI/playground. `ide-blood/` (6,251 lines of `.blood` across 10 modules
plus `package.blood` and its README) and both workflows
(`ci-blood.yml`, `ci-compare.yml`)
landed in `a5633f1`; `8e41239` dropped `--frozen` from both workflows
(see CI below). The latest completed `ci-blood` run at HEAD
(51314642651) **failed at `blood check`** (an unattached `///` doc comment
in `main.blood`), and no green Blood or compare run exists yet — so the
window, the headless render, and every comparison number below are
**written and wired, not proven**. This page records what the Blood port
is meant to be, how far it has actually got, how CI builds and measures
it, where parity with the Rune IDE is known to break, and what must not
be claimed until it is measured.

## What the Blood port is

Blood (`anomalyco/blood`, studied at snapshot `v0.0.19`) is a pre-alpha,
self-hosting systems language with an LLVM/Clang backend and a first-party UI
package, `pkg/ui`. The port re-implements the PrismForge IDE **window** in
Blood on `pkg/ui` — editor, preview, generator browser, inspector, timeline,
bottom panel, command palette, settings — as a third front-end beside the
Rune IDE and the egui Studio, so the two IDE frameworks can be compared on
the same product: compile time, target/binary size, dependencies, startup,
preview throughput, memory, and code size.

The engine does not move. The PrismForge engine, PrismScript compiler,
catalog, export, and MCP core stay Rust and stay the single source of truth
for pixels, diagnostics, and manifests. The designed shape is two processes:

```text
ide-blood (Blood, pkg/ui)            prismforge mcp (Rust, stdio)
window, editor, gallery,      ──▶    compile / analyze / render /
timeline, palette, panels     ◀──    catalog / export / MCP core
owns files, tabs, UI state   JSON-RPC over stdin/stdout
```

- The Blood side is a standalone Blood package, `ide-blood/` (entry
  `ide_blood.main`, toolchain pinned to `0.0.19`, caps
  `[.Env, .Fs, .Process, .Stdio]`, depending on `ui` with
  `allow_ffi: true` and the `blood_ui_live_relayout_cb` callback, plus
  `ui.authority` named directly by the editor/state modules). It is not
  a Cargo feature: no Blood reference exists in `Cargo.toml`, `src/`, or
  `release.yml`. Modules: `main` (root integrator, flag parsing),
  `state` (the only state mutator), pure views `theme`, `sidebar`,
  `editor_pane`, `preview`, `gallery`, `panels`, `palette`, and
  `mcp_client`. No `ui.app` / `ui.desktop` dep yet — `main` runs
  `ui.run`; they join only when a slice needs them.
- **Engine link, v1 decision: the existing `prismforge mcp` stdio
  subprocess** — JSON-RPC over its stdin/stdout, tool calls
  (`get_source` / `set_source` / render / catalog) arriving as UI messages.
  No new `engine-serve` sidecar protocol and no FFI into the Rust crate.
  This supersedes the framed-pipe sidecar in the earlier architecture
  design, which had proposed a dedicated protocol with binary RGBA blobs
  and unsolicited events; whether preview/thumbnail pixels and
  agent-side changes can cross the MCP tool surface at IDE cadence without
  hurting is now an open spike question, not a settled design. Freshness
  still has to be explicit (latest-wins sequencing, diagnostics tied to
  the text revision they were computed from, compile error keeps the
  last-good preview — exactly today's behaviour), however it is carried.
  **Not spawned yet:** `mcp_client.blood` is written, but `ui.run` owns
  the event loop and gives `main` no between-turns hook to flush
  `state.engine.outbox` or drain replies, so requests queue in the
  outbox, the catalog/example lists stay empty, gallery thumbnails are
  gradient placeholders, and the status bar says "engine not spawned
  yet". Wiring it needs the manual `Window` + `Scene` pump (the
  `ui.smoke` shape); until then there is no live preview, catalog, or
  MCP sync in the Blood window, whatever the views draw.
- Live MCP control stays where it is: the MCP core and its bearer-token
  HTTP transport live in the Rust process. The Blood UI never hosts MCP,
  TLS, or token crypto itself (Blood's crypto/TLS packages are unaudited
  pre-alpha — see Limits).
- Alternatives considered and rejected: FFI into the Rust `cdylib`
  (callback allowlists, framebuffer ownership, a compiler panic taking the
  window down) and porting the engine to Blood (out of scope, and it would
  destroy the comparison by moving the constant).

One thread in the Blood process; all parallelism (rayon, GPU, JIT) stays in
the engine subprocess. Edit debounce (~150–180 ms), at most one preview
render in flight, frame-skipping playback, and a bounded thumbnail queue
are bookkeeping in UI state; how they are woken by the engine child's
stdout becoming readable is part of the unproven pump design above.

## Spike status

Honest state, in order:

| Piece | State |
|---|---|
| Blood language / `pkg/ui` API study | Done, read-only, from Blood's own skill/docs/examples at `v0.0.19`. Doc claims, unverified by running Blood. |
| Rune IDE inventory + feature parity matrix | Done, source-level only (see Parity gaps). No Blood build, window, or headless render was executed for it. |
| Architecture design (two-process, pipe protocol, state, build order) | Done, design only; the pipe sidecar was then superseded by the `prismforge mcp` stdio decision above. |
| Risk/limits audit | Done. Verdict: **spike, do not replace.** |
| CI inventory + comparison methodology | Done, and implemented as `ci-compare.yml` (below). No green comparison run yet, so no result stands. |
| `ide-blood/` package | Landed on `blood-port` (`a5633f1`): full view set wired in `main` — sidebar, plain editor pane with one starter tab, preview/inspector, gallery, bottom panels/timeline, command palette, theme — plus `state`, `mcp_client`, 19 `test` cases, and `--version`/`--help`/`--smoke`/`--headless-render <path> [--frames N]` flag parsing (unknown argument exits 2). **Engine subprocess not spawned yet** (above), so preview/catalog/MCP sync are placeholders, not live data. `--smoke` prints only the interim line `ide-blood smoke ok 0.1.0 engine=prismforge mcp transport=stdio` — it does not prove the Rune smoke contract (`preview 640x360`, `100 generator examples`, `50 palettes`). No `--list-scenes`/`--snap`/`--tree`/`--script`/`--mcp`/`--mcp-port` yet; those exit 2. Unverified: CI is red at `blood check`. |
| `--headless-render` | **Wired, not proven.** `main` validates the flag, then calls the same `ui.run`; the native `pkg/ui` shell itself reads `--headless-render`/`--frames` from argv (the `ui.smoke` precedent), opens an offscreen surface, replays a fixed input script for N frames (default 20), writes the final frame as PNG, and quits. The path/frames are consumed by the shell from argv, not passed programmatically — if upstream drops that argv contract, no PNG is written and CI goes red, which is the honest failure mode. No renderer linked ⇒ `ui.run` returns 2. |
| `ci-blood.yml`, `ci-compare.yml` | **In the tree** (`a5633f1`), triggers include `blood-port` as well as `main`. `--frozen` was dropped from both in `8e41239` (it needs an accepted head this branch does not have); offline pinning is kept. Latest completed `ci-blood` at HEAD failed at `blood check`; the first `ci-compare` run also failed. **No green run of either exists yet.** |
| Any Blood compile-time / size / speed number | **None stands.** A compare run was attempted and failed; until a green run's artifact is read and the parity rows checked, every number in the comparison plan is a definition, not a result. |

The views were written before the three architecture-deciding spikes were
run, so these remain open and can still change the main-loop shape:

1. **Dynamic image upload / main-loop shape** — `v.image` needs an
   `ImageId` and upload is a `Window` method; `main` currently uses
   `ui.run`, which exposes no between-turns hook (that is exactly why
   the engine is not spawned yet). Whether `ui.app.Runner` exposes the
   window handle between turns, or the low-level `Window` + `Scene`
   pump is required, is undecided by execution.
2. **`Shell.fd` wake semantics + Blood subprocess pipes** — level- vs
   edge-triggered readiness, spawn-with-pipes, nonblocking read, kill/wait
   under the app's capabilities, on Linux first. `mcp_client.blood`
   assumes answers; none are proven.
3. **Editor intelligence** — whether Blood upstream plans editor span
   highlighting / decorations / hover-offset (see Parity gaps). Everything
   else is negotiable; this is not.

Next real slice, in order: get `ci-blood` green (`blood check` first),
prove `--headless-render` writes a non-blank PNG in CI, then engine
spawn + JSON-RPC over the `prismforge mcp` child's stdin/stdout with
debounced render to preview (last-good on error), then the Rune headless
contract (`--smoke` lines, scenes, `--tree`, `--script`, `--mcp`), live-MCP
sync, and polish — each slice independently provable headlessly.

## How CI builds it

Two workflows are in the tree, following the house style (`ubuntu-latest`,
`permissions: contents: read`, per-workflow concurrency group, timeouts,
path-filtered push triggers that list their own workflow file); there are
13 workflows in total. **Neither Blood workflow has a green run yet**, so
the Blood IDE currently has no CI proof of any kind — the descriptions
below are what the YAML does, not results.

### `ci-blood.yml` — correctness ("CI Blood IDE (headless verified)")

- Triggers: push to `main` **and `blood-port`** (drop `blood-port` at
  merge), path-filtered to `ide-blood/**` and the workflow file itself
  only — unlike the original proposal it does **not** watch the shared
  Rust paths (`src/mcp.rs`, engine, compiler, examples), because the
  Blood binary does not link them and the engine subprocess is not
  spawned yet; plus `workflow_dispatch`. Timeout 60 minutes,
  cancel-in-progress per ref.
- Toolchain: Blood is pinned, never floating — `BLOOD_VERSION: "0.0.19"`
  matching `toolchain: "0.0.19"` in `package.blood`, installed by the
  installer script pinned to the same release tag (it SHA-256-verifies
  the toolchain archive), with `BLOOD_TOOLCHAIN_AUTO=0` so a
  missing/mismatched toolchain is an error, not a silent download.
  `blood pkg lock` fetches the `.Blood` deps and writes `package.lock`
  in the job; check/lint/test/build then run with `BLOOD_OFFLINE=1`.
  **`--frozen` is not used**: it was in the first landing and was
  dropped from both workflows in `8e41239` because `--frozen` needs an
  accepted head this branch does not have — offline mode is kept, but
  that is weaker than frozen: `package.lock` is **not committed yet**
  (it rides the CI artifact), so dep contents are re-resolved by
  `blood pkg lock` on each run until the lockfile is committed and
  `--frozen` can return. Clang ≥ 19 is installed for `pkg/ui` (16+
  suffices for the language alone), plus Mesa Vulkan drivers and
  Wayland/FreeType/HarfBuzz/Fontconfig/xkbcommon/XCB/dbus dev packages,
  and `wgpu-native` `v29.0.1.1` into `/usr/local`, SHA-256 verified,
  wired through a `BLOOD_CC` wrapper defining `UI_LINUX_HAS_WGPU=1` so a
  missing renderer is a build error instead of a silently
  renderer-less binary. A runner without AVX2/BMI2 falls back to
  `BLOOD_CPU=generic` (labelled in the artifact) instead of SIGILL.
- Gates as wired: `blood check` + `blood lint` + `blood test` (the
  finish gate — `blood test` alone only checks selected tests and what
  they reach), `blood build ide_blood.main -o ../dist/ide-blood`
  (release; no `--dev`), an `ldd` assert that `libwgpu_native.so` is
  really linked with nothing "not found", smoke greps (`--version`
  contains `prismforge ide-blood`, `--help` contains `--smoke`,
  `--smoke` contains the interim `ide-blood smoke ok` line, unknown
  flag exits 2), and the headless-render hard gate:
  `./dist/ide-blood --headless-render headless/ide-blood.png --frames 20`
  must produce a PNG at least 800×600 whose decompressed scanlines are
  non-blank (> 32 distinct raw bytes). Binary, PNG, `package.lock`,
  runner facts, and smoke output upload as the
  `prismforge-blood-headless` artifact (30 days, `if: always()`).
  The latest completed run at HEAD failed at the first gate
  (`blood check`, unattached doc comment in `main.blood`), so none of
  the later gates have passed yet.
- **Not yet the Rune acceptance surface.** `ci-ide.yml` additionally
  asserts the `--smoke` contract lines, MCP stdio
  (`initialize`/`tools/list`/`ide_status`), the six scenes
  (`script`, `generators`, `problems`, `animation`, `command`, `ir`)
  as PNGs, `--tree`, and the scripted edit-and-render run; `ci-blood`
  asserts none of those, because the Blood flags do not exist yet
  (they exit 2 — see `ide-blood/README.md` for the target contract).
  That gap is recorded here and in the compare parity rows, not hidden:
  closing it is port work, and the workflow should assert each item
  only once a slice claims it. Likewise there is no Rune/Studio
  cross-check job in `ci-blood` (no Rust is built there at all, and no
  `rust-cache` key is used); the Rune IDE keeps building and releasing
  through its own workflows throughout the spike. Blood is not a Cargo
  feature, so the `ci-core --all-features` co-compile question does not
  arise.

### `ci-compare.yml` — measurement, not a gate

In the tree and triggered on push to `main`/`blood-port` (path-filtered
to the Rune IDE's shared Rust paths, `ide-blood/**`, `Cargo.toml`/
`Cargo.lock`, and both Blood workflow files, so a pin bump in
`ci-blood.yml` re-runs the comparison) as well as `workflow_dispatch`
with `cold_repeats` (1–3) / `warm_repeats` (1–5) inputs; push runs
default to cold 1 / warm 3. One job, one `ubuntu-latest` runner, both
IDEs interleaved, timeout 180 minutes, never cancel-in-progress (a
measurement must not be cancelled mid-run). It is report-only: red only
if a build or a `--version`/`--smoke` exit fails, never because one
side is slower; parity gaps are labelled `not_comparable` in the
report. Results upload as the `prismforge-compare-<run_id>` artifact
(`compare.json` + `compare.md` + raw logs), never committed and never
a release asset. `--frozen` was dropped here too in `8e41239`
(offline kept). The first run failed and no green run exists yet, so
no comparison number from it stands. The full method is summarised
below; the fairness rules are the point.

## Parity gaps summary

From the source-level parity matrix (Rune `src/ide_rune/`, 6,182 lines, vs
Blood `pkg/ui`): **49 features assessed — 18 Yes, 25 Partial, 6 No.**
"Yes" means a named Blood API covers the feature; it does not mean the port
exists or works on Linux today. The shell, panels, controls, generator
browser, inspector, timeline, export panel, command palette, and settings
all map onto `ui` + `ui.kit` with ordinary app-side work (Blood's animation
support actually exceeds what the Rune IDE uses). The hard gaps concentrate
in three places:

1. **Code-editor intelligence — the single biggest UI gap.** Blood's editor
   (`v.editor` over `ui.SharedDocument`) has no API for syntax-highlight
   spans, wavy diagnostic underlines, find-match highlighting, or
   hover-by-byte-offset. The styled-span layout kernel exists
   (`pkg/ui/tokens/rich_text.blood`) but is not wired into the editor.
   Without an upstream editor-span/decoration API, the Script workspace
   loses its defining features; the interim is a plain editor plus the
   Problems panel, signature bar, and caret-based info, stated honestly in
   the UI. Related partials: no line-number gutter or tab-width control
   found, completion popup cannot yet anchor to the caret rectangle,
   minimap must aggregate line bands under the canvas caps (256 strokes /
   128 triangles per canvas).
2. **Linux platform holes.** `ui.desktop` file dialogs return
   `Unsupported` on Linux (the Rune IDE's open/save dialogs work there) —
   parity needs a custom in-app picker or upstream support, decided before
   porting save/open flows. Also on Linux: no Wayland IME, no screen-reader
   support, no horizontal scroll, left mouse button only (no context menus
   or middle-click tab close — design around it), `frost`/`glass` blur is
   macOS-only so Linux gets alpha-layered panels (the same approximation
   Rune already makes), and gradients are 2-stop where the design's prism
   edge is 3-stop. No flex-wrap (fixed-column grid instead), no
   absolute-offset API found (badges/pan need stack-and-spacer arithmetic
   or canvas — spike required), custom SVG icon rendering on Linux
   unverified.
3. **Everything outside `pkg/ui`.** Blood replaces only the window. The
   engine/compiler/catalog/export/MCP cores are Rust; the
   `prismforge mcp` stdio subprocess is the chosen bridge, but it is not
   spawned yet and its core risks are unproven: preview image upload
   cost and slot lifecycle per debounced render (640×360–960×540 RGBA),
   thumbnail upload/eviction for 100+ cards, threading/wake behaviour,
   and MCP document sync. App logic that is framework-agnostic (catalog
   filtering, outline, completion items, signature help, diagnostics)
   has been re-implemented in Blood views/state, but without the engine
   feeding it, none of it is proven against live data. Linux
   runtime packaging (Clang 19+, Vulkan, `wgpu-native` v29, six dev
   packages, rpath wrapper, wgpu-native's 128 MiB + 64 MiB GPU memory
   reservation) must be proven on a real machine before any parity claim.

Recommended spike order from the matrix: editor intelligence upstream
question, preview pipeline throwaway app, Linux file dialogs, engine
bridge round-trip measurement, then design match against the approved
concepts — with the user's eyes as the gate, not CI.

## Comparison methodology summary

The Rune-vs-Blood comparison exists to answer "which framework should the
IDE be built on" with numbers that survive scrutiny. The method is
implemented in `ci-compare.yml`; **its first run failed and no green run
or standing result exists yet.** Where the wired workflow is narrower
than the designed method, that is stated below. The load-bearing rules:

- **One job, one runner, both variants, interleaved A/B/A/B** with the
  starting variant alternating each round. Two matrix jobs would measure
  GitHub's fleet, not the frameworks; all-Rune-then-all-Blood would let
  runner drift pick the winner.
- **Parity rows before any number counts.** The wired checklist is
  P1 version/help, P2 the `--smoke` contract, P3 MCP stdio, P4 scene
  list, P5 snapshot/headless-render, P6 tree dump, P7 scripted run,
  P8 preview checksum. Blood flags that do not exist yet exit 2 and are
  probed as `not_comparable`, P5 compares different scene/size by
  construction (Rune `--snap` 1600×1000 vs Blood `--headless-render`
  ≥800×600) and stays `not_comparable`, and P7/P8 are
  `not_comparable` until Blood has `--script` and a live preview path.
  A variant that does less work wins every metric, so dependent
  metrics (smoke/first-frame/scripted timing, shared-touch control,
  and bundle bytes without the wgpu renderer) are labelled
  `not_comparable`, not silently compared.
- **Identical inputs except the framework:** same commit, Cargo
  `--locked --offline` for the Rune side, empty `RUSTFLAGS`, recorded
  toolchains and framework revs, Blood offline after the fetch step
  (`BLOOD_OFFLINE=1`, `BLOOD_TOOLCHAIN_AUTO=0`; no `--frozen` — see
  above). **No build cache in the measured path** (no `rust-cache` /
  `actions/cache` anywhere in `ci-compare.yml`) — caches are the
  biggest source of fake compile-time wins. Dependency fetch is timed
  separately and excluded from compile time.
- **Metrics as wired:** cold compile interleaved (empty target dir /
  empty Blood store; push default 1 repeat, dispatch up to 3), warm
  no-op and warm touch-one-IDE-file rebuilds (push default 3, dispatch
  up to 5), a Rune-only touch-shared-file control (3,
  `not_comparable` — Blood has no shared engine code), binary/bundle
  bytes, dependency counts (Rune total/exclusive/duplicate/native via
  `cargo tree`/`ldd`; Blood counted from the generated
  `package.lock` entries plus `ldd` natives — a coarser method,
  recorded in the workflow), startup (`--version` ×20, `--smoke` ×10,
  first-frame ×10, after 2 discarded warm-ups; smoke and first-frame
  `not_comparable` today), the Rune-only 200-frame scripted run
  (`not_comparable`), peak RSS per timed command, and
  IDE-attributable LOC (`src/ide_rune/*.rs` + the IDE bin vs
  `ide-blood/*.blood`, total and non-comment). Preview throughput at
  fixed sizes is designed but **not wired** — it needs the live engine
  path on the Blood side first.
- **Statistics:** median + min/max/range + raw samples for every repeated
  metric and an environment block in the JSON, as wired. The artifact's
  per-metric verdict is provisional single-run (`tie` within 5%,
  `inconclusive` on overlapping ranges, otherwise the lower median);
  **two independent job runs** in the same direction are still the
  minimum before any public claim. Percentages always appear beside
  absolute medians.
- **Explicitly not measured by CI:** interactive frame rate on a real
  display, GPU preview, input latency, visual quality. Those need the
  user's machine (Ryzen 5 PRO 5650G / Vega 7, RADV) and eyes; headless CI
  numbers must not be dressed up as UX verdicts.

## Honest limits

- **Blood is early pre-alpha with no backward compatibility before 1.0**
  (its own README/SECURITY/release notes; `v0.0.19` is its first public
  pre-alpha). Syntax, std, and `ui` APIs are expected to break; each
  upgrade is porting work, pinning an old compiler forfeits fixes (only
  latest + `dev` get them), and upstream takes no outside PRs — if `ui`
  lacks or breaks something the IDE needs, the options are wait, work
  around it, or FFI. Pin the exact Blood revision the port targets.
- **Memory safety is not yet proven.** Blood's SECURITY notes say the
  ownership checker still accepts some unsafe programs; traps (overflow,
  bounds, contract failures — contracts are runtime checks, not proofs)
  are process-fatal and skip `defer`. A Blood IDE must journal unsaved
  work outside its own process. This removes, for now, the theoretical
  safety advantage over the Rust IDE.
- **Crypto/TLS are unaudited** (`std.crypto`, BLAKE3, `pkg/tls`,
  `pkg/http/tls`, `pkg/jwt`, and friends — "do not use in production").
  MCP transport, token generation/comparison, and manifest checksums stay
  in the Rust engine. This is contained only as long as that rule holds.
- **Linux install friction is a regression vs Rune** (which needs
  `libxkbcommon0` + `libwayland-client0`): Clang 19+, Vulkan driver,
  `wgpu-native` v29 in `/usr/local` or a hand-written `BLOOD_CC` wrapper
  with rpath, six dev packages, x86-64-v3 CPU, glibc 2.27+, no musl.
  Failure mode without them is a silent no-window exit unless the launcher
  adds preflight diagnostics. Version skew (wgpu-native v28/v30, Clang 18)
  is unverified. The 128 MiB + 64 MiB wgpu-native memory floor matters on
  a ~6.7 GiB machine running IDE + GPU preview together.
- **Platform matrix shrinks:** Blood releases today are effectively
  Linux x64 + macOS 15+ Apple Silicon; Windows is experimental and absent
  from `v0.0.19`. A Blood IDE release must either label Windows
  experimental or drop it explicitly.
- **FFI is all-or-nothing trust:** `ui` needs `allow_ffi: true` plus a
  callback allowlist; native code runs with full program privileges, not
  in a sandbox. Capability grants for transitive packages are manual
  manifest work that will churn with the language.
- **Nothing here is verified by execution yet.** The parity matrix, risk
  audit, and architecture are source/document reading; the code and
  workflows are written and wired, but the latest completed `ci-blood`
  run at HEAD failed at `blood check` and no green Blood/compare run
  exists. Every "Yes" still needs a build + window/headless proof,
  Linux behaviour needs CI with the full native stack and a
  real-machine verdict, and design match needs the user's eyes. Green
  CI, when it exists, will not by itself prove the IDE opens, feels
  right, or looks right.
- **Promotion gate:** the Blood IDE stays a spike beside the shipping Rune
  IDE until all of these are measured, not promised — clean-machine Linux
  install and window-open without hand-installed `/usr/local` pieces (or a
  bundled equivalent), working Linux file open/save and clipboard, the
  editor parity checklist demonstrated (highlighting, completion, hover,
  multi-tab, find/replace, undo, IME or a documented workaround), preview
  frame time and GPU memory acceptable on Vega 7, one full Blood version
  upgrade absorbed with bounded counted effort, and an explicit Windows
  decision. Park it if upgrades break the IDE twice with multi-day ports,
  if Linux dependencies cannot be packaged, or if upstream `ui` direction
  diverges from IDE needs with no PR path.

## Sources

Working notes behind this page (research seats, 2026-12-23, read-only):
Blood skill study, `pkg/ui` API and examples study, Rune IDE inventory, MCP
inventory, CI workflows inventory, design tokens, comparison methodology,
parity matrix, risk/limits audit, Rune/Blood measurement notes, and the
Blood IDE architecture design. Tree/CI state on this page was checked
against `blood-port` HEAD `8e41239`, `ide-blood/package.blood`,
`ide-blood/main.blood`, `ide-blood/README.md`, and the two workflow
files as landed. Where this page and those notes disagree, the notes'
caveats win; where either disagrees with a future green CI run or a
real-machine verdict, the measurement wins.
