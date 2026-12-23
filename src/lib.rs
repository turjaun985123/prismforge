//! PrismForge: a deterministic procedural image creation engine.
//!
//! The engine is the PrismScript compiler + VM/JIT/GPU backends;
//! the 100 designs are editable PrismScript examples under
//! `examples/generators/` (embedded as text, see `catalog`).
//! No image models, no external assets, no network.

pub mod batch;
pub mod bench;
pub mod catalog;
pub mod color;
pub mod compiler;
pub mod config;
pub mod engine;
pub mod export;
pub mod fuzz;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(feature = "ide-rune")]
pub mod ide_rune;
#[cfg(feature = "jit")]
pub mod jit;
pub mod lsp;
pub mod mcp;
pub mod noise;
pub mod quality;
pub mod script;
pub mod serve;
pub mod similarity;
#[cfg(feature = "studio-desktop")]
pub mod studio_desktop;
pub mod video;
#[cfg(target_arch = "wasm32")]
pub mod wasm;

pub use catalog::{DesignInfo, find_design, generator_infos, render_design};
pub use engine::{CopySpace, Framebuffer, Profile, Quality, RenderSettings, ToneMapping};
