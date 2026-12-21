//! TOML configuration. Precedence: built-in defaults, then config file,
//! then explicit command-line arguments.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FileConfig {
    pub render: RenderSection,
    pub output: OutputSection,
    pub color: ColorSection,
    pub composition: CompositionSection,
    pub postprocessing: PostSection,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RenderSection {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub resolution: Option<String>,
    pub quality: Option<String>,
    pub samples: Option<u32>,
    pub seed: Option<u64>,
    pub threads: Option<usize>,
    pub tile_size: Option<u32>,
    pub memory_limit_mb: Option<u64>,
    pub design: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OutputSection {
    pub directory: Option<String>,
    pub format: Option<String>,
    pub jpeg_quality: Option<u8>,
    pub overwrite: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ColorSection {
    pub palette: Option<String>,
    pub exposure: Option<f32>,
    pub contrast: Option<f32>,
    pub saturation: Option<f32>,
    pub tone_mapping: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CompositionSection {
    pub profile: Option<String>,
    pub copy_space: Option<String>,
    pub copy_space_ratio: Option<f32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PostSection {
    pub bloom_strength: Option<f32>,
    pub vignette: Option<f32>,
}

pub fn load(path: &Path) -> Result<FileConfig> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading config {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))
}
