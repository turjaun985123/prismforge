# PrismForge IDE — Blood port (`ide-blood`)

The second production IDE, written in Blood (pinned 0.0.19) on
`pkg/ui`. Ships beside the Rune IDE (`prismforge-ide`) in every
release; both are 1:1 feature-complete (parity matrix + evidence:
`docs/blood-ide.md`).

**Engine link:** a spawned `prismforge mcp` stdio subprocess
(override the program with `PRISMFORGE_ENGINE`) — no FFI into the
Rust crate. Two clients (main document + catalog), FIFO job queues,
one request in flight per pipe. Every preview/thumbnail/diagnostic
is a real engine result.

## Layout

- `main.blood` — root state wiring, engine job pump, CLI, scenes,
  script replay, tree dump, headless HTTP server loop.
- `state.blood` — pure IDE state machine (`Tab.source` is truth,
  caret/undo/redo, gallery grade snapshots, engine outbox).
- `editor_custom.blood` — custom editor surface: highlighting,
  squiggles, hover-by-offset, caret/selection, find, minimap.
- `editor_pane.blood`, `panels.blood`, `gallery.blood`,
  `sidebar.blood`, `theme.blood` — view modules.
- `dialog.blood` — native zenity/kdialog dialogs (spawn + poll)
  with in-app picker fallback.
- `http_mcp.blood` — loopback HTTP MCP front door (Bearer token,
  one connection at a time, forwards raw JSON-RPC to the engine).
- `mcp_client.blood` — stdio JSON-RPC client for the engine.

Caps: `[.Env, .Fs, .Process, .Stdio, .Net, .Random]`; root
`provide` wires the system layers plus `std.sys.Net.Live` /
`std.sys.Random.Live` and `ui.WindowHost`.

## CLI

```
prismforge-ide-blood                      # open the IDE window
prismforge-ide-blood --version            # prismforge-ide-blood 2.2.0
prismforge-ide-blood --smoke              # headless engine round-trip
prismforge-ide-blood --mcp                # stdio MCP proxy (35 tools)
prismforge-ide-blood --mcp-port 0         # headless HTTP MCP; prints url:/token:
prismforge-ide-blood --file-dialog-probe open|save
prismforge-ide-blood --list-scenes
prismforge-ide-blood --snap ide.png --scene script --size 1600x1000 --scale 1 --settle
prismforge-ide-blood --tree tree.json --scene hover --size 1600x1000
prismforge-ide-blood --script events.json --frames 200 --every 50 --strip strip.png --dump-source out.txt
```

Scenes: `script generators problems animation command ir
highlight hover picker gallery-grade`. Unknown arguments exit 2.
`--mcp-port` is headless (no window); the palette `mcp-start` /
`mcp-stop` runs the same HTTP server in the live window.

## Verification

CI only (`ci-blood.yml`): Blood unit tests, CLI contract,
headless scene PNGs with pixel assertions (highlight hues,
squiggle red, hover/picker diffs, gallery-grade diff), tree JSON
checks, typing-sync script probe (dump-source from live engine),
zenity shim probe, HTTP MCP probe (auth, edit round-trip, PNG).
No local builds — GitHub Actions is the judge. Real-window /
real-GPU verdicts are the user's.
