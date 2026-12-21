//! Batch generation with a durable manifest, per-item failure isolation,
//! checksum-verified resume and optional similarity rejection.

use crate::engine::{RenderSettings, generator_infos, render_design};
use crate::export::{self, ImageFormat};
use crate::noise::derive_seed;
use crate::quality;
use crate::similarity::{Fingerprint, fingerprint, similarity};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatchItem {
    pub design: String,
    pub seed: u64,
    pub variation: u32,
    pub output_file: String,
    pub status: String,
    pub score: Option<u32>,
    pub blake3: Option<String>,
    pub fingerprint: Option<Fingerprint>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatchManifest {
    pub software: String,
    pub software_version: String,
    pub created_unix_seconds: u64,
    pub output_directory: String,
    pub format: String,
    pub jpeg_quality: u8,
    pub variation_level: String,
    pub reject_similar: bool,
    pub similarity_threshold: f32,
    pub settings: RenderSettings,
    pub items: Vec<BatchItem>,
}

pub struct BatchOptions {
    pub output_directory: PathBuf,
    pub format: ImageFormat,
    pub jpeg_quality: u8,
    pub variation_level: String,
    pub reject_similar: bool,
    pub similarity_threshold: f32,
    pub overwrite: bool,
}

pub struct BatchReport {
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub flagged: usize,
    pub manifest_path: PathBuf,
}

/// Build a plan: every design x variations, deterministic variation seeds.
pub fn plan(
    designs: &[String],
    variations: u32,
    master_seed: u64,
    format: ImageFormat,
) -> Vec<BatchItem> {
    let mut items = Vec::new();
    for design in designs {
        for variation in 0..variations.max(1) {
            let seed = if variation == 0 {
                master_seed
            } else {
                derive_seed(master_seed, &format!("{design}:variation:{variation}"))
            };
            items.push(BatchItem {
                design: design.clone(),
                seed,
                variation,
                output_file: format!("{design}_{seed}.{}", format.extension()),
                status: "pending".to_string(),
                score: None,
                blake3: None,
                fingerprint: None,
                error: None,
            });
        }
    }
    items
}

pub fn designs_for(category: Option<&str>, explicit: &[String]) -> Vec<String> {
    if !explicit.is_empty() {
        return explicit.to_vec();
    }
    generator_infos()
        .into_iter()
        .filter(|i| category.is_none_or(|c| i.category == c))
        .map(|i| i.id.to_string())
        .collect()
}

fn save_manifest(path: &Path, manifest: &BatchManifest) -> Result<()> {
    let json = serde_json::to_string_pretty(manifest)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_manifest(path: &Path) -> Result<BatchManifest> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading batch manifest {}", path.display()))?;
    serde_json::from_str(&text)
        .with_context(|| format!("parsing batch manifest {}", path.display()))
}

/// Run (or resume) a batch. Completed items whose file checksum still
/// matches the manifest are skipped; everything else is re-rendered.
/// One failed item never stops the batch.
pub fn run_batch(
    manifest: &mut BatchManifest,
    options: &BatchOptions,
) -> Result<BatchReport> {
    std::fs::create_dir_all(&options.output_directory)?;
    let manifest_path = options.output_directory.join("batch.json");
    let mut report = BatchReport {
        succeeded: 0,
        failed: 0,
        skipped: 0,
        flagged: 0,
        manifest_path: manifest_path.clone(),
    };
    let total = manifest.items.len();
    let mut accepted: Vec<Fingerprint> = manifest
        .items
        .iter()
        .filter(|i| i.status == "done")
        .filter_map(|i| i.fingerprint.clone())
        .collect();

    for index in 0..total {
        let (design, seed, output_file, status, recorded_checksum) = {
            let item = &manifest.items[index];
            (
                item.design.clone(),
                item.seed,
                item.output_file.clone(),
                item.status.clone(),
                item.blake3.clone(),
            )
        };
        let output_path = options.output_directory.join(&output_file);

        // Resume: trust a completed item only if its checksum verifies.
        if status == "done" && !options.overwrite {
            if let Some(expected) = &recorded_checksum {
                if output_path.exists()
                    && export::file_checksum(&output_path)
                        .map(|actual| &actual == expected)
                        .unwrap_or(false)
                {
                    println!(
                        "[{:03}/{total:03}] {design} seed {seed}: skipped (verified)",
                        index + 1
                    );
                    report.skipped += 1;
                    continue;
                }
            }
        }

        println!("[{:03}/{total:03}] {design} seed {seed}", index + 1);
        let started = Instant::now();
        let mut settings = manifest.settings.clone();
        settings.seed = seed;
        settings.quiet = true;
        let result = render_design(&design, settings.clone()).and_then(|(fb, info)| {
            let quality_report = quality::validate(&fb);
            let print = fingerprint(&fb);
            let similar_to = if options.reject_similar {
                accepted
                    .iter()
                    .map(|other| similarity(&print, other))
                    .fold(0.0f32, f32::max)
            } else {
                0.0
            };
            let flagged = options.reject_similar
                && similar_to >= options.similarity_threshold;
            let target = if flagged {
                options.output_directory.join("review").join(&output_file)
            } else {
                output_path.clone()
            };
            let bytes = export::save_image(
                &fb,
                &target,
                options.format,
                options.jpeg_quality,
                true,
            )?;
            let checksum = export::file_checksum(&target)?;
            let palette_id = if settings.palette.is_empty() {
                info.default_palette.to_string()
            } else if settings.palette.contains('#') {
                "custom".to_string()
            } else {
                settings.palette.clone()
            };
            let item_manifest = export::build_manifest(export::ManifestInput {
                info: &info,
                settings: &settings,
                palette_id: &palette_id,
                output: &target,
                format: options.format,
                quality: quality_report.clone(),
                render_ms: started.elapsed().as_millis(),
                file_bytes: bytes,
                checksum: checksum.clone(),
            });
            export::write_manifest(&target.with_extension("manifest.json"), &item_manifest)?;
            Ok((quality_report.score, checksum, print, flagged, similar_to))
        });

        match result {
            Ok((score, checksum, print, flagged, similar_to)) => {
                let item = &mut manifest.items[index];
                item.score = Some(score);
                item.blake3 = Some(checksum);
                item.fingerprint = Some(print.clone());
                item.error = None;
                if flagged {
                    item.status = "flagged-similar".to_string();
                    report.flagged += 1;
                    println!(
                        "    flagged similar ({similar_to:.3}) -> review/{output_file}"
                    );
                } else {
                    item.status = "done".to_string();
                    accepted.push(print);
                    report.succeeded += 1;
                    println!(
                        "    done in {} ms, score {score}/100",
                        started.elapsed().as_millis()
                    );
                }
            }
            Err(error) => {
                let item = &mut manifest.items[index];
                item.status = "failed".to_string();
                item.error = Some(format!("{error:#}"));
                report.failed += 1;
                println!("    FAILED: {error:#}");
            }
        }
        // Durable progress after every item: interruption-safe.
        save_manifest(&manifest_path, manifest)?;
    }

    save_manifest(&manifest_path, manifest)?;
    write_aggregate_metadata(manifest, &options.output_directory)?;
    Ok(report)
}

fn write_aggregate_metadata(manifest: &BatchManifest, directory: &Path) -> Result<()> {
    let infos = generator_infos();
    let mut csv = String::from(
        "Filename,Title,Description,Keywords,Categories,Editorial,\
         Mature content,Illustration\n",
    );
    for item in &manifest.items {
        if item.status != "done" {
            continue;
        }
        if let Some(info) = infos.iter().find(|i| i.id == item.design) {
            let row = [
                item.output_file.clone(),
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
                .map(|field| {
                    if field.contains([',', '"', '\n']) {
                        format!("\"{}\"", field.replace('"', "\"\""))
                    } else {
                        field.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            csv.push_str(&line);
            csv.push('\n');
        }
    }
    std::fs::write(directory.join("metadata.csv"), csv)?;
    Ok(())
}

pub fn new_manifest(
    settings: RenderSettings,
    items: Vec<BatchItem>,
    options: &BatchOptions,
) -> BatchManifest {
    BatchManifest {
        software: "PrismForge".to_string(),
        software_version: env!("CARGO_PKG_VERSION").to_string(),
        created_unix_seconds: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        output_directory: options.output_directory.display().to_string(),
        format: options.format.extension().to_string(),
        jpeg_quality: options.jpeg_quality,
        variation_level: options.variation_level.clone(),
        reject_similar: options.reject_similar,
        similarity_threshold: options.similarity_threshold,
        settings,
        items,
    }
}
