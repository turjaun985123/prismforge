//! Technical quality validation: heuristic metrics and a 0-100 score.
//! Scores estimate technical soundness only; they never guarantee artistic
//! value or marketplace acceptance.

use crate::engine::Framebuffer;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct QualityReport {
    pub width: u32,
    pub height: u32,
    pub mean_luminance: f32,
    pub luminance_stddev: f32,
    pub highlight_clipping_pct: f32,
    pub shadow_clipping_pct: f32,
    pub edge_density: f32,
    pub colorfulness: f32,
    pub finite_pixels_pct: f32,
    pub score: u32,
    pub warnings: Vec<String>,
}

pub fn validate(fb: &Framebuffer) -> QualityReport {
    let n = fb.pixels.len().max(1) as f32;
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut highlights = 0u64;
    let mut shadows = 0u64;
    let mut finite = 0u64;
    let mut color_sum = 0.0f64;
    for p in &fb.pixels {
        let lum = f64::from(p.luminance());
        sum += lum;
        sum_sq += lum * lum;
        if p.r > 0.995 && p.g > 0.995 && p.b > 0.995 {
            highlights += 1;
        }
        if p.r < 0.004 && p.g < 0.004 && p.b < 0.004 {
            shadows += 1;
        }
        if p.r.is_finite() && p.g.is_finite() && p.b.is_finite() {
            finite += 1;
        }
        let rg = f64::from(p.r - p.g);
        let yb = f64::from(0.5 * (p.r + p.g) - p.b);
        color_sum += (rg * rg + yb * yb).sqrt();
    }
    let mean = (sum / f64::from(n)) as f32;
    let variance = (sum_sq / f64::from(n) - f64::from(mean) * f64::from(mean)).max(0.0);
    let stddev = variance.sqrt() as f32;

    // Edge density from horizontal luminance steps (sampled rows).
    let w = fb.width as usize;
    let mut edges = 0u64;
    let mut checked = 0u64;
    if w > 1 {
        for y in (0..fb.height as usize).step_by(3) {
            for x in 0..w - 1 {
                let a = fb.pixels[y * w + x].luminance();
                let b = fb.pixels[y * w + x + 1].luminance();
                if (a - b).abs() > 0.08 {
                    edges += 1;
                }
                checked += 1;
            }
        }
    }
    let edge_density = if checked > 0 {
        edges as f32 / checked as f32
    } else {
        0.0
    };

    let highlight_pct = highlights as f32 / n * 100.0;
    let shadow_pct = shadows as f32 / n * 100.0;
    let finite_pct = finite as f32 / n * 100.0;

    let mut warnings = Vec::new();
    let mut score = 100.0f32;
    if finite_pct < 100.0 {
        warnings.push(format!(
            "non-finite pixels present ({finite_pct:.2}% finite)"
        ));
        score -= 40.0;
    }
    if highlight_pct > 4.0 {
        warnings.push(format!("highlight clipping {highlight_pct:.1}%"));
        score -= (highlight_pct - 4.0).min(18.0);
    }
    if shadow_pct > 45.0 {
        warnings.push(format!("deep shadow area {shadow_pct:.1}%"));
        score -= ((shadow_pct - 45.0) * 0.4).min(14.0);
    }
    if stddev < 0.015 {
        warnings.push("image looks almost flat (very low luminance variance)".to_string());
        score -= 25.0;
    }
    if mean < 0.01 {
        warnings.push("image is nearly black".to_string());
        score -= 30.0;
    }
    if edge_density > 0.45 {
        warnings.push(format!("very high edge density {edge_density:.2}"));
        score -= 8.0;
    }

    QualityReport {
        width: fb.width,
        height: fb.height,
        mean_luminance: mean,
        luminance_stddev: stddev,
        highlight_clipping_pct: highlight_pct,
        shadow_clipping_pct: shadow_pct,
        edge_density,
        colorfulness: (color_sum / f64::from(n)) as f32,
        finite_pixels_pct: finite_pct,
        score: score.clamp(0.0, 100.0).round() as u32,
        warnings,
    }
}
