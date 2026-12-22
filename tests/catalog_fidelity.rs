//! Generator-migration fidelity evidence: render every design
//! before (built-in generator) and after (PrismScript example)
//! at the same settings, write per-category contact sheets
//! (before row over after row) plus per-design statistics.
//!
//! Run in CI (ci-render) with PF_FIDELITY_DIR set; sheets are
//! uploaded as artifacts, never committed. The test itself only
//! asserts both sides render and vary — the visual verdict is
//! made by inspecting the sheets, and mean/stddev deltas are
//! reported in stats.json for the honest mismatch list.

use prismforge::catalog::{embedded_designs, render_design_example};
use prismforge::engine::{Framebuffer, RenderSettings, render_design};
use prismforge::export::{ImageFormat, encode_bytes};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn stats(fb: &Framebuffer) -> (f32, f32) {
    let mean = fb.pixels.iter().map(|p| p.luminance()).sum::<f32>() / fb.pixels.len() as f32;
    let variance = fb
        .pixels
        .iter()
        .map(|p| {
            let d = p.luminance() - mean;
            d * d
        })
        .sum::<f32>()
        / fb.pixels.len() as f32;
    (mean, variance.sqrt())
}

fn mean_color(fb: &Framebuffer) -> [f32; 3] {
    let n = fb.pixels.len() as f32;
    [
        fb.pixels.iter().map(|p| p.r).sum::<f32>() / n,
        fb.pixels.iter().map(|p| p.g).sum::<f32>() / n,
        fb.pixels.iter().map(|p| p.b).sum::<f32>() / n,
    ]
}

#[test]
fn before_after_contact_sheets() {
    let out_dir = PathBuf::from(
        std::env::var("PF_FIDELITY_DIR").unwrap_or_else(|_| "target/fidelity".to_string()),
    );
    std::fs::create_dir_all(&out_dir).unwrap();
    let settings = RenderSettings {
        width: 320,
        height: 180,
        samples: 4,
        quiet: true,
        ..RenderSettings::default()
    };
    let designs = embedded_designs().unwrap();
    assert_eq!(designs.len(), 100);
    let mut by_category: BTreeMap<String, Vec<(String, Framebuffer, Framebuffer)>> =
        BTreeMap::new();
    let mut report = String::from("[\n");
    for (index, design) in designs.iter().enumerate() {
        let (before, _info) = render_design(&design.info.id, settings.clone())
            .unwrap_or_else(|error| panic!("before {}: {error}", design.info.id));
        let (after, _info) = render_design_example(design, settings.clone())
            .unwrap_or_else(|error| panic!("after {}: {error}", design.info.id));
        let (before_mean, before_std) = stats(&before);
        let (after_mean, after_std) = stats(&after);
        let before_rgb = mean_color(&before);
        let after_rgb = mean_color(&after);
        assert!(before_std > 0.005, "{} before flat", design.info.id);
        assert!(after_std > 0.005, "{} after flat", design.info.id);
        report.push_str(&format!(
            "{{\"id\":\"{}\",\"category\":\"{}\",\"before_mean\":{:.4},\"after_mean\":{:.4},\"before_std\":{:.4},\"after_std\":{:.4},\"before_rgb\":[{:.4},{:.4},{:.4}],\"after_rgb\":[{:.4},{:.4},{:.4}]}}{}\n",
            design.info.id,
            design.info.category,
            before_mean,
            after_mean,
            before_std,
            after_std,
            before_rgb[0],
            before_rgb[1],
            before_rgb[2],
            after_rgb[0],
            after_rgb[1],
            after_rgb[2],
            if index + 1 == designs.len() { "" } else { "," }
        ));
        by_category
            .entry(design.info.category.clone())
            .or_default()
            .push((design.info.id.clone(), before, after));
    }
    report.push_str("]\n");
    std::fs::write(out_dir.join("stats.json"), report).unwrap();

    // Contact sheet per category: grid of (before over after)
    // pairs, 4 columns, each tile 320x180 with a 4px gap.
    for (category, items) in &by_category {
        let cols = 4usize;
        let rows = items.len().div_ceil(cols);
        let tile_w = 320usize;
        let tile_h = 180usize;
        let gap = 4usize;
        let sheet_w = cols * tile_w + (cols + 1) * gap;
        let sheet_h = rows * (tile_h * 2 + gap) + gap;
        let mut sheet = Framebuffer::new(sheet_w as u32, sheet_h as u32);
        for (index, (_id, before, after)) in items.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let x0 = gap + col * (tile_w + gap);
            let y0 = gap + row * (tile_h * 2 + gap);
            for (dy, fb) in [(0usize, before), (tile_h + gap, after)] {
                for y in 0..tile_h {
                    for x in 0..tile_w {
                        sheet.pixels[(y0 + dy + y) * sheet_w + x0 + x] =
                            fb.pixels[y * tile_w + x];
                    }
                }
            }
        }
        let png = encode_bytes(&sheet, ImageFormat::Png, 90).unwrap();
        std::fs::write(out_dir.join(format!("{category}.png")), png).unwrap();
        // Tile order sidecar so sheets can be read design by design.
        let order: Vec<&str> = items.iter().map(|(id, _, _)| id.as_str()).collect();
        std::fs::write(
            out_dir.join(format!("{category}.txt")),
            order.join("\n") + "\n",
        )
        .unwrap();
    }
}
