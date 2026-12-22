//! Deterministic procedural noise and scalar field helpers.
//!
//! All noise is a pure function of coordinates and seed, so tile size and
//! thread count can never change the generated scene.

/// SplitMix64 finalizer: strong, fast integer hash.
pub fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Derive a child seed from a master seed and a named stream.
pub fn derive_seed(master: u64, stream: &str) -> u64 {
    let mut h = master ^ 0xA076_1D64_78BD_642F;
    for b in stream.bytes() {
        h = mix64(h ^ u64::from(b));
    }
    mix64(h)
}

/// Hash an integer lattice point to [0, 1).
pub fn hash01(ix: i64, iy: i64, seed: u64) -> f32 {
    let h = mix64(
        seed ^ (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (iy as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F),
    );
    (h >> 40) as f32 / (1u64 << 24) as f32
}

pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = clamp01((x - edge0) / (edge1 - edge0));
    t * t * (3.0 - 2.0 * t)
}

pub fn smootherstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = clamp01((x - edge0) / (edge1 - edge0));
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

pub fn remap(x: f32, in0: f32, in1: f32, out0: f32, out1: f32) -> f32 {
    if (in1 - in0).abs() < f32::EPSILON {
        return out0;
    }
    out0 + (out1 - out0) * ((x - in0) / (in1 - in0))
}

/// Smooth value noise in [0, 1]. C1 continuous via smootherstep weights.
pub fn value_noise(x: f32, y: f32, seed: u64) -> f32 {
    let ix = x.floor() as i64;
    let iy = y.floor() as i64;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let a = hash01(ix, iy, seed);
    let b = hash01(ix + 1, iy, seed);
    let c = hash01(ix, iy + 1, seed);
    let d = hash01(ix + 1, iy + 1, seed);
    lerp(lerp(a, b, ux), lerp(c, d, ux), uy)
}

/// Fractal Brownian motion in approximately [0, 1].
pub fn fbm(x: f32, y: f32, seed: u64, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut norm = 0.0;
    let mut px = x;
    let mut py = y;
    for i in 0..octaves.max(1) {
        // Rotate each octave to hide axis alignment.
        let rx = px * 0.8 - py * 0.6;
        let ry = px * 0.6 + py * 0.8;
        sum += amp * value_noise(rx, ry, seed.wrapping_add(u64::from(i) * 0x2545));
        norm += amp;
        px *= 2.03;
        py *= 2.03;
        amp *= 0.5;
    }
    clamp01(sum / norm.max(f32::EPSILON))
}

/// Ridged multifractal: sharp crests near 1, good for veins and ridges.
pub fn ridged(x: f32, y: f32, seed: u64, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.55;
    let mut norm = 0.0;
    let mut px = x;
    let mut py = y;
    for i in 0..octaves.max(1) {
        let n = value_noise(px, py, seed.wrapping_add(u64::from(i) * 0x9E37));
        let r = 1.0 - (2.0 * n - 1.0).abs();
        sum += amp * r * r;
        norm += amp;
        px = px * 2.11 + 13.7;
        py = py * 2.11 + 7.3;
        amp *= 0.52;
    }
    clamp01(sum / norm.max(f32::EPSILON))
}

/// Two-level domain warp offset (Inigo Quilez style), returns warped point.
pub fn domain_warp(x: f32, y: f32, seed: u64, strength: f32) -> (f32, f32) {
    let qx = fbm(x, y, seed, 4);
    let qy = fbm(x + 5.2, y + 1.3, seed ^ 0x51_7c_c1_b7, 4);
    let rx = fbm(
        x + strength * qx + 1.7,
        y + strength * qy + 9.2,
        seed ^ 0x27_22_0a_95,
        4,
    );
    let ry = fbm(
        x + strength * qx + 8.3,
        y + strength * qy + 2.8,
        seed ^ 0x16_56_67_91,
        4,
    );
    (
        x + strength * (rx - 0.5) * 2.0,
        y + strength * (ry - 0.5) * 2.0,
    )
}

/// Curl of an fbm potential field: divergence-free flow direction.
pub fn curl(x: f32, y: f32, seed: u64) -> (f32, f32) {
    let e = 0.08;
    let dx = fbm(x + e, y, seed, 4) - fbm(x - e, y, seed, 4);
    let dy = fbm(x, y + e, seed, 4) - fbm(x, y - e, seed, 4);
    (dy / (2.0 * e), -dx / (2.0 * e))
}

/// Worley / cellular F1 distance and cell id hash.
pub fn worley(x: f32, y: f32, seed: u64) -> (f32, f32) {
    let ix = x.floor() as i64;
    let iy = y.floor() as i64;
    let mut best = f32::MAX;
    let mut cell = 0.0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let px = cx as f32 + hash01(cx, cy, seed);
            let py = cy as f32 + hash01(cx, cy, seed ^ 0xB529);
            let d = ((x - px) * (x - px) + (y - py) * (y - py)).sqrt();
            if d < best {
                best = d;
                cell = hash01(cx, cy, seed ^ 0x1B56);
            }
        }
    }
    (best, cell)
}

/// Voronoi distances plus a stable hash of the nearest cell:
/// (F1, F2, cell id). Flat per-cell shading follows the cell
/// shape instead of the grid square.
pub fn voronoi_cell(x: f32, y: f32, seed: u64) -> (f32, f32, f32) {
    let cx = x.floor() as i64;
    let cy = y.floor() as i64;
    let mut f1 = f32::MAX;
    let mut f2 = f32::MAX;
    let mut id = 0.0;
    for j in (cy - 1)..=(cy + 1) {
        for i in (cx - 1)..=(cx + 1) {
            let px = i as f32 + hash01(i, j, seed);
            let py = j as f32 + hash01(i, j, seed ^ 0x5EED);
            let d = (x - px).hypot(y - py);
            if d < f1 {
                f2 = f1;
                f1 = d;
                id = hash01(i, j, seed ^ 0xCE11);
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    (f1, f2, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_deterministic_and_finite() {
        for i in 0..200 {
            let x = i as f32 * 0.37;
            let y = i as f32 * -0.19;
            assert_eq!(fbm(x, y, 42, 6), fbm(x, y, 42, 6));
            assert!(ridged(x, y, 7, 5).is_finite());
            assert_ne!(fbm(x, y, 42, 6), fbm(x, y, 43, 6));
        }
    }

    #[test]
    fn seed_streams_differ() {
        assert_ne!(derive_seed(1, "geometry"), derive_seed(1, "material"));
        assert_eq!(derive_seed(9, "geometry"), derive_seed(9, "geometry"));
    }
}
