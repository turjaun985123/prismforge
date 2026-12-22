//! PrismForge Studio desktop binary (feature `studio-desktop`).
//!
//! `--smoke`, `--version` and `--help` are handled headlessly, before
//! any window is opened; with no arguments the egui window opens.

use prismforge::studio_desktop::{run_gui, smoke};
use std::process::ExitCode;

const HELP: &str = "\
PrismForge Studio — desktop editor for PrismScript

Usage: prismforge-studio [--smoke | --version | --help]

With no arguments, opens the desktop Studio window: code editor with
line numbers, example browser, parameter sliders, live preview,
diagnostics and PNG export. Mirrors the web studio served by
`prismforge serve` at /studio.

  --smoke     headless check: load an example, compile and render the
              preview, print \"smoke ok: WxH, N params\", exit 0
  --version   print version and exit
  --help      print this help and exit
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--smoke") => match smoke() {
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
            println!("prismforge-studio {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("unknown argument '{other}'\n\n{HELP}");
            ExitCode::FAILURE
        }
        None => match run_gui() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                ExitCode::FAILURE
            }
        },
    }
}
