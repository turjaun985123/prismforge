//! Phase 2 generators: seven more distinct designs across luxury, cosmic,
//! technology, nature, fluid, geometric and fractal categories.

use crate::color::LinearRgb;
use crate::engine::{Generator, GeneratorInfo, PreparedScene, RenderContext};
use crate::generators::star_field;
use crate::noise::{clamp01, domain_warp, fbm, hash01, ridged, smoothstep, value_noise};

pub fn registry() -> Vec<Box<dyn Generator>> {
    vec![
        Box::new(RoseGoldSilk),
        Box::new(VioletNebula),
        Box::new(CyberpunkHorizon),
        Box::new(DesertDunes),
        Box::new(LiquidChrome),
        Box::new(GoldenGuilloche),
        Box::new(JuliaSapphire),
    ]
}

macro_rules! simple_generator {
    ($name:ident, $scene:ident, $info:expr) => {
        struct $name;
        struct $scene {
            seed: u64,
        }
        impl Generator for $name {
            fn info(&self) -> GeneratorInfo {
                $info
            }
            fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
                Box::new($scene {
                    seed: ctx.geometry_seed,
                })
            }
        }
    };
}

// ---------------------------------------------------------------------------
// 002. Rose Gold Silk
// ---------------------------------------------------------------------------

simple_generator!(
    RoseGoldSilk,
    SilkScene,
    GeneratorInfo {
        id: "rose-gold-silk",
        name: "Rose Gold Silk",
        category: "luxury",
        description: "Metallic pink satin folds with anisotropic highlights, \
                      smooth fabric curvature and soft studio lighting.",
        default_palette: "rose-gold",
        title: "Rose Gold Satin Silk Fabric with Elegant Flowing Folds",
        keywords: &[
            "rose gold",
            "silk",
            "satin",
            "fabric",
            "luxury",
            "folds",
            "pink",
            "elegant",
            "texture",
            "background",
            "metallic",
            "soft",
            "waves",
            "premium",
            "textile",
            "smooth",
            "glossy",
            "romantic",
            "backdrop",
            "abstract",
        ],
    }
);

impl PreparedScene for SilkScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        // Flowing fold phase, warped so folds curve like real cloth.
        let warp = fbm(px * 1.6 + 3.0, py * 1.6, self.seed, 5) - 0.5;
        let phase = (px * 3.8 + py * 1.4 + warp * 1.7) * std::f32::consts::TAU;
        let fold = phase.sin();
        let fold2 = (phase * 0.37 + 1.7).sin();
        let height = fold * 0.72 + fold2 * 0.28;
        // Slope drives diffuse; crest drives anisotropic specular streaks.
        let slope = phase.cos();
        let diffuse = 0.55 + 0.45 * slope;
        let crest = smoothstep(0.55, 0.98, height).powf(2.0);
        let streaks = value_noise(px * 6.0, py * 220.0, self.seed ^ 0x51A7);
        let sheen = crest * (0.55 + 0.45 * streaks) * complexity;
        let t = clamp01(0.30 + height * 0.34 + diffuse * 0.16);
        let mut color = ctx.gradient(t);
        color = color * (0.62 + 0.55 * diffuse);
        color = color + ctx.gradient(0.98) * sheen * 0.42;
        // Soft shadow in fold valleys.
        let valley = smoothstep(-0.35, -0.95, height);
        color = color * (1.0 - valley * 0.35);
        color
    }
}

// ---------------------------------------------------------------------------
// 012. Violet Nebula
// ---------------------------------------------------------------------------

simple_generator!(
    VioletNebula,
    NebulaScene,
    GeneratorInfo {
        id: "violet-nebula",
        name: "Violet Nebula",
        category: "cosmic",
        description: "Multi-scale volumetric-inspired cosmic gas clouds with \
                      glowing violet emission regions, dust lanes and stars.",
        default_palette: "cosmic-violet",
        title: "Violet Nebula Gas Clouds with Glowing Stars in Deep Space",
        keywords: &[
            "nebula",
            "violet",
            "space",
            "cosmic",
            "stars",
            "gas cloud",
            "galaxy",
            "purple",
            "astronomy",
            "background",
            "deep space",
            "glow",
            "universe",
            "stellar",
            "dust",
            "wallpaper",
            "science",
            "interstellar",
            "dreamy",
            "dark",
        ],
    }
);

impl PreparedScene for NebulaScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        let px = (u - 0.5) * aspect * 2.0;
        let py = (v - 0.5) * 2.0;
        let (wx, wy) = domain_warp(px * 1.3, py * 1.3, self.seed, 1.6);
        let density = fbm(wx * 1.8, wy * 1.8, self.seed ^ 0xDE15, 6);
        let detail = fbm(wx * 5.0 + 7.0, wy * 5.0, self.seed ^ 0xDE16, 5);
        let gas = clamp01((density * 0.78 + detail * 0.42 - 0.40) * 1.9);
        let mut color = ctx.gradient(0.01 + gas * 0.50) * (0.55 + gas * 0.65);
        // Bright emission cores where ridged field crests inside dense gas.
        let core_field = ridged(wx * 2.6, wy * 2.6, self.seed ^ 0xC02E, 5);
        let core = smoothstep(0.78, 0.98, core_field) * gas;
        color = color + ctx.gradient(0.85) * core * 1.1 * complexity;
        // Dark dust lanes carved through the gas.
        let dust = smoothstep(
            0.62,
            0.85,
            fbm(wx * 3.2 + 13.0, wy * 3.2, self.seed ^ 0xD057, 5),
        );
        color = color * (1.0 - dust * gas * 0.55);
        // Two star populations, dimmed inside dense gas.
        let stars = star_field(u, v, aspect, 55.0, self.seed ^ 0x57A2, 0.16)
            + 0.7 * star_field(u, v, aspect, 120.0, self.seed ^ 0x57B3, 0.10);
        color = color
            + LinearRgb::new(0.9, 0.93, 1.0) * (stars * 0.5 * (1.0 - gas * 0.55) * complexity);
        color
    }
}

// ---------------------------------------------------------------------------
// 021. Cyberpunk Horizon
// ---------------------------------------------------------------------------

simple_generator!(
    CyberpunkHorizon,
    CyberpunkScene,
    GeneratorInfo {
        id: "cyberpunk-horizon",
        name: "Cyberpunk Horizon",
        category: "technology",
        description: "Perspective neon grid landscape with a glowing striped \
                      sun, atmospheric haze and diminishing grid lines.",
        default_palette: "cyberpunk-neon",
        title: "Cyberpunk Neon Grid Horizon with Striped Sun at Dusk",
        keywords: &[
            "cyberpunk",
            "neon",
            "grid",
            "horizon",
            "retro",
            "synthwave",
            "sun",
            "futuristic",
            "technology",
            "purple",
            "pink",
            "cyan",
            "background",
            "digital",
            "80s",
            "landscape",
            "glow",
            "perspective",
            "night",
            "electronic",
        ],
    }
);

impl PreparedScene for CyberpunkScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        let horizon = 0.58;
        let mut color;
        if v < horizon {
            // Sky: deep violet zenith to magenta horizon haze.
            color = ctx.gradient(clamp01(0.05 + (v / horizon) * 0.55));
            // Striped sun.
            let d = ((u - 0.5) * aspect).hypot(v - 0.40);
            let glow = (-d * d * 6.0).exp() * 0.45;
            color = color + ctx.gradient(0.80) * glow;
            let disc = smoothstep(0.205, 0.198, d);
            if disc > 0.0 {
                let stripe_phase = (v - 0.40) * 46.0;
                let gap = smoothstep(0.25, 0.75, (v - 0.40) * 3.2);
                let stripe = smoothstep(-0.55, -0.15, stripe_phase.sin() + gap * 0.9);
                let sun_color = ctx.gradient(clamp01(0.95 - (v - 0.20) * 1.1)) * 1.25;
                color = color.lerp(sun_color, disc * stripe);
            }
            // Sparse stars in the upper sky.
            let stars = star_field(u, v, aspect, 70.0, self.seed ^ 0x57C9, 0.14)
                * (1.0 - smoothstep(0.05, 0.38, v));
            color = color + LinearRgb::WHITE * (stars * 0.4);
            // Mountain silhouette against the sun.
            let ridge =
                horizon - 0.015 - (fbm(u * 5.0, 3.3, self.seed ^ 0x41D6, 4) - 0.5).abs() * 0.13;
            let mountain = smoothstep(ridge - 0.003, ridge + 0.003, v);
            color = color.lerp(ctx.gradient(0.06), mountain);
        } else {
            // Perspective grid floor.
            let depth = (v - horizon) / (1.0 - horizon);
            let z = 0.16 / (depth + 0.045);
            let gx = (u - 0.5) * aspect * z * 2.4 + 0.5;
            let gz = z * 2.4;
            let line_x = smoothstep(0.44, 0.5, (gx.rem_euclid(1.0) - 0.5).abs());
            let line_z = smoothstep(0.44, 0.5, (gz.rem_euclid(1.0) - 0.5).abs());
            let fade = (1.0 - depth * 0.55) * complexity;
            color = ctx.gradient(0.04 + depth * 0.05);
            let grid_color = ctx.gradient(0.72).lerp(ctx.gradient(0.98), depth);
            color = color + grid_color * (line_x.max(line_z) * 1.15 * fade);
            // Horizon haze band.
            let haze = (-(v - horizon) * 26.0).exp();
            color = color + ctx.gradient(0.75) * haze * 0.55;
        }
        color
    }
}

// ---------------------------------------------------------------------------
// 032. Desert Golden Dunes
// ---------------------------------------------------------------------------

simple_generator!(
    DesertDunes,
    DunesScene,
    GeneratorInfo {
        id: "desert-dunes",
        name: "Desert Golden Dunes",
        category: "nature",
        description: "Smooth sand height fields with wind-shaped ridges, \
                      micro-ripple patterns and warm directional light.",
        default_palette: "desert-sunset",
        title: "Golden Desert Sand Dunes with Wind Ripples at Sunset",
        keywords: &[
            "desert",
            "dunes",
            "sand",
            "golden",
            "sunset",
            "landscape",
            "ripples",
            "warm",
            "nature",
            "background",
            "minimal",
            "curves",
            "sahara",
            "serene",
            "texture",
            "wallpaper",
            "arid",
            "horizon",
            "smooth",
            "abstract",
        ],
    }
);

impl PreparedScene for DunesScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        // Warm sky with a low sun.
        let mut color = ctx.gradient(clamp01(0.30 + v * 1.35));
        let d = ((u - 0.72) * aspect).hypot(v - 0.16);
        color = color + ctx.gradient(0.98) * ((-d * d * 16.0).exp() * 0.45);
        let disc = smoothstep(0.045, 0.04, d);
        color = color.lerp(ctx.gradient(1.0) * 1.12, disc);

        // Layered dune crests, far to near. Each layer is lit near its
        // crest and falls into shadow below, like a slip face.
        for i in 0..4 {
            let fi = i as f32;
            let base = 0.34 + fi * 0.17;
            let amp = 0.055 + fi * 0.02;
            let crest = base
                + (fbm(
                    u * (1.6 + fi * 0.5),
                    fi * 9.1,
                    self.seed ^ (0xD00E + i as u64),
                    4,
                ) - 0.5)
                    * 2.0
                    * amp
                + (u - 0.5) * (0.10 - fi * 0.05);
            let cover = smoothstep(crest - 0.003, crest + 0.003, v);
            if cover <= 0.0 {
                continue;
            }
            let below = clamp01((v - crest) / 0.34);
            let lit = (1.0 - below).powf(1.6);
            let t = clamp01(0.52 + fi * 0.07 + lit * 0.34);
            let mut sand = ctx.gradient(t);
            // Wind ripples following the slope.
            let ripple = ((u * aspect * 46.0 + v * 120.0 + fi * 17.0) * std::f32::consts::PI).sin();
            sand = sand * (1.0 + ripple * 0.035 * lit * complexity);
            // Bright crest line.
            let crest_light = smoothstep(0.012, 0.0, (v - crest).abs());
            sand = sand + ctx.gradient(0.97) * crest_light * 0.22;
            color = color.lerp(sand, cover);
        }
        color
    }
}

// ---------------------------------------------------------------------------
// 044. Liquid Chrome
// ---------------------------------------------------------------------------

simple_generator!(
    LiquidChrome,
    ChromeScene,
    GeneratorInfo {
        id: "liquid-chrome",
        name: "Liquid Chrome",
        category: "abstract",
        description: "Reflective chrome blobs with smooth-union signed \
                      distance fields and studio environment reflections.",
        default_palette: "graphite-silver",
        title: "Liquid Chrome Metal Blobs with Studio Reflections",
        keywords: &[
            "liquid chrome",
            "metal",
            "abstract",
            "reflective",
            "blobs",
            "silver",
            "futuristic",
            "background",
            "glossy",
            "3d render",
            "metallic",
            "smooth",
            "mercury",
            "premium",
            "technology",
            "sculpture",
            "shiny",
            "dark",
            "modern",
            "fluid",
        ],
    }
);

impl PreparedScene for ChromeScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        let px = (u - 0.5) * aspect * 2.0;
        let py = (v - 0.5) * 2.0;
        // Metaball field from seeded blob centers.
        let field = |x: f32, y: f32| {
            let mut sum = 0.0;
            for i in 0..7 {
                let fi = i as f32;
                let cx = (hash01(i, 11, self.seed) - 0.5) * 2.3 * aspect * 0.62;
                let cy = (hash01(i, 23, self.seed) - 0.5) * 1.05;
                let r = 0.13 + 0.15 * hash01(i, 37, self.seed) + fi * 0.003;
                let d2 = (x - cx) * (x - cx) + (y - cy) * (y - cy);
                sum += (r * r) / (d2 + 0.012);
            }
            sum
        };
        // Dark studio backdrop with a soft horizon glow.
        let mut color = LinearRgb::from_hex("#0A0E14")
            .unwrap_or(LinearRgb::BLACK)
            .lerp(
                LinearRgb::from_hex("#1C2A38").unwrap_or(LinearRgb::BLACK),
                smoothstep(0.15, 0.85, v),
            );
        let f = field(px, py);
        let mask = smoothstep(0.92, 1.02, f);
        if mask > 0.0 {
            // Normal from field gradient, treated as a height surface.
            let e = 0.01;
            let gx = field(px + e, py) - field(px - e, py);
            let gy = field(px, py + e) - field(px, py - e);
            let nx = -gx * 1.4;
            let ny = -gy * 1.4;
            let nz = 1.0;
            let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            let (nx, ny, nz) = (nx * inv, ny * inv, nz * inv);
            // Studio environment: bright softbox above, dark floor below,
            // warm accent from the left.
            let env_t = clamp01(0.68 - ny * 1.05 + nx * 0.10);
            let mut env = ctx.gradient(env_t);
            let softbox = smoothstep(0.05, 0.92, -ny) * 0.55;
            env = env + LinearRgb::WHITE * softbox * 1.3;
            let warm = smoothstep(0.55, 0.98, -nx) * smoothstep(0.55, 0.95, nz) * 0.18;
            env = env + LinearRgb::new(0.55, 0.32, 0.12) * warm;
            let fresnel = (1.0 - nz).powf(3.0);
            env = env * (0.75 + fresnel * 0.9);
            color = color.lerp(env * (0.45 + 0.55 * complexity + 0.45), mask);
        }
        // Contact shadow under the blobs.
        let shadow = smoothstep(1.4, 0.5, f) * smoothstep(0.55, 0.95, v);
        color = color * (1.0 - shadow * 0.25 * (1.0 - mask));
        color
    }
}

// ---------------------------------------------------------------------------
// 051. Golden Guilloche
// ---------------------------------------------------------------------------

simple_generator!(
    GoldenGuilloche,
    GuillocheScene,
    GeneratorInfo {
        id: "golden-guilloche",
        name: "Golden Guilloche",
        category: "geometric",
        description: "Intricate parametric rosettes with controlled line \
                      spacing and fine golden curves on a dark ground.",
        default_palette: "obsidian-gold",
        title: "Golden Guilloche Rosette Pattern on Dark Premium Background",
        keywords: &[
            "guilloche",
            "gold",
            "rosette",
            "pattern",
            "luxury",
            "geometric",
            "ornamental",
            "security print",
            "certificate",
            "dark",
            "background",
            "elegant",
            "lines",
            "symmetry",
            "premium",
            "decorative",
            "fine art",
            "engraving",
            "classic",
            "abstract",
        ],
    }
);

impl PreparedScene for GuillocheScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        let r = px.hypot(py);
        let theta = py.atan2(px);
        // Dark radial ground.
        let mut color = ctx.gradient(clamp01(0.16 - r * 0.18));
        // Three interlaced rosette families.
        let families = [
            (12.0_f32, 26.0_f32, 1.0_f32),
            (18.0, 38.0, 0.75),
            (7.0, 15.0, 0.9),
        ];
        let mut line_glow = 0.0;
        for (i, (petals, rings, weight)) in families.iter().enumerate() {
            let seed_phase = hash01(i as i64, 41, self.seed) * std::f32::consts::TAU;
            let phase = theta * petals
                + seed_phase
                + (r * rings - i as f32 * 2.1).sin() * 2.6
                + r * rings * 0.55;
            let wave = phase.sin().abs();
            let line = smoothstep(0.16, 0.02, wave);
            let envelope = smoothstep(0.52, 0.30, r) * smoothstep(0.015, 0.07, r);
            line_glow += line * envelope * weight;
        }
        // Concentric medallion rings.
        let ring_wave = (r * 90.0).sin().abs();
        let rings = smoothstep(0.22, 0.05, ring_wave) * smoothstep(0.30, 0.12, r);
        line_glow += rings * 0.5;
        let gold = ctx.gradient(0.62 + clamp01(line_glow) * 0.38) * 1.35;
        color = color.lerp(gold, clamp01(line_glow) * (0.35 + 0.65 * complexity));
        color = color + ctx.gradient(0.95) * clamp01(line_glow - 0.85) * 0.7;
        color
    }
}

// ---------------------------------------------------------------------------
// 071. Julia Sapphire
// ---------------------------------------------------------------------------

simple_generator!(
    JuliaSapphire,
    JuliaScene,
    GeneratorInfo {
        id: "julia-sapphire",
        name: "Julia Sapphire",
        category: "optical",
        description: "High-detail Julia fractal with orbit traps, smooth \
                      escape coloring and sapphire-inspired gradients.",
        default_palette: "sapphire-gold",
        title: "Sapphire Julia Fractal with Golden Orbit Trap Highlights",
        keywords: &[
            "julia set",
            "fractal",
            "sapphire",
            "mathematical",
            "abstract",
            "blue",
            "gold",
            "spiral",
            "complex",
            "background",
            "science",
            "geometry",
            "infinite",
            "pattern",
            "wallpaper",
            "digital art",
            "recursive",
            "elegant",
            "dark",
            "glow",
        ],
    }
);

impl PreparedScene for JuliaScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let complexity = ctx.complexity(u, v);
        // Seed picks a point near the classic dendrite/spiral family.
        let family = [
            (-0.800, 0.156),
            (-0.701, 0.270),
            (-0.835, -0.232),
            (0.285, 0.010),
            (-0.726, 0.188),
        ];
        let pick = (hash01(5, 9, self.seed) * family.len() as f32) as usize;
        let (cx, cy) = family[pick.min(family.len() - 1)];
        let zoom = 1.18;
        let mut zx = (u - 0.5) * aspect * 2.0 * zoom;
        let mut zy = (v - 0.5) * 2.0 * zoom;
        let max_iter = 190;
        let mut iter = 0;
        let mut trap = f32::MAX;
        while iter < max_iter {
            let x2 = zx * zx;
            let y2 = zy * zy;
            if x2 + y2 > 256.0 {
                break;
            }
            trap = trap.min((zx - 0.35).hypot(zy + 0.2));
            zy = 2.0 * zx * zy + cy;
            zx = x2 - y2 + cx;
            iter += 1;
        }
        if iter >= max_iter {
            // Interior: deep sapphire with a faint trap glow at the rim.
            let rim = smoothstep(0.30, 0.02, trap);
            return ctx.gradient(0.05) + ctx.gradient(0.62) * rim * 0.30;
        }
        // Smooth escape count.
        let mag = (zx * zx + zy * zy).sqrt().max(1.000_1);
        let smooth = iter as f32 + 1.0 - mag.ln().log2().max(0.0);
        let band = (smooth * 0.055).fract();
        let depth = clamp01((smooth / 46.0).powf(0.55));
        let t = clamp01(0.06 + depth * 0.55 + band * 0.34);
        let mut color = ctx.gradient(t) * (0.55 + depth * 0.85);
        // Orbit-trap golden filaments.
        let filament = smoothstep(0.16, 0.015, trap) * complexity;
        color = color.lerp(ctx.gradient(0.93) * 1.3, filament * 0.8);
        color
    }
}
