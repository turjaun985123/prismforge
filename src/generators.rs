//! Phase 1 generators. Each has a distinct artistic identity and shares
//! only the mathematical building blocks (noise, gradients, lighting).

use crate::color::LinearRgb;
use crate::engine::{Generator, GeneratorInfo, PreparedScene, RenderContext};
use crate::noise::{clamp01, domain_warp, fbm, hash01, ridged, smoothstep, value_noise};

pub fn registry() -> Vec<Box<dyn Generator>> {
    vec![
        Box::new(ObsidianGold),
        Box::new(EmeraldAurora),
        Box::new(SunsetMountains),
    ]
}

pub(crate) fn star_field(u: f32, v: f32, aspect: f32, scale: f32, seed: u64, density: f32) -> f32 {
    let gx = u * aspect * scale;
    let gy = v * scale;
    let ix = gx.floor() as i64;
    let iy = gy.floor() as i64;
    let mut glow = 0.0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let present = hash01(cx, cy, seed);
            if present > density {
                continue;
            }
            let px = cx as f32 + 0.15 + 0.7 * hash01(cx, cy, seed ^ 0xA53A);
            let py = cy as f32 + 0.15 + 0.7 * hash01(cx, cy, seed ^ 0x5C3B);
            let d = ((gx - px) * (gx - px) + (gy - py) * (gy - py)).sqrt();
            let bright = 0.35 + 0.65 * hash01(cx, cy, seed ^ 0x77D1);
            glow += bright * (-d * d * 170.0).exp();
            glow += bright * 0.18 * (-d * d * 22.0).exp();
        }
    }
    glow
}

// ---------------------------------------------------------------------------
// 001. Obsidian Gold Marble
// ---------------------------------------------------------------------------

struct ObsidianGold;
struct ObsidianScene {
    seed: u64,
}

impl Generator for ObsidianGold {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "obsidian-gold",
            name: "Obsidian Gold Marble",
            category: "luxury",
            description: "Dark polished marble with branching golden mineral veins, \
                          domain-warped multi-scale noise and specular studio light.",
            default_palette: "obsidian-gold",
            title: "Luxury Black Marble with Flowing Golden Mineral Veins",
            keywords: &[
                "black marble",
                "gold",
                "luxury",
                "texture",
                "background",
                "marble",
                "golden",
                "stone",
                "elegant",
                "veins",
                "dark",
                "abstract",
                "metallic",
                "premium",
                "polished",
                "mineral",
                "decorative",
                "sophisticated",
                "branding",
                "packaging",
                "design",
                "obsidian",
            ],
        }
    }

    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        Box::new(ObsidianScene {
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for ObsidianScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        let px = (u - 0.5) * aspect * 2.4;
        let py = (v - 0.5) * 2.4;
        let (wx, wy) = domain_warp(px * 1.15, py * 1.15, self.seed, 1.35);

        // Stone body: layered cloudy mineral structure.
        let body = fbm(wx * 1.5, wy * 1.5, self.seed ^ 0xB0D1, 6);
        let clouds = fbm(wx * 3.4 + 9.0, wy * 3.4, self.seed ^ 0xC10D, 5);
        let mut color = ctx.gradient(0.03 + body * 0.24 + clouds * 0.10);

        // Branching gold veins: two ridged scales, thin and luminous.
        let vein_field = ridged(wx * 1.9, wy * 1.9, self.seed ^ 0x9E17, 6);
        let vein = smoothstep(0.76, 0.98, vein_field).powf(1.35);
        let halo = smoothstep(0.58, 0.92, vein_field).powf(2.0) * 0.30;
        let fine_field = ridged(wx * 5.2 + 4.0, wy * 5.2, self.seed ^ 0xF17E, 5);
        let fine = smoothstep(0.80, 0.99, fine_field).powf(1.8) * 0.65;
        let gold_amount = clamp01((vein + fine + halo) * (0.30 + 0.70 * complexity));
        let gold_tone = 0.55 + 0.45 * fbm(wx * 6.0, wy * 6.0, self.seed ^ 0x601D, 4);
        let gold = ctx.gradient(0.58 + gold_tone * 0.42) * 1.9;
        color = color.lerp(gold, gold_amount);

        // Polished specular from the height field gradient.
        let e = 0.012;
        let h0 = body + vein * 0.6;
        let hx = fbm((wx + e) * 1.5, wy * 1.5, self.seed ^ 0xB0D1, 4);
        let hy = fbm(wx * 1.5, (wy + e) * 1.5, self.seed ^ 0xB0D1, 4);
        let nx = (h0 - hx) * 2.4;
        let ny = (h0 - hy) * 2.4;
        let nz = 1.0;
        let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
        // Light from upper left, viewer straight on: half-vector specular.
        let (lx, ly, lz) = (-0.45_f32, -0.62_f32, 0.64_f32);
        let (hxv, hyv, hzv) = (lx * 0.5, ly * 0.5, lz * 0.5 + 0.5);
        let hlen = (hxv * hxv + hyv * hyv + hzv * hzv).sqrt();
        let ndoth = ((nx * hxv + ny * hyv + nz * hzv) * inv_len / hlen).max(0.0);
        let spec = ndoth.powf(90.0) * (0.10 + 0.85 * gold_amount) + ndoth.powf(14.0) * 0.05;
        color = color + ctx.gradient(0.92) * spec;

        // Mineral sparkle inside the veins.
        let sparkle = hash01(
            (u * aspect * 900.0) as i64,
            (v * 900.0) as i64,
            self.seed ^ 0x59A2,
        );
        if sparkle > 0.997 {
            color = color + LinearRgb::WHITE * (gold_amount * 0.8);
        }

        // Gentle large-scale light falloff for composition depth.
        let falloff = 0.95 + 0.35 * (1.0 - ((u - 0.38) * aspect).hypot(v - 0.36));
        color * falloff.max(0.55)
    }
}

// ---------------------------------------------------------------------------
// 011. Emerald Aurora
// ---------------------------------------------------------------------------

struct EmeraldAurora;
struct AuroraScene {
    seed: u64,
}

impl Generator for EmeraldAurora {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "emerald-aurora",
            name: "Emerald Aurora",
            category: "cosmic",
            description: "Layered aurora light curtains over a dark mountain \
                          silhouette and still lake, with a sparse star field.",
            default_palette: "aurora-borealis",
            title: "Emerald Aurora Borealis Curtains over Mountain Lake at Night",
            keywords: &[
                "aurora",
                "borealis",
                "northern lights",
                "emerald",
                "night sky",
                "mountains",
                "lake",
                "reflection",
                "stars",
                "cosmic",
                "background",
                "nature",
                "green",
                "curtain",
                "arctic",
                "serene",
                "wallpaper",
                "landscape",
                "glow",
                "atmosphere",
            ],
        }
    }

    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        Box::new(AuroraScene {
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for AuroraScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);

        // Night sky: deep zenith to a faint teal horizon.
        let mut color = ctx.gradient(0.02 + (1.0 - v) * 0.10);
        color = color.lerp(
            LinearRgb::from_hex("#0A2E3D").unwrap_or(LinearRgb::BLACK),
            smoothstep(0.45, 0.80, v) * 0.55,
        );

        // Stars fade toward the horizon.
        let star_fade = (1.0 - smoothstep(0.45, 0.78, v)) * complexity;
        let stars = star_field(u, v, aspect, 42.0, self.seed ^ 0x57A2, 0.12)
            + 0.6 * star_field(u, v, aspect, 95.0, self.seed ^ 0x57B3, 0.08);
        color = color + LinearRgb::new(0.85, 0.92, 1.0) * (stars * 0.38 * star_fade);

        // Aurora curtains: three flowing ribbons with vertical ray structure.
        let mut aurora = LinearRgb::BLACK;
        for i in 0..3 {
            let fi = i as f32;
            let sway = fbm(u * 2.6 + fi * 7.0, fi * 3.1, self.seed ^ 0xA020, 4) - 0.5;
            let center = 0.20 + fi * 0.13 + sway * 0.34 + 0.05 * (u * 5.0 + fi * 2.0).sin();
            let dist = v - center;
            let width = (0.055 + fi * 0.030)
                * (0.72 + 0.65 * fbm(u * 2.3, fi * 5.1, self.seed ^ 0xA021, 3));
            let curtain = (-dist * dist / (2.0 * width * width)).exp();
            let rays = 0.72
                + 0.28
                    * value_noise(
                        u * aspect * 68.0 + sway * 22.0,
                        v * 3.0 + fi * 9.0,
                        self.seed ^ 0x9A15,
                    );
            let lower_edge = smoothstep(-0.16, 0.02, dist);
            let strength = curtain * rays * lower_edge * (0.95 - fi * 0.22);
            let ribbon_color = ctx.gradient(0.38 + fi * 0.24 + clamp01(dist * 2.2) * 0.18);
            aurora = aurora + ribbon_color * strength;
        }
        color = color + aurora * (1.25 * (0.35 + 0.65 * complexity));

        // Mountain silhouette.
        let ridge = 0.74
            + (fbm(u * 3.4, 2.7, self.seed ^ 0x41D6, 5) - 0.5) * 0.24
            + (fbm(u * 11.0, 8.1, self.seed ^ 0x41D7, 4) - 0.5) * 0.045;
        let mountain = smoothstep(ridge - 0.004, ridge + 0.004, v);
        let snow = smoothstep(0.035, 0.0, v - ridge) * smoothstep(0.62, 0.80, ridge);
        let rock = LinearRgb::from_hex("#0B1D26")
            .unwrap_or(LinearRgb::BLACK)
            .lerp(
                LinearRgb::from_hex("#33566B").unwrap_or(LinearRgb::BLACK),
                snow * 0.8,
            );
        color = color.lerp(rock, mountain);

        // Lake reflection below the shore line.
        let shore = 0.885;
        if v > shore {
            let depth = (v - shore) / (1.0 - shore);
            let ripple = value_noise(u * aspect * 160.0, v * 420.0, self.seed ^ 0x1A4E);
            let streak = (0.35 + 0.65 * ripple) * (1.0 - depth * 0.75);
            let reflected = aurora * streak * 0.55;
            let water = LinearRgb::from_hex("#04141C").unwrap_or(LinearRgb::BLACK);
            color = color.lerp(water + reflected, smoothstep(shore, shore + 0.012, v));
        }
        color
    }
}

// ---------------------------------------------------------------------------
// 031. Sunset Mountain Layers
// ---------------------------------------------------------------------------

struct SunsetMountains;
struct SunsetScene {
    seed: u64,
}

impl Generator for SunsetMountains {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "sunset-mountains",
            name: "Sunset Mountain Layers",
            category: "nature",
            description: "Layered mountain ridges with atmospheric perspective, \
                          a low sun, banded clouds and a pine foreground.",
            default_palette: "sunset-coral",
            title: "Layered Mountain Ridges at Sunset with Warm Coral Sky",
            keywords: &[
                "sunset",
                "mountains",
                "layers",
                "landscape",
                "coral",
                "sky",
                "sun",
                "ridges",
                "atmospheric",
                "nature",
                "background",
                "serene",
                "dusk",
                "silhouette",
                "pine",
                "horizon",
                "wallpaper",
                "minimal",
                "warm",
                "gradient",
            ],
        }
    }

    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        Box::new(SunsetScene {
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for SunsetScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);

        // Sky gradient: violet zenith through coral to a pale horizon.
        let mut color = ctx.gradient(clamp01(0.10 + v * 0.95));

        // Sun disc and glow, placed on a rule-of-thirds point.
        let sun_x = 0.66;
        let sun_y = 0.40;
        let d = ((u - sun_x) * aspect).hypot(v - sun_y);
        let glow = (-d * d * 7.0).exp() * 0.32 + (-d * d * 42.0).exp() * 0.45;
        color = color + ctx.gradient(0.97) * glow;
        let disc = smoothstep(0.052, 0.046, d);
        color = color.lerp(ctx.gradient(1.0) * 1.12, disc);

        // Banded clouds lit from below.
        let (cx, cy) = domain_warp(u * aspect * 2.2, v * 6.5, self.seed ^ 0xC10D, 0.55);
        let cloud_field = fbm(cx * 1.6, cy * 1.6, self.seed ^ 0xC10E, 5);
        let band = smoothstep(0.08, 0.30, v) * (1.0 - smoothstep(0.42, 0.62, v));
        let cloud_alpha =
            smoothstep(0.52, 0.78, cloud_field) * band * 0.75 * (0.4 + 0.6 * complexity);
        let cloud_color = ctx
            .gradient(0.30)
            .lerp(ctx.gradient(0.88), smoothstep(0.55, 0.9, cloud_field));
        color = color.lerp(cloud_color, cloud_alpha);

        // Five ridge layers, far to near, with atmospheric perspective.
        for i in 0..5 {
            let fi = i as f32;
            let base = 0.46 + fi * 0.105;
            let amp = 0.135 - fi * 0.014;
            let freq = 1.7 + fi * 0.85;
            let ridge = base
                + (fbm(u * freq, fi * 13.7, self.seed ^ (0x41D6 + i as u64), 5) - 0.5) * 2.0 * amp
                + (fbm(u * freq * 4.0, fi * 7.9, self.seed ^ (0x51E7 + i as u64), 4) - 0.5)
                    * amp
                    * 0.5;
            let cover = smoothstep(ridge - 0.0035, ridge + 0.0035, v);
            if cover <= 0.0 {
                continue;
            }
            let depth_t = fi / 4.0;
            // Far layers borrow the sky color; near layers go deep teal-violet.
            let layer = ctx.gradient(0.42 - depth_t * 0.18).lerp(
                LinearRgb::from_hex("#140E2A").unwrap_or(LinearRgb::BLACK),
                0.30 + depth_t * 0.58,
            );
            // Warm rim light along the ridge crest.
            let crest = smoothstep(0.007, 0.0, (v - ridge).abs()) * (1.0 - depth_t * 0.6) * 0.26;
            let texture = fbm(u * 9.0 + fi * 4.0, v * 26.0, self.seed ^ 0x7E57, 4);
            let shaded = layer * (0.88 + texture * 0.24)
                + ctx.gradient(0.9) * crest * cover;
            color = color.lerp(shaded, cover);
        }

        // Pine silhouettes along the foreground.
        let ground = 0.94 + (fbm(u * 2.4, 4.4, self.seed ^ 0x600D, 4) - 0.5) * 0.05;
        if v > ground - 0.16 {
            let cells = 34.0;
            let cell = (u * aspect * cells).floor();
            let local = (u * aspect * cells).fract() - 0.5;
            let tree_h = 0.07 + 0.13 * hash01(cell as i64, 3, self.seed ^ 0x71EE);
            let base_y = ground + 0.03 * hash01(cell as i64, 5, self.seed ^ 0x71EF);
            let t = (base_y - v) / tree_h;
            let present = hash01(cell as i64, 7, self.seed ^ 0x71F0) > 0.30;
            if present && (0.0..=1.0).contains(&t) {
                let half_width = 0.52 * (1.0 - t * 0.82) * (0.75 + 0.25 * (t * 22.0).sin().abs());
                if local.abs() < half_width {
                    let pine = LinearRgb::from_hex("#0A0718").unwrap_or(LinearRgb::BLACK);
                    color = color.lerp(pine, 0.96);
                }
            }
            if v > ground {
                let floor = LinearRgb::from_hex("#0D0920").unwrap_or(LinearRgb::BLACK);
                color = color.lerp(floor, smoothstep(ground, ground + 0.02, v));
            }
        }

        // Faint early stars in the upper sky.
        let stars = star_field(u, v, aspect, 60.0, self.seed ^ 0x57C4, 0.16)
            * (1.0 - smoothstep(0.05, 0.34, v));
        color = color + LinearRgb::WHITE * (stars * 0.35);
        color
    }
}
