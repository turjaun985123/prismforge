//! PrismForge command-line interface.

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use prismforge::color::PALETTES;
use prismforge::config;
use prismforge::engine::{
    CopySpace, Profile, Quality, RenderSettings, ToneMapping, find_generator,
    generator_infos,
    parse_resolution, render_design,
};
use prismforge::export::{self, ImageFormat};
use prismforge::quality;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "prismforge",
    version,
    about = "PrismForge: deterministic procedural image creation engine",
    long_about = "Creates original high-resolution artwork from mathematical \
                  formulas and procedural algorithms. Every pixel is calculated \
                  in Rust; no image models, no external assets, works offline."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List implemented generators
    List {
        /// Only show one category (luxury, cosmic, nature, ...)
        #[arg(long)]
        category: Option<String>,
    },
    /// List the 50 built-in color palettes
    Palettes,
    /// Show details for one design
    Info { design: String },
    /// Render a single design
    Render(Box<RenderArgs>),
    /// Render previews of all (or one category of) designs + contact sheet
    Preview {
        #[arg(long)]
        category: Option<String>,
        #[arg(long, default_value = "output/previews")]
        output: PathBuf,
        #[arg(long, default_value = "1280x720")]
        resolution: String,
        #[arg(long, default_value_t = 82_931)]
        seed: u64,
        #[arg(long)]
        overwrite: bool,
    },
    /// Render without saving and report measured time
    Benchmark {
        #[arg(long, default_value = "obsidian-gold")]
        design: String,
        #[arg(long, default_value = "1920x1080")]
        resolution: String,
        #[arg(long, default_value_t = 82_931)]
        seed: u64,
    },
    /// Check the installation and report capabilities
    Doctor,
}

#[derive(Args)]
struct RenderArgs {
    /// Design id, e.g. obsidian-gold (see `prismforge list`)
    #[arg(long)]
    design: Option<String>,
    /// TOML configuration file
    #[arg(long)]
    config: Option<PathBuf>,
    /// Resolution preset (preview|fhd|qhd|4k|stock|5k|6k|8k|12k|square|
    /// portrait|vertical|ultrawide) or WxH, e.g. 4800x2700
    #[arg(long)]
    resolution: Option<String>,
    #[arg(long)]
    width: Option<u32>,
    #[arg(long)]
    height: Option<u32>,
    /// preview|standard|high|ultra (sets samples unless --samples given)
    #[arg(long)]
    quality: Option<String>,
    #[arg(long)]
    samples: Option<u32>,
    #[arg(long)]
    seed: Option<u64>,
    /// Palette id (see `prismforge palettes`) or "#111111,#222222,..."
    #[arg(long)]
    palette: Option<String>,
    /// jpg or png
    #[arg(long)]
    format: Option<String>,
    #[arg(long)]
    jpeg_quality: Option<u8>,
    /// Output file, or a directory to place the render in
    #[arg(long)]
    output: Option<PathBuf>,
    #[arg(long)]
    threads: Option<usize>,
    #[arg(long)]
    tile_size: Option<u32>,
    #[arg(long)]
    memory_limit_mb: Option<u64>,
    #[arg(long, allow_hyphen_values = true)]
    exposure: Option<f32>,
    #[arg(long)]
    contrast: Option<f32>,
    #[arg(long)]
    saturation: Option<f32>,
    #[arg(long)]
    bloom: Option<f32>,
    #[arg(long)]
    vignette: Option<f32>,
    /// neutral|reinhard|aces|none
    #[arg(long)]
    tone_mapping: Option<String>,
    /// left|right|center|top|bottom|none
    #[arg(long)]
    copy_space: Option<String>,
    #[arg(long)]
    copy_space_ratio: Option<f32>,
    /// Creative profile: luxury|cinematic|minimalist|corporate|futuristic|
    /// nature|editorial|elegant|pastel|vibrant|dark-premium|high-key|
    /// low-key|scientific|abstract-math|product-display|organic|experimental
    #[arg(long)]
    profile: Option<String>,
    #[arg(long)]
    overwrite: bool,
    #[arg(long)]
    quiet: bool,
    /// Print effective settings and exit without rendering
    #[arg(long)]
    dry_run: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::List { category } => list(category.as_deref()),
        Command::Palettes => {
            for p in PALETTES {
                println!("{:<24} {:<24} {}", p.id, p.name, p.hex.join(" "));
            }
            println!(
                "\n{} palettes. Custom: --palette \"#080808,#C89540,#FFE1A1\"",
                PALETTES.len()
            );
            Ok(())
        }
        Command::Info { design } => info(&design),
        Command::Render(args) => render(*args),
        Command::Preview {
            category,
            output,
            resolution,
            seed,
            overwrite,
        } => preview(category.as_deref(), &output, &resolution, seed, overwrite),
        Command::Benchmark {
            design,
            resolution,
            seed,
        } => benchmark(&design, &resolution, seed),
        Command::Doctor => doctor(),
    }
}

fn list(category: Option<&str>) -> Result<()> {
    let infos = generator_infos();
    let mut shown = 0;
    for info in &infos {
        if let Some(cat) = category {
            if info.category != cat {
                continue;
            }
        }
        println!("{:<22} [{:<8}] {}", info.id, info.category, info.name);
        shown += 1;
    }
    if shown == 0 {
        bail!("no generators in category '{}'", category.unwrap_or(""));
    }
    println!("\n{shown} implemented generator(s).");
    Ok(())
}

fn info(design: &str) -> Result<()> {
    let generator = find_generator(design)?;
    let info = generator.info();
    println!("{} ({})", info.name, info.id);
    println!("Category:        {}", info.category);
    println!("Default palette: {}", info.default_palette);
    println!("Title:           {}", info.title);
    println!("Description:     {}", info.description);
    println!("Keywords:        {}", info.keywords.join(", "));
    Ok(())
}

fn doctor() -> Result<()> {
    println!("PrismForge {}", env!("CARGO_PKG_VERSION"));
    println!("Generators:      {}", generator_infos().len());
    println!("Palettes:        {}", PALETTES.len());
    println!(
        "CPU threads:     {}",
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    );
    println!("Backend:         cpu (GPU arrives in a later phase)");
    println!("Formats:         jpg, png");
    println!("Status:          OK");
    Ok(())
}

type ResolvedRender = (String, RenderSettings, PathBuf, ImageFormat, u8, bool);

fn resolve_settings(args: &RenderArgs) -> Result<ResolvedRender> {
    let mut settings = RenderSettings::default();
    let mut design = args.design.clone();
    let mut output = args.output.clone();
    let mut format = ImageFormat::Jpeg;
    let mut jpeg_quality = 97u8;
    let mut overwrite = args.overwrite;

    let file_config = match &args.config {
        Some(path) => Some(config::load(path)?),
        None => None,
    };
    // Art-director profile fills defaults first; config and CLI override it.
    let profile_spec = args.profile.clone().or_else(|| {
        file_config
            .as_ref()
            .and_then(|cfg| cfg.composition.profile.clone())
    });
    if let Some(spec) = &profile_spec {
        let profile = Profile::from_str(spec)?;
        let params = profile.params();
        settings.profile = Some(profile);
        settings.saturation = params.saturation;
        settings.contrast = params.contrast;
        settings.exposure = params.exposure;
        settings.bloom_strength = params.bloom_strength;
        settings.vignette = params.vignette;
        if let Some(copy_space) = params.copy_space {
            settings.copy_space = copy_space;
        }
    }

    if let Some(cfg) = &file_config {
        if design.is_none() {
            design = cfg.render.design.clone();
        }
        if let Some(res) = &cfg.render.resolution {
            let (w, h) = parse_resolution(res)?;
            settings.width = w;
            settings.height = h;
        }
        if let Some(w) = cfg.render.width {
            settings.width = w;
        }
        if let Some(h) = cfg.render.height {
            settings.height = h;
        }
        if let Some(q) = &cfg.render.quality {
            settings.quality = Quality::from_str(q)?;
            settings.samples = settings.quality.samples();
        }
        if let Some(s) = cfg.render.samples {
            settings.samples = s;
        }
        if let Some(seed) = cfg.render.seed {
            settings.seed = seed;
        }
        if let Some(t) = cfg.render.threads {
            settings.threads = t;
        }
        if let Some(t) = cfg.render.tile_size {
            settings.tile_size = t;
        }
        if let Some(m) = cfg.render.memory_limit_mb {
            settings.memory_limit_mb = m;
        }
        if output.is_none() {
            output = cfg.output.directory.clone().map(PathBuf::from);
        }
        if let Some(f) = &cfg.output.format {
            format = ImageFormat::parse(f)?;
        }
        if let Some(q) = cfg.output.jpeg_quality {
            jpeg_quality = q;
        }
        if let Some(o) = cfg.output.overwrite {
            overwrite = overwrite || o;
        }
        if let Some(p) = &cfg.color.palette {
            settings.palette = p.clone();
        }
        if let Some(v) = cfg.color.exposure {
            settings.exposure = v;
        }
        if let Some(v) = cfg.color.contrast {
            settings.contrast = v;
        }
        if let Some(v) = cfg.color.saturation {
            settings.saturation = v;
        }
        if let Some(t) = &cfg.color.tone_mapping {
            settings.tone_mapping = ToneMapping::from_str(t)?;
        }
        if let Some(c) = &cfg.composition.copy_space {
            settings.copy_space = CopySpace::from_str(c)?;
        }
        if let Some(r) = cfg.composition.copy_space_ratio {
            settings.copy_space_ratio = r;
        }
        if let Some(b) = cfg.postprocessing.bloom_strength {
            settings.bloom_strength = b;
        }
        if let Some(v) = cfg.postprocessing.vignette {
            settings.vignette = v;
        }
    }

    if let Some(res) = &args.resolution {
        let (w, h) = parse_resolution(res)?;
        settings.width = w;
        settings.height = h;
    }
    if let Some(w) = args.width {
        settings.width = w;
    }
    if let Some(h) = args.height {
        settings.height = h;
    }
    if let Some(q) = &args.quality {
        settings.quality = Quality::from_str(q)?;
        settings.samples = settings.quality.samples();
    }
    if let Some(s) = args.samples {
        settings.samples = s;
    }
    if let Some(seed) = args.seed {
        settings.seed = seed;
    }
    if let Some(p) = &args.palette {
        settings.palette = p.clone();
    }
    if let Some(f) = &args.format {
        format = ImageFormat::parse(f)?;
    }
    if let Some(q) = args.jpeg_quality {
        jpeg_quality = q;
    }
    if let Some(t) = args.threads {
        settings.threads = t;
    }
    if let Some(t) = args.tile_size {
        settings.tile_size = t;
    }
    if let Some(m) = args.memory_limit_mb {
        settings.memory_limit_mb = m;
    }
    if let Some(v) = args.exposure {
        settings.exposure = v;
    }
    if let Some(v) = args.contrast {
        settings.contrast = v;
    }
    if let Some(v) = args.saturation {
        settings.saturation = v;
    }
    if let Some(v) = args.bloom {
        settings.bloom_strength = v;
    }
    if let Some(v) = args.vignette {
        settings.vignette = v;
    }
    if let Some(t) = &args.tone_mapping {
        settings.tone_mapping = ToneMapping::from_str(t)?;
    }
    if let Some(c) = &args.copy_space {
        settings.copy_space = CopySpace::from_str(c)?;
    }
    if let Some(r) = args.copy_space_ratio {
        settings.copy_space_ratio = r;
    }
    settings.quiet = args.quiet;
    settings.validate()?;

    let design =
        design.ok_or_else(|| anyhow::anyhow!("--design is required (see `prismforge list`)"))?;
    let output = output.unwrap_or_else(|| PathBuf::from("output"));
    Ok((design, settings, output, format, jpeg_quality, overwrite))
}

fn output_path(output: &Path, design: &str, seed: u64, format: ImageFormat) -> PathBuf {
    let looks_like_file = output.extension().is_some_and(|e| {
        let e = e.to_string_lossy().to_ascii_lowercase();
        e == "jpg" || e == "jpeg" || e == "png"
    });
    if looks_like_file {
        output.to_path_buf()
    } else {
        output.join(format!("{design}_{seed}.{}", format.extension()))
    }
}

fn render(args: RenderArgs) -> Result<()> {
    let (design, settings, output, format, jpeg_quality, overwrite) = resolve_settings(&args)?;
    let path = output_path(&output, &design, settings.seed, format);
    if args.dry_run {
        println!("design:     {design}");
        println!("resolution: {}x{}", settings.width, settings.height);
        println!("seed:       {}", settings.seed);
        println!("samples:    {}", settings.samples);
        println!("output:     {}", path.display());
        println!(
            "est. memory:{} MiB",
            settings.estimated_memory_bytes() / (1024 * 1024)
        );
        return Ok(());
    }

    println!("PrismForge {} - {design}", env!("CARGO_PKG_VERSION"));
    println!(
        "Resolution {}x{} | seed {} | samples {} | format {}",
        settings.width,
        settings.height,
        settings.seed,
        settings.samples,
        format.extension()
    );
    let started = Instant::now();
    let (fb, info) = render_design(&design, settings.clone())?;
    let render_ms = started.elapsed().as_millis();
    let report = quality::validate(&fb);
    let bytes = export::save_image(&fb, &path, format, jpeg_quality, overwrite)?;
    let checksum = export::file_checksum(&path)?;
    let palette_id = if settings.palette.is_empty() {
        info.default_palette.to_string()
    } else if settings.palette.contains('#') {
        "custom".to_string()
    } else {
        settings.palette.clone()
    };
    let manifest = export::build_manifest(export::ManifestInput {
        info: &info,
        settings: &settings,
        palette_id: &palette_id,
        output: &path,
        format,
        quality: report.clone(),
        render_ms,
        file_bytes: bytes,
        checksum: checksum.clone(),
    });
    let manifest_path = path.with_extension("manifest.json");
    export::write_manifest(&manifest_path, &manifest)?;
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let metadata_path = path.with_extension("metadata.csv");
    export::write_metadata_csv(&metadata_path, &info, &filename)?;

    println!("Rendered in {render_ms} ms");
    println!("Technical score: {}/100", report.score);
    for warning in &report.warnings {
        println!("Warning: {warning}");
    }
    println!("Saved {} ({bytes} bytes)", path.display());
    println!("Manifest: {}", manifest_path.display());
    println!("Metadata: {}", metadata_path.display());
    println!("BLAKE3:   {}", &checksum[..16]);
    Ok(())
}

fn preview(
    category: Option<&str>,
    output: &Path,
    resolution: &str,
    seed: u64,
    overwrite: bool,
) -> Result<()> {
    let (w, h) = parse_resolution(resolution)?;
    let infos: Vec<_> = generator_infos()
        .into_iter()
        .filter(|i| category.is_none_or(|c| i.category == c))
        .collect();
    if infos.is_empty() {
        bail!("no generators match category '{}'", category.unwrap_or(""));
    }
    std::fs::create_dir_all(output)?;
    let mut thumbs = Vec::new();
    for info in &infos {
        let settings = RenderSettings {
            width: w,
            height: h,
            seed,
            quality: Quality::Standard,
            samples: Quality::Standard.samples(),
            quiet: true,
            ..RenderSettings::default()
        };
        let started = Instant::now();
        let (fb, _) = render_design(info.id, settings)?;
        let path = output.join(format!("{}_{seed}.jpg", info.id));
        let bytes = export::save_image(&fb, &path, ImageFormat::Jpeg, 92, overwrite)?;
        let report = quality::validate(&fb);
        println!(
            "{}: {} ms, {bytes} bytes, score {}/100 -> {}",
            info.id,
            started.elapsed().as_millis(),
            report.score,
            path.display()
        );
        thumbs.push(export::to_rgb_image(&fb));
    }

    // Contact sheet: grid of thumbnails on a dark background.
    let cols = 3u32.min(thumbs.len() as u32).max(1);
    let rows = (thumbs.len() as u32).div_ceil(cols);
    let thumb_w = 480u32;
    let thumb_h = (thumb_w * h / w.max(1)).max(1);
    let gap = 16u32;
    let sheet_w = cols * thumb_w + (cols + 1) * gap;
    let sheet_h = rows * thumb_h + (rows + 1) * gap;
    let mut sheet = image::RgbImage::from_pixel(sheet_w, sheet_h, image::Rgb([18, 18, 22]));
    for (i, thumb) in thumbs.iter().enumerate() {
        let resized = image::imageops::resize(
            thumb,
            thumb_w,
            thumb_h,
            image::imageops::FilterType::Triangle,
        );
        let x = gap + (i as u32 % cols) * (thumb_w + gap);
        let y = gap + (i as u32 / cols) * (thumb_h + gap);
        image::imageops::replace(&mut sheet, &resized, i64::from(x), i64::from(y));
    }
    let sheet_path = output.join("contact-sheet.jpg");
    let mut buf = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
    image::ImageEncoder::write_image(
        encoder,
        sheet.as_raw(),
        sheet_w,
        sheet_h,
        image::ExtendedColorType::Rgb8,
    )?;
    if sheet_path.exists() && !overwrite {
        bail!("{} already exists (pass --overwrite)", sheet_path.display());
    }
    std::fs::write(&sheet_path, buf)?;
    println!("Contact sheet: {}", sheet_path.display());
    Ok(())
}

fn benchmark(design: &str, resolution: &str, seed: u64) -> Result<()> {
    let (w, h) = parse_resolution(resolution)?;
    let settings = RenderSettings {
        width: w,
        height: h,
        seed,
        quiet: true,
        ..RenderSettings::default()
    };
    let started = Instant::now();
    let (fb, info) = render_design(design, settings)?;
    let elapsed = started.elapsed();
    let megapixels = f64::from(w) * f64::from(h) / 1_000_000.0;
    println!(
        "{} at {w}x{h}: {:.2} s ({:.2} MP/s), mean luminance {:.3}",
        info.id,
        elapsed.as_secs_f64(),
        megapixels / elapsed.as_secs_f64().max(f64::EPSILON),
        quality::validate(&fb).mean_luminance
    );
    Ok(())
}
