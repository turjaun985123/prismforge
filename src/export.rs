//! Atomic image export (JPEG/PNG), render manifest and stock metadata.
//! Files are written to a temporary sibling and renamed, so an interrupted
//! render never leaves a partial file that looks successful.

use crate::catalog::DesignInfo;
use crate::engine::{Framebuffer, RenderSettings};
use crate::noise::hash01;
use crate::quality::QualityReport;
use anyhow::{Context, Result, bail};
use image::{ExtendedColorType, ImageEncoder, RgbImage};
use serde::Serialize;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Jpeg,
    Png,
    WebP,
    Tiff,
    Bmp,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Png => "png",
            ImageFormat::WebP => "webp",
            ImageFormat::Tiff => "tiff",
            ImageFormat::Bmp => "bmp",
        }
    }

    pub fn parse(spec: &str) -> Result<Self> {
        match spec.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "png" => Ok(Self::Png),
            "webp" => Ok(Self::WebP),
            "tiff" | "tif" => Ok(Self::Tiff),
            "bmp" => Ok(Self::Bmp),
            other => bail!("unsupported format '{other}' (jpg|png|webp|tiff|bmp)"),
        }
    }
}

/// Convert the graded linear framebuffer to 8-bit sRGB with dithering.
pub fn to_rgb_image(fb: &Framebuffer) -> RgbImage {
    let mut img = RgbImage::new(fb.width, fb.height);
    for (i, p) in fb.pixels.iter().enumerate() {
        let x = i as u32 % fb.width;
        let y = i as u32 / fb.width;
        let dither = hash01(i64::from(x), i64::from(y), 0xD17E) - 0.5;
        img.put_pixel(x, y, image::Rgb(p.to_srgb_u8(dither)));
    }
    img
}

pub fn save_image(
    fb: &Framebuffer,
    path: &Path,
    format: ImageFormat,
    jpeg_quality: u8,
    overwrite: bool,
) -> Result<u64> {
    if path.exists() && !overwrite {
        bail!(
            "{} already exists (pass --overwrite to replace it)",
            path.display()
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let img = to_rgb_image(fb);
    let tmp = temp_sibling(path);
    {
        let file = File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let mut writer = std::io::BufWriter::new(file);
        match format {
            ImageFormat::Png => {
                let encoder = image::codecs::png::PngEncoder::new(&mut writer);
                encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
            }
            ImageFormat::Jpeg => {
                let encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, jpeg_quality);
                encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
            }
            ImageFormat::WebP => {
                let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut writer);
                encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
            }
            ImageFormat::Tiff => {
                let encoder = image::codecs::tiff::TiffEncoder::new(&mut writer);
                encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
            }
            ImageFormat::Bmp => {
                let mut encoder = image::codecs::bmp::BmpEncoder::new(&mut writer);
                encoder.encode(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
            }
        }
        writer.flush()?;
    }
    std::fs::rename(&tmp, path)
        .with_context(|| format!("moving {} to {}", tmp.display(), path.display()))?;
    Ok(std::fs::metadata(path)?.len())
}

fn temp_sibling(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "render".to_string());
    name.push_str(".tmp");
    path.with_file_name(name)
}

pub fn file_checksum(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

#[derive(Serialize)]
pub struct Manifest {
    pub software: &'static str,
    pub software_version: &'static str,
    pub created_unix_seconds: u64,
    pub backend: &'static str,
    pub generator_id: String,
    pub generator_name: String,
    pub category: String,
    pub method: &'static str,
    pub title: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub output_file: String,
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub palette: String,
    pub settings: RenderSettings,
    pub quality: QualityReport,
    pub render_ms: u128,
    pub file_bytes: u64,
    pub blake3: String,
}

pub fn write_manifest(path: &Path, manifest: &Manifest) -> Result<()> {
    let json = serde_json::to_string_pretty(manifest)?;
    write_atomic(path, json.as_bytes())
}

pub struct ManifestInput<'a> {
    pub info: &'a DesignInfo,
    pub settings: &'a RenderSettings,
    pub palette_id: &'a str,
    pub output: &'a Path,
    pub format: ImageFormat,
    pub quality: QualityReport,
    pub render_ms: u128,
    pub file_bytes: u64,
    pub checksum: String,
}

pub fn build_manifest(input: ManifestInput<'_>) -> Manifest {
    let ManifestInput {
        info,
        settings,
        palette_id,
        output,
        format,
        quality,
        render_ms,
        file_bytes,
        checksum,
    } = input;
    Manifest {
        software: "PrismForge",
        software_version: env!("CARGO_PKG_VERSION"),
        created_unix_seconds: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        backend: "cpu",
        generator_id: info.id.clone(),
        generator_name: info.name.clone(),
        category: info.category.clone(),
        method: "deterministic procedural rendering (PrismScript example, \
                 noise, domain warping, layered composition, linear-RGB lighting)",
        title: info.title.clone(),
        description: info.description.clone(),
        keywords: info.keywords.clone(),
        output_file: output
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        format: format.extension(),
        width: settings.width,
        height: settings.height,
        seed: settings.seed,
        palette: palette_id.to_string(),
        settings: settings.clone(),
        quality,
        render_ms,
        file_bytes,
        blake3: checksum,
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Stock-oriented metadata CSV: one row describing the actual image.
pub fn write_metadata_csv(path: &Path, info: &DesignInfo, filename: &str) -> Result<()> {
    let header = "Filename,Title,Description,Keywords,Categories,Editorial,\
                  Mature content,Illustration";
    let row = [
        filename.to_string(),
        info.title.to_string(),
        info.description.replace('\n', " "),
        info.keywords.join(", "),
        "Abstract, Backgrounds/Textures".to_string(),
        "No".to_string(),
        "No".to_string(),
        "Yes".to_string(),
    ];
    let line = row
        .iter()
        .map(|f| csv_escape(f))
        .collect::<Vec<_>>()
        .join(",");
    write_atomic(path, format!("{header}\n{line}\n").as_bytes())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(path);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Encode a framebuffer to in-memory bytes (used by the local web GUI).
pub fn encode_bytes(fb: &Framebuffer, format: ImageFormat, jpeg_quality: u8) -> Result<Vec<u8>> {
    let img = to_rgb_image(fb);
    let mut bytes: Vec<u8> = Vec::new();
    match format {
        ImageFormat::Png => {
            let encoder = image::codecs::png::PngEncoder::new(&mut bytes);
            encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
        }
        ImageFormat::Jpeg => {
            let encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, jpeg_quality);
            encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
        }
        ImageFormat::WebP => {
            let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
            encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
        }
        ImageFormat::Tiff => {
            let encoder = image::codecs::tiff::TiffEncoder::new(std::io::Cursor::new(&mut bytes));
            encoder.write_image(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
        }
        ImageFormat::Bmp => {
            let mut encoder = image::codecs::bmp::BmpEncoder::new(&mut bytes);
            encoder.encode(img.as_raw(), fb.width, fb.height, ExtendedColorType::Rgb8)?;
        }
    }
    Ok(bytes)
}
