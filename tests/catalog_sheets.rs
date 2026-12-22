//! Generator example contact sheets: render every design in
//! the example library at the same settings, write per-category
//! contact sheets plus per-design statistics. Run in CI
//! (ci-render) with PF_FIDELITY_DIR set; sheets are uploaded as
//! artifacts, never committed. (During the generator migration
//! this test rendered built-in vs .pf pairs; the built-ins are
//! gone, so it now guards the example library itself.)

use prismforge::catalog::{embedded_designs, render_design_example};
use prismforge::engine::{Framebuffer, RenderSettings};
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
fn example_contact_sheets() {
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
    let mut by_category: BTreeMap<String, Vec<(String, Framebuffer)>> = BTreeMap::new();
    let mut report = String::from("[\n");
    for (index, design) in designs.iter().enumerate() {
        let (fb, _info) = render_design_example(design, settings.clone())
            .unwrap_or_else(|error| panic!("{}: {error}", design.info.id));
        let (mean, std) = stats(&fb);
        let rgb = mean_color(&fb);
        assert!(std > 0.0015, "{} flat (stddev {std})", design.info.id);
        report.push_str(&format!(
            "{{\"id\":\"{}\",\"category\":\"{}\",\"mean\":{:.4},\"std\":{:.4},\"rgb\":[{:.4},{:.4},{:.4}]}}{}\n",
            design.info.id,
            design.info.category,
            mean,
            std,
            rgb[0],
            rgb[1],
            rgb[2],
            if index + 1 == designs.len() { "" } else { "," }
        ));
        by_category
            .entry(design.info.category.clone())
            .or_default()
            .push((design.info.id.clone(), fb));
    }
    report.push_str("]\n");
    std::fs::write(out_dir.join("stats.json"), report).unwrap();

    // Contact sheet per category: grid of tiles, 4 columns,
    // each tile 320x180 with a 4px gap.
    for (category, items) in &by_category {
        let cols = 4usize;
        let rows = items.len().div_ceil(cols);
        let tile_w = 320usize;
        let tile_h = 180usize;
        let gap = 4usize;
        let sheet_w = cols * tile_w + (cols + 1) * gap;
        let sheet_h = rows * (tile_h + gap) + gap;
        let mut sheet = Framebuffer::new(sheet_w as u32, sheet_h as u32);
        for (index, (_id, fb)) in items.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let x0 = gap + col * (tile_w + gap);
            let y0 = gap + row * (tile_h + gap);
            for y in 0..tile_h {
                for x in 0..tile_w {
                    sheet.pixels[(y0 + y) * sheet_w + x0 + x] = fb.pixels[y * tile_w + x];
                }
            }
        }
        let png = encode_bytes(&sheet, ImageFormat::Png, 90).unwrap();
        std::fs::write(out_dir.join(format!("{category}.png")), png).unwrap();
        let order: Vec<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
        std::fs::write(
            out_dir.join(format!("{category}.txt")),
            order.join("\n") + "\n",
        )
        .unwrap();
    }
}
