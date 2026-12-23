# PrismForge IDE on Blood — the Blood port

Status at writing (2026-12-23): **spike / design stage. Nothing Blood-shaped
is built, shipped, or in the release.** The shipping IDE is still the Rune
IDE (`prismforge-ide`, feature `ide-rune`, `anomalyco/rune` rev
`d1ead15f3bc5b04f7cc8b942195f633b4c113b1c`), beside the egui Studio and the
CLI/playground. This page records what the Blood port is meant to be, how far
it has actually got, how CI is intended to build and measure it, where parity
with the Rune IDE is known to break, and what must not be claimed until it is
measured.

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
  `[.Env, .Fs, .Process, .Stdio]`, currently depending only on `ui` with
  `allow_ffi: true` and the `blood_ui_live_relayout_cb` callback), with a
  pure `draw(state, view)` / `on(state, msg)` split mirroring today's
  `src/ide_rune/view.rs` vs `mod.rs`, so the port is mechanical where APIs
  allow. `ui.app` / `ui.desktop` join only when a slice needs them.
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
- Live MCP control stays where it is: the MCP core and its bearer-token
  HTTP transport live in the Rust process. The Blood UI never hosts MCP,
  TLS, or token crypto itself (Blood's crypto/TLS packages are unaudited
  pre-alpha — see Limits).
- Alternatives considered and rejected: FFI into the Rust `cdylib`
  (callback allowlists, framebuffer ownership, a compiler panic taking the
  window down) and porting the engine to Blood (out of scope, and it would
  destroy the comparison by moving the constant).

One thread in the Blood process; all parallelism (rayon, GPU, JIT) stays in
the sidecar. Edit debounce (~150–180 ms), at most one preview render in
flight, frame-skipping playback, and a bounded thumbnail queue are
bookkeeping in UI state, woken by the engine child's stdout becoming readable.

## Spike status

Honest state, in order:

| Piece | State |
|---|---|
| Blood language / `pkg/ui` API study | Done, read-only, from Blood's own skill/docs/examples at `v0.0.19`. Doc claims, unverified by running Blood. |
| Rune IDE inventory + feature parity matrix | Done, source-level only (see Parity gaps). No Blood build, window, or headless render was executed for it. |
| Architecture design (two-process, pipe protocol, state, build order) | Done, design only. |
| Risk/limits audit | Done. Verdict: **spike, do not replace.** |
| CI inventory + comparison methodology | Done, design only. No comparison builds were run. |
| `ide-blood/` skeleton | Landed in the working tree (branch `blood-port`): window shell only — top bar, icon rail, centre placeholder, status bar, `--version`/`--help`/`--smoke` without a window. **No editor, preview, or gallery yet, and it does not spawn the engine subprocess yet.** Unverified until CI builds it. |
| `ci-blood.yml`, `ci-compare.yml` | **Not in the tree yet.** No Blood reference exists in `Cargo.toml`, `src/`, or `.github/` at the time of writing (HEAD `babda1c`); the compare binary name (`prismforge-ide-blood`) is still a proposal. |
| Any Blood compile-time / size / speed number | **None exists.** Every number in the comparison plan is a definition, not a result. |

The designed build order starts with three throwaway spikes before any real
IDE code, because each can change the architecture:

1. **Dynamic image upload under `ui.app.Runner`** — `v.image` needs an
   `ImageId` and upload is a `Window` method; whether the Runner exposes
   the window handle between turns decides the main-loop shape. Fallback is
   the low-level `Scene` loop.
2. **`Shell.fd` wake semantics + Blood subprocess pipes** — level- vs
   edge-triggered readiness, spawn-with-pipes, nonblocking read, kill/wait
   under the app's capabilities, on Linux first.
3. **Editor intelligence** — whether Blood upstream plans editor span
   highlighting / decorations / hover-offset (see Parity gaps). Everything
   else is negotiable; this is not.

Then: engine spawn + JSON-RPC over the `prismforge mcp` child's
stdin/stdout, one tab with a plain editor and debounced render to preview
(last-good on error), and only then inspector, explorer, gallery,
timeline, export, live-MCP sync, and polish, each slice independently
provable headlessly. The window-shell skeleton above is the first of those
slices; the rest is not written.

## How CI builds it (proposed)

No Blood workflow exists yet; this is the intended shape, following the
house style of the existing 11 workflows (all `ubuntu-latest`,
`permissions: contents: read`, per-workflow concurrency group, timeouts,
path-filtered push triggers that list their own workflow file). Two new
workflows are proposed. Until they land and go green, the Blood IDE has no
CI proof of any kind.

### `ci-blood.yml` — correctness, cloned from `ci-ide.yml`

- Triggers: push to `main` **and `blood-port`** (every existing push
  trigger is `main`-only, so a verbatim clone would never run on the port
  branch; drop `blood-port` at merge), path-filtered to the Blood IDE tree,
  the shared Rust paths the IDE depends on (`src/mcp.rs`, `src/lib.rs`,
  `src/script.rs`, `src/compiler/**`, `src/engine.rs`, `src/color.rs`,
  `src/export.rs`, `examples/**`, `ide/**`), `Cargo.toml`/`Cargo.lock`, and
  the workflow file itself; plus `workflow_dispatch`.
- Toolchain: Blood is pinned, never floating — `toolchain: "0.0.19"` in the
  Blood manifest plus `package.lock`, installed from the verified release
  archive (SHA-256 checked, `blood` and its `std-store` kept together),
  then run offline (`BLOOD_OFFLINE=1` / `BLOOD_TOOLCHAIN_AUTO=0`) so a
  missing version is an error, not a silent download. Clang is required
  (16+ for the language, **19+ for `pkg/ui`**); the UI additionally needs a
  Vulkan driver, `wgpu-native` v29, and Wayland/XCB/xkbcommon/FreeType/
  HarfBuzz/Fontconfig dev packages on Linux — without them headless tests
  still pass but opening a window or rendering a PNG fails (`ui.run`
  returns 2), so CI must install the full stack to prove anything visual.
  The runner must be x86-64-v3 capable for the prebuilt compiler.
  Start from a clean `.blood/` cache; never trust one from an untrusted
  checkout.
- Gates, mirroring `ci-ide.yml`: `blood check` + `blood lint` (the finish
  gate — `blood test` alone only checks selected tests and what they
  reach, and exits 2 on zero matches, which CI must not read as pass),
  `blood test`, `blood build ide_blood.main -o ide-blood` (optimized by
  default), then the same
  headless acceptance surface as the Rune IDE so divergence is a red build,
  not a doc note: `--version`/`--help`, `--smoke` asserting
  `preview 640x360`, `100 generator examples`, `50 palettes`, MCP stdio
  smoke (`initialize`, `tools/list` containing `render_preview`,
  `ide_status`), the six scenes (`script`, `generators`, `problems`,
  `animation`, `command`, `ir`) rendered headlessly to PNG at the same
  sizes, and the scripted edit-and-render run. Any headless flag Blood
  cannot support yet is an explicit, reasoned omission in the workflow —
  never a silent drop. Headless proof inside Blood uses `ui.FakeShell` /
  `ui.OutlineText` scene stepping; PNG rendering needs the wgpu renderer
  present.
- Cache: a fresh `shared-key: blood` if the Rust sidecar build uses
  `Swatinem/rust-cache` — never share the Rune IDE's `ide` key, or the
  first Blood run restores Rune artifacts and pollutes both correctness
  and timing. Blood's own package cache (`~/.cache/blood/pkgs`) is separate.
- Cross-check, symmetric with `ci-ide.yml` proving the egui Studio still
  builds: `ci-blood.yml` ends by proving the Rune IDE still builds. The
  Rune IDE keeps building and releasing throughout the spike.
- Open wiring questions for whoever lands it: Blood binary/package naming,
  whether `ide-rune` and a Blood feature can co-compile (the `ci-core`
  clippy job uses `--all-features`, so mutually exclusive features would
  break every PR), the exact apt list Blood actually dlopens, and headless
  flag parity. Note the skeleton's current `--smoke` is a shell smoke,
  not yet the Rune contract above; closing that gap is port work, and the
  workflow should assert the contract only once a slice claims it.

### `ci-compare.yml` — measurement, not a gate

A separate, manually dispatched (`workflow_dispatch`) workflow that builds
and runs **both** IDEs and reports numbers. It is deliberately slow and
report-only: it goes red only if a build or smoke fails or the report is
malformed, never because one side is slower. Results are uploaded as an
artifact (`compare.json` + Markdown table), never committed and never a
release asset. The full method is summarised below; the fairness rules are
the point.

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
   engine/compiler/catalog/export/MCP cores are Rust; the pipe-sidecar
   design above is the chosen bridge, but its core risks are unproven:
   preview image upload cost and slot lifecycle per debounced render
   (640×360–960×540 RGBA), thumbnail upload/eviction for 100+ cards,
   threading/wake behaviour, and MCP document sync. App logic that is
   framework-agnostic (catalog filtering, outline, completion items,
   signature help, diagnostics) still has to be re-implemented in Blood —
   that re-implementation, not the widgets, is the real cost. Linux
   runtime packaging (Clang 19+, Vulkan, `wgpu-native` v29, six dev
   packages, rpath wrapper, wgpu-native's 128 MiB + 64 MiB GPU memory
   reservation) must be proven on a real machine before any parity claim.

Recommended spike order from the matrix: editor intelligence upstream
question, preview pipeline throwaway app, Linux file dialogs, engine
bridge round-trip measurement, then design match against the approved
concepts — with the user's eyes as the gate, not CI.

## Comparison methodology summary

The Rune-vs-Blood comparison exists to answer "which framework should the
IDE be built on" with numbers that survive scrutiny. Design only so far;
**no builds were run for it and no results exist.** The load-bearing rules:

- **One job, one runner, both variants, interleaved A/B/A/B** with the
  starting variant alternating each round. Two matrix jobs would measure
  GitHub's fleet, not the frameworks; all-Rune-then-all-Blood would let
  runner drift pick the winner.
- **Parity gate before any number counts.** Both binaries must pass the
  identical checklist first (version/help, the `--smoke` contract, MCP
  stdio, scene list, scene snapshots at fixed sizes with dimension/
  non-blank checks, tree dump, scripted edit-and-render, and a fixed
  generator+seed preview checksum against the shared engine). A variant
  that does less work wins every metric, so a missing item is recorded as
  a parity gap and dependent metrics are labelled `not_comparable`, not
  silently compared.
- **Identical inputs except the framework:** same shared-code commit, same
  lockfile resolution for shared crates, same release profile
  (`opt-level=3`, `lto="thin"`, `codegen-units=1`, `strip=true`), empty
  `RUSTFLAGS`, same toolchain (recorded), `--locked`, feature sets
  differing only in the IDE framework. **No build cache in the measured
  path** — caches are the biggest source of fake compile-time wins.
  Dependency fetch runs untimed, builds run `--offline`; fetch is reported
  separately as context, never folded into compile time.
- **Metrics:** cold compile (empty target dir, fetched deps, 3 interleaved
  repeats), warm no-op and warm touch-one-IDE-file rebuilds (5), a
  touch-shared-file control (3), target-dir and binary bytes (plus gzip
  size), dependency graph (unique/exclusive/duplicate/git crates — shared
  crates cancel out and are attributed to neither), startup
  (`--version` ×20, `--smoke` ×10, first-frame snapshot ×10, after
  discarded warm-ups), preview throughput at 640×360 and 1280×720 plus the
  200-frame scripted run, peak RSS, IDE-attributable LOC (shared code
  excluded; generated/vendored/test code itemised separately), and CI wall
  time split into shared setup vs per-variant phases. Same scenes, sizes,
  corpus, `--scale 1`, software rendering for both; output correctness is
  checked so nobody wins by rendering nothing.
- **Statistics:** median + min/max/range + raw samples for every repeated
  metric, environment block (runner image, CPU, RAM, kernel, toolchain,
  both framework revs) in the JSON, and **two independent job runs**
  minimum before any public claim. A difference is called real only if
  medians differ by more than 5% **and** sample ranges do not overlap, in
  both runs, same direction; within 5% is a tie; everything else is
  `inconclusive` — an honest verdict, rerun rather than spun. Percentages
  always appear beside absolute medians.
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
- **Nothing here is verified by execution.** The parity matrix, risk
  audit, architecture, and comparison method are source/document reading.
  Every "Yes" still needs a build + window/headless proof, Linux behaviour
  needs CI with the full native stack and a real-machine verdict, and
  design match needs the user's eyes. Green CI, when it exists, will not
  by itself prove the IDE opens, feels right, or looks right.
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
Blood IDE architecture design. Where this page and those notes disagree,
the notes' caveats win; where either disagrees with a future green CI run
or a real-machine verdict, the measurement wins.
