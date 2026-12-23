# PrismForge IDE on Blood — the Blood port

`prismforge-ide-blood` is the second production IDE, written in
[Blood](https://github.com/turjaun985123/blood) (pinned 0.0.19 in
CI) under `ide-blood/`. It ships in the same release as the Rune
IDE (`prismforge-ide`): both are 1:1 feature-complete against the
parity matrix below, and CI asserts that parity on every push
(`ci-blood.yml`, `ci-mcp.yml`, release fresh-download smoke).

## Architecture

- The Blood binary owns UI state and rendering only. The engine is
  a spawned `prismforge mcp` subprocess (override with
  `PRISMFORGE_ENGINE`); every preview, thumbnail, diagnostic and
  catalog row is a real MCP tool result — no placeholder pixels.
- Two engine clients: the main document client and a catalog
  client, each a FIFO job queue with exactly one request in
  flight. HTTP MCP forwards and native-dialog results join the
  same queues, so ordering is deterministic.
- `Tab.source` is the document truth. Typing mutates it in
  `state.update` (caret/undo/redo included), syncs to the engine
  with `set_source`, and renders debounced. Dirty = source differs
  from `saved_source`.

## Editor

The editor surface is custom (`editor_custom.blood`), not the
toolkit text widget: PrismScript syntax highlighting (keyword,
string, number, comment, hex colour, builtin, type spans),
diagnostic squiggles under the exact byte range, hover by byte
offset (word-span throttled), caret/selection, find highlights,
minimap jump, goto-line, completion at the real caret.

Honest limits: monospace-cell geometry (one cell per UTF-8 leading
byte, so wide glyphs misalign), IME composition is dropped, hover
cards render in-flow rather than floating, and undo lives in state
(not the surface).

## File dialogs

Open / Save-As try the native Linux helper first — `zenity
--file-selection` (`--save` for save), then `kdialog` — spawned
and polled per UI turn. If neither helper can spawn, or the helper
fails, the in-app picker overlay opens (directory listing, typed
path, filter). Cancel is reported, never treated as an error.

`--file-dialog-probe <open|save>` exercises the zenity contract
headlessly: picked path on stdout (exit 0), `cancelled` (exit 0),
`unavailable` when zenity cannot spawn (exit 3).

## MCP: stdio and HTTP

35 tools, shared by both IDEs and the headless core
(`inspect_ir`, `optimize_report`, `bytecode_info` and `set_grade`
joined in v2.2.0). Transports:

- `--mcp`: stdio proxy to a spawned `prismforge mcp`.
- `--mcp-port <port>`: headless loopback HTTP server (no window;
  port 0 = OS-assigned). Prints `url: http://127.0.0.1:<port>/mcp`
  and `token: <token>`; `POST /mcp`, `GET /health`, Bearer token
  required (`PRISMFORGE_MCP_TOKEN` or generated). One connection
  at a time; requests forward raw to the engine client.
- Command palette `mcp-start` / `mcp-stop` in the window runs the
  same HTTP server against the live document: mutating forwards
  refresh the visible tab (`ide_status` + `get_source`).

Difference from Rune, stated plainly: Rune `--mcp-port` opens the
IDE window hosting the server; Blood `--mcp-port` is a dedicated
headless loop. The palette path is the live-window equivalent.

## Gallery grade

Generator and example entries render through the engine with the
gallery grade snapshot: exposure, contrast, saturation, vignette,
bloom, tone mapping, quality (samples) and resolution. Grade is
applied by the MCP `set_grade` tool on the catalog client, so
thumbnails and the detail view show graded pixels, and changing a
slider re-streams the catalog generation. Thumbnail supersampling
is capped at 4 samples for throughput; the detail view uses the
full quality sample count. Quality samples apply on the CPU
backend at frame 0.

## IR / bytecode panels

Each render also fetches `inspect_ir` + `bytecode_info`
(optional calls — a compile error still shows diagnostics). The
panels show IR text, HIR text, inspect text, the optimize report,
bytecode disassembly, instruction/register counts and opt level.

## Headless scenes and scripted input

`--list-scenes`: `script generators problems animation command ir
highlight hover picker gallery-grade`. `--snap <png> --scene
<name> --size 1600x1000 --scale 1 --settle` renders a scene
offscreen; `--tree <path> --scene <name>` writes the scene element
tree as JSON derived from real state and engine data (tabs,
editor hover, picker entries, gallery grade, IR/bytecode).

`--script <events.json> --frames N --every M --strip <png>
--dump-source <path>` replays tap/type/key events in the headless
window (event times are seconds at 60 turns/s). The strip is the
final presented frame; `--dump-source` writes the live engine
`get_source` after replay — typing-sync proof, not the editor
buffer.

## Parity matrix (Blood vs Rune)

| Feature | Blood | Evidence |
|---|---|---|
| Multi-tab editor, source truth, dirty, undo/redo | Yes | state tests + typing-sync CI probe |
| Syntax highlighting | Yes | `highlight` scene pixel assertion (>=5 hue buckets) |
| Diagnostic squiggles | Yes | `problems` scene red-pixel assertion |
| Hover | Yes | `hover` scene diff + tree hover text |
| Completion / goto / find / minimap | Yes | custom surface + state wiring |
| Live preview, params, timeline | Yes | `script`/`animation` scenes, smoke 640x360 |
| Generator browser + thumbnails | Yes | `generators` scene, catalog client |
| Gallery grade (sliders/tone/quality/resolution) | Yes | `gallery-grade` pixel diff vs `generators` |
| Problems / IR / bytecode / profile / export panels | Yes | `ir` scene + tree bytecode; IR MCP probe |
| Command palette | Yes | `command` scene |
| Native file dialogs + picker fallback | Yes | zenity shim probe + `picker` scene/tree |
| MCP stdio (35 tools) | Yes | mcp-smoke via `--mcp`, IR probe |
| MCP HTTP + token + health | Yes | HTTP probe (401 unauth, edit round-trip, PNG) |
| CLI: version/help/smoke/list-scenes/snap/tree/script | Yes | ci-blood CLI contract steps |
| Export PNG/JPEG/WebP/TIFF/BMP + sequence | Yes | engine export tools, panels |

Real-window / real-GPU appearance remains the user's verdict;
CI proof is headless (llvmpipe) plus the probes above.

## How CI builds it

`ci-blood.yml` downloads the pinned Blood 0.0.19 toolchain,
builds `ide-blood`, runs the Blood unit tests, the CLI contract,
headless scene PNGs with pixel assertions, tree JSON checks, the
typing-sync script probe, the zenity shim probe and the HTTP MCP
probe. `ci-compare.yml` measures Rune vs Blood (compile time,
binary size, dependencies) — measurement, not a gate. The release
workflow fresh-downloads both IDE assets and smokes them,
including the new scenes and the dialog probe.
