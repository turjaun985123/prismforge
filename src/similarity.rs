//! Local image similarity: average hash, difference hash and luminance
//! histogram. Used to keep batches diverse; it does not guarantee
//! originality.

use crate::engine::Framebuffer;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fingerprint {
    pub ahash: u64,
    pub dhash: u64,
    pub histogram: Vec<f32>,
}

fn luminance_grid(fb: &Framebuffer, gw: usize, gh: usize) -> Vec<f32> {
    let (w, h) = (fb.width as usize, fb.height as usize);
    let mut grid = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let x0 = gx * w / gw;
            let x1 = ((gx + 1) * w / gw).max(x0 + 1).min(w);
            let y0 = gy * h / gh;
            let y1 = ((gy + 1) * h / gh).max(y0 + 1).min(h);
            let mut sum = 0.0;
            let mut n = 0.0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    sum += fb.pixels[y * w + x].luminance();
                    n += 1.0;
                }
            }
            grid[gy * gw + gx] = sum / n.max(1.0);
        }
    }
    grid
}

pub fn fingerprint(fb: &Framebuffer) -> Fingerprint {
    let grid = luminance_grid(fb, 8, 8);
    let mean = grid.iter().sum::<f32>() / grid.len() as f32;
    let mut ahash = 0u64;
    for (i, v) in grid.iter().enumerate() {
        if *v > mean {
            ahash |= 1 << i;
        }
    }
    let wide = luminance_grid(fb, 9, 8);
    let mut dhash = 0u64;
    let mut bit = 0;
    for y in 0..8 {
        for x in 0..8 {
            if wide[y * 9 + x] > wide[y * 9 + x + 1] {
                dhash |= 1 << bit;
            }
            bit += 1;
        }
    }
    let mut histogram = vec![0.0f32; 16];
    for p in &fb.pixels {
        let bin = (p.luminance().clamp(0.0, 0.999) * 16.0) as usize;
        histogram[bin] += 1.0;
    }
    let total = fb.pixels.len().max(1) as f32;
    for bin in &mut histogram {
        *bin /= total;
    }
    Fingerprint {
        ahash,
        dhash,
        histogram,
    }
}

fn hash_similarity(a: u64, b: u64) -> f32 {
    1.0 - (a ^ b).count_ones() as f32 / 64.0
}

/// Combined similarity in [0, 1]; 1.0 means identical fingerprints.
pub fn similarity(a: &Fingerprint, b: &Fingerprint) -> f32 {
    let hist: f32 = a
        .histogram
        .iter()
        .zip(b.histogram.iter())
        .map(|(x, y)| x.min(*y))
        .sum();
    0.4 * hash_similarity(a.ahash, b.ahash)
        + 0.4 * hash_similarity(a.dhash, b.dhash)
        + 0.2 * hist.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::LinearRgb;

    fn gradient_fb(invert: bool) -> Framebuffer {
        let mut fb = Framebuffer::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let t = x as f32 / 63.0;
                let t = if invert { 1.0 - t } else { t };
                fb.pixels[y * 64 + x] = LinearRgb::new(t, t, t);
            }
        }
        fb
    }

    #[test]
    fn identical_is_one_and_inverted_is_lower() {
        let a = fingerprint(&gradient_fb(false));
        let b = fingerprint(&gradient_fb(false));
        let c = fingerprint(&gradient_fb(true));
        assert!((similarity(&a, &b) - 1.0).abs() < 0.001);
        assert!(similarity(&a, &c) < 0.75);
    }
}
