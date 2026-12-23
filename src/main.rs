//! PrismForge command-line interface.

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use prismforge::catalog::{find_design, generator_infos, render_design};
use prismforge::color::PALETTES;
use prismforge::config;
use prismforge::engine::{
    CopySpace, Profile, Quality, RenderSettings, ToneMapping, parse_resolution,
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
    long_about = "Creates original high-resolution artwork from PrismScript \
                  programs. The 100 designs are editable examples under \
                  examples/generators/; no image models, no external assets, \
                  works offline."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Type-check a PrismScript .pf program
    Check { file: PathBuf },
    /// Compile a PrismScript .pf program to .pfc bytecode
    /// (v4 by default; --format v3 for the legacy format)
    Compile {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Optimization level 0-3
        #[arg(short = 'O', long, default_value_t = 2)]
        opt_level: u8,
        /// Bytecode format: v4 (default) or v3
        #[arg(long, default_value = "v4")]
        format: String,
    },
    /// Convert .pfc bytecode between formats (v3 <-> v4)
    Convert {
        file: PathBuf,
        /// Target format: v4 or v3
        #[arg(long)]
        to: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Compile and render a PrismScript .pf program
    Run {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
        /// Parameter override, e.g. --param scale=6.0
        #[arg(long = "param")]
        params: Vec<String>,
        /// Execution backend: cpu, gpu, jit (native code; trusted local programs only) or auto
        #[arg(long, default_value = "cpu")]
        backend: String,
        /// Render one animation frame (time = frame / fps)
        #[arg(long)]
        frame: Option<u32>,
        /// Render a frame range START..END (half-open) as a
        /// sequence; pattern from -o or export_sequence
        #[arg(long)]
        frames: Option<String>,
    },
    /// Export an animation as a looping MP4 (H.264 via external
    /// ffmpeg; frames 0..N encoded, frame N only loop-checked)
    #[command(visible_alias = "export_video")]
    ExportVideo {
        file: PathBuf,
        /// Output MP4 (default: <input-stem>.mp4 beside the input)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Frames per second (default: declared animation fps, else 30)
        #[arg(long)]
        fps: Option<f32>,
        /// Frames to encode, 0..N (default: declared animation
        /// frames; required when the scene declares no animation)
        #[arg(long, conflicts_with = "duration")]
        frames: Option<u32>,
        /// Loop duration in seconds; frames = round(duration * fps)
        #[arg(long)]
        duration: Option<f64>,
        /// Resolution WxH or preset; width and height must be
        /// even (yuv420p chroma subsampling)
        #[arg(long)]
        resolution: Option<String>,
        /// x264 quality 0..=51, lower is better
        #[arg(long, default_value_t = 18)]
        crf: u8,
        /// x264 preset: ultrafast..placebo
        #[arg(long, default_value = "medium")]
        preset: String,
        /// Execution backend: cpu, gpu, jit (native code; trusted local programs only) or auto
        #[arg(long, default_value = "cpu")]
        backend: String,
        /// Parameter override, e.g. --param scale=6.0
        #[arg(long = "param")]
        params: Vec<String>,
        /// Path to ffmpeg (default: $PRISMFORGE_FFMPEG, else PATH)
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
        /// Also write frame-{frame:04}.png for every encoded
        /// frame into this directory (extra PNG encode per frame)
        #[arg(long)]
        keep_frames: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
    },
    /// Print typed IR for a PrismScript .pf program
    Ir {
        file: PathBuf,
        #[arg(long)]
        optimized: bool,
        /// Optimization level 0-3 (with --optimized)
        #[arg(short = 'O', long, default_value_t = 2)]
        opt_level: u8,
    },
    /// Per-pass optimizer statistics for a .pf program
    OptimizeReport {
        file: PathBuf,
        /// Optimization level 0-3
        #[arg(short = 'O', long, default_value_t = 2)]
        opt_level: u8,
    },
    /// Print lexer tokens
    Tokens { file: PathBuf },
    /// Print parsed AST
    Ast { file: PathBuf },
    /// Disassemble .pfc bytecode
    Disassemble { file: PathBuf },
    /// Inspect a .pf/.pfc program (layers, params, effects)
    Inspect { file: PathBuf },
    /// Print parameter reflection as JSON
    Params { file: PathBuf },
    /// Explain a diagnostic error code
    Explain { code: String },
    /// Format a .pf file (prints, or --write in place)
    Fmt {
        file: PathBuf,
        #[arg(long)]
        write: bool,
    },
    /// Lint a .pf file
    Lint { file: PathBuf },
    /// Pixel debugger: registers at one pixel
    Debug {
        file: PathBuf,
        #[arg(long, default_value = "640,360")]
        pixel: String,
    },
    /// Profile compile and render stages
    Profile { file: PathBuf },
    /// Benchmark the PrismScript corpus (stage medians + p95, JSON)
    Bench {
        /// Directory holding the corpus example .pf files
        #[arg(long, default_value = "examples")]
        examples_dir: PathBuf,
        /// Render resolution for the corpus, e.g. 320x180
        #[arg(long, default_value = "320x180")]
        resolution: String,
        /// Timed iterations per stage (after warmup)
        #[arg(long, default_value_t = 7)]
        iterations: usize,
        /// Warmup iterations per stage
        #[arg(long, default_value_t = 2)]
        warmup: usize,
        /// Optimization level 0-3
        #[arg(short = 'O', long, default_value_t = 2)]
        opt_level: u8,
        /// Rayon worker threads (default: all cores)
        #[arg(long)]
        threads: Option<usize>,
        /// Comma-separated corpus entries (default: whole corpus)
        #[arg(long)]
        only: Option<String>,
        /// Print the machine-readable JSON report instead of a table
        #[arg(long)]
        json: bool,
        /// Also write the JSON report to this file
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Emit WGSL compute shader for a .pf program
    EmitWgsl { file: PathBuf },
    /// Print the backend capability matrix (cpu/gpu/jit)
    Capabilities,
    /// Watch a .pf file and re-render preview on save
    Watch {
        file: PathBuf,
        #[arg(long, default_value = "960x540")]
        resolution: String,
        #[arg(long, default_value_t = 250)]
        debounce_ms: u64,
        /// Stop after N renders (for CI smoke tests)
        #[arg(long)]
        max_renders: Option<u32>,
        /// Execution backend: cpu or jit (native code, cached
        /// across saves; trusted local programs only)
        #[arg(long, default_value = "cpu")]
        backend: String,
    },
    /// Create a new PrismScript project
    Init { name: String },
    /// Build all .pf files in the current project (Prism.toml)
    Build,
    /// Remove build outputs of the current project
    Clean,
    /// Package project sources and compiled programs into a zip-less tar listing
    Package,
    /// Parameter sweep: render combinations
    Sweep {
        file: PathBuf,
        #[arg(long = "param")]
        params: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Compile every .pf file in a directory
    CompileDir {
        dir: PathBuf,
        #[arg(short, long, default_value = "output/compiled")]
        output: PathBuf,
    },
    /// Measure cold vs warm (module-cache) rebuild medians for a
    /// multi-module .pf project
    ModuleBench {
        file: PathBuf,
        #[arg(long, default_value_t = 7)]
        iterations: usize,
    },
    /// Measure cold (fresh GPU context+pipeline per render) vs
    /// warm (shared context, cached pipeline) GPU medians
    /// (requires build with --features gpu)
    GpuBench {
        file: PathBuf,
        #[arg(long, default_value_t = 5)]
        iterations: usize,
        #[arg(long, default_value = "320x180")]
        resolution: String,
    },
    /// Run the PrismScript language server over stdio
    Lsp,
    /// Run the MCP (Model Context Protocol) control server: live
    /// agent control of the document/preview/export. Stdio by
    /// default; --http-port serves loopback HTTP with a session
    /// token instead. File tools are confined to the working
    /// directory plus any --root directories.
    Mcp {
        /// Serve MCP over http://127.0.0.1:<port>/mcp (0 = pick a
        /// free port) instead of stdio; prints URL + bearer token
        #[arg(long)]
        http_port: Option<u16>,
        /// Extra allowed root directory for MCP file tools
        /// (repeatable); the working directory is always allowed
        #[arg(long = "root")]
        roots: Vec<PathBuf>,
        /// Open this example/generator id at startup
        #[arg(long)]
        example: Option<String>,
    },
    /// Deterministic mutational fuzzing (lexer/parser/decoder/
    /// verifier/imports); bounded by iterations and seconds
    Fuzz {
        #[arg(long, default_value_t = 20_000)]
        iterations: usize,
        #[arg(long, default_value_t = 120)]
        seconds: u64,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// List generator examples (examples/generators/)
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
    /// Render one generator example by id (examples/generators/)
    Generate {
        /// Design id, e.g. obsidian-gold (see `prismforge list`)
        design: String,
        #[arg(long)]
        resolution: Option<String>,
        #[arg(long)]
        quality: Option<String>,
        #[arg(long)]
        seed: Option<u64>,
        #[arg(long)]
        palette: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        copy_space: Option<String>,
        #[arg(long)]
        format: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        gpu: bool,
    },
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
        /// preview|standard|high|ultra (default preview: 1 sample,
        /// previews of 100 designs stay fast; standard supersamples)
        #[arg(long, default_value = "preview")]
        quality: String,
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
    /// Start the local web GUI gallery (offline, 127.0.0.1)
    Serve {
        #[arg(long, default_value_t = 7878)]
        port: u16,
    },
    /// Batch-render many designs/variations with resume support
    Batch(Box<BatchArgs>),
    /// Deterministically pick and render N designs
    Random {
        #[arg(long, default_value_t = 10)]
        count: usize,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long, default_value_t = 111_222)]
        seed: u64,
        #[arg(long, default_value = "1280x720")]
        resolution: String,
        #[arg(long, default_value = "output/random")]
        output: PathBuf,
        #[arg(long)]
        overwrite: bool,
    },
    /// Resume an interrupted batch from its manifest
    Resume {
        #[arg(long)]
        manifest: PathBuf,
    },
    /// Validate rendered images in a directory
    Validate {
        #[arg(long)]
        input: PathBuf,
    },
    /// Aggregate per-image manifests into one metadata CSV
    Metadata {
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value = "csv")]
        format: String,
    },
    /// Build a contact sheet (and optional HTML gallery) from a directory
    ContactSheet {
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value_t = 5)]
        columns: u32,
        #[arg(long)]
        html: bool,
    },
    /// Report pairwise similarity of images in a directory
    Compare {
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value_t = 0.90)]
        threshold: f32,
    },
    /// Check the installation and report capabilities
    Doctor,
}

#[derive(Args)]
struct BatchArgs {
    /// Render every generator example
    #[arg(long)]
    all: bool,
    /// Only this category
    #[arg(long)]
    category: Option<String>,
    /// Comma-separated design ids
    #[arg(long)]
    designs: Option<String>,
    #[arg(long, default_value_t = 1)]
    variations: u32,
    /// subtle|balanced|creative|experimental (seed distance)
    #[arg(long, default_value = "balanced")]
    variation: String,
    #[arg(long, default_value = "4800x2700")]
    resolution: String,
    #[arg(long, default_value = "high")]
    quality: String,
    #[arg(long, default_value_t = 82_931)]
    seed: u64,
    #[arg(long)]
    palette: Option<String>,
    #[arg(long)]
    profile: Option<String>,
    #[arg(long)]
    copy_space: Option<String>,
    #[arg(long, default_value = "jpg")]
    format: String,
    #[arg(long, default_value_t = 97)]
    jpeg_quality: u8,
    #[arg(long, default_value = "output/batch")]
    output: PathBuf,
    #[arg(long)]
    reject_similar: bool,
    #[arg(long, default_value_t = 0.94)]
    similarity_threshold: f32,
    #[arg(long)]
    overwrite: bool,
}

#[derive(Args)]
struct RenderArgs {
    /// PrismScript .pf source or .pfc bytecode file
    file: Option<PathBuf>,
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
    /// Render on GPU (requires build with --features gpu)
    #[arg(long)]
    gpu: bool,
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
        Command::Generate {
            design,
            resolution,
            quality,
            seed,
            palette,
            profile,
            copy_space,
            format,
            output,
            overwrite,
            gpu,
        } => render(RenderArgs {
            file: None,
            design: Some(design),
            config: None,
            resolution,
            width: None,
            height: None,
            quality,
            samples: None,
            seed,
            palette,
            format,
            jpeg_quality: None,
            output,
            threads: None,
            tile_size: None,
            memory_limit_mb: None,
            exposure: None,
            contrast: None,
            saturation: None,
            bloom: None,
            vignette: None,
            tone_mapping: None,
            copy_space,
            copy_space_ratio: None,
            profile,
            overwrite,
            quiet: false,
            dry_run: false,
            gpu,
        }),
        Command::Preview {
            category,
            output,
            resolution,
            seed,
            quality,
            overwrite,
        } => preview(
            category.as_deref(),
            &output,
            &resolution,
            seed,
            &quality,
            overwrite,
        ),
        Command::Benchmark {
            design,
            resolution,
            seed,
        } => benchmark(&design, &resolution, seed),
        Command::Check { file } => script_check(&file),
        Command::Compile {
            file,
            output,
            opt_level,
            format,
        } => script_compile(&file, output.as_deref(), opt_level, &format),
        Command::Convert { file, to, output } => script_convert(&file, &to, output.as_deref()),
        Command::Run {
            file,
            output,
            overwrite,
            params,
            backend,
            frame,
            frames,
        } => script_run_backend(
            &file,
            output.as_deref(),
            overwrite,
            &params,
            &backend,
            frame,
            frames.as_deref(),
        ),
        Command::ExportVideo {
            file,
            output,
            fps,
            frames,
            duration,
            resolution,
            crf,
            preset,
            backend,
            params,
            ffmpeg,
            keep_frames,
            overwrite,
        } => script_export_video(
            &file,
            output.as_deref(),
            fps,
            frames,
            duration,
            resolution.as_deref(),
            crf,
            &preset,
            &backend,
            &params,
            ffmpeg.as_deref(),
            keep_frames.as_deref(),
            overwrite,
        ),
        Command::Ir {
            file,
            optimized,
            opt_level,
        } => script_ir(&file, optimized, opt_level),
        Command::OptimizeReport { file, opt_level } => script_optimize_report(&file, opt_level),
        Command::Tokens { file } => script_tokens(&file),
        Command::Ast { file } => script_ast(&file),
        Command::Disassemble { file } => script_disassemble(&file),
        Command::Inspect { file } => script_inspect(&file),
        Command::Params { file } => script_params(&file),
        Command::Explain { code } => script_explain(&code),
        Command::Fmt { file, write } => script_fmt(&file, write),
        Command::Lint { file } => script_lint(&file),
        Command::Debug { file, pixel } => script_debug(&file, &pixel),
        Command::Profile { file } => script_profile(&file),
        Command::Bench {
            examples_dir,
            resolution,
            iterations,
            warmup,
            opt_level,
            threads,
            only,
            json,
            output,
        } => script_bench(
            &examples_dir,
            &resolution,
            iterations,
            warmup,
            opt_level,
            threads,
            only.as_deref(),
            json,
            output.as_deref(),
        ),
        Command::EmitWgsl { file } => script_emit_wgsl(&file),
        Command::Capabilities => {
            println!(
                "{:<46} {:<10} {:<24} jit",
                "feature", "cpu (VM)", "gpu (WGSL)"
            );
            for (feature, vm, gpu, jit) in prismforge::script::backend_capabilities() {
                println!("{feature:<46} {vm:<10} {gpu:<24} {jit}");
            }
            Ok(())
        }
        Command::Watch {
            file,
            resolution,
            debounce_ms,
            max_renders,
            backend,
        } => script_watch(&file, &resolution, debounce_ms, max_renders, &backend),
        Command::Init { name } => script_init(&name),
        Command::Build => script_build(),
        Command::Clean => script_clean(),
        Command::Package => script_package(),
        Command::Sweep {
            file,
            params,
            dry_run,
        } => script_sweep(&file, &params, dry_run),
        Command::CompileDir { dir, output } => script_compile_dir(&dir, &output),
        Command::ModuleBench { file, iterations } => script_module_bench(&file, iterations),
        Command::GpuBench {
            file,
            iterations,
            resolution,
        } => script_gpu_bench(&file, iterations, &resolution),
        Command::Lsp => prismforge::lsp::serve_lsp(),
        Command::Mcp {
            http_port,
            roots,
            example,
        } => serve_mcp(http_port, &roots, example.as_deref()),
        Command::Fuzz {
            iterations,
            seconds,
            seed,
        } => {
            let started = Instant::now();
            let report = prismforge::fuzz::run_fuzz(
                iterations,
                std::time::Duration::from_secs(seconds.max(1)),
                seed,
            )?;
            println!(
                "{}",
                report.to_json(seed, started.elapsed().as_secs_f64() * 1000.0)
            );
            if report.total() == 0 {
                anyhow::bail!("fuzz executed zero iterations");
            }
            Ok(())
        }
        Command::Serve { port } => prismforge::serve::serve(port),
        Command::Batch(args) => batch_command(*args),
        Command::Random {
            count,
            profile,
            seed,
            resolution,
            output,
            overwrite,
        } => random_command(count, profile, seed, &resolution, output, overwrite),
        Command::Resume { manifest } => resume_command(&manifest),
        Command::Validate { input } => validate_command(&input),
        Command::Metadata { input, format } => metadata_command(&input, &format),
        Command::ContactSheet {
            input,
            columns,
            html,
        } => contact_sheet_command(&input, columns, html),
        Command::Compare { input, threshold } => compare_command(&input, threshold),
        Command::Doctor => doctor(),
    }
}

fn serve_mcp(http_port: Option<u16>, roots: &[PathBuf], example: Option<&str>) -> Result<()> {
    let handle = prismforge::mcp::ControlHandle::new(roots);
    if let Some(example) = example {
        let result = handle
            .call_tool("open_example", &serde_json::json!({ "name": example }))
            .map_err(|message| anyhow::anyhow!(message))?;
        if result["isError"] == true {
            bail!("opening example '{example}' failed: {result}");
        }
    }
    match http_port {
        None => prismforge::mcp::serve_stdio(&handle),
        Some(port) => {
            handle.set_transport("http (headless)");
            let (port, token) = handle
                .start_http(port)
                .map_err(|message| anyhow::anyhow!(message))?;
            println!("PrismForge MCP server (headless core, live document control)");
            println!("  url:   http://127.0.0.1:{port}/mcp");
            println!("  token: {token}");
            println!("  auth:  Authorization: Bearer {token}");
            println!("Loopback only. Ctrl+C to stop.");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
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
        bail!(
            "no generator examples in category '{}'",
            category.unwrap_or("")
        );
    }
    println!("\n{shown} generator example(s) in examples/generators/.");
    Ok(())
}

fn info(design: &str) -> Result<()> {
    let found = find_design(design)?;
    let info = &found.info;
    println!("{} ({})", info.name, info.id);
    println!("Category:        {}", info.category);
    println!("Default palette: {}", info.default_palette);
    println!("Title:           {}", info.title);
    println!("Description:     {}", info.description);
    println!("Keywords:        {}", info.keywords.join(", "));
    println!("Source:          {}", info.source);
    println!(
        "Example:         examples/generators/{}/{}.pf",
        info.category, info.id
    );
    Ok(())
}

fn doctor() -> Result<()> {
    println!("PrismForge {}", env!("CARGO_PKG_VERSION"));
    println!("Generator examples: {}", generator_infos().len());
    println!("Palettes:        {}", PALETTES.len());
    println!(
        "CPU threads:     {}",
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    );
    println!("Backend:         cpu (GPU arrives in a later phase)");
    println!("Formats:         jpg, png");
    println!("{}", prismforge::video::ffmpeg_status_line());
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
    if let Some(file) = &args.file {
        return script_run(file, None, args.overwrite);
    }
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
    let (fb, info) = if args.gpu {
        #[cfg(feature = "gpu")]
        {
            let info = find_design(&design)?.info;
            (prismforge::gpu::render_gpu(&design, &settings)?, info)
        }
        #[cfg(not(feature = "gpu"))]
        {
            anyhow::bail!("GPU support not compiled in; rebuild with --features gpu")
        }
    } else {
        render_design(&design, settings.clone())?
    };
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
    quality: &str,
    overwrite: bool,
) -> Result<()> {
    let (w, h) = parse_resolution(resolution)?;
    let quality: Quality = quality.parse()?;
    let infos: Vec<_> = generator_infos()
        .into_iter()
        .filter(|i| category.is_none_or(|c| i.category == c))
        .collect();
    if infos.is_empty() {
        bail!(
            "no generator examples match category '{}'",
            category.unwrap_or("")
        );
    }
    std::fs::create_dir_all(output)?;
    let mut thumbs = Vec::new();
    for info in &infos {
        let settings = RenderSettings {
            width: w,
            height: h,
            seed,
            quality,
            samples: quality.samples(),
            quiet: true,
            ..RenderSettings::default()
        };
        let started = Instant::now();
        let (fb, _) = render_design(&info.id, settings)?;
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

// ---------------------------------------------------------------------------
// Phase 3: commercial workflow commands
// ---------------------------------------------------------------------------

fn batch_settings(
    resolution: &str,
    quality: &str,
    seed: u64,
    palette: Option<String>,
    profile: Option<String>,
    copy_space: Option<String>,
) -> Result<RenderSettings> {
    let (width, height) = parse_resolution(resolution)?;
    let quality = Quality::from_str(quality)?;
    let mut settings = RenderSettings {
        width,
        height,
        seed,
        quality,
        samples: quality.samples(),
        quiet: true,
        ..RenderSettings::default()
    };
    if let Some(spec) = &profile {
        let profile = Profile::from_str(spec)?;
        let params = profile.params();
        settings.profile = Some(profile);
        settings.saturation = params.saturation;
        settings.contrast = params.contrast;
        settings.exposure = params.exposure;
        settings.bloom_strength = params.bloom_strength;
        settings.vignette = params.vignette;
        if let Some(cs) = params.copy_space {
            settings.copy_space = cs;
        }
    }
    if let Some(palette) = palette {
        settings.palette = palette;
    }
    if let Some(cs) = copy_space {
        settings.copy_space = CopySpace::from_str(&cs)?;
    }
    settings.validate()?;
    Ok(settings)
}

fn run_and_report(
    mut manifest: prismforge::batch::BatchManifest,
    options: prismforge::batch::BatchOptions,
) -> Result<()> {
    println!(
        "PrismForge batch: {} item(s), {}x{}, output {}",
        manifest.items.len(),
        manifest.settings.width,
        manifest.settings.height,
        options.output_directory.display()
    );
    let started = Instant::now();
    let report = prismforge::batch::run_batch(&mut manifest, &options)?;
    println!("--------------------------------------------------------");
    println!("Succeeded: {}", report.succeeded);
    println!("Skipped (verified): {}", report.skipped);
    println!("Flagged similar: {}", report.flagged);
    println!("Failed: {}", report.failed);
    println!("Total time: {:.1} s", started.elapsed().as_secs_f64());
    println!("Manifest: {}", report.manifest_path.display());
    println!(
        "Metadata: {}",
        options.output_directory.join("metadata.csv").display()
    );
    Ok(())
}

fn batch_command(args: BatchArgs) -> Result<()> {
    let explicit: Vec<String> = args
        .designs
        .as_deref()
        .map(|list| {
            list.split(',')
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !args.all && args.category.is_none() && explicit.is_empty() {
        bail!("choose --all, --category <name> or --designs id1,id2");
    }
    let designs = prismforge::batch::designs_for(args.category.as_deref(), &explicit);
    if designs.is_empty() {
        bail!("no designs match the selection");
    }
    let format = ImageFormat::parse(&args.format)?;
    let settings = batch_settings(
        &args.resolution,
        &args.quality,
        args.seed,
        args.palette,
        args.profile,
        args.copy_space,
    )?;
    let options = prismforge::batch::BatchOptions {
        output_directory: args.output,
        format,
        jpeg_quality: args.jpeg_quality,
        variation_level: args.variation,
        reject_similar: args.reject_similar,
        similarity_threshold: args.similarity_threshold,
        overwrite: args.overwrite,
    };
    let items = prismforge::batch::plan(&designs, args.variations, args.seed, format);
    let manifest = prismforge::batch::new_manifest(settings, items, &options);
    run_and_report(manifest, options)
}

fn random_command(
    count: usize,
    profile: Option<String>,
    seed: u64,
    resolution: &str,
    output: PathBuf,
    overwrite: bool,
) -> Result<()> {
    let infos = generator_infos();
    if infos.is_empty() || count == 0 {
        bail!("count must be at least 1");
    }
    let mut designs = Vec::new();
    for i in 0..count {
        let pick =
            prismforge::noise::derive_seed(seed, &format!("random:{i}")) % infos.len() as u64;
        designs.push(infos[pick as usize].id.to_string());
    }
    let settings = batch_settings(resolution, "standard", seed, None, profile, None)?;
    let options = prismforge::batch::BatchOptions {
        output_directory: output,
        format: ImageFormat::Jpeg,
        jpeg_quality: 95,
        variation_level: "creative".to_string(),
        reject_similar: false,
        similarity_threshold: 0.94,
        overwrite,
    };
    // Distinct seed per pick so repeats become variations, not duplicates.
    let mut items = Vec::new();
    for (i, design) in designs.iter().enumerate() {
        let item_seed = prismforge::noise::derive_seed(seed, &format!("random-seed:{i}"));
        items.push(prismforge::batch::BatchItem {
            design: design.clone(),
            seed: item_seed,
            variation: i as u32,
            output_file: format!("{design}_{item_seed}.jpg"),
            status: "pending".to_string(),
            score: None,
            blake3: None,
            fingerprint: None,
            error: None,
        });
    }
    let manifest = prismforge::batch::new_manifest(settings, items, &options);
    run_and_report(manifest, options)
}

fn resume_command(manifest_path: &Path) -> Result<()> {
    let manifest = prismforge::batch::load_manifest(manifest_path)?;
    let directory = manifest_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let options = prismforge::batch::BatchOptions {
        output_directory: directory,
        format: ImageFormat::parse(&manifest.format)?,
        jpeg_quality: manifest.jpeg_quality,
        variation_level: manifest.variation_level.clone(),
        reject_similar: manifest.reject_similar,
        similarity_threshold: manifest.similarity_threshold,
        overwrite: false,
    };
    run_and_report(manifest, options)
}

fn image_files(input: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if input.is_file() {
        files.push(input.to_path_buf());
        return Ok(files);
    }
    for entry in
        std::fs::read_dir(input).map_err(|e| anyhow::anyhow!("reading {}: {e}", input.display()))?
    {
        let path = entry?.path();
        if path.is_file() {
            if let Some(ext) = path.extension() {
                let ext = ext.to_string_lossy().to_ascii_lowercase();
                if ext == "jpg" || ext == "jpeg" || ext == "png" {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    Ok(files)
}

fn decode_framebuffer(path: &Path) -> Result<prismforge::Framebuffer> {
    let img = image::open(path)
        .map_err(|e| anyhow::anyhow!("decoding {}: {e}", path.display()))?
        .to_rgb8();
    let mut fb = prismforge::Framebuffer::new(img.width(), img.height());
    for (i, pixel) in img.pixels().enumerate() {
        fb.pixels[i] = prismforge::color::LinearRgb::new(
            prismforge::color::srgb_to_linear(f32::from(pixel[0]) / 255.0),
            prismforge::color::srgb_to_linear(f32::from(pixel[1]) / 255.0),
            prismforge::color::srgb_to_linear(f32::from(pixel[2]) / 255.0),
        );
    }
    Ok(fb)
}

fn validate_command(input: &Path) -> Result<()> {
    let files = image_files(input)?;
    if files.is_empty() {
        bail!("no jpg/png images in {}", input.display());
    }
    let mut problems = 0;
    for path in &files {
        match decode_framebuffer(path) {
            Ok(fb) => {
                let report = quality::validate(&fb);
                println!(
                    "{}: {}x{}, score {}/100, mean luminance {:.3}{}",
                    path.display(),
                    fb.width,
                    fb.height,
                    report.score,
                    report.mean_luminance,
                    if report.warnings.is_empty() {
                        String::new()
                    } else {
                        format!(", warnings: {}", report.warnings.join("; "))
                    }
                );
                if report.score < 60 {
                    problems += 1;
                }
            }
            Err(error) => {
                println!("{}: INVALID ({error:#})", path.display());
                problems += 1;
            }
        }
    }
    println!("Validated {} image(s), {problems} problem(s)", files.len());
    Ok(())
}

fn metadata_command(input: &Path, format: &str) -> Result<()> {
    if format != "csv" {
        bail!("only --format csv is supported");
    }
    let mut rows = vec![
        "Filename,Title,Description,Keywords,Categories,Editorial,\
         Mature content,Illustration"
            .to_string(),
    ];
    let mut found = 0;
    for entry in
        std::fs::read_dir(input).map_err(|e| anyhow::anyhow!("reading {}: {e}", input.display()))?
    {
        let path = entry?.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !name.ends_with(".manifest.json") {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        let value: serde_json::Value = serde_json::from_str(&text)?;
        let get = |key: &str| {
            value
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let keywords = value
            .get("keywords")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let row = [
            get("output_file"),
            get("title"),
            get("description").replace('\n', " "),
            keywords,
            "Abstract, Backgrounds/Textures".to_string(),
            "No".to_string(),
            "No".to_string(),
            "Yes".to_string(),
        ];
        rows.push(
            row.iter()
                .map(|field| {
                    if field.contains([',', '"', '\n']) {
                        format!("\"{}\"", field.replace('"', "\"\""))
                    } else {
                        field.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(","),
        );
        found += 1;
    }
    if found == 0 {
        bail!("no *.manifest.json files in {}", input.display());
    }
    let output = input.join("metadata.csv");
    std::fs::write(&output, rows.join("\n") + "\n")?;
    println!("Wrote {found} row(s) to {}", output.display());
    Ok(())
}

fn contact_sheet_command(input: &Path, columns: u32, html: bool) -> Result<()> {
    let files = image_files(input)?;
    if files.is_empty() {
        bail!("no jpg/png images in {}", input.display());
    }
    let cols = columns.max(1).min(files.len() as u32);
    let rows = (files.len() as u32).div_ceil(cols);
    let thumb_w = 420u32;
    let thumb_h = 236u32;
    let gap = 14u32;
    let sheet_w = cols * thumb_w + (cols + 1) * gap;
    let sheet_h = rows * thumb_h + (rows + 1) * gap;
    let mut sheet = image::RgbImage::from_pixel(sheet_w, sheet_h, image::Rgb([18, 18, 22]));
    for (i, path) in files.iter().enumerate() {
        let img = image::open(path)
            .map_err(|e| anyhow::anyhow!("decoding {}: {e}", path.display()))?
            .to_rgb8();
        let resized = image::imageops::resize(
            &img,
            thumb_w,
            thumb_h,
            image::imageops::FilterType::Triangle,
        );
        let x = gap + (i as u32 % cols) * (thumb_w + gap);
        let y = gap + (i as u32 / cols) * (thumb_h + gap);
        image::imageops::replace(&mut sheet, &resized, i64::from(x), i64::from(y));
    }
    let sheet_path = input.join("contact-sheet.jpg");
    let mut buf = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
    image::ImageEncoder::write_image(
        encoder,
        sheet.as_raw(),
        sheet_w,
        sheet_h,
        image::ExtendedColorType::Rgb8,
    )?;
    std::fs::write(&sheet_path, buf)?;
    println!(
        "Contact sheet: {} ({} images, {cols} columns)",
        sheet_path.display(),
        files.len()
    );
    if html {
        let mut page = String::from(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
             <title>PrismForge gallery</title><style>\
             body{background:#101014;color:#eee;font-family:sans-serif}\
             .grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(320px,1fr));gap:16px}\
             figure{margin:0}img{width:100%;border-radius:8px}\
             figcaption{font-size:13px;opacity:.8;padding:6px 2px}\
             input{width:100%;padding:10px;margin:16px 0;border-radius:8px;border:1px solid #333;\
             background:#1a1a20;color:#eee}</style></head><body>\
             <h1>PrismForge gallery</h1>\
             <input id=\"q\" placeholder=\"Search filename...\" oninput=\"\
             document.querySelectorAll('figure').forEach(f=>f.style.display=\
             f.textContent.toLowerCase().includes(this.value.toLowerCase())?'':'none')\">\
             <div class=\"grid\">",
        );
        for path in &files {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            page.push_str(&format!(
                "<figure><a href=\"{name}\"><img src=\"{name}\" loading=\"lazy\"></a>\
                 <figcaption>{name}</figcaption></figure>"
            ));
        }
        page.push_str("</div></body></html>");
        let gallery = input.join("gallery.html");
        std::fs::write(&gallery, page)?;
        println!("HTML gallery: {}", gallery.display());
    }
    Ok(())
}

fn compare_command(input: &Path, threshold: f32) -> Result<()> {
    let files = image_files(input)?;
    if files.len() < 2 {
        bail!("need at least two images to compare");
    }
    let mut prints = Vec::new();
    for path in &files {
        let fb = decode_framebuffer(path)?;
        prints.push((path.clone(), prismforge::similarity::fingerprint(&fb)));
    }
    let mut flagged = 0;
    for i in 0..prints.len() {
        for j in (i + 1)..prints.len() {
            let score = prismforge::similarity::similarity(&prints[i].1, &prints[j].1);
            if score >= threshold {
                flagged += 1;
                println!(
                    "similar {score:.3}: {} <-> {}",
                    prints[i].0.display(),
                    prints[j].0.display()
                );
            }
        }
    }
    println!(
        "Compared {} image(s); {flagged} pair(s) at or above {threshold:.2}",
        files.len()
    );
    Ok(())
}

/// Legacy flattening loader (bench corpus): imports stripped,
/// declarations concatenated. Real compilation goes through the
/// module graph (`compile_script`).
pub fn load_script_source(file: &std::path::Path) -> Result<String> {
    prismforge::compiler::modules::flatten_source(file)
}

/// Process-wide bounded module cache, shared by watch/build/
/// compile-dir/sweep so unchanged modules are not re-parsed.
/// Disable with PRISMFORGE_NO_MODULE_CACHE=1.
fn compile_script(
    file: &std::path::Path,
    overrides: &std::collections::HashMap<String, String>,
) -> Result<prismforge::script::Program> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<prismforge::compiler::ModuleCache>> = OnceLock::new();
    if std::env::var_os("PRISMFORGE_NO_MODULE_CACHE").is_some() {
        return prismforge::compiler::modules::compile_file(file, overrides, None);
    }
    let cache = CACHE.get_or_init(|| Mutex::new(prismforge::compiler::ModuleCache::default()));
    let mut guard = cache.lock().expect("module cache mutex");
    prismforge::compiler::modules::compile_file(file, overrides, Some(&mut guard))
}

fn script_module_bench(file: &std::path::Path, iterations: usize) -> Result<()> {
    let iterations = iterations.max(1);
    let overrides = std::collections::HashMap::new();
    let median = |mut samples: Vec<f64>| -> f64 {
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        samples[samples.len() / 2]
    };
    // Cold: fresh cache every iteration (parse every module).
    let mut cold = Vec::new();
    let mut modules = 0usize;
    for _ in 0..iterations {
        let mut cache = prismforge::compiler::ModuleCache::default();
        let started = Instant::now();
        let (_, stats) = prismforge::compiler::modules::compile_file_with_stats(
            file,
            &overrides,
            Some(&mut cache),
        )?;
        cold.push(started.elapsed().as_secs_f64() * 1000.0);
        modules = stats.modules.len();
    }
    // Warm: one cache, first compile primes it (not timed).
    let mut cache = prismforge::compiler::ModuleCache::default();
    prismforge::compiler::modules::compile_file(file, &overrides, Some(&mut cache))?;
    let mut warm = Vec::new();
    let mut last_stats = None;
    for _ in 0..iterations {
        let started = Instant::now();
        let (_, stats) = prismforge::compiler::modules::compile_file_with_stats(
            file,
            &overrides,
            Some(&mut cache),
        )?;
        warm.push(started.elapsed().as_secs_f64() * 1000.0);
        last_stats = Some(stats);
    }
    let (cold_ms, warm_ms) = (median(cold), median(warm));
    let stats = last_stats.expect("at least one iteration");
    println!(
        "{{\"file\": {:?}, \"modules\": {modules}, \"iterations\": {iterations},          \"cold_median_ms\": {cold_ms:.3}, \"warm_median_ms\": {warm_ms:.3},          \"warm_speedup\": {:.2}, \"cache_hits\": {}, \"cache_misses\": {}}}",
        file.display().to_string(),
        cold_ms / warm_ms.max(1e-9),
        stats.cache_hits.len(),
        stats.cache_misses.len()
    );
    Ok(())
}

/// Cold vs warm GPU render medians (V3 P1): cold creates a fresh
/// GpuContext (instance/adapter/device/pipeline) per iteration;
/// warm reuses one context and its pipeline cache. Prints JSON
/// with the counters CI asserts on (warm adapter/device requests
/// unchanged, pipeline hits on every warm render).
fn script_gpu_bench(file: &Path, iterations: usize, resolution: &str) -> Result<()> {
    #[cfg(not(feature = "gpu"))]
    {
        let _ = (file, iterations, resolution);
        bail!("GPU support not compiled in; rebuild with --features gpu");
    }
    #[cfg(feature = "gpu")]
    {
        let iterations = iterations.max(1);
        let (width, height) = parse_resolution(resolution)?;
        let mut program = compile_script(file, &std::collections::HashMap::new())?;
        program.width = width;
        program.height = height;
        let median = |mut samples: Vec<f64>| -> f64 {
            samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            samples[samples.len() / 2]
        };
        let mut cold = Vec::new();
        for _ in 0..iterations {
            let started = Instant::now();
            let context = prismforge::gpu::GpuContext::new_blocking()?;
            let framebuffer = context.render_script_blocking(&program)?;
            std::hint::black_box(framebuffer.pixels.len());
            cold.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        let context = prismforge::gpu::GpuContext::new_blocking()?;
        // Prime context + pipeline cache (not timed).
        context.render_script_blocking(&program)?;
        let before = context.stats();
        let mut warm = Vec::new();
        for _ in 0..iterations {
            let started = Instant::now();
            let framebuffer = context.render_script_blocking(&program)?;
            std::hint::black_box(framebuffer.pixels.len());
            warm.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        let after = context.stats();
        let (cold_ms, warm_ms) = (median(cold), median(warm));
        println!(
            "{{\"file\": {:?}, \"adapter\": {:?}, \"resolution\": \"{width}x{height}\", \
             \"iterations\": {iterations}, \"cold_median_ms\": {cold_ms:.3}, \
             \"warm_median_ms\": {warm_ms:.3}, \"warm_speedup\": {:.2}, \
             \"adapter_requests_before\": {}, \"adapter_requests_after\": {}, \
             \"device_requests_before\": {}, \"device_requests_after\": {}, \
             \"pipeline_hits\": {}, \"pipeline_misses\": {}, \
             \"cache_entries\": {}, \"renders\": {}, \"errors\": {}}}",
            file.display().to_string(),
            context.adapter_label(),
            cold_ms / warm_ms.max(1e-9),
            before.adapter_requests,
            after.adapter_requests,
            before.device_requests,
            after.device_requests,
            after.pipeline_hits - before.pipeline_hits,
            after.pipeline_misses - before.pipeline_misses,
            after.cache_entries,
            after.renders,
            after.errors
        );
        Ok(())
    }
}

fn parse_param_overrides(params: &[String]) -> Result<std::collections::HashMap<String, String>> {
    let mut map = std::collections::HashMap::new();
    for param in params {
        let Some((name, value)) = param.split_once('=') else {
            anyhow::bail!("--param expects name=value, got {param}");
        };
        if map.insert(name.to_string(), value.to_string()).is_some() {
            anyhow::bail!("duplicate --param for '{name}'");
        }
    }
    Ok(map)
}

fn script_check(file: &std::path::Path) -> Result<()> {
    let program = compile_script(file, &std::collections::HashMap::new())?;
    println!(
        "ok: {:?} {}x{} seed {}",
        program.name, program.width, program.height, program.seed
    );
    Ok(())
}

fn parse_bytecode_format(format: &str) -> Result<u16> {
    match format {
        "v3" | "3" => Ok(prismforge::script::BYTECODE_V3),
        "v4" | "4" => Ok(prismforge::script::BYTECODE_V4),
        other => anyhow::bail!("unknown bytecode format '{other}' (v3|v4)"),
    }
}

fn script_compile(
    file: &std::path::Path,
    output: Option<&std::path::Path>,
    opt_level: u8,
    format: &str,
) -> Result<()> {
    let format = parse_bytecode_format(format)?;
    let mut program = compile_script(file, &std::collections::HashMap::new())?;
    let (before, after) = prismforge::script::optimize(&mut program, opt_level.min(3));
    println!("optimizer -O{opt_level}: {before} -> {after} instructions");
    let bytes = prismforge::script::encode_format(&program, format)?;
    let out = output
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| file.with_extension("pfc"));
    std::fs::write(&out, &bytes)?;
    println!(
        "compiled {} ({} bytes, .pfc v{format})",
        out.display(),
        bytes.len()
    );
    Ok(())
}

fn script_convert(
    file: &std::path::Path,
    to: &str,
    output: Option<&std::path::Path>,
) -> Result<()> {
    let to = parse_bytecode_format(to)?;
    let data = std::fs::read(file)?;
    let from = prismforge::script::bytecode_version(&data)?;
    let bytes = prismforge::script::convert_bytes(&data, to)?;
    let out = output
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| file.with_extension(format!("v{to}.pfc")));
    std::fs::write(&out, &bytes)?;
    println!(
        "converted {} (.pfc v{from}) -> {} (.pfc v{to}, {} bytes)",
        file.display(),
        out.display(),
        bytes.len()
    );
    Ok(())
}

fn script_ir(file: &std::path::Path, optimized: bool, opt_level: u8) -> Result<()> {
    let mut program = compile_script(file, &std::collections::HashMap::new())?;
    if optimized {
        let report = prismforge::script::optimize_with_report(&mut program, opt_level.min(3));
        println!(
            "; optimized -O{}: {} -> {} instructions",
            report.level, report.before, report.after
        );
        for pass in &report.passes {
            println!(
                ";   {:<28} {} -> {} ({} changed)",
                pass.name, pass.before, pass.after, pass.changed
            );
        }
    }
    print!("{}", prismforge::script::print_ir(&program));
    Ok(())
}

fn script_optimize_report(file: &std::path::Path, opt_level: u8) -> Result<()> {
    let mut program = compile_script(file, &std::collections::HashMap::new())?;
    let report = prismforge::script::optimize_with_report(&mut program, opt_level.min(3));
    print!("{}", report.to_text());
    Ok(())
}

fn load_program(file: &std::path::Path) -> Result<prismforge::script::Program> {
    if file.extension().is_some_and(|e| e == "pfc") {
        prismforge::script::decode(&std::fs::read(file)?)
    } else {
        compile_script(file, &std::collections::HashMap::new())
    }
}

fn script_tokens(file: &std::path::Path) -> Result<()> {
    print!(
        "{}",
        prismforge::script::token_dump(&std::fs::read_to_string(file)?)?
    );
    Ok(())
}

fn script_ast(file: &std::path::Path) -> Result<()> {
    print!(
        "{}",
        prismforge::script::ast_dump(&std::fs::read_to_string(file)?)?
    );
    Ok(())
}

fn script_disassemble(file: &std::path::Path) -> Result<()> {
    print!("{}", prismforge::script::disassemble(&load_program(file)?));
    Ok(())
}

fn script_inspect(file: &std::path::Path) -> Result<()> {
    if file.extension().is_some_and(|e| e == "pfc") {
        let version = prismforge::script::bytecode_version(&std::fs::read(file)?)?;
        println!("format: .pfc v{version}");
    }
    print!("{}", prismforge::script::inspect(&load_program(file)?));
    Ok(())
}

fn script_params(file: &std::path::Path) -> Result<()> {
    print!("{}", prismforge::script::params_json(&load_program(file)?));
    Ok(())
}

fn script_explain(code: &str) -> Result<()> {
    match prismforge::script::explain(code) {
        Some(text) => {
            println!("{code}: {text}");
            Ok(())
        }
        None => anyhow::bail!("unknown error code {code}"),
    }
}

fn script_fmt(file: &std::path::Path, write: bool) -> Result<()> {
    let source = std::fs::read_to_string(file)?;
    let formatted = prismforge::script::format_source(&source)?;
    if write {
        std::fs::write(file, &formatted)?;
        println!("formatted {}", file.display());
    } else {
        print!("{formatted}");
    }
    Ok(())
}

fn script_lint(file: &std::path::Path) -> Result<()> {
    // Module graph must compile; unused-variable lint runs on the
    // entry file (imported names are resolved by the graph).
    compile_script(file, &std::collections::HashMap::new())?;
    let source = std::fs::read_to_string(file)?;
    let warnings = if source
        .lines()
        .any(|line| line.trim_start().starts_with("import "))
    {
        Vec::new()
    } else {
        prismforge::script::lint(&source)?
    };
    if warnings.is_empty() {
        println!("no lint warnings");
    }
    for warning in warnings {
        println!("{warning}");
    }
    Ok(())
}

fn script_debug(file: &std::path::Path, pixel: &str) -> Result<()> {
    let (x, y) = pixel
        .split_once(',')
        .ok_or_else(|| anyhow::anyhow!("--pixel expects x,y"))?;
    let program = load_program(file)?;
    print!(
        "{}",
        prismforge::script::debug_pixel(&program, x.trim().parse()?, y.trim().parse()?)
    );
    Ok(())
}

fn script_profile(file: &std::path::Path) -> Result<()> {
    let source = std::fs::read_to_string(file)?;
    let started = Instant::now();
    let _tokens = prismforge::script::token_dump(&source)?;
    let lex_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let mut program = compile_script(file, &std::collections::HashMap::new())?;
    let compile_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let (before, after) = prismforge::script::optimize(&mut program, 2);
    let opt_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let fb = prismforge::script::render_scaled(&program, 640, 360);
    let render_secs = started.elapsed().as_secs_f64();
    let pixels = (fb.width * fb.height) as f64;
    println!("lex: {lex_ms:.2} ms");
    println!("parse+typecheck+IR: {compile_ms:.2} ms");
    println!("optimize: {opt_ms:.2} ms ({before} -> {after} instructions)");
    println!(
        "render 640x360 batched (row-parallel VM): {:.1} ms ({:.0} pixels/sec)",
        render_secs * 1000.0,
        pixels / render_secs.max(1e-9)
    );
    let started = Instant::now();
    let _scalar = prismforge::script::render_scalar(&program, 640, 360);
    let scalar_secs = started.elapsed().as_secs_f64();
    println!(
        "render 640x360 scalar (single-thread VM): {:.1} ms ({:.0} pixels/sec)",
        scalar_secs * 1000.0,
        pixels / scalar_secs.max(1e-9)
    );
    println!(
        "batched speedup (measured): {:.2}x",
        scalar_secs / render_secs.max(1e-9)
    );
    #[cfg(feature = "jit")]
    match prismforge::jit::compile_jit(&program) {
        Ok(jit) => {
            let started = Instant::now();
            match jit.render(&program, 640, 360) {
                Ok(_native) => {
                    let jit_secs = started.elapsed().as_secs_f64();
                    println!(
                        "render 640x360 jit (native code): {:.1} ms ({:.0} pixels/sec), compile {:.1} ms",
                        jit_secs * 1000.0,
                        pixels / jit_secs.max(1e-9),
                        jit.compile_ms
                    );
                    println!(
                        "jit speedup vs scalar (measured): {:.2}x",
                        scalar_secs / jit_secs.max(1e-9)
                    );
                }
                Err(error) => println!("jit render unavailable: {error}"),
            }
        }
        Err(error) => println!("jit compile unavailable: {error}"),
    }
    #[cfg(not(feature = "jit"))]
    println!("jit: not compiled in (rebuild with --features jit)");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn script_bench(
    examples_dir: &std::path::Path,
    resolution: &str,
    iterations: usize,
    warmup: usize,
    opt_level: u8,
    threads: Option<usize>,
    only: Option<&str>,
    json: bool,
    output: Option<&std::path::Path>,
) -> Result<()> {
    let (width, height) = prismforge::engine::parse_resolution(resolution)?;
    let config = prismforge::bench::BenchConfig {
        examples_dir: examples_dir.to_path_buf(),
        width,
        height,
        iterations: iterations.max(1),
        warmup,
        opt_level: opt_level.min(3),
        only: only
            .map(|list| {
                list.split(',')
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
    };
    let run = || prismforge::bench::run_bench(&config, &load_script_source);
    let report = match threads {
        Some(threads) => rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .build()
            .map_err(|error| anyhow::anyhow!("thread pool: {error}"))?
            .install(run)?,
        None => run()?,
    };
    let json_text = prismforge::bench::report_json(&report)?;
    if let Some(path) = output {
        std::fs::write(path, &json_text)?;
    }
    if json {
        println!("{json_text}");
    } else {
        prismforge::bench::print_report(&report);
        if let Some(path) = output {
            println!("json report written to {}", path.display());
        }
    }
    Ok(())
}

fn script_emit_wgsl(file: &std::path::Path) -> Result<()> {
    print!("{}", prismforge::script::emit_wgsl(&load_program(file)?)?);
    Ok(())
}

fn script_run(
    file: &std::path::Path,
    output: Option<&std::path::Path>,
    overwrite: bool,
) -> Result<()> {
    script_run_params(file, output, overwrite, &[])
}

fn script_run_params(
    file: &std::path::Path,
    output: Option<&std::path::Path>,
    overwrite: bool,
    params: &[String],
) -> Result<()> {
    script_run_backend(file, output, overwrite, params, "cpu", None, None)
}

fn render_backend_frame(
    program: &prismforge::script::Program,
    backend: &str,
    frame: u32,
) -> Result<prismforge::engine::Framebuffer> {
    Ok(match backend {
        "cpu" => prismforge::script::render_frame(program, frame),
        "gpu" => {
            #[cfg(feature = "gpu")]
            {
                prismforge::gpu::render_script_gpu_frame(program, frame)?
            }
            #[cfg(not(feature = "gpu"))]
            {
                anyhow::bail!("GPU support not compiled in; rebuild with --features gpu")
            }
        }
        "auto" => {
            #[cfg(feature = "gpu")]
            {
                match prismforge::gpu::render_script_gpu_frame(program, frame) {
                    Ok(fb) => fb,
                    Err(error) => {
                        eprintln!("GPU backend unavailable ({error}); falling back to CPU");
                        prismforge::script::render_frame(program, frame)
                    }
                }
            }
            #[cfg(not(feature = "gpu"))]
            {
                prismforge::script::render_frame(program, frame)
            }
        }
        "jit" => {
            #[cfg(feature = "jit")]
            {
                prismforge::jit::render_jit_frame(program, frame)?
            }
            #[cfg(not(feature = "jit"))]
            {
                anyhow::bail!("JIT support not compiled in; rebuild with --features jit")
            }
        }
        other => anyhow::bail!("unknown backend '{other}' (cpu|gpu|jit|auto)"),
    })
}

fn save_framebuffer(
    fb: &prismforge::engine::Framebuffer,
    out: &std::path::Path,
    overwrite: bool,
) -> Result<u64> {
    let format = match out.extension().and_then(|e| e.to_str()) {
        Some("jpg") | Some("jpeg") => export::ImageFormat::Jpeg,
        Some("webp") => export::ImageFormat::WebP,
        Some("tiff") | Some("tif") => export::ImageFormat::Tiff,
        Some("bmp") => export::ImageFormat::Bmp,
        _ => export::ImageFormat::Png,
    };
    if let Some(parent) = out.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    export::save_image(fb, out, format, 95, overwrite)
}

/// Load a .pf (compiled with `--param` overrides) or .pfc
/// (parameters baked in, so overrides are an honest error).
fn load_program_with_params(
    file: &std::path::Path,
    params: &[String],
) -> Result<prismforge::script::Program> {
    let overrides = parse_param_overrides(params)?;
    if file.extension().is_some_and(|e| e == "pfc") {
        if !overrides.is_empty() {
            anyhow::bail!(
                "--param overrides need the .pf source (parameters are baked into .pfc bytecode); recompile from source with the new values"
            );
        }
        prismforge::script::decode(&std::fs::read(file)?)
    } else {
        compile_script(file, &overrides)
    }
}

#[allow(clippy::too_many_arguments)]
fn script_export_video(
    file: &std::path::Path,
    output: Option<&std::path::Path>,
    fps: Option<f32>,
    frames: Option<u32>,
    duration: Option<f64>,
    resolution: Option<&str>,
    crf: u8,
    preset: &str,
    backend: &str,
    params: &[String],
    ffmpeg: Option<&std::path::Path>,
    keep_frames: Option<&std::path::Path>,
    overwrite: bool,
) -> Result<()> {
    // Every check that can fail runs before frame 0 renders:
    // backend name, spec resolution (fps/frames/duration, even
    // dimensions, crf/preset), output existence, kept-frame
    // existence, then ffmpeg discovery + libx264 verification.
    match backend {
        "cpu" | "auto" => {}
        "gpu" if cfg!(feature = "gpu") => {}
        "gpu" => anyhow::bail!("GPU support not compiled in; rebuild with --features gpu"),
        "jit" if cfg!(feature = "jit") => {}
        "jit" => anyhow::bail!("JIT support not compiled in; rebuild with --features jit"),
        other => anyhow::bail!("unknown backend '{other}' (cpu|gpu|jit|auto)"),
    }
    let mut program = load_program_with_params(file, params)?;
    let resolution = match resolution {
        Some(spec) => Some(parse_resolution(spec)?),
        None => None,
    };
    let declared = program.animation;
    let resolved = prismforge::video::VideoRequest {
        declared,
        scene_width: program.width,
        scene_height: program.height,
        fps,
        frames,
        duration,
        resolution,
        crf,
        preset: preset.to_string(),
        title: Some(program.name.clone()),
    }
    .resolve()?;
    let spec = resolved.spec;
    let output = output
        .map(|path| path.to_path_buf())
        .unwrap_or_else(|| prismforge::video::default_output_path(file));
    if output.exists() && !overwrite {
        anyhow::bail!(
            "{} already exists (pass --overwrite to replace it)",
            output.display()
        );
    }
    if let Some(dir) = keep_frames
        && !overwrite
    {
        for frame in spec.frame_range() {
            let kept = dir.join(prismforge::script::format_sequence_path(
                "frame-{frame:04}.png",
                frame,
            ));
            if kept.exists() {
                anyhow::bail!(
                    "{} already exists (pass --overwrite to replace it)",
                    kept.display()
                );
            }
        }
    }
    let fallback = prismforge::video::frames_fallback_command(file, spec.frames);
    let ffmpeg = prismforge::video::probe_ffmpeg(ffmpeg, Some(&fallback))?;
    // One consistent spec for every backend and for frame_time:
    // time = frame / fps exactly, frames 0..N encoded.
    program.animation = Some(prismforge::script::AnimationSpec {
        fps: spec.fps,
        frames: spec.frames,
    });
    program.width = spec.width;
    program.height = spec.height;
    println!(
        "export-video: {} frames @ {} fps = {:.3}s loop, {}x{}, crf {}, preset {}, \
         backend {} -> {}",
        spec.frames,
        prismforge::video::format_fps(spec.fps),
        spec.duration_seconds(),
        spec.width,
        spec.height,
        spec.crf,
        spec.preset,
        backend,
        output.display()
    );
    if resolved.period_changed
        && let Some(declared) = declared
    {
        println!(
            "note: overrides change the declared animation ({} frames @ {} fps); \
             loop period changed, loop closure below will judge the result",
            declared.frames,
            prismforge::video::format_fps(declared.fps)
        );
    }
    if let Some(requested) = resolved.requested_duration
        && (requested - spec.duration_seconds()).abs() > 1e-9
    {
        println!(
            "note: --duration {requested}s quantizes to {} frames = {:.3}s at {} fps",
            spec.frames,
            spec.duration_seconds(),
            prismforge::video::format_fps(spec.fps)
        );
    }
    println!("ffmpeg: {} ({})", ffmpeg.version, ffmpeg.path.display());
    let total_frames = spec.frames;
    let report = prismforge::video::export_video(
        &ffmpeg,
        &spec,
        &output,
        overwrite,
        |frame| render_backend_frame(&program, backend, frame),
        |frame, framebuffer| {
            let done = frame + 1;
            if total_frames >= 4 && done < total_frames && done * 4 % total_frames == 0 {
                println!(
                    "  {done}/{total_frames} frames ({:.0}%)",
                    f64::from(done) * 100.0 / f64::from(total_frames)
                );
            }
            if let Some(dir) = keep_frames {
                let kept = dir.join(prismforge::script::format_sequence_path(
                    "frame-{frame:04}.png",
                    frame,
                ));
                save_framebuffer(framebuffer, &kept, overwrite)?;
            }
            Ok(())
        },
    )?;
    println!(
        "wrote {} ({} bytes) in {} ms",
        report.output.display(),
        report.bytes,
        report.elapsed_ms
    );
    if let Some(dir) = keep_frames {
        println!(
            "kept {} frame(s) in {}",
            report.frames_written,
            dir.display()
        );
    }
    let closure = report.loop_closure;
    if closure.is_seamless() {
        println!(
            "loop closure: frame {} vs frame 0 mean|Δ|={:.3} max|Δ|={} (seamless)",
            spec.frames, closure.mean_abs_diff, closure.max_abs_diff
        );
    } else {
        println!(
            "loop closure: frame {} vs frame 0 mean|Δ|={:.3} max|Δ|={}",
            spec.frames, closure.mean_abs_diff, closure.max_abs_diff
        );
        eprintln!(
            "warning: scene is not periodic at T={:.3}s ({} frames @ {} fps); the loop \
             will jump at the seam. Usual causes: loop_time period != T, non-integer \
             pulse/sin cycles over T, or frame % k where k does not divide {}",
            spec.duration_seconds(),
            spec.frames,
            prismforge::video::format_fps(spec.fps),
            spec.frames
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn script_run_backend(
    file: &std::path::Path,
    output: Option<&std::path::Path>,
    overwrite: bool,
    params: &[String],
    backend: &str,
    frame: Option<u32>,
    frames: Option<&str>,
) -> Result<()> {
    let program = load_program_with_params(file, params)?;
    if frame.is_some() && frames.is_some() {
        anyhow::bail!("--frame and --frames are mutually exclusive");
    }
    // Sequence mode: explicit --frames range, or the declared
    // export_sequence when no single frame/output overrides it.
    let sequence: Option<(u32, u32, String)> = match frames {
        Some(range) => {
            let (start, end) = range
                .split_once("..")
                .ok_or_else(|| anyhow::anyhow!("--frames expects START..END, got {range}"))?;
            let start: u32 = start
                .trim()
                .parse()
                .map_err(|_| anyhow::anyhow!("--frames start is not a frame number: {start}"))?;
            let end: u32 = end
                .trim()
                .parse()
                .map_err(|_| anyhow::anyhow!("--frames end is not a frame number: {end}"))?;
            if end <= start || end - start > 100_000 {
                anyhow::bail!("--frames range must be non-empty and at most 100000 frames");
            }
            let pattern = output
                .map(|p| p.to_string_lossy().into_owned())
                .or_else(|| program.export_sequence.clone())
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "--frames needs a sequence pattern: -o 'frames/frame-{{frame:04}}.png' \
                         or an export_sequence declaration"
                    )
                })?;
            prismforge::script::validate_sequence_pattern(&pattern)?;
            Some((start, end, pattern))
        }
        None if frame.is_none() && output.is_none() => {
            program.export_sequence.as_ref().map(|pattern| {
                let count = program.animation.map_or(60, |spec| spec.frames);
                (0, count, pattern.clone())
            })
        }
        None => None,
    };
    let started = Instant::now();
    if let Some((start, end, pattern)) = sequence {
        for frame in start..end {
            let fb = render_backend_frame(&program, backend, frame)?;
            let out = PathBuf::from(prismforge::script::format_sequence_path(&pattern, frame));
            let bytes = save_framebuffer(&fb, &out, overwrite)?;
            println!(
                "rendered {:?} frame {frame} (t={:.4}s) {}x{} -> {} ({} bytes)",
                program.name,
                prismforge::script::frame_time(&program, frame),
                program.width,
                program.height,
                out.display(),
                bytes
            );
        }
        println!(
            "sequence {}..{} ({} frames) in {} ms",
            start,
            end,
            end - start,
            started.elapsed().as_millis()
        );
        return Ok(());
    }
    let frame = frame.unwrap_or(0);
    let fb = render_backend_frame(&program, backend, frame)?;
    let out = output
        .map(|p| p.to_path_buf())
        .or_else(|| program.export.as_ref().map(PathBuf::from))
        .unwrap_or_else(|| file.with_extension("png"));
    let bytes = save_framebuffer(&fb, &out, overwrite)?;
    if !program.metadata.is_empty() {
        let mut json = String::from("{\n");
        for (key, value) in &program.metadata {
            json.push_str(&format!("  {key:?}: {value:?},\n"));
        }
        json.push_str(&format!(
            "  \"seed\": {}, \"resolution\": \"{}x{}\", \"backend\": \"prismscript-vm\", \"provenance\": \"procedural, computer-generated\"\n}}\n",
            program.seed, program.width, program.height
        ));
        let sidecar = out.with_extension("metadata.json");
        std::fs::write(&sidecar, json)?;
        println!("metadata: {}", sidecar.display());
    }
    println!(
        "rendered {:?} frame {frame} {}x{} in {} ms -> {} ({} bytes)",
        program.name,
        program.width,
        program.height,
        started.elapsed().as_millis(),
        out.display(),
        bytes
    );
    Ok(())
}

fn script_watch(
    file: &std::path::Path,
    resolution: &str,
    debounce_ms: u64,
    max_renders: Option<u32>,
    backend: &str,
) -> Result<()> {
    if backend != "cpu" && backend != "jit" {
        anyhow::bail!("unknown watch backend '{backend}' (cpu|jit)");
    }
    let (width, height) = prismforge::engine::parse_resolution(resolution)?;
    let preview = file.with_extension("preview.png");
    let mut last_modified: Option<std::time::SystemTime> = None;
    let mut renders = 0u32;
    loop {
        let modified = std::fs::metadata(file).and_then(|m| m.modified()).ok();
        if modified != last_modified {
            last_modified = modified;
            std::thread::sleep(std::time::Duration::from_millis(debounce_ms));
            match compile_script(file, &std::collections::HashMap::new()) {
                Ok(program) => {
                    // JIT renders go through the bounded compile
                    // cache: re-saving an unchanged (or previously
                    // seen) program skips Cranelift code generation.
                    let fb = if backend == "jit" {
                        #[cfg(feature = "jit")]
                        {
                            match prismforge::jit::compile_jit_cached(&program)
                                .and_then(|jit| jit.render(&program, width, height))
                            {
                                Ok(fb) => fb,
                                Err(error) => {
                                    eprintln!("jit error (keeping last preview): {error}");
                                    continue;
                                }
                            }
                        }
                        #[cfg(not(feature = "jit"))]
                        {
                            eprintln!("JIT support not compiled in; rebuild with --features jit");
                            return Ok(());
                        }
                    } else {
                        prismforge::script::render_scaled(&program, width, height)
                    };
                    export::save_image(&fb, &preview, export::ImageFormat::Png, 95, true)?;
                    renders += 1;
                    println!("preview rendered: {} ({renders})", preview.display());
                    if max_renders.is_some_and(|max| renders >= max) {
                        return Ok(());
                    }
                }
                Err(error) => eprintln!("compile error (keeping last preview): {error}"),
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn script_init(name: &str) -> Result<()> {
    let root = PathBuf::from(name);
    std::fs::create_dir_all(root.join("examples"))?;
    std::fs::write(
        root.join("Prism.toml"),
        format!(
            "[project]\nname = \"{name}\"\nversion = \"1.0.0\"\nlanguage = \"1\"\n\n[render]\nwidth = 1920\nheight = 1080\nquality = \"high\"\n\n[output]\ndirectory = \"output\"\nformat = \"png\"\n\n[compiler]\noptimization = 2\n"
        ),
    )?;
    std::fs::write(
        root.join("main.pf"),
        "scene \"Hello PrismScript\" {\n    resolution 1280 x 720;\n    layer main {\n        let wave = sin(uv.x * 12.0) + cos(uv.y * 9.0);\n        color = mix(#041122, #00DDEE, wave * 0.25 + 0.5);\n    }\n    export \"main.png\";\n}\n",
    )?;
    println!("created project {name}/ (Prism.toml, main.pf)");
    Ok(())
}

fn project_pf_files() -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(".")? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "pf") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn script_build() -> Result<()> {
    if !std::path::Path::new("Prism.toml").exists() {
        anyhow::bail!("no Prism.toml in current directory (run `prismforge init <name>` first)");
    }
    std::fs::create_dir_all("output")?;
    for file in project_pf_files()? {
        let mut program = compile_script(&file, &std::collections::HashMap::new())?;
        prismforge::script::optimize(&mut program, 2);
        let pfc = PathBuf::from("output").join(file.with_extension("pfc").file_name().unwrap());
        std::fs::write(&pfc, prismforge::script::encode_checked(&program)?)?;
        let fb = prismforge::script::render(&program);
        let image = PathBuf::from("output").join(file.with_extension("png").file_name().unwrap());
        export::save_image(&fb, &image, export::ImageFormat::Png, 95, true)?;
        println!(
            "built {} -> {}, {}",
            file.display(),
            pfc.display(),
            image.display()
        );
    }
    Ok(())
}

fn script_clean() -> Result<()> {
    if std::path::Path::new("output").exists() {
        std::fs::remove_dir_all("output")?;
        println!("removed output/");
    } else {
        println!("nothing to clean");
    }
    Ok(())
}

fn script_package() -> Result<()> {
    let mut manifest = String::from("# PrismForge package manifest\n");
    for file in project_pf_files()? {
        let bytes = std::fs::read(&file)?;
        manifest.push_str(&format!(
            "{} {} bytes blake3={}\n",
            file.display(),
            bytes.len(),
            blake3::hash(&bytes).to_hex()
        ));
    }
    std::fs::write("package-manifest.txt", &manifest)?;
    print!("{manifest}");
    Ok(())
}

fn script_sweep(file: &std::path::Path, params: &[String], dry_run: bool) -> Result<()> {
    let mut axes: Vec<(String, Vec<String>)> = Vec::new();
    for param in params {
        let Some((name, values)) = param.split_once('=') else {
            anyhow::bail!("--param expects name=v1,v2,... got {param}");
        };
        axes.push((
            name.to_string(),
            values.split(',').map(|v| v.trim().to_string()).collect(),
        ));
    }
    let total: usize = axes.iter().map(|(_, values)| values.len()).product();
    if total > 256 {
        anyhow::bail!("sweep would render {total} combinations (max 256)");
    }
    println!("sweep: {total} combinations");
    let mut combos: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for (name, values) in &axes {
        let mut next = Vec::new();
        for combo in &combos {
            for value in values {
                let mut extended = combo.clone();
                extended.push((name.clone(), value.clone()));
                next.push(extended);
            }
        }
        combos = next;
    }
    for (index, combo) in combos.iter().enumerate() {
        let label = combo
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        println!("  [{index}] {label}");
        if !dry_run {
            let overrides: std::collections::HashMap<String, String> =
                combo.iter().cloned().collect();
            let program = compile_script(file, &overrides)?;
            let fb = prismforge::script::render_scaled(&program, 640, 360);
            let out = PathBuf::from(format!(
                "sweep-{}-{index}.png",
                file.file_stem().unwrap_or_default().to_string_lossy()
            ));
            export::save_image(&fb, &out, export::ImageFormat::Png, 95, true)?;
            println!("      -> {}", out.display());
        }
    }
    Ok(())
}

fn script_compile_dir(dir: &std::path::Path, output: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(output)?;
    let mut count = 0;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "pf"))
        .collect();
    entries.sort();
    let mut skipped = 0;
    for file in entries {
        let mut program = compile_script(&file, &std::collections::HashMap::new())?;
        prismforge::script::optimize(&mut program, 2);
        let out = output.join(file.with_extension("pfc").file_name().unwrap());
        match prismforge::script::encode_checked(&program) {
            Ok(bytes) => {
                std::fs::write(&out, bytes)?;
                count += 1;
                println!("compiled {} -> {}", file.display(), out.display());
            }
            Err(error) => {
                // Report and continue with the rest.
                skipped += 1;
                println!("skipped {}: {error}", file.display());
            }
        }
    }
    println!("{count} programs compiled, {skipped} skipped");
    Ok(())
}
