# PrismForge MCP — live agent control reference

MCP (Model Context Protocol) server, JSON-RPC 2.0, protocol
2025-03-26 (2025-06-18 / 2024-11-05 clients accepted). Methods:
`initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`,
`resources/read`, `resources/templates/list` (empty), `prompts/list`
(empty). No batching, no SSE stream, no server notifications.

## Transports — konta kokhon

| Command | What |
|---|---|
| `prismforge mcp` | Headless core over stdio. `--example <name>`, `--root <dir>` (repeatable). Default choice for agents/CI. |
| `prismforge mcp --http-port 8765` | Headless core, loopback HTTP. Prints URL + token. `--http-port 0` = free port. |
| `prismforge-ide --mcp` | Same stdio server from the IDE binary. |
| `prismforge-ide --mcp-port 8765` | **Live window**: IDE hosts MCP on `http://127.0.0.1:8765/mcp`, token printed + in status bar. MCP edits appear in editor/preview next frame; UI edits visible to MCP. |
| Ctrl+P → Start MCP Server | Same live hosting from a running window (default 8765); Stop MCP Server ends it. |
| `prismforge-ide-blood --mcp` | Blood IDE stdio proxy to a spawned `prismforge mcp`. |
| `prismforge-ide-blood --mcp-port 8765` | Blood IDE **headless** loopback HTTP (no window); prints `url:` / `token:` lines, `POST /mcp` + `GET /health`, Bearer required, port 0 = OS-assigned. Palette `mcp-start`/`mcp-stop` = live-window equivalent. |

Agent config:

```json
{
  "mcpServers": {
    "prismforge": { "command": "prismforge", "args": ["mcp"] },
    "prismforge-ide": {
      "type": "http",
      "url": "http://127.0.0.1:8765/mcp",
      "headers": { "Authorization": "Bearer <session-token>" }
    }
  }
}
```

## Tools (35)

Document: `ide_status`, `list_examples`, `list_generators`
(categories+counts, optional `category`), `list_palettes`,
`list_profiles`, `open_example {name}` (embedded example, generator
id, or `examples/<name>.pf`; disk wins), `open_file {path}` (.pf
only), `new_scene`, `get_source`, `set_source {source}`,
`apply_patch {find, replace, occurrence?}` (exact; errors absent /
ambiguous), `insert_text {text, offset | line+column}`,
`save_file {path?}`.

Settings: `list_params`, `set_param {name, value}` (clamped to
declared range; `value: null` clears), `set_seed {seed|null}`,
`set_palette {palette|null}` (id or `"#111111,#222222"`; replaces
`main` palette else first declared), `set_profile {profile|null}`
(grade after render), `set_resolution {width,height|clear}`,
`set_backend {cpu|gpu|jit|auto}` (honest availability),
`set_grade {exposure?, contrast?, saturation?, vignette?, bloom?,
tone?, quality?, samples?, clear?}` (partial merge over current
grade; `grade: null`/`clear: true` resets; samples supersample on
CPU frame 0).

Render/export: `render_preview {width?,height?,frame?}` → PNG image
content + text/structured metadata (timings, frame_hash,
luminance_stddev, non_uniform, diagnostics). Default size:
`set_resolution` or 640×360. `get_diagnostics`, `format_source`,
`export_image {path, format?, width?, height?, quality?,
overwrite=true}` (default size: resolution or scene declared),
`export_sequence {pattern|dir+prefix, frames?, fps?, width?,
height?}`.

Inspect: `inspect_ir` (IR + HIR + inspect text + optimize report +
counts), `optimize_report` (per-level O0-O3 pass stats),
`bytecode_info` (sections + disassembly).

Animation/commands: `animation_seek {frame|fraction}`,
`animation_play`, `animation_pause`, `list_commands`,
`run_command {id}` (dialog/UI-only commands error honestly),
`screenshot_ide` (always errors with the `--snap` guidance — window
screenshots are Rune tooling, not MCP).

Resources: `prismforge://source`, `prismforge://diagnostics`,
`prismforge://preview` (last-preview metadata, last-good across
compile errors), `prismforge://status`.

## Example session

1. `ide_status` — document, settings, allowed roots, limits.
2. `open_example {"name":"warp"}` (or a generator id).
3. `list_params` → `set_param {"name":"strength","value":2.4}`.
4. `render_preview {"width":640,"height":360}` — look at the image.
5. `apply_patch` a colour/formula → `get_diagnostics` (0 errors).
6. `export_image {"path":"output/warp.png","width":3840,"height":2160}`.

Broken source is kept (last-good preview retained) so
`get_diagnostics` can explain it; fix with `apply_patch`/`set_source`
and re-render. Tool errors come back as `isError: true` text, never
a crash.

## Security + honest limits

- HTTP: 127.0.0.1 only, per-session bearer token required,
  non-loopback `Host`/`Origin` rejected, payload cap 4 MiB.
  Token shown in IDE/printed at startup, never returned by tools.
- File tools confined to cwd + `--root` dirs; `..` and symlink
  escapes rejected. Source cap 1 MiB; render cap 16384 px/side and
  64 Mpx; sequence cap 600 frames.
- Headless `animation_play` records state only; the live window
  advances frames. Seek before headless preview of a frame.
- Seed/palette/profile/resolution/backend are shared render
  settings; in the live window they mirror generator-browser +
  preview controls.
- GPU/JIT need `--features gpu`/`jit` builds; otherwise
  `set_backend` reports it and render errors honestly; `auto`
  falls back to CPU.
- CI proof: `ci-mcp.yml` (unit + spawned stdio/HTTP protocol
  tests), `ci-ide.yml` (IDE binary `--mcp` smoke + `--smoke` live
  two-way sync check). The live window itself is not CI-proven
  (no display); its sync core is.
