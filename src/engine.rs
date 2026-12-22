//! Core rendering engine: settings, generator interface, tile renderer,
//! grading and tone mapping. Rendering is linear-RGB and deterministic:
//! every sample is a pure function of coordinates, seed and settings.

use crate::color::{LinearRgb, resolve_palette, sample_gradient};
use crate::generators;
use crate::generators2;
use crate::generators3;
use crate::generators4;
use crate::generators5;
use crate::noise::{clamp01, derive_seed, hash01, smoothstep};
use anyhow::{Result, bail};
use indicatif::{ProgressBar, ProgressStyle};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Preview,
    Standard,
    High,
    Ultra,
}

impl Quality {
    pub fn samples(self) -> u32 {
        match self {
            Quality::Preview => 1,
            Quality::Standard => 4,
            Quality::High => 9,
            Quality::Ultra => 16,
        }
    }
}

impl FromStr for Quality {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "preview" => Ok(Self::Preview),
            "standard" => Ok(Self::Standard),
            "high" => Ok(Self::High),
            "ultra" => Ok(Self::Ultra),
            other => bail!("unknown quality '{other}' (preview|standard|high|ultra)"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToneMapping {
    Neutral,
    Reinhard,
    Aces,
    None,
}

impl FromStr for ToneMapping {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "neutral" => Ok(Self::Neutral),
            "reinhard" => Ok(Self::Reinhard),
            "aces" => Ok(Self::Aces),
            "none" => Ok(Self::None),
            other => bail!("unknown tone mapping '{other}' (neutral|reinhard|aces|none)"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CopySpace {
    None,
    Left,
    Right,
    Center,
    Top,
    Bottom,
}

impl FromStr for CopySpace {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "center" => Ok(Self::Center),
            "top" => Ok(Self::Top),
            "bottom" => Ok(Self::Bottom),
            other => bail!("unknown copy space '{other}' (left|right|center|top|bottom|none)"),
        }
    }
}

/// Rule-based creative profile: the art director's parameter ranges.
/// A profile fills settings the user did not set explicitly; explicit
/// config/CLI values always win.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    Luxury,
    Cinematic,
    Minimalist,
    Corporate,
    Futuristic,
    Nature,
    Editorial,
    Elegant,
    Pastel,
    Vibrant,
    DarkPremium,
    HighKey,
    LowKey,
    Scientific,
    AbstractMath,
    ProductDisplay,
    Organic,
    Experimental,
}

pub struct ProfileParams {
    pub saturation: f32,
    pub contrast: f32,
    pub exposure: f32,
    pub bloom_strength: f32,
    pub vignette: f32,
    pub copy_space: Option<CopySpace>,
}

impl Profile {
    pub fn params(self) -> ProfileParams {
        match self {
            Profile::Luxury => ProfileParams {
                saturation: 0.92,
                contrast: 1.06,
                exposure: -0.05,
                bloom_strength: 0.08,
                vignette: 0.16,
                copy_space: None,
            },
            Profile::Cinematic => ProfileParams {
                saturation: 0.95,
                contrast: 1.12,
                exposure: -0.08,
                bloom_strength: 0.12,
                vignette: 0.22,
                copy_space: None,
            },
            Profile::Minimalist => ProfileParams {
                saturation: 0.82,
                contrast: 0.96,
                exposure: 0.10,
                bloom_strength: 0.03,
                vignette: 0.05,
                copy_space: Some(CopySpace::Center),
            },
            Profile::Corporate => ProfileParams {
                saturation: 0.88,
                contrast: 1.02,
                exposure: 0.06,
                bloom_strength: 0.04,
                vignette: 0.06,
                copy_space: Some(CopySpace::Right),
            },
            Profile::Futuristic => ProfileParams {
                saturation: 1.12,
                contrast: 1.10,
                exposure: 0.0,
                bloom_strength: 0.20,
                vignette: 0.14,
                copy_space: None,
            },
            Profile::Nature => ProfileParams {
                saturation: 1.05,
                contrast: 1.03,
                exposure: 0.04,
                bloom_strength: 0.07,
                vignette: 0.10,
                copy_space: None,
            },
            Profile::Editorial => ProfileParams {
                saturation: 0.90,
                contrast: 1.05,
                exposure: 0.02,
                bloom_strength: 0.05,
                vignette: 0.08,
                copy_space: Some(CopySpace::Left),
            },
            Profile::Elegant => ProfileParams {
                saturation: 0.88,
                contrast: 1.00,
                exposure: 0.08,
                bloom_strength: 0.06,
                vignette: 0.10,
                copy_space: None,
            },
            Profile::Pastel => ProfileParams {
                saturation: 0.78,
                contrast: 0.92,
                exposure: 0.16,
                bloom_strength: 0.05,
                vignette: 0.04,
                copy_space: None,
            },
            Profile::Vibrant => ProfileParams {
                saturation: 1.22,
                contrast: 1.08,
                exposure: 0.03,
                bloom_strength: 0.12,
                vignette: 0.08,
                copy_space: None,
            },
            Profile::DarkPremium => ProfileParams {
                saturation: 0.94,
                contrast: 1.14,
                exposure: -0.14,
                bloom_strength: 0.10,
                vignette: 0.24,
                copy_space: None,
            },
            Profile::HighKey => ProfileParams {
                saturation: 0.85,
                contrast: 0.94,
                exposure: 0.28,
                bloom_strength: 0.06,
                vignette: 0.02,
                copy_space: None,
            },
            Profile::LowKey => ProfileParams {
                saturation: 0.96,
                contrast: 1.10,
                exposure: -0.26,
                bloom_strength: 0.09,
                vignette: 0.26,
                copy_space: None,
            },
            Profile::Scientific => ProfileParams {
                saturation: 0.92,
                contrast: 1.04,
                exposure: 0.0,
                bloom_strength: 0.04,
                vignette: 0.06,
                copy_space: None,
            },
            Profile::AbstractMath => ProfileParams {
                saturation: 1.04,
                contrast: 1.08,
                exposure: 0.0,
                bloom_strength: 0.08,
                vignette: 0.12,
                copy_space: None,
            },
            Profile::ProductDisplay => ProfileParams {
                saturation: 0.95,
                contrast: 1.02,
                exposure: 0.10,
                bloom_strength: 0.05,
                vignette: 0.05,
                copy_space: Some(CopySpace::Center),
            },
            Profile::Organic => ProfileParams {
                saturation: 1.02,
                contrast: 1.00,
                exposure: 0.05,
                bloom_strength: 0.06,
                vignette: 0.10,
                copy_space: None,
            },
            Profile::Experimental => ProfileParams {
                saturation: 1.16,
                contrast: 1.16,
                exposure: 0.0,
                bloom_strength: 0.18,
                vignette: 0.18,
                copy_space: None,
            },
        }
    }
}

impl FromStr for Profile {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().replace('_', "-").as_str() {
            "luxury" => Ok(Self::Luxury),
            "cinematic" => Ok(Self::Cinematic),
            "minimalist" => Ok(Self::Minimalist),
            "corporate" => Ok(Self::Corporate),
            "futuristic" => Ok(Self::Futuristic),
            "nature" => Ok(Self::Nature),
            "editorial" => Ok(Self::Editorial),
            "elegant" => Ok(Self::Elegant),
            "pastel" => Ok(Self::Pastel),
            "vibrant" => Ok(Self::Vibrant),
            "dark-premium" => Ok(Self::DarkPremium),
            "high-key" => Ok(Self::HighKey),
            "low-key" => Ok(Self::LowKey),
            "scientific" => Ok(Self::Scientific),
            "abstract-math" => Ok(Self::AbstractMath),
            "product-display" => Ok(Self::ProductDisplay),
            "organic" => Ok(Self::Organic),
            "experimental" => Ok(Self::Experimental),
            other => bail!("unknown profile '{other}'"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub quality: Quality,
    pub samples: u32,
    pub tile_size: u32,
    pub threads: usize,
    pub palette: String,
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vignette: f32,
    pub bloom_strength: f32,
    pub tone_mapping: ToneMapping,
    pub copy_space: CopySpace,
    pub copy_space_ratio: f32,
    pub profile: Option<Profile>,
    pub memory_limit_mb: u64,
    pub quiet: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            seed: 82_931,
            quality: Quality::High,
            samples: Quality::High.samples(),
            tile_size: 256,
            threads: 0,
            palette: String::new(),
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            vignette: 0.12,
            bloom_strength: 0.10,
            tone_mapping: ToneMapping::Neutral,
            copy_space: CopySpace::None,
            copy_space_ratio: 0.35,
            profile: None,
            memory_limit_mb: 0,
            quiet: false,
        }
    }
}

impl RenderSettings {
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            bail!("width and height must be greater than zero");
        }
        if self.width > 32_768 || self.height > 32_768 {
            bail!("dimensions above 32768 are not supported");
        }
        if self.samples == 0 || self.samples > 256 {
            bail!("samples must be between 1 and 256");
        }
        if !(0.0..=0.9).contains(&self.copy_space_ratio) {
            bail!("copy-space-ratio must be between 0.0 and 0.9");
        }
        for (name, v) in [
            ("exposure", self.exposure),
            ("contrast", self.contrast),
            ("saturation", self.saturation),
            ("vignette", self.vignette),
            ("bloom", self.bloom_strength),
        ] {
            if !v.is_finite() {
                bail!("{name} must be a finite number");
            }
        }
        if self.memory_limit_mb > 0 {
            let est_mb = self.estimated_memory_bytes() / (1024 * 1024);
            if est_mb > self.memory_limit_mb {
                bail!(
                    "estimated memory {est_mb} MiB exceeds limit {} MiB; \
                     reduce resolution or raise --memory-limit-mb",
                    self.memory_limit_mb
                );
            }
        }
        Ok(())
    }

    /// Framebuffer + bloom pyramid + output buffer estimate.
    pub fn estimated_memory_bytes(&self) -> u64 {
        let px = u64::from(self.width) * u64::from(self.height);
        px * (12 + 3 + 3) + px / 4 * 12
    }

    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }
}

/// Everything a generator needs for one render. Prepared once, shared by
/// all tiles and threads.
#[derive(Clone, Debug)]
pub struct RenderContext {
    pub settings: RenderSettings,
    pub palette_id: String,
    pub palette: Vec<LinearRgb>,
    pub geometry_seed: u64,
    pub material_seed: u64,
    pub lighting_seed: u64,
    pub particle_seed: u64,
}

impl RenderContext {
    pub fn new(settings: RenderSettings, default_palette: &str) -> Result<Self> {
        settings.validate()?;
        let spec = if settings.palette.is_empty() {
            default_palette
        } else {
            &settings.palette
        };
        let (palette_id, palette) = resolve_palette(spec)?;
        let master = settings.seed;
        Ok(Self {
            geometry_seed: derive_seed(master, "geometry"),
            material_seed: derive_seed(master, "material"),
            lighting_seed: derive_seed(master, "lighting"),
            particle_seed: derive_seed(master, "particle"),
            settings,
            palette_id,
            palette,
        })
    }

    pub fn aspect(&self) -> f32 {
        self.settings.aspect()
    }

    pub fn gradient(&self, t: f32) -> LinearRgb {
        sample_gradient(&self.palette, t)
    }

    /// 1.0 = full detail, lower inside the copy-space region. Generators
    /// scale local complexity by this instead of painting a rectangle.
    pub fn complexity(&self, u: f32, v: f32) -> f32 {
        let ratio = self.settings.copy_space_ratio;
        let mask = match self.settings.copy_space {
            CopySpace::None => 0.0,
            CopySpace::Left => 1.0 - smoothstep(ratio * 0.55, ratio, u),
            CopySpace::Right => smoothstep(1.0 - ratio, 1.0 - ratio * 0.55, u),
            CopySpace::Top => 1.0 - smoothstep(ratio * 0.55, ratio, v),
            CopySpace::Bottom => smoothstep(1.0 - ratio, 1.0 - ratio * 0.55, v),
            CopySpace::Center => {
                let d = ((u - 0.5) * self.aspect()).hypot(v - 0.5);
                1.0 - smoothstep(ratio * 0.45, ratio * 0.85, d)
            }
        };
        1.0 - 0.82 * clamp01(mask)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct GeneratorInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub default_palette: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
}

/// A prepared scene: global preparation done once, then pure per-sample
/// shading so tiles can render in any order on any thread count.
pub trait PreparedScene: Send + Sync {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb;
}

pub trait Generator: Send + Sync {
    fn info(&self) -> GeneratorInfo;
    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene>;
}

pub fn all_generators() -> Vec<Box<dyn Generator>> {
    let mut all = generators::registry();
    all.extend(generators2::registry());
    all.extend(generators3::registry());
    all.extend(generators4::registry());
    all.extend(generators5::registry());
    all
}

pub fn generator_infos() -> Vec<GeneratorInfo> {
    all_generators().iter().map(|g| g.info()).collect()
}

pub fn find_generator(id: &str) -> Result<Box<dyn Generator>> {
    let wanted = id.to_ascii_lowercase().replace('_', "-");
    for g in all_generators() {
        if g.info().id == wanted {
            return Ok(g);
        }
    }
    let known: Vec<&str> = generator_infos().iter().map(|i| i.id).collect();
    bail!("unknown design '{id}'. Available: {}", known.join(", "))
}

#[derive(Clone, Debug)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<LinearRgb>,
}

impl Framebuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![LinearRgb::BLACK; width as usize * height as usize],
        }
    }
}

/// Render one design end to end: prepare, tile-render, bloom, grade.
pub fn render_design(id: &str, settings: RenderSettings) -> Result<(Framebuffer, GeneratorInfo)> {
    let generator = find_generator(id)?;
    let info = generator.info();
    let ctx = RenderContext::new(settings, info.default_palette)?;
    let scene = generator.prepare(&ctx);
    let mut fb = render_scene(scene.as_ref(), &ctx);
    if ctx.settings.bloom_strength > 0.0 {
        apply_bloom(&mut fb, ctx.settings.bloom_strength);
    }
    apply_grade(&mut fb, &ctx.settings);
    Ok((fb, info))
}

fn render_scene(scene: &dyn PreparedScene, ctx: &RenderContext) -> Framebuffer {
    let w = ctx.settings.width as usize;
    let h = ctx.settings.height as usize;
    let mut fb = Framebuffer::new(ctx.settings.width, ctx.settings.height);
    let samples = ctx.settings.samples.max(1);
    let grid = (samples as f32).sqrt().ceil() as u32;
    let band_rows = (ctx.settings.tile_size.max(1) as usize).min(h.max(1));
    let bar = if ctx.settings.quiet {
        ProgressBar::hidden()
    } else {
        let bar = ProgressBar::new(h as u64);
        if let Ok(style) = ProgressStyle::with_template("{msg} [{bar:40}] {pos}/{len} rows ({eta})")
        {
            bar.set_style(style);
        }
        bar.set_message("Rendering");
        bar
    };

    let work = |pixels: &mut [LinearRgb]| {
        pixels
            .par_chunks_mut(w * band_rows)
            .enumerate()
            .for_each(|(band, chunk)| {
                let y0 = band * band_rows;
                let rows = chunk.len() / w;
                for row in 0..rows {
                    let y = y0 + row;
                    for x in 0..w {
                        let mut acc = LinearRgb::BLACK;
                        for s in 0..samples {
                            let sx = (s % grid) as f32;
                            let sy = (s / grid) as f32;
                            // Deterministic jitter inside each sub-cell.
                            let jx =
                                hash01(x as i64 * 131 + i64::from(s), y as i64, ctx.geometry_seed);
                            let jy =
                                hash01(x as i64, y as i64 * 137 + i64::from(s), ctx.material_seed);
                            let u = (x as f32 + (sx + 0.15 + 0.7 * jx) / grid as f32) / w as f32;
                            let v = (y as f32 + (sy + 0.15 + 0.7 * jy) / grid as f32) / h as f32;
                            acc = acc + scene.shade(ctx, u, v).sanitized();
                        }
                        chunk[row * w + x] = acc * (1.0 / samples as f32);
                    }
                }
                bar.inc(rows as u64);
            });
    };

    if ctx.settings.threads > 0 {
        match rayon::ThreadPoolBuilder::new()
            .num_threads(ctx.settings.threads)
            .build()
        {
            Ok(pool) => pool.install(|| work(&mut fb.pixels)),
            Err(_) => work(&mut fb.pixels),
        }
    } else {
        work(&mut fb.pixels);
    }
    bar.finish_and_clear();
    fb
}

/// Multi-scale bloom: bright-pass, quarter-res separable blur, additive.
pub(crate) fn apply_bloom(fb: &mut Framebuffer, strength: f32) {
    let (w, h) = (fb.width as usize, fb.height as usize);
    let (bw, bh) = ((w / 4).max(1), (h / 4).max(1));
    let mut small = vec![LinearRgb::BLACK; bw * bh];
    for y in 0..bh {
        for x in 0..bw {
            let mut acc = LinearRgb::BLACK;
            let mut n = 0.0;
            for dy in 0..4 {
                for dx in 0..4 {
                    let sx = (x * 4 + dx).min(w - 1);
                    let sy = (y * 4 + dy).min(h - 1);
                    let p = fb.pixels[sy * w + sx];
                    let lum = p.luminance();
                    let t = smoothstep(0.55, 1.1, lum);
                    acc = acc + p * t;
                    n += 1.0;
                }
            }
            small[y * bw + x] = acc * (1.0 / n);
        }
    }
    for _ in 0..3 {
        small = box_blur(&small, bw, bh, 6);
    }
    fb.pixels.par_iter_mut().enumerate().for_each(|(i, p)| {
        let x = i % w;
        let y = i / w;
        let fx = x as f32 / 4.0;
        let fy = y as f32 / 4.0;
        let x0 = (fx.floor() as usize).min(bw - 1);
        let y0 = (fy.floor() as usize).min(bh - 1);
        let x1 = (x0 + 1).min(bw - 1);
        let y1 = (y0 + 1).min(bh - 1);
        let tx = fx - fx.floor();
        let ty = fy - fy.floor();
        let top = small[y0 * bw + x0].lerp(small[y0 * bw + x1], tx);
        let bottom = small[y1 * bw + x0].lerp(small[y1 * bw + x1], tx);
        *p = *p + top.lerp(bottom, ty) * strength;
    });
}

fn box_blur(src: &[LinearRgb], w: usize, h: usize, radius: usize) -> Vec<LinearRgb> {
    let mut tmp = vec![LinearRgb::BLACK; w * h];
    let mut out = vec![LinearRgb::BLACK; w * h];
    let span = (2 * radius + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = LinearRgb::BLACK;
            for k in 0..=(2 * radius) {
                let sx = (x + k).saturating_sub(radius).min(w - 1);
                acc = acc + src[y * w + sx];
            }
            tmp[y * w + x] = acc * (1.0 / span);
        }
    }
    for y in 0..h {
        for x in 0..w {
            let mut acc = LinearRgb::BLACK;
            for k in 0..=(2 * radius) {
                let sy = (y + k).saturating_sub(radius).min(h - 1);
                acc = acc + tmp[sy * w + x];
            }
            out[y * w + x] = acc * (1.0 / span);
        }
    }
    out
}

fn tone_map(c: LinearRgb, mode: ToneMapping) -> LinearRgb {
    let f = |x: f32| match mode {
        ToneMapping::None => x,
        ToneMapping::Reinhard => x / (1.0 + x),
        ToneMapping::Neutral => {
            // Khronos PBR neutral approximation: soft highlight rolloff.
            let start = 0.8;
            if x <= start {
                x
            } else {
                let d = 1.0 - start;
                start + d * (1.0 - (-(x - start) / d).exp())
            }
        }
        ToneMapping::Aces => {
            let x = x.max(0.0);
            clamp01((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14))
        }
    };
    LinearRgb::new(f(c.r), f(c.g), f(c.b))
}

/// Exposure, contrast, saturation, tone mapping and vignette, image-wide.
pub(crate) fn apply_grade(fb: &mut Framebuffer, settings: &RenderSettings) {
    let (w, h) = (fb.width as f32, fb.height as f32);
    let exposure = 2f32.powf(settings.exposure);
    fb.pixels.par_iter_mut().enumerate().for_each(|(i, p)| {
        let x = (i as u32 % fb.width) as f32 / w;
        let y = (i as u32 / fb.width) as f32 / h;
        let mut c = *p * exposure;
        let lum = c.luminance();
        c = LinearRgb::new(lum, lum, lum).lerp(c, settings.saturation);
        let pivot = 0.18;
        c = LinearRgb::new(
            ((c.r - pivot) * settings.contrast + pivot).max(0.0),
            ((c.g - pivot) * settings.contrast + pivot).max(0.0),
            ((c.b - pivot) * settings.contrast + pivot).max(0.0),
        );
        c = tone_map(c, settings.tone_mapping);
        let d = ((x - 0.5) * settings.aspect()).hypot(y - 0.5);
        let vig = 1.0 - settings.vignette * smoothstep(0.45, 1.05, d);
        *p = (c * vig).sanitized();
    });
}

/// Parse "4800x2700" or a named preset.
pub fn parse_resolution(spec: &str) -> Result<(u32, u32)> {
    let preset = match spec.to_ascii_lowercase().as_str() {
        "preview" => Some((1280, 720)),
        "fhd" | "full-hd" => Some((1920, 1080)),
        "qhd" => Some((2560, 1440)),
        "4k" | "uhd" => Some((3840, 2160)),
        "stock" => Some((4800, 2700)),
        "5k" => Some((5120, 2880)),
        "6k" => Some((6144, 3456)),
        "8k" => Some((7680, 4320)),
        "12k" => Some((11520, 6480)),
        "square" => Some((4000, 4000)),
        "portrait" => Some((3600, 5400)),
        "vertical" => Some((2700, 4800)),
        "ultrawide" => Some((6720, 2880)),
        _ => None,
    };
    if let Some(size) = preset {
        return Ok(size);
    }
    let lower = spec.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('x').collect();
    if parts.len() == 2 {
        let invalid =
            || anyhow::anyhow!("invalid resolution '{spec}' (expected e.g. 4800x2700 or 'stock')");
        let w: u32 = parts[0].trim().parse().map_err(|_| invalid())?;
        let h: u32 = parts[1].trim().parse().map_err(|_| invalid())?;
        if w == 0 || h == 0 {
            bail!("resolution dimensions must be greater than zero");
        }
        return Ok((w, h));
    }
    bail!("invalid resolution '{spec}' (expected e.g. 4800x2700 or 'stock')")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_presets_and_custom() {
        assert_eq!(parse_resolution("stock").unwrap(), (4800, 2700));
        assert_eq!(parse_resolution("1280x720").unwrap(), (1280, 720));
        assert!(parse_resolution("0x720").is_err());
        assert!(parse_resolution("banana").is_err());
    }

    #[test]
    fn settings_validation() {
        let mut s = RenderSettings::default();
        assert!(s.validate().is_ok());
        s.width = 0;
        assert!(s.validate().is_err());
    }
}
