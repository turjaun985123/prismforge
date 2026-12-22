//! Benchmark corpus and machine-readable stage timings (V3 PR1).
//!
//! Hand-rolled timing harness (no Criterion dependency): warmup
//! plus repeated iterations, median + p95 per stage, JSON report
//! with environment metadata. Every timed render is checked
//! against the setup framebuffer hash, so a benchmark can never
//! silently measure different visual output. CI prints/uploads
//! the JSON and reports trends; it does not fail on noisy timings.

use crate::script;
use anyhow::{Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Corpus example files, relative to the examples directory.
pub const CORPUS_EXAMPLES: &[&str] = &[
    "first",
    "energy",
    "warp",
    "aurora",
    "nebula",
    "marble",
    "glass-sphere",
    "textured-marble",
];

const TINY: &str = r#"
scene "Tiny" {
    resolution 320 x 180;
    layer main {
        color = mix(#041122, #00DDEE, uv.x * 0.5 + uv.y * 0.5);
    }
}
"#;

/// Generated stress script: arithmetic chain + builtin-heavy +
/// branch/loop + palette sampling in one layer. Deterministic
/// text; regenerated identically on every run.
pub fn stress_source() -> String {
    let mut source = String::from(
        "scene \"Stress\" {\n    resolution 320 x 180;\n    seed 31337;\n    \
         background #060612;\n    \
         palette stress { #060612, #123A6D, #00B8D9, #FFCE62, #FFF3D6 }\n    \
         layer main {\n        var total = 0.0;\n        \
         for i in 0..16 {\n            \
         let fi = float(i);\n            \
         let p = centered_uv * (1.5 + fi * 0.13) + vec2(fi * 0.07, -fi * 0.05);\n            \
         let wave = sin(p.x * 3.1 + fi) * cos(p.y * 2.7 - fi * 0.6);\n            \
         if wave > 0.0 {\n                \
         total += exp(-abs(wave) * 2.5) * (0.5 + fbm(p * 1.7, 5));\n            \
         } else {\n                \
         total += noise(p * 4.0) * clamp(abs(wave), 0.0, 1.0) * 0.6;\n            \
         }\n        }\n",
    );
    source.push_str("        let a0 = total * 0.11 + uv.x;\n");
    for i in 1..40 {
        let prev = i - 1;
        let expr = match i % 5 {
            0 => format!("sin(a{prev} * 2.3) * 0.4 + a{prev} * 0.6"),
            1 => format!("a{prev} * a{prev} * 0.21 + cos(uv.y * 9.0 + a{prev}) * 0.3"),
            2 => format!("clamp(a{prev}, -1.5, 1.5) + sqrt(abs(a{prev})) * 0.2"),
            3 => format!("mix(a{prev}, fbm(centered_uv * 3.0 + vec2(a{prev} * 0.1), 4), 0.35)"),
            _ => format!("smoothstep(-1.0, 1.0, a{prev}) + pow(abs(a{prev}), 1.5) * 0.1"),
        };
        source.push_str(&format!("        let a{i} = {expr};\n"));
    }
    source.push_str(
        "        let t = clamp(a39 * 0.5 + total * 0.05, 0.0, 1.0);\n        \
         color = gradient(stress, t);\n    }\n}\n",
    );
    source
}

#[derive(Clone, Debug)]
pub struct BenchConfig {
    pub examples_dir: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Timed iterations per stage (after warmup).
    pub iterations: usize,
    pub warmup: usize,
    pub opt_level: u8,
    /// Corpus entry names to run; empty means the whole corpus.
    pub only: Vec<String>,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            examples_dir: PathBuf::from("examples"),
            width: 320,
            height: 180,
            iterations: 7,
            warmup: 2,
            opt_level: 2,
            only: Vec::new(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct StageStats {
    pub median_ms: f64,
    pub p95_ms: f64,
    pub min_ms: f64,
    pub mean_ms: f64,
    pub iterations: usize,
    pub samples_ms: Vec<f64>,
}

fn stats(mut samples: Vec<f64>) -> StageStats {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = samples.len().max(1);
    let median = if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    };
    // Nearest-rank p95.
    let rank = ((0.95 * n as f64).ceil() as usize).clamp(1, n);
    StageStats {
        median_ms: median,
        p95_ms: samples[rank - 1],
        min_ms: samples[0],
        mean_ms: samples.iter().sum::<f64>() / n as f64,
        iterations: samples.len(),
        samples_ms: samples,
    }
}

fn time_iterations<T>(
    warmup: usize,
    iterations: usize,
    mut run: impl FnMut() -> Result<T>,
    mut check: impl FnMut(&T) -> Result<()>,
) -> Result<StageStats> {
    for _ in 0..warmup {
        let value = run()?;
        check(&value)?;
    }
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations.max(1) {
        let started = Instant::now();
        let value = run()?;
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
        check(&value)?;
    }
    Ok(stats(samples))
}

#[derive(Serialize, Clone, Debug)]
pub struct BackendStage {
    /// "ok" or the reason this backend cannot run the entry.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compile: Option<StageStats>,
    /// JIT only: compile through the bounded process-wide cache
    /// after a warm entry exists (the watch/Studio repeat-render
    /// path). Compare with `compile` (always uncached) for the
    /// cache saving; pixels are identical either way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_compile: Option<StageStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render: Option<StageStats>,
    /// GPU only: first call in the process for this entry (device,
    /// adapter and pipeline creation included; the current runtime
    /// recreates them on every call, so `render` is a repeat call,
    /// not a cached-context warm render).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_call_ms: Option<f64>,
    /// Max absolute per-channel difference vs the CPU VM setup
    /// frame at the same resolution, when both rendered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_abs_diff_vs_vm: Option<f32>,
}

impl BackendStage {
    fn unavailable(reason: String) -> Self {
        Self {
            status: reason,
            compile: None,
            cached_compile: None,
            render: None,
            first_call_ms: None,
            max_abs_diff_vs_vm: None,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct BenchEntry {
    pub name: String,
    pub source: String,
    pub instructions: usize,
    pub max_registers: u16,
    /// BLAKE3 of the exact setup framebuffer at bench resolution.
    pub pixel_hash: String,
    pub load_import: StageStats,
    pub lex: StageStats,
    pub parse: StageStats,
    pub typecheck_lower: StageStats,
    pub optimize: StageStats,
    pub encode: StageStats,
    pub decode_verify: StageStats,
    pub render_vm: StageStats,
    pub render_vm_pixels_per_sec_median: f64,
    pub jit: BackendStage,
    pub gpu: BackendStage,
}

#[derive(Serialize, Clone, Debug)]
pub struct BenchEnvironment {
    pub prismforge_version: String,
    pub cpu: String,
    pub os: String,
    pub arch: String,
    pub rustc: String,
    pub features: Vec<String>,
    pub threads: usize,
    pub width: u32,
    pub height: u32,
    pub opt_level: u8,
    pub git_sha: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct BenchReport {
    pub schema: u32,
    pub environment: BenchEnvironment,
    pub entries: Vec<BenchEntry>,
}

fn cpu_name() -> String {
    if let Ok(cpuinfo) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in cpuinfo.lines() {
            if let Some((_, value)) = line.split_once(':')
                && line.starts_with("model name")
            {
                return value.trim().to_string();
            }
        }
    }
    std::env::consts::ARCH.to_string()
}

fn rustc_version() -> String {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    match std::process::Command::new(rustc).arg("--version").output() {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => "unknown (rustc not on PATH at bench time)".to_string(),
    }
}

fn enabled_features() -> Vec<String> {
    let mut features = Vec::new();
    if cfg!(feature = "gpu") {
        features.push("gpu".to_string());
    }
    if cfg!(feature = "jit") {
        features.push("jit".to_string());
    }
    if cfg!(feature = "studio-desktop") {
        features.push("studio-desktop".to_string());
    }
    features
}

#[cfg(any(feature = "jit", feature = "gpu"))]
fn max_abs_diff(a: &crate::engine::Framebuffer, b: &crate::engine::Framebuffer) -> Option<f32> {
    if a.width != b.width || a.height != b.height || a.pixels.len() != b.pixels.len() {
        return None;
    }
    Some(
        a.pixels
            .iter()
            .zip(b.pixels.iter())
            .map(|(x, y)| {
                (x.r - y.r)
                    .abs()
                    .max((x.g - y.g).abs())
                    .max((x.b - y.b).abs())
            })
            .fold(0.0f32, f32::max),
    )
}

#[cfg(feature = "jit")]
fn bench_jit(
    program: &script::Program,
    config: &BenchConfig,
    reference: &crate::engine::Framebuffer,
) -> BackendStage {
    let compile = time_iterations(
        config.warmup.min(1),
        config.iterations,
        || crate::jit::compile_jit(program),
        |_| Ok(()),
    );
    let compile = match compile {
        Ok(stats) => stats,
        Err(error) => return BackendStage::unavailable(format!("unavailable: {error}")),
    };
    // Warm the process-wide cache once, then time cached compiles
    // (hash + lookup) separately from uncached code generation.
    if let Err(error) = crate::jit::compile_jit_cached(program) {
        return BackendStage::unavailable(format!("unavailable: {error}"));
    }
    let cached_compile = time_iterations(
        config.warmup.min(1),
        config.iterations,
        || crate::jit::compile_jit_cached(program),
        |_| Ok(()),
    )
    .ok();
    let jit = match crate::jit::compile_jit(program) {
        Ok(jit) => jit,
        Err(error) => return BackendStage::unavailable(format!("unavailable: {error}")),
    };
    let mut diff = None;
    let render = time_iterations(
        config.warmup,
        config.iterations,
        || jit.render(program, config.width, config.height),
        |fb| {
            diff = max_abs_diff(fb, reference);
            Ok(())
        },
    );
    match render {
        Ok(render) => BackendStage {
            status: "ok".to_string(),
            compile: Some(compile),
            cached_compile,
            render: Some(render),
            first_call_ms: None,
            max_abs_diff_vs_vm: diff,
        },
        Err(error) => BackendStage::unavailable(format!("unavailable: {error}")),
    }
}

#[cfg(not(feature = "jit"))]
fn bench_jit(
    _program: &script::Program,
    _config: &BenchConfig,
    _reference: &crate::engine::Framebuffer,
) -> BackendStage {
    BackendStage::unavailable("not compiled in (rebuild with --features jit)".to_string())
}

#[cfg(feature = "gpu")]
fn bench_gpu(
    program: &script::Program,
    config: &BenchConfig,
    reference: &crate::engine::Framebuffer,
) -> BackendStage {
    // The GPU runtime renders at the program's own resolution on
    // the shared long-lived context (V3 P1): the first call pays
    // context + pipeline creation, repeats reuse both (pipeline
    // cache keyed by IR hash + caps + version).
    let mut gpu_program = program.clone();
    gpu_program.width = config.width;
    gpu_program.height = config.height;
    let started = Instant::now();
    let first = match crate::gpu::render_script_gpu(&gpu_program) {
        Ok(fb) => fb,
        Err(error) => return BackendStage::unavailable(format!("unavailable: {error}")),
    };
    let first_call_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut diff = max_abs_diff(&first, reference);
    let render = time_iterations(
        0,
        config.iterations.min(3),
        || crate::gpu::render_script_gpu(&gpu_program),
        |fb| {
            diff = max_abs_diff(fb, reference);
            Ok(())
        },
    );
    match render {
        Ok(render) => BackendStage {
            status: "ok".to_string(),
            compile: None,
            cached_compile: None,
            render: Some(render),
            first_call_ms: Some(first_call_ms),
            max_abs_diff_vs_vm: diff,
        },
        Err(error) => BackendStage::unavailable(format!("unavailable: {error}")),
    }
}

#[cfg(not(feature = "gpu"))]
fn bench_gpu(
    _program: &script::Program,
    _config: &BenchConfig,
    _reference: &crate::engine::Framebuffer,
) -> BackendStage {
    BackendStage::unavailable("not compiled in (rebuild with --features gpu)".to_string())
}

struct CorpusItem<'a> {
    name: String,
    source_label: String,
    load: Box<dyn Fn() -> Result<String> + 'a>,
}

/// Run the whole corpus. `load_file` resolves imports for example
/// files (the CLI passes its import-flattening loader); embedded
/// entries load by cloning their source text.
pub fn run_bench(
    config: &BenchConfig,
    load_file: &dyn Fn(&Path) -> Result<String>,
) -> Result<BenchReport> {
    let mut corpus: Vec<CorpusItem> = vec![
        CorpusItem {
            name: "tiny".to_string(),
            source_label: "embedded".to_string(),
            load: Box::new(|| Ok(TINY.to_string())),
        },
        CorpusItem {
            name: "stress".to_string(),
            source_label: "generated".to_string(),
            load: Box::new(|| Ok(stress_source())),
        },
    ];
    for name in CORPUS_EXAMPLES {
        let path = config.examples_dir.join(format!("{name}.pf"));
        corpus.push(CorpusItem {
            name: (*name).to_string(),
            source_label: path.display().to_string(),
            load: Box::new(move || load_file(&path)),
        });
    }
    if !config.only.is_empty() {
        corpus.retain(|item| config.only.iter().any(|name| name == &item.name));
        if corpus.is_empty() {
            bail!(
                "no corpus entries match --only {} (corpus: tiny, stress, {})",
                config.only.join(","),
                CORPUS_EXAMPLES.join(", ")
            );
        }
    }

    let mut entries = Vec::new();
    for item in &corpus {
        entries.push(bench_entry(item, config)?);
    }

    Ok(BenchReport {
        schema: 1,
        environment: BenchEnvironment {
            prismforge_version: env!("CARGO_PKG_VERSION").to_string(),
            cpu: cpu_name(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            rustc: rustc_version(),
            features: enabled_features(),
            threads: rayon::current_num_threads(),
            width: config.width,
            height: config.height,
            opt_level: config.opt_level,
            git_sha: std::env::var("GITHUB_SHA").ok(),
        },
        entries,
    })
}

fn bench_entry(item: &CorpusItem<'_>, config: &BenchConfig) -> Result<BenchEntry> {
    let iterations = config.iterations.max(1);
    // Load/import stage (file read + import flattening for examples).
    let load_import = time_iterations(config.warmup, iterations, || (item.load)(), |_| Ok(()))?;
    let source = (item.load)()?;

    // Compiler stages, sampled together per compile so each stage
    // gets `iterations` honest samples.
    let mut lex_samples = Vec::new();
    let mut parse_samples = Vec::new();
    let mut lower_samples = Vec::new();
    let mut optimize_samples = Vec::new();
    let mut program = None;
    for round in 0..(config.warmup + iterations) {
        let (compiled, timings) = script::compile_timed(&source, config.opt_level)?;
        if round >= config.warmup {
            lex_samples.push(timings.lex.as_secs_f64() * 1000.0);
            parse_samples.push(timings.parse.as_secs_f64() * 1000.0);
            lower_samples.push(timings.typecheck_lower.as_secs_f64() * 1000.0);
            optimize_samples.push(timings.optimize.as_secs_f64() * 1000.0);
        }
        program = Some(compiled);
    }
    let program = program.expect("at least one compile round");

    // Correctness setup: the reference frame every timed render
    // must reproduce bit-for-bit.
    let reference = script::render_scaled(&program, config.width, config.height);
    let pixel_hash = script::framebuffer_hash(&reference);

    let encode = time_iterations(
        config.warmup,
        iterations,
        || Ok::<Vec<u8>, anyhow::Error>(script::encode(&program)),
        |_| Ok(()),
    )?;
    let bytes = script::encode(&program);
    let decode_verify = time_iterations(
        config.warmup,
        iterations,
        || script::decode(&bytes),
        |decoded| {
            // Decoded program must render the identical frame.
            let fb = script::render_scaled(decoded, config.width, config.height);
            if script::framebuffer_hash(&fb) != pixel_hash {
                bail!("decoded .pfc renders different pixels for {}", item.name);
            }
            Ok(())
        },
    )?;

    let render_vm = time_iterations(
        config.warmup,
        iterations,
        || {
            Ok::<crate::engine::Framebuffer, anyhow::Error>(script::render_scaled(
                &program,
                config.width,
                config.height,
            ))
        },
        |fb| {
            if script::framebuffer_hash(fb) != pixel_hash {
                bail!("VM render is not deterministic for {}", item.name);
            }
            Ok(())
        },
    )?;
    let pixels = (config.width * config.height) as f64;
    let render_vm_pixels_per_sec_median = pixels / (render_vm.median_ms / 1000.0).max(1e-9);

    let jit = bench_jit(&program, config, &reference);
    let gpu = bench_gpu(&program, config, &reference);

    Ok(BenchEntry {
        name: item.name.clone(),
        source: item.source_label.clone(),
        instructions: script::instruction_count(&program),
        max_registers: script::max_registers(&program),
        pixel_hash,
        load_import,
        lex: stats(lex_samples),
        parse: stats(parse_samples),
        typecheck_lower: stats(lower_samples),
        optimize: stats(optimize_samples),
        encode,
        decode_verify,
        render_vm,
        render_vm_pixels_per_sec_median,
        jit,
        gpu,
    })
}

/// Human-readable summary table (medians in ms).
pub fn print_report(report: &BenchReport) {
    let env = &report.environment;
    println!(
        "prismforge {} bench {}x{} -O{} threads={} features=[{}]",
        env.prismforge_version,
        env.width,
        env.height,
        env.opt_level,
        env.threads,
        env.features.join(",")
    );
    println!(
        "cpu: {} | os: {} {} | {}",
        env.cpu, env.os, env.arch, env.rustc
    );
    println!(
        "{:<16} {:>6} {:>8} {:>8} {:>8} {:>9} {:>9} {:>10} {:>12}",
        "entry", "instrs", "load", "lex", "parse", "lower", "opt", "render_vm", "px/s"
    );
    for entry in &report.entries {
        println!(
            "{:<16} {:>6} {:>8.3} {:>8.3} {:>8.3} {:>9.3} {:>9.3} {:>10.3} {:>12.0}",
            entry.name,
            entry.instructions,
            entry.load_import.median_ms,
            entry.lex.median_ms,
            entry.parse.median_ms,
            entry.typecheck_lower.median_ms,
            entry.optimize.median_ms,
            entry.render_vm.median_ms,
            entry.render_vm_pixels_per_sec_median
        );
        println!("{:<16} hash {}", "", entry.pixel_hash);
        if entry.jit.status == "ok" {
            if let (Some(compile), Some(render)) = (&entry.jit.compile, &entry.jit.render) {
                println!(
                    "{:<16} jit compile {:.3} ms, render {:.3} ms (median)",
                    "", compile.median_ms, render.median_ms
                );
                if let Some(cached) = &entry.jit.cached_compile {
                    println!(
                        "{:<16} jit cached compile {:.3} ms (median, cache hit)",
                        "", cached.median_ms
                    );
                }
            }
        }
        if entry.gpu.status == "ok" {
            if let (Some(first), Some(render)) = (entry.gpu.first_call_ms, &entry.gpu.render) {
                println!(
                    "{:<16} gpu first call {:.3} ms, repeat render {:.3} ms (median)",
                    "", first, render.median_ms
                );
            }
        }
    }
    println!("medians of repeated iterations; use --json for p95/samples/environment");
}

pub fn report_json(report: &BenchReport) -> Result<String> {
    Ok(serde_json::to_string_pretty(report)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_median_and_p95() {
        let s = stats(vec![1.0, 2.0, 3.0, 4.0, 100.0]);
        assert_eq!(s.median_ms, 3.0);
        assert_eq!(s.p95_ms, 100.0);
        assert_eq!(s.min_ms, 1.0);
        let even = stats(vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(even.median_ms, 2.5);
    }

    #[test]
    fn stress_source_compiles_and_renders() {
        let program = script::compile(&stress_source()).expect("stress compiles");
        assert!(script::instruction_count(&program) > 200);
        let fb = script::render_scaled(&program, 32, 18);
        assert!(fb.pixels.iter().any(|p| p.g > 0.01));
    }

    #[test]
    fn bench_embedded_entries_json_shape() {
        let config = BenchConfig {
            width: 32,
            height: 18,
            iterations: 2,
            warmup: 1,
            only: vec!["tiny".to_string(), "stress".to_string()],
            ..BenchConfig::default()
        };
        let report = run_bench(&config, &|path| {
            bail!("embedded-only bench must not load {}", path.display())
        })
        .expect("bench embedded");
        assert_eq!(report.entries.len(), 2);
        for entry in &report.entries {
            assert_eq!(entry.pixel_hash.len(), 64);
            assert_eq!(entry.render_vm.iterations, 2);
            assert!(entry.render_vm.median_ms > 0.0);
        }
        let json = report_json(&report).expect("json");
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("parse json");
        assert_eq!(parsed["schema"], 1);
        assert!(parsed["environment"]["threads"].as_u64().unwrap() >= 1);
        assert!(parsed["entries"][0]["render_vm"]["p95_ms"].is_number());
    }
}
