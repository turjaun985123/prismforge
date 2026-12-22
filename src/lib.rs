//! PrismForge: a deterministic procedural image creation engine.
//!
//! Every pixel is calculated by Rust rendering algorithms: procedural noise,
//! domain warping, signed-distance style fields, layered composition and
//! linear-RGB lighting. No image models, no external assets, no network.

pub mod batch;
pub mod catalog;
pub mod bench;
pub mod color;
pub mod compiler;
pub mod config;
pub mod engine;
pub mod export;
pub mod fuzz;
pub mod generators;
pub mod generators2;
pub mod generators3;
pub mod generators4;
pub mod generators5;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(feature = "ide-rune")]
pub mod ide_rune;
#[cfg(feature = "jit")]
pub mod jit;
pub mod lsp;
pub mod noise;
pub mod quality;
pub mod script;
pub mod sdf;
pub mod serve;
pub mod similarity;
#[cfg(feature = "studio-desktop")]
pub mod studio_desktop;
#[cfg(target_arch = "wasm32")]
pub mod wasm;

pub use engine::{
    CopySpace, Framebuffer, Generator, GeneratorInfo, PreparedScene, Profile, Quality,
    RenderContext, RenderSettings, ToneMapping, find_generator, generator_infos, render_design,
};
