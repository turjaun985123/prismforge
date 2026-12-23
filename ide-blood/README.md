# PrismForge IDE — Blood port (`ide-blood`)

The PrismForge IDE re-implemented in [Blood](https://github.com/anomalyco/blood)
on `pkg/ui`, replacing the Rune IDE (`src/ide_rune/`, binary `prismforge-ide`).

**Engine link (v1 decision):** the existing `prismforge mcp` stdio
subprocess — no new `engine-serve` sidecar, no FFI into the Rust crate.
This supersedes the framed-pipe sidecar in
`prismforge-blood-work/14-blood-ide-architecture.md` §1/§6.

This file is also the **headless test plan** (seat W2-16). It separates what
exists today from the parity contract the port must reach, so no reader
mistakes a target for a working feature. Sources:
`prismforge-blood-work/02-blood-ui-api.md` §8 (Blood headless levels) and
`04-rune-ide-inventory.md` §3/§5/§9.3 (Rune CLI, scenes, CI gate).

## Status today (skeleton seats landing in parallel)

- `package.blood` — package `ide-blood`, entry `ide_blood.main`, toolchain
  pinned `0.0.19`, caps `[.Env, .Fs, .Process, .Stdio]`, `ui` dep with
  `allow_ffi: true` + `allow_callbacks: ["blood_ui_live_relayout_cb"]`
  (required: `pkg/ui` is native code).
- `main.blood` — window shell: top bar / icon rail / centre placeholder /
  status bar via one `ui.run("PrismForge", 1600.0, 1000.0, …)` call.
  The MCP subprocess is **not spawned yet**; the status bar says so.
  Sibling modules (state/theme/editor pane) are landing seat by seat;
  no editor/preview/gallery is wired end-to-end yet.
- CLI today: no args = window; `--version`/`-V`, `--help`/`-h`, `--smoke`
  print and exit 0; any unknown argument exits 2. `--smoke` is currently a
  stub line only (see Smoke contract) — it does **not** yet prove preview,
  catalog, or MCP sync.
- No headless scenes, `--snap`, `--tree`, or `--script` yet. Those are the
  target contract below, not current behaviour.
- Nothing here is verified until CI is green on the exact commit
  (workspace law: no local builds; GitHub Actions is the judge).

## Prerequisites

- Blood toolchain `0.0.19` (the pin in `package.blood`) on `PATH`
  (`blood --version`), plus Clang (Blood needs Clang 16+; `pkg/ui` on
  Linux wants Clang ≥ 19).
- Linux window/PNG rendering: Wayland/XCB + xkbcommon + wgpu-native v29
  (Vulkan), FreeType, HarfBuzz, Fontconfig dev packages. **Missing dev
  packages ⇒ headless logic tests only; `ui.run` returns 2** (window could
  not open; see Blood `pkg/ui/README.md`). macOS is the reference platform
  (Metal/CoreText, Xcode CLT ≥ 16.3); Windows is experimental
  (Win32 + D3D12 + DirectWrite).
- `prismforge` binary on `PATH` once the engine seat lands (the IDE spawns
  `prismforge mcp` over stdio). Not needed for the current skeleton.
- Known Blood/`pkg/ui` limits that shape the tests: desktop delivers left
  mouse button only (no right/middle-click context menus), Linux has no
  AT-SPI a11y, no Wayland IME, no horizontal scroll, triangle edges not
  antialiased; the editor is a plain-text shared document (no built-in
  syntax highlighting/gutter/folding — custom work). Blood is pre-alpha;
  API churn expected, zero back-compat.

## Build and run

From this directory (`ide-blood/`):

```sh
blood test                              # inner loop: unit tests (incl. FakeShell, below)
blood check && blood lint               # finish gate (CI only)
blood build ide_blood.main -o ide-blood # release binary (add --dev for a dev build)
./ide-blood                             # open the IDE window (1600×1000)
./ide-blood --version                   # print version, exit 0
./ide-blood --help                      # print help, exit 0
./ide-blood --smoke                     # headless smoke, exit 0/1 (see contract)
blood run ide_blood.main -- --smoke     # same, without a separate build step
```

Exit codes: `0` clean close / successful flag, `1` smoke or print failure,
`2` usage error (unknown argument) or window could not open (`ui.run`).
Argument dispatch happens **before any window opens**, matching the Rune
binary — `--smoke`/`--version`/`--help` (and later `--mcp`, `--snap`, …)
must never require a display.

## Headless testing: the three Blood levels

Blood has three distinct headless levels (`02` §8). The plan uses all
three; they are not interchangeable.

### Level 1 — no-window logic tests (no GPU, no fonts)

`ui.Scene.open<Msg>(cap, vw, vh)` + `ui.FakeShell{}` (counts presented
frames, `set_cursor`, implements `ui.engine.Backend`) + `ui.OutlineText{}`
(fixed-advance metrics), driven with `Scene.step_with(state, mut shell,
text, draw)` and `Scene.input_with(mut state, ev: ui.Input, draw, on)`
(`.Activate{id}`, `.Down{x,y}`, `.Key{key}`, …). Replay via
`ui.Tape{steps: Vec<ui.Input>}` → `Tape.run/run_with` →
`ui.TapeRun{kinds_text, a11y_text, allocs_from}` (deterministic metrics).
Works on Linux without any dev packages — this is the level that must run
in every CI job, display or not.

Plan:

- Every scene (below) gets a Level-1 test: build its deterministic state,
  step it through FakeShell at 1600×1000, assert presented-frame count > 0,
  assert the expected element kinds / a11y text (`kinds_text`, `a11y_text`)
  contain the scene's landmark keys, and run `ui.lint_layout` /
  `ui.audit_frame_panes` clean.
- Interaction tests drive `Scene.input_with` / Tape with the stable element
  keys (below): activate `rail-examples` → `example-nebula` →
  `render-button`, Ctrl+P, type `export`, Escape, `rail-generators` — the
  same sequence as `ide/headless/edit-render.json` — asserting state after
  each step (workspace, active tab, palette open/closed, render requested).
- State-machine tests port the Rune IDE's 8 unit tests and `smoke()`
  assertions (param merge/clamp, latest-wins stale-drop, last-good
  retention on compile error, MCP set_param → slider sync, source edit →
  `get_source` visibility) as plain `blood test` cases; they need no shell
  at all.
- Determinism: fixed viewport, `OutlineText` metrics, synchronous render
  for explicit actions (button/tab/scene setup), no wall-clock dependence —
  animation tests pin the frame, they do not sleep.

### Level 2 — offscreen GPU render to PNG

`SurfaceMode.Headless{scale}` windows (`ui.BackingScale`:
`Scale1x|Retina2x|…`), `Runner.open_headless(scale)`,
`Window.present_offscreen/flush_offscreen`, `Window.screenshot(path) ->
bool`, `Window.read_pixels(mut dst) -> u64`, `Window.pixel_size`.
Needs a real renderer (Metal/D3D12/wgpu-Vulkan); without one, window open
fails (`ui.run` returns 2) and the snap step must fail loudly, not skip.

Plan: this level produces the scene PNGs (below) at `--scale 1`, plus
`ui.lint_contrast_pixels` over the raw buffer as a cheap sanity gate.
PNGs are CI artifacts for human eyes — screenshot comparison is by eye
(charcoal-navy glass, gradients, minimap, gradient sliders, palette
swatches, gallery, timeline, status bar); green CI alone does not prove
the port looks right. Never commit rendered PNGs to git.

### Level 3 — app-wired headless flags

Blood has no library `--headless-render` flag; the `ui.smoke` example
(`blood build ui.smoke.main -o ui-smoke`, then
`./ui-smoke --headless-render out.png --frames 20`) is example-app CLI
parsing. **This app must wire its own flags** on top of Level 2 — and to
keep the existing CI gate meaningful, it wires the **same flags the Rune
binary exposes** (target contract; none implemented yet):

| Invocation | Target behaviour |
|---|---|
| `--list-scenes` | Print the 6 scene names, one per line, exit 0. |
| `--snap out.png [--scene NAME] [--size WxH] [--scale 1] [--settle]` | Level-2 offscreen render of the scene's deterministic setup to PNG, no display server. |
| `--tree tree.json [--scene NAME] [--size WxH]` | Dump the scene's element/a11y tree as JSON (Level-1 data, file form). |
| `--script events.json --frames N --every N --strip strip.png` | Replay timed input events (`tap` by key, `key` with modifiers, `type`), write a frame strip PNG. |
| `--mcp` | Headless MCP server over stdio (JSON-RPC 2.0), no window — same core as `prismforge mcp`. |
| `--mcp-port <p>` | Window hosting live MCP on loopback HTTP with Bearer token printed to stdout + status bar; bad/missing port exits failure. |

Until a flag lands, it must stay an unknown argument (exit 2), never a
silent no-op — CI greps and exit codes are the contract.

## Scene parity list

The 6 named Rune scenes, with deterministic setup, are part of the public
contract (`04` §5/§9.3) — setup functions and element keys included.
Blood must reproduce each scene's state, not just its name:

| Scene | Deterministic setup | Must show / assert |
|---|---|---|
| `script` | Default startup: embedded `warp` example open, rendered synchronously, MCP core seeded. | Editor + tab strip, preview 640×360 with badges, param sliders, outline/libraries sidebar, status bar. Tree dump target. |
| `generators` | Generators workspace; first category with ≥ 6 entries; all visible thumbnails rendered synchronously (no drip-feed). | Category pills with counts, search, card grid (192×108 thumbs), detail preview 640×360 graded, palette dots, grade sliders. |
| `problems` | Intentionally broken source open. | Problems panel with diagnostics (code/message/line:col), wavy underlines, quick-fix buttons, last-good preview retained. |
| `animation` | Animated scene pinned at frame 4. | Timeline panel, per-layer tracks (≤ 3 shown), transport + scrub, frame badge = 4. No playback timing in the snap. |
| `command` | Command palette open, query `export`. | Filtered command list (22 commands, substring filter), query input focused. |
| `ir` | Script workspace, bottom panel on IR tab. | IR/inspect/optimize text, instruction/register/bytecode counts. |

Sizes (mirroring `ci-ide.yml`): **all 6 scenes snapped at 1600×1000,
`--scale 1 --settle`**; `script`, `generators`, `animation` additionally
at **1280×800 and 1920×1080**. Plus `--tree` dump of `script` at
1600×1000, and the scripted-input strip from
`ide/headless/edit-render.json` (`--frames 200 --every 50`).

Stable element keys the script/tree/tests rely on (do not rename without
updating `edit-render.json` and this list): `rail-examples`,
`rail-generators`, `example-nebula`, `render-button`,
`command-palette-button`, `command-palette-input`, `find-input`,
`generator-search`, `export-button`, `export-path`, `export-quality`,
`timeline-play`, `editor-<tab_id>`.

## Smoke contract

`--smoke` is the headless end-to-end state-machine check: no window, no
display, prints a report, **exit 0 on pass, 1 on any failed assertion**.
It must be deterministic and synchronous (explicit-action render path).

Interim (skeleton today): prints exactly

```text
ide-blood smoke ok 0.1.0 engine=prismforge mcp transport=stdio
```

and exits 0. That proves only that the binary starts and parses flags.
CI may grep `ide-blood smoke ok` as a liveness check, but must not treat
it as feature parity.

Target (parity with Rune `smoke()`, `04` §3/§5/§7): the report must
contain, and CI must grep, all three lines —

```text
smoke ok: preview 640x360
100 generator examples
50 palettes
```

— earned by actually: opening the startup example and rendering a
640×360 preview through the engine, loading the generator catalog
(100 examples) and palette list (50), and proving live MCP sync both
ways (`set_param` lands on the slider via sync; a source edit
`seed 777→778` is visible to `get_source`). Any count drift (catalog or
palettes change upstream) updates this contract in the same change —
never loosen the grep to make CI pass. The MCP stdio probe is separate:
`initialize` / `tools/list` / `ide_status` over `--mcp`, expecting
`render_preview` and `prismforge-mcp` in the replies.

## CI gate (target, mirroring `ci-ide.yml`)

A Blood IDE build is not done until, in GitHub Actions:

1. `blood check` + `blood lint` clean; `blood build ide_blood.main`
   succeeds (release; binary size reported, `ls -lh`).
2. `blood test` green — including Level-1 FakeShell scene tests and the
   ported state-machine tests. Zero matched tests is a failure
   (`blood test` exits 2), never a pass.
3. `--smoke` exit 0 with the three target greps above.
4. MCP stdio probe passes (above).
5. `--list-scenes` lists exactly the 6 scenes; 6 snaps @1600×1000 +
   3 scenes @1280×800/1920×1080 written as artifacts; `--tree` dump
   written; scripted-input strip from `edit-render.json` written.
6. The egui studio (`prismforge-studio`) still builds — the port does not
   break its sibling.
7. A human looks at the snap artifacts. Design verdict is the user's;
   green CI is necessary, not sufficient.

Failure honesty: missing renderer/dev packages, a scene that cannot set
up, or an unimplemented flag must fail the step with a clear message —
no `continue-on-error`, no skipped snaps, no placeholder PNGs. Known
asymmetries inherited from Rune (MCP sync subset, grade settings ignored
for plain example entries, timeline ≤ 3 tracks, completion cap 14,
settings not persisted, Ctrl+Space = completion) are preserved unless a
product decision changes them; tests assert current behaviour, they do
not silently "fix" it.
