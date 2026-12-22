use prismforge::catalog::{generator_infos, render_design};
use prismforge::engine::{Quality, RenderSettings};
use prismforge::export::{ImageFormat, save_image};
use prismforge::quality::validate;

fn small(seed: u64) -> RenderSettings {
    RenderSettings {
        width: 320,
        height: 180,
        seed,
        quality: Quality::Standard,
        samples: 4,
        quiet: true,
        ..RenderSettings::default()
    }
}

#[test]
fn every_generator_renders_meaningful_finite_image() {
    for info in generator_infos() {
        let (fb, _) = render_design(&info.id, small(82_931)).unwrap();
        assert_eq!(fb.width, 320);
        assert_eq!(fb.height, 180);
        assert_eq!(fb.pixels.len(), 320 * 180);
        let report = validate(&fb);
        assert_eq!(report.finite_pixels_pct, 100.0, "{}", info.id);
        assert!(
            report.luminance_stddev > 0.01,
            "{} looks flat: stddev {}",
            info.id,
            report.luminance_stddev
        );
        assert!(report.mean_luminance > 0.005, "{} nearly black", info.id);
    }
}

#[test]
fn same_seed_is_deterministic_across_threads_and_tiles() {
    let mut a = small(1234);
    a.threads = 1;
    a.tile_size = 64;
    let mut b = small(1234);
    b.threads = 4;
    b.tile_size = 17;
    let (fa, _) = render_design("obsidian-gold", a).unwrap();
    let (fb, _) = render_design("obsidian-gold", b).unwrap();
    assert_eq!(fa.pixels, fb.pixels);
}

#[test]
fn different_seed_changes_image() {
    let (fa, _) = render_design("emerald-aurora", small(1)).unwrap();
    let (fb, _) = render_design("emerald-aurora", small(2)).unwrap();
    assert_ne!(fa.pixels, fb.pixels);
}

#[test]
fn unknown_design_and_bad_dimensions_are_rejected() {
    assert!(render_design("does-not-exist", small(1)).is_err());
    let mut bad = small(1);
    bad.width = 0;
    assert!(render_design("obsidian-gold", bad).is_err());
}

#[test]
fn jpeg_and_png_export_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (fb, _) = render_design("sunset-mountains", small(7)).unwrap();
    for (format, name) in [(ImageFormat::Jpeg, "a.jpg"), (ImageFormat::Png, "a.png")] {
        let path = dir.path().join(name);
        let bytes = save_image(&fb, &path, format, 95, false).unwrap();
        assert!(bytes > 1000);
        let decoded = image::open(&path).unwrap();
        assert_eq!(decoded.width(), 320);
        assert_eq!(decoded.height(), 180);
        // Overwrite protection.
        assert!(save_image(&fb, &path, format, 95, false).is_err());
        assert!(save_image(&fb, &path, format, 95, true).is_ok());
    }
}

#[test]
fn aspect_ratios_render_without_panicking() {
    for (w, h) in [(180, 320), (200, 200), (420, 180), (160, 90)] {
        let settings = RenderSettings {
            width: w,
            height: h,
            quiet: true,
            samples: 1,
            ..small(99)
        };
        for info in generator_infos() {
            let (fb, _) = render_design(&info.id, settings.clone()).unwrap();
            assert_eq!(fb.pixels.len(), (w * h) as usize);
        }
    }
}

#[test]
fn batch_runs_and_resume_skips_verified_items() {
    let dir = tempfile::tempdir().unwrap();
    let settings = RenderSettings {
        width: 160,
        height: 90,
        seed: 42,
        samples: 1,
        quiet: true,
        ..RenderSettings::default()
    };
    let options = prismforge::batch::BatchOptions {
        output_directory: dir.path().to_path_buf(),
        format: ImageFormat::Jpeg,
        jpeg_quality: 90,
        variation_level: "balanced".to_string(),
        reject_similar: false,
        similarity_threshold: 0.94,
        overwrite: false,
    };
    let designs = vec!["obsidian-gold".to_string(), "desert-dunes".to_string()];
    let items = prismforge::batch::plan(&designs, 2, 42, ImageFormat::Jpeg);
    assert_eq!(items.len(), 4);
    let mut manifest = prismforge::batch::new_manifest(settings, items, &options);
    let report = prismforge::batch::run_batch(&mut manifest, &options).unwrap();
    assert_eq!(report.succeeded, 4);
    assert_eq!(report.failed, 0);
    assert!(dir.path().join("batch.json").exists());
    assert!(dir.path().join("metadata.csv").exists());

    // Resume from the durable manifest: everything verified, all skipped.
    let mut loaded = prismforge::batch::load_manifest(&dir.path().join("batch.json")).unwrap();
    let report = prismforge::batch::run_batch(&mut loaded, &options).unwrap();
    assert_eq!(report.skipped, 4);
    assert_eq!(report.succeeded, 0);
}

#[test]
fn batch_failure_does_not_stop_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let settings = RenderSettings {
        width: 120,
        height: 68,
        seed: 7,
        samples: 1,
        quiet: true,
        ..RenderSettings::default()
    };
    let options = prismforge::batch::BatchOptions {
        output_directory: dir.path().to_path_buf(),
        format: ImageFormat::Png,
        jpeg_quality: 90,
        variation_level: "balanced".to_string(),
        reject_similar: true,
        similarity_threshold: 0.99,
        overwrite: false,
    };
    let designs = vec!["no-such-design".to_string(), "julia-sapphire".to_string()];
    let items = prismforge::batch::plan(&designs, 1, 7, ImageFormat::Png);
    let mut manifest = prismforge::batch::new_manifest(settings, items, &options);
    let report = prismforge::batch::run_batch(&mut manifest, &options).unwrap();
    assert_eq!(report.failed, 1);
    assert_eq!(report.succeeded, 1);
}
