//! PrismForge IDE binary (feature `ide-rune`, Rune UI framework).
//!
//! `--smoke`, `--version`, `--help`, `--mcp` and `--mcp-port` are
//! handled before any window opens (except `--mcp-port`, which
//! opens the window hosting live MCP control). Every other
//! argument is passed through to Rune, whose headless tooling
//! (`--snap`, `--tree`, `--script`, `--list-scenes`) renders the
//! IDE scenes to PNG in CI without a display. With no arguments
//! the native IDE window opens.

use std::process::ExitCode;

const HELP: &str = "\
PrismForge IDE — native editor for PrismScript and the design library

Usage: prismforge-ide [--smoke | --version | --help | --mcp |
                       --mcp-port <port> | <rune tooling flags>]

With no arguments, opens the IDE window: PrismScript editor with
syntax highlighting, completion, hover and inline diagnostics,
multi-tab editing, live preview with parameter sliders, animation
timeline, the 100 generator-example browser with engine-rendered
thumbnails, problems/IR/profile/export panels and a command
palette (Ctrl+P).

Live MCP control (Model Context Protocol) for AI agents:
  --mcp           headless MCP server over stdio (JSON-RPC 2.0):
                  open/edit/render/export the document, no window.
                  Same core as `prismforge mcp`.
  --mcp-port <p>  open the IDE window hosting MCP over loopback
                  HTTP at http://127.0.0.1:<p>/mcp. A session token
                  is printed to stdout and shown in the status bar;
                  clients send Authorization: Bearer <token>. MCP
                  edits appear live in the editor/preview, and UI
                  edits are visible to MCP. The command palette
                  (Ctrl+P) can also start/stop the server
                  (default port 8765).

The lightweight egui editor remains available as prismforge-studio
(feature studio-desktop); this is the flagship IDE.

  --smoke     headless check: load an example, edit, compile and
              render, browse generator examples, MCP live-sync
              check, print a report, exit 0
  --version   print version and exit
  --help      print this help and exit

Rune headless tooling (release builds carry the tooling feature):
  --list-scenes
  --snap out.png [--scene script|generators|problems|animation|command|ir]
                 [--size 1600x1000] [--scale 1] [--settle]
  --tree tree.json [--scene <name>]
  --script events.json --frames N --every N --strip strip.png
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--smoke") => match prismforge::ide_rune::smoke() {
            Ok(report) => {
                println!("{report}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("smoke failed: {error:#}");
                ExitCode::FAILURE
            }
        },
        Some("--version" | "-V") => {
            println!("prismforge-ide {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some("--mcp") => {
            let handle = prismforge::mcp::ControlHandle::new(&[]);
            match prismforge::mcp::serve_stdio(&handle) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("mcp failed: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("--mcp-port") => match args.get(1).and_then(|port| port.parse::<u16>().ok()) {
            Some(port) => {
                prismforge::ide_rune::run_with_mcp(port);
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("--mcp-port needs a port number, e.g. --mcp-port 8765");
                ExitCode::FAILURE
            }
        },
        _ => {
            prismforge::ide_rune::run();
            ExitCode::SUCCESS
        }
    }
}
