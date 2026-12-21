//! Phase 6 generators: the complete 100-design collection.

use crate::color::LinearRgb;
use crate::engine::{Generator, GeneratorInfo, PreparedScene, RenderContext};
use crate::generators::star_field;
use crate::generators3::{Grid, grid_size, voronoi_cell};
use crate::noise::{clamp01, curl, fbm, hash01, ridged, smoothstep, value_noise};
use crate::sdf::{
    Hit, Material, SdfSceneDef, Vec3, render, rotate_x, rotate_y, sd_box, sd_cylinder,
    sd_round_box, sd_sphere, sd_torus, smooth_union, union,
};

macro_rules! simple_generator {
    ($gen:ident, $scene:ident, $info:expr) => {
        pub struct $gen;
        struct $scene {
            seed: u64,
        }
        impl Generator for $gen {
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

macro_rules! sdf_generator {
    ($gen:ident, $scene:ident, $info:expr) => {
        pub struct $gen;
        struct $scene {
            seed: u64,
        }
        impl Generator for $gen {
            fn info(&self) -> GeneratorInfo {
                $info
            }
            fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
                Box::new($scene {
                    seed: ctx.geometry_seed,
                })
            }
        }
        impl PreparedScene for $scene {
            fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
                render(
                    &SeededScene {
                        inner: self,
                        seed: self.seed,
                    },
                    ctx,
                    u,
                    v,
                )
            }
        }
    };
}

macro_rules! particle_generator {
    ($gen:ident, $scene:ident, $info:expr, $build:expr, $shade:expr) => {
        pub struct $gen;
        struct $scene {
            density: Grid,
            seed: u64,
        }
        impl Generator for $gen {
            fn info(&self) -> GeneratorInfo {
                $info
            }
            fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
                let (w, h) = grid_size(ctx);
                let mut density = Grid::new(w, h);
                let build: fn(&mut Grid, &RenderContext) = $build;
                build(&mut density, ctx);
                Box::new($scene {
                    density,
                    seed: ctx.geometry_seed,
                })
            }
        }
        impl PreparedScene for $scene {
            fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
                let shade: fn(&Grid, u64, &RenderContext, f32, f32) -> LinearRgb = $shade;
                shade(&self.density, self.seed, ctx, u, v)
            }
        }
    };
}

struct SeededScene<'a, S> {
    inner: &'a S,
    seed: u64,
}

impl<S: SdfSceneDef> SdfSceneDef for SeededScene<'_, S> {
    fn map(&self, p: Vec3) -> Hit {
        self.inner.map(p)
    }
    fn seed(&self) -> u64 {
        self.seed
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        self.inner.camera()
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        self.inner.background(ctx, dir)
    }
    fn fog(&self) -> f32 {
        self.inner.fog()
    }
}

fn info(
    id: &'static str,
    name: &'static str,
    category: &'static str,
    description: &'static str,
    palette: &'static str,
    title: &'static str,
    keywords: &'static [&'static str],
) -> GeneratorInfo {
    GeneratorInfo {
        id,
        name,
        category,
        description,
        default_palette: palette,
        title,
        keywords,
    }
}

// --- Luxury -----------------------------------------------------------------
simple_generator!(
    VelvetDrape,
    VelvetScene,
    info(
        "velvet-drape",
        "Velvet Drape",
        "luxury",
        "Deep velvet curtain folds with soft sheen.",
        "dark-burgundy",
        "Velvet Curtain Drape Luxury Background",
        &["velvet", "curtain", "drape", "luxury", "fabric", "theatre"]
    )
);
impl PreparedScene for VelvetScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let warp = fbm(u * aspect * 2.0, v * 1.2, self.seed, 3);
        let phase = (u * aspect * 5.5 + warp * 1.6) * std::f32::consts::TAU;
        let fold = 0.5 + 0.5 * phase.sin();
        let sheen = fold.powf(6.0);
        let mut color = ctx.gradient(0.10 + fold * 0.55);
        color = color + ctx.gradient(0.92) * sheen * 0.28;
        color * (1.08 - v * 0.30)
    }
}

sdf_generator!(
    MarbleColumns,
    ColumnsScene,
    info(
        "marble-columns",
        "Marble Columns",
        "luxury",
        "Classical marble columns with capitals in a bright hall.",
        "pearl-white",
        "Marble Columns Classical Hall Architecture",
        &[
            "marble",
            "columns",
            "classical",
            "hall",
            "architecture",
            "luxury"
        ]
    )
);
impl SdfSceneDef for ColumnsScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = (p.y, Material::new(0.84, 0.6, 0.0));
        for i in 0..5 {
            let x = (i as f32 - 2.0) * 1.7;
            let z = -1.2 - (i as f32 - 2.0).abs() * 0.4;
            let shaft = (
                sd_cylinder(p - Vec3::new(x, 1.6, z), 1.6, 0.34),
                Material::new(0.88, 0.35, 0.05),
            );
            let capital = (
                sd_round_box(p - Vec3::new(x, 3.32, z), Vec3::new(0.48, 0.14, 0.48), 0.04),
                Material::new(0.80, 0.4, 0.05),
            );
            let base = (
                sd_round_box(p - Vec3::new(x, 0.12, z), Vec3::new(0.48, 0.12, 0.48), 0.04),
                Material::new(0.80, 0.4, 0.05),
            );
            scene = union(scene, union(shaft, union(capital, base)));
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 6.4), Vec3::new(0.0, 1.6, -1.2), 44.0)
    }
}

simple_generator!(
    DiamondSparkle,
    DiamondScene,
    info(
        "diamond-sparkle",
        "Diamond Sparkle",
        "luxury",
        "Brilliant diamond facets with spectral sparkle bursts.",
        "arctic-crystal",
        "Diamond Facets Sparkle Luxury Background",
        &[
            "diamond",
            "sparkle",
            "facets",
            "luxury",
            "jewel",
            "brilliant"
        ]
    )
);
impl PreparedScene for DiamondScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let (f1, f2, cell) = voronoi_cell(u * aspect * 7.0, v * 7.0, self.seed);
        let edge = smoothstep(0.01, 0.06, f2 - f1);
        let mut color = ctx.gradient(0.25 + cell * 0.65) * (0.35 + edge * 0.85);
        let sparkle = hash01((u * 700.0) as i64, (v * 700.0) as i64, self.seed ^ 0x59A2);
        let burst = smoothstep(0.995, 1.0, sparkle);
        color = color + ctx.gradient(1.0) * burst * 1.6;
        let _ = f1;
        color
    }
}

simple_generator!(
    ArtDecoSunburst,
    DecoScene,
    info(
        "art-deco-sunburst",
        "Art Deco Sunburst",
        "luxury",
        "Art deco sunburst rays with gold arcs and geometric fan.",
        "obsidian-gold",
        "Art Deco Sunburst Gold Geometric Background",
        &[
            "art deco",
            "sunburst",
            "gold",
            "geometric",
            "vintage",
            "luxury"
        ]
    )
);
impl PreparedScene for DecoScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.92;
        let r = px.hypot(py);
        let theta = py.atan2(px);
        let rays = smoothstep(0.25, 0.75, (theta * 24.0).sin() * 0.5 + 0.5);
        let arcs = smoothstep(0.92, 1.0, (r * 7.0).fract());
        let fan = smoothstep(0.85, 0.80, r);
        let mut color = ctx.gradient(0.05);
        color = color.lerp(ctx.gradient(0.35), rays * fan * 0.8);
        color = color + ctx.gradient(0.90) * arcs * fan * 0.8;
        color = color + ctx.gradient(0.85) * smoothstep(0.16, 0.13, r) * 0.9;
        let _ = self.seed;
        color
    }
}

simple_generator!(
    LacquerWaves,
    LacquerScene,
    info(
        "lacquer-waves",
        "Lacquer Waves",
        "luxury",
        "Glossy lacquer waves with gold dust in deep troughs.",
        "dark-burgundy",
        "Lacquer Waves Glossy Luxury Abstract Background",
        &[
            "lacquer",
            "waves",
            "glossy",
            "luxury",
            "abstract",
            "gold dust"
        ]
    )
);
impl PreparedScene for LacquerScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let warp = fbm(u * aspect * 2.4, v * 2.4, self.seed, 4);
        let wave = (v * 7.0 + warp * 3.2).sin() * 0.5 + 0.5;
        let gloss = wave.powf(8.0);
        let mut color = ctx.gradient(0.08 + wave * 0.5);
        color = color + ctx.gradient(0.95) * gloss * 0.45;
        let dust = hash01((u * 900.0) as i64, (v * 900.0) as i64, self.seed ^ 0xD057);
        color = color + ctx.gradient(0.85) * smoothstep(0.997, 1.0, dust) * (1.0 - wave);
        color
    }
}

simple_generator!(
    SilkGoldWaves,
    SilkGoldScene,
    info(
        "silk-gold-waves",
        "Silk Gold Waves",
        "luxury",
        "Flowing gold silk waves with luminous crests.",
        "champagne-beige",
        "Gold Silk Waves Luxury Fabric Background",
        &[
            "gold silk",
            "waves",
            "fabric",
            "luxury",
            "flowing",
            "elegant"
        ]
    )
);
impl PreparedScene for SilkGoldScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let warp = fbm(u * aspect * 1.8, v * 1.8, self.seed, 4);
        let phase = (v * 3.4 + u * 1.2 + warp * 2.2) * std::f32::consts::TAU;
        let fold = 0.5 + 0.5 * phase.sin();
        let mut color = ctx.gradient(0.18 + fold * 0.68);
        color = color + ctx.gradient(0.99) * fold.powf(10.0) * 0.5;
        color
    }
}

// --- Cosmic -----------------------------------------------------------------
sdf_generator!(
    PlanetRings,
    PlanetScene,
    info(
        "planet-rings",
        "Planet Rings",
        "cosmic",
        "Ringed planet with banded atmosphere over starfield.",
        "cosmic-dust",
        "Ringed Planet Space Astronomy Background",
        &["planet", "rings", "space", "astronomy", "saturn", "cosmic"]
    )
);
impl SdfSceneDef for PlanetScene {
    fn map(&self, p: Vec3) -> Hit {
        let planet = (
            sd_sphere(p - Vec3::new(0.0, 1.35, -1.0), 1.25),
            Material::new(0.55, 0.7, 0.0),
        );
        let ring_q = rotate_x(p - Vec3::new(0.0, 1.35, -1.0), 1.25);
        let ring = (sd_torus(ring_q, 2.05, 0.10), Material::new(0.85, 0.5, 0.2));
        union(planet, ring)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 6.2), Vec3::new(0.0, 1.25, -1.0), 42.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.02 + dir.y * 0.08))
    }
}

simple_generator!(
    EclipseCorona,
    EclipseScene,
    info(
        "eclipse-corona",
        "Eclipse Corona",
        "cosmic",
        "Total solar eclipse with streaming corona and diamond ring.",
        "golden-hour",
        "Solar Eclipse Corona Astronomy Background",
        &["eclipse", "corona", "sun", "astronomy", "space", "dramatic"]
    )
);
impl PreparedScene for EclipseScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.46;
        let r = px.hypot(py);
        let theta = py.atan2(px);
        let streamers = fbm(theta.cos() * 2.0 + 5.0, theta.sin() * 2.0, self.seed, 4);
        let corona = (-((r - 0.24) * (5.5 - streamers * 3.0))).exp() * smoothstep(0.22, 0.26, r);
        let mut color = ctx.gradient(0.03);
        color = color
            + ctx.gradient(0.95) * star_field(u, v, aspect, 90.0, self.seed ^ 0x57A2, 0.99) * 0.7;
        color = color + ctx.gradient(0.92) * corona * 1.3;
        color = color.lerp(ctx.gradient(0.01), smoothstep(0.245, 0.235, r));
        let diamond = (-((px - 0.17).powi(2) + (py + 0.17).powi(2)) * 220.0).exp();
        color = color + ctx.gradient(1.0) * diamond * 1.8;
        color
    }
}

particle_generator!(
    MeteorShower,
    MeteorScene,
    info(
        "meteor-shower",
        "Meteor Shower",
        "cosmic",
        "Meteor streaks raining through a starry night sky.",
        "midnight-navy",
        "Meteor Shower Night Sky Astronomy Background",
        &[
            "meteor",
            "shower",
            "shooting stars",
            "night sky",
            "space",
            "astronomy"
        ]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..130i64 {
            let mut x = hash01(i, 3, ctx.particle_seed) * 1.2 - 0.1;
            let mut y = hash01(i, 5, ctx.particle_seed) * 0.8;
            let len = 26 + (hash01(i, 7, ctx.particle_seed) * 40.0) as usize;
            for step in 0..len {
                density.splat(x, y, 1.0, 0.10 * (1.0 - step as f32 / len as f32));
                x -= 0.0038;
                y += 0.0052;
            }
        }
    },
    |density: &Grid, seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let mut color = ctx.gradient(clamp01(0.04 + v * 0.10));
        color = color
            + ctx.gradient(0.95) * star_field(u, v, ctx.aspect(), 110.0, seed ^ 0x57A2, 0.985);
        let d = density.sample(u, v);
        color + ctx.gradient(0.92) * d * 1.8
    }
);

simple_generator!(
    NebulaPillars,
    PillarsScene,
    info(
        "nebula-pillars",
        "Nebula Pillars",
        "cosmic",
        "Towering nebula gas pillars backlit by young stars.",
        "cosmic-violet",
        "Nebula Pillars Star Formation Space Background",
        &[
            "nebula",
            "pillars",
            "gas clouds",
            "space",
            "star formation",
            "cosmic"
        ]
    )
);
impl PreparedScene for PillarsScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let columns = ridged(u * aspect * 3.2, v * 0.9, self.seed, 5);
        let gas = fbm(u * aspect * 4.0, v * 4.0, self.seed ^ 0x6A5, 5);
        let pillar = smoothstep(0.45, 0.85, columns) * smoothstep(1.05, 0.35, v);
        let mut color = ctx.gradient(clamp01(0.05 + gas * 0.4));
        color = color.lerp(ctx.gradient(0.22), pillar * 0.85);
        color = color + ctx.gradient(0.85) * pillar * smoothstep(0.7, 0.95, columns) * 0.5;
        color =
            color + ctx.gradient(0.97) * star_field(u, v, aspect, 100.0, self.seed ^ 0x57A2, 0.988);
        color
    }
}

particle_generator!(
    SupernovaRemnant,
    SupernovaScene,
    info(
        "supernova-remnant",
        "Supernova Remnant",
        "cosmic",
        "Expanding supernova shell of glowing filaments.",
        "volcanic-magma",
        "Supernova Remnant Explosion Space Background",
        &[
            "supernova",
            "explosion",
            "remnant",
            "space",
            "filaments",
            "cosmic"
        ]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        let aspect = ctx.aspect();
        for i in 0..9000i64 {
            let angle = hash01(i, 11, ctx.particle_seed) * std::f32::consts::TAU;
            let r = 0.30 + (hash01(i, 13, ctx.particle_seed) - 0.5) * 0.16;
            let x = 0.5 + angle.cos() * r / aspect.max(0.6);
            let y = 0.5 + angle.sin() * r;
            density.splat(x, y, 1.2, 0.05 + hash01(i, 17, ctx.particle_seed) * 0.08);
        }
    },
    |density: &Grid, seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let mut color = ctx.gradient(0.02);
        color = color
            + ctx.gradient(0.95) * star_field(u, v, ctx.aspect(), 90.0, seed ^ 0x57A2, 0.99) * 0.8;
        let d = density.sample(u, v);
        color + ctx.gradient(0.75) * d * 1.6 + ctx.gradient(0.97) * d.powf(2.0)
    }
);

particle_generator!(
    MilkyWayBand,
    MilkyWayScene,
    info(
        "milky-way-band",
        "Milky Way Band",
        "cosmic",
        "Dense milky way star band with dark dust lanes.",
        "deep-space-blue",
        "Milky Way Galaxy Band Night Sky Background",
        &[
            "milky way",
            "galaxy",
            "stars",
            "night sky",
            "dust lane",
            "astronomy"
        ]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..24000i64 {
            let t = hash01(i, 19, ctx.particle_seed);
            let spread = (hash01(i, 23, ctx.particle_seed) - 0.5)
                * (hash01(i, 29, ctx.particle_seed) - 0.5)
                * 0.85;
            let x = t;
            let y = 0.78 - t * 0.55 + spread;
            density.splat(x, y, 1.0, 0.035 + hash01(i, 31, ctx.particle_seed) * 0.06);
        }
    },
    |density: &Grid, seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let mut color = ctx.gradient(clamp01(0.03 + v * 0.06));
        color = color
            + ctx.gradient(0.95) * star_field(u, v, ctx.aspect(), 130.0, seed ^ 0x57A2, 0.982);
        let dust = fbm(u * ctx.aspect() * 5.0, v * 5.0, seed ^ 0xD057, 4);
        let d = density.sample(u, v) * (0.35 + dust * 0.9);
        color + ctx.gradient(0.80) * d * 1.5
    }
);

// --- Technology -------------------------------------------------------------
particle_generator!(
    DnaHelix,
    DnaScene,
    info(
        "dna-helix",
        "DNA Helix",
        "technology",
        "Double helix strands with connecting rungs, biotechnology art.",
        "electric-cyan",
        "DNA Double Helix Biotechnology Background",
        &[
            "dna",
            "helix",
            "biotechnology",
            "genetics",
            "science",
            "molecule"
        ]
    ),
    |density: &mut Grid, _ctx: &RenderContext| {
        for i in 0..260 {
            let t = i as f32 / 259.0;
            let x = 0.08 + t * 0.84;
            let phase = t * std::f32::consts::TAU * 3.2;
            let y1 = 0.5 + phase.sin() * 0.26;
            let y2 = 0.5 - phase.sin() * 0.26;
            density.splat(x, y1, 2.2, 0.16);
            density.splat(x, y2, 2.2, 0.16);
            if i % 9 == 0 {
                for s in 0..=8 {
                    let y = y1 + (y2 - y1) * s as f32 / 8.0;
                    density.splat(x, y, 1.0, 0.05);
                }
            }
        }
    },
    |density: &Grid, _seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.04 + v * 0.08));
        let d = density.sample(u, v);
        color + ctx.gradient(0.80) * d * 1.7 + ctx.gradient(0.97) * d.powf(2.0) * 0.8
    }
);

simple_generator!(
    NeuralNetwork,
    NeuralScene,
    info(
        "neural-network",
        "Neural Network",
        "technology",
        "Neural network nodes and connections, artificial intelligence art.",
        "electric-cyan",
        "Neural Network Artificial Intelligence Background",
        &[
            "neural network",
            "ai",
            "nodes",
            "connections",
            "technology",
            "data"
        ]
    )
);
impl PreparedScene for NeuralScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.04 + v * 0.08));
        let nodes = 26i64;
        let node_pos = |i: i64| {
            (
                0.06 + hash01(i, 37, self.seed) * 0.88,
                0.08 + hash01(i, 41, self.seed) * 0.84,
            )
        };
        let mut line = 0.0f32;
        let mut glow = 0.0f32;
        for i in 0..nodes {
            let (ax, ay) = node_pos(i);
            let d = ((u - ax) * aspect).hypot(v - ay);
            glow = glow.max((-d * d * 900.0).exp());
            for j in (i + 1)..nodes {
                let (bx, by) = node_pos(j);
                let dist = ((ax - bx) * aspect).hypot(ay - by);
                if dist > 0.42 {
                    continue;
                }
                let px = (u - ax) * aspect;
                let py = v - ay;
                let ex = (bx - ax) * aspect;
                let ey = by - ay;
                let t = clamp01((px * ex + py * ey) / (ex * ex + ey * ey).max(1e-6));
                let dd = (px - ex * t).hypot(py - ey * t);
                line = line.max(smoothstep(0.004, 0.001, dd) * (1.0 - dist / 0.42));
            }
        }
        color = color + ctx.gradient(0.65) * line * 0.55;
        color = color + ctx.gradient(0.95) * glow * 1.1;
        color
    }
}

simple_generator!(
    HologramGlobe,
    GlobeScene,
    info(
        "hologram-globe",
        "Hologram Globe",
        "technology",
        "Wireframe hologram globe with latitude and longitude lines.",
        "electric-cyan",
        "Hologram Globe Wireframe Technology Background",
        &[
            "hologram",
            "globe",
            "wireframe",
            "technology",
            "earth",
            "digital"
        ]
    )
);
impl PreparedScene for GlobeScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        let r2 = px * px + py * py;
        let mut color = ctx.gradient(clamp01(0.03 + v * 0.07));
        if r2 < 0.16 {
            let z = (0.16 - r2).sqrt();
            let lon = px.atan2(z);
            let lat = (py / 0.4).asin();
            let line_lon = smoothstep(0.06, 0.01, (lon * 6.0).sin().abs());
            let line_lat = smoothstep(0.06, 0.01, (lat * 6.0).sin().abs());
            let rim = smoothstep(0.14, 0.16, r2);
            let land = fbm(lon * 2.2 + 4.0, lat * 2.2, self.seed, 4);
            color = color.lerp(ctx.gradient(0.30), smoothstep(0.52, 0.62, land) * 0.7);
            color = color + ctx.gradient(0.88) * line_lon.max(line_lat) * 0.75;
            color = color + ctx.gradient(0.95) * rim * 0.8;
        }
        color
    }
}

simple_generator!(
    QuantumWaves,
    QuantumScene,
    info(
        "quantum-waves",
        "Quantum Waves",
        "technology",
        "Interfering quantum wave functions with probability ripples.",
        "royal-amethyst",
        "Quantum Wave Interference Science Background",
        &[
            "quantum",
            "waves",
            "interference",
            "physics",
            "science",
            "abstract"
        ]
    )
);
impl PreparedScene for QuantumScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let d1 = ((u - 0.36) * aspect).hypot(v - 0.5);
        let d2 = ((u - 0.64) * aspect).hypot(v - 0.5);
        let wave = ((d1 * 46.0).sin() + (d2 * 46.0).sin()) * 0.25 + 0.5;
        let envelope = (-d1 * 1.6).exp() + (-d2 * 1.6).exp();
        let t = clamp01(wave * envelope * 0.85);
        let mut color = ctx.gradient(0.04 + t * 0.8);
        color = color + ctx.gradient(0.97) * smoothstep(0.92, 1.0, wave) * envelope * 0.5;
        let _ = self.seed;
        color
    }
}

sdf_generator!(
    MicrochipMacro,
    ChipScene,
    info(
        "microchip-macro",
        "Microchip Macro",
        "technology",
        "Macro computer chip with gold pins on circuit substrate.",
        "botanical-green",
        "Microchip Macro Computer Processor Technology",
        &[
            "microchip",
            "processor",
            "cpu",
            "technology",
            "macro",
            "electronics"
        ]
    )
);
impl SdfSceneDef for ChipScene {
    fn map(&self, p: Vec3) -> Hit {
        let board = (p.y, Material::new(0.18, 0.6, 0.1));
        let chip = (
            sd_round_box(
                p - Vec3::new(0.0, 0.32, -0.4),
                Vec3::new(1.05, 0.32, 1.05),
                0.06,
            ),
            Material::new(0.08, 0.35, 0.3),
        );
        let die = (
            sd_round_box(
                p - Vec3::new(0.0, 0.68, -0.4),
                Vec3::new(0.55, 0.06, 0.55),
                0.03,
            ),
            Material::new(0.85, 0.15, 0.95),
        );
        let mut scene = union(board, union(chip, die));
        for i in 0..9 {
            let offset = (i as f32 - 4.0) * 0.24;
            for side in [-1.0f32, 1.0] {
                let pin = (
                    sd_box(
                        p - Vec3::new(side * 1.28, 0.10, -0.4 + offset),
                        Vec3::new(0.24, 0.045, 0.07),
                    ),
                    Material::new(0.88, 0.2, 0.95),
                );
                scene = union(scene, pin);
            }
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(2.4, 3.0, 5.2), Vec3::new(0.0, 0.3, -0.4), 42.0)
    }
}

simple_generator!(
    SatelliteOrbit,
    SatelliteScene,
    info(
        "satellite-orbit",
        "Satellite Orbit",
        "technology",
        "Satellite with solar panels orbiting above a planet limb.",
        "deep-space-blue",
        "Satellite Orbit Earth Space Technology",
        &[
            "satellite",
            "orbit",
            "earth",
            "space",
            "technology",
            "solar panels"
        ]
    )
);
impl PreparedScene for SatelliteScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.03 + v * 0.10));
        color =
            color + ctx.gradient(0.95) * star_field(u, v, aspect, 100.0, self.seed ^ 0x57A2, 0.988);
        // Planet limb.
        let planet_d = ((u - 0.5) * aspect).hypot(v - 1.85);
        let limb = smoothstep(1.12, 1.10, planet_d);
        let clouds = fbm(u * aspect * 6.0, v * 6.0, self.seed ^ 0xC10D, 4);
        color = color.lerp(ctx.gradient(0.35 + clouds * 0.4), limb);
        color = color + ctx.gradient(0.90) * smoothstep(0.02, 0.0, (planet_d - 1.11).abs()) * 0.8;
        // Satellite silhouette with panels.
        let sx = (u - 0.62) * aspect;
        let sy = v - 0.30;
        let body = smoothstep(0.055, 0.045, sx.abs().max(sy.abs() * 1.6));
        let panel_l = smoothstep(0.16, 0.15, (sx + 0.22).abs()) * smoothstep(0.05, 0.04, sy.abs());
        let panel_r = smoothstep(0.16, 0.15, (sx - 0.22).abs()) * smoothstep(0.05, 0.04, sy.abs());
        let sat = body.max(panel_l).max(panel_r);
        color = color.lerp(ctx.gradient(0.75), sat);
        color = color.lerp(ctx.gradient(0.45), panel_l.max(panel_r) * 0.8);
        color
    }
}

// --- Nature -----------------------------------------------------------------
simple_generator!(
    WaterfallCliff,
    WaterfallScene,
    info(
        "waterfall-cliff",
        "Waterfall Cliff",
        "nature",
        "Waterfall cascading down a mossy cliff into mist.",
        "botanical-green",
        "Waterfall Cliff Nature Landscape Background",
        &["waterfall", "cliff", "nature", "mist", "river", "landscape"]
    )
);
impl PreparedScene for WaterfallScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let cliff_edge = 0.30 + fbm(v * 3.0, 1.0, self.seed, 3) * 0.22;
        let rock = fbm(u * aspect * 7.0, v * 7.0, self.seed ^ 0x20C4, 5);
        let mut color = ctx.gradient(clamp01(0.55 + v * 0.3));
        let is_cliff = smoothstep(cliff_edge, cliff_edge - 0.03, u).max(smoothstep(
            1.0 - cliff_edge,
            1.03 - cliff_edge,
            u,
        ));
        color = color.lerp(ctx.gradient(0.12 + rock * 0.35), is_cliff);
        let falls = smoothstep(0.16, 0.05, (u - 0.5).abs()) * smoothstep(0.12, 0.3, v);
        let streaks = value_noise(u * aspect * 90.0, v * 6.0, self.seed ^ 0x57EE);
        color = color.lerp(ctx.gradient(0.88), falls * (0.55 + streaks * 0.45));
        let mist = smoothstep(0.72, 1.0, v) * smoothstep(0.35, 0.0, (u - 0.5).abs());
        color = color.lerp(ctx.gradient(0.95), mist * 0.65);
        color
    }
}

simple_generator!(
    AutumnForest,
    AutumnScene,
    info(
        "autumn-forest",
        "Autumn Forest",
        "nature",
        "Autumn forest layers in amber and crimson with falling leaves.",
        "terracotta-earth",
        "Autumn Forest Fall Colors Nature Background",
        &[
            "autumn",
            "forest",
            "fall colors",
            "leaves",
            "nature",
            "season"
        ]
    )
);
impl PreparedScene for AutumnScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.78 - v * 0.5));
        for i in 0..5 {
            let fi = i as f32;
            let ridge = 0.30
                + fi * 0.14
                + (fbm(u * (2.0 + fi), fi * 9.0, self.seed ^ (0xA070 + i as u64), 4) - 0.5) * 0.14;
            let cover = smoothstep(ridge - 0.003, ridge + 0.003, v);
            let canopy = value_noise(
                u * aspect * (30.0 + fi * 12.0),
                v * 30.0,
                self.seed ^ 0xCA90,
            );
            let t = clamp01(0.30 + fi * 0.10 + canopy * 0.35);
            color = color.lerp(ctx.gradient(t), cover);
        }
        color
    }
}

particle_generator!(
    CherryBlossom,
    BlossomScene,
    info(
        "cherry-blossom",
        "Cherry Blossom",
        "nature",
        "Cherry blossom petals drifting on a spring breeze.",
        "soft-peach",
        "Cherry Blossom Petals Spring Nature Background",
        &[
            "cherry blossom",
            "petals",
            "spring",
            "sakura",
            "nature",
            "pink"
        ]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..420i64 {
            let mut x = hash01(i, 43, ctx.particle_seed);
            let mut y = hash01(i, 47, ctx.particle_seed);
            for step in 0..26 {
                density.splat(x, y, 1.8, 0.10 * (1.0 - step as f32 / 40.0));
                x += 0.006 + (step as f32 * 0.4).sin() * 0.002;
                y += 0.007;
            }
        }
    },
    |density: &Grid, _seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.82 - v * 0.35));
        let d = density.sample(u, v);
        color.lerp(ctx.gradient(0.55), clamp01(d * 1.4))
    }
);

simple_generator!(
    CoralReef,
    CoralScene,
    info(
        "coral-reef",
        "Coral Reef",
        "nature",
        "Branching coral reef silhouettes in turquoise water.",
        "ocean-turquoise",
        "Coral Reef Underwater Ocean Nature Background",
        &[
            "coral reef",
            "underwater",
            "ocean",
            "marine",
            "tropical",
            "nature"
        ]
    )
);
impl PreparedScene for CoralScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let rays =
            (0.5 + 0.5 * ((u * aspect * 3.0 + v * 1.5) * std::f32::consts::TAU).sin()).powf(3.0);
        let mut color = ctx.gradient(clamp01(0.72 - v * 0.55)) * (0.85 + rays * 0.3);
        for i in 0..4 {
            let fi = i as f32;
            let ridge = 0.55
                + fi * 0.12
                + (ridged(
                    u * (2.5 + fi * 1.5),
                    fi * 7.0,
                    self.seed ^ (0xC02A + i as u64),
                    4,
                ) - 0.5)
                    * 0.22;
            let cover = smoothstep(ridge - 0.003, ridge + 0.003, v);
            color = color.lerp(ctx.gradient(0.18 + fi * 0.13), cover);
        }
        color
    }
}

simple_generator!(
    LightningStorm,
    LightningScene,
    info(
        "lightning-storm",
        "Lightning Storm",
        "nature",
        "Forked lightning bolt over a stormy night landscape.",
        "midnight-navy",
        "Lightning Storm Night Sky Dramatic Background",
        &[
            "lightning",
            "storm",
            "thunder",
            "night",
            "dramatic",
            "weather"
        ]
    )
);
impl PreparedScene for LightningScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let clouds = fbm(u * aspect * 3.5, v * 3.5, self.seed, 5);
        let mut color = ctx.gradient(clamp01(0.10 + clouds * 0.22 - v * 0.05));
        // Jagged bolt path.
        let mut bolt_x = 0.58f32;
        let mut bolt = 0.0f32;
        let segments = 16;
        for i in 0..segments {
            let t0 = i as f32 / segments as f32;
            let t1 = (i + 1) as f32 / segments as f32;
            let next_x = bolt_x + (hash01(i, 53, self.seed) - 0.5) * 0.11;
            if v >= t0 * 0.78 && v < t1 * 0.78 {
                let local = (v / 0.78 - t0) * segments as f32;
                let cx = bolt_x + (next_x - bolt_x) * local;
                bolt = smoothstep(0.010, 0.002, ((u - cx) * aspect).abs());
            }
            bolt_x = next_x;
        }
        color = color + ctx.gradient(0.85) * bolt * 0.35;
        color = color + ctx.gradient(1.0) * bolt.powf(3.0) * 1.6;
        let ground = smoothstep(0.78, 0.80, v);
        color = color.lerp(ctx.gradient(0.03), ground);
        color
    }
}

simple_generator!(
    RainbowValley,
    RainbowScene,
    info(
        "rainbow-valley",
        "Rainbow Valley",
        "nature",
        "Rainbow arc over green valley hills after rain.",
        "pastel-rainbow",
        "Rainbow Over Green Valley Nature Background",
        &[
            "rainbow",
            "valley",
            "hills",
            "nature",
            "colorful",
            "landscape"
        ]
    )
);
impl PreparedScene for RainbowScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.80 - v * 0.55));
        let r = ((u - 0.5) * aspect).hypot(v - 0.95);
        let band = smoothstep(0.78, 0.74, r) * smoothstep(0.52, 0.56, r);
        let t = clamp01((0.78 - r) / 0.26);
        color = color.lerp(ctx.gradient(t), band * 0.75);
        for i in 0..3 {
            let fi = i as f32;
            let ridge = 0.62
                + fi * 0.13
                + (fbm(u * (1.8 + fi), fi * 8.0, self.seed ^ (0x9A11 + i as u64), 4) - 0.5) * 0.12;
            let cover = smoothstep(ridge - 0.003, ridge + 0.003, v);
            color = color.lerp(ctx.gradient(0.30 + fi * 0.10), cover * 0.9);
        }
        color
    }
}

simple_generator!(
    BambooGrove,
    BambooScene,
    info(
        "bamboo-grove",
        "Bamboo Grove",
        "nature",
        "Bamboo stalks with segmented joints in soft forest light.",
        "botanical-green",
        "Bamboo Grove Forest Nature Background",
        &["bamboo", "grove", "forest", "nature", "green", "zen"]
    )
);
impl PreparedScene for BambooScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.55 - v * 0.3));
        for layer in 0..3 {
            let fl = layer as f32;
            let stalks = 9.0 + fl * 5.0;
            let gx = u * aspect * stalks + fl * 0.37;
            let cell = gx.floor() as i64;
            let frac = gx.fract();
            let lean = (hash01(cell, layer, self.seed) - 0.5) * 0.06 * v;
            let width = 0.10 + fl * 0.05;
            let stalk = smoothstep(width, width * 0.7, (frac - 0.5 - lean).abs());
            let joint = smoothstep(
                0.03,
                0.0,
                ((v * (5.0 + fl) + hash01(cell, 61, self.seed)).fract() - 0.5).abs(),
            );
            let shade = 0.35 + fl * 0.16 - joint * 0.18;
            color = color.lerp(ctx.gradient(clamp01(shade)), stalk);
        }
        color
    }
}

// --- Abstract ---------------------------------------------------------------
simple_generator!(
    TopographicLines,
    TopoScene,
    info(
        "topographic-lines",
        "Topographic Lines",
        "abstract",
        "Topographic contour lines of imaginary terrain.",
        "coffee-cream",
        "Topographic Contour Lines Map Background",
        &[
            "topographic",
            "contour lines",
            "map",
            "terrain",
            "minimal",
            "abstract"
        ]
    )
);
impl PreparedScene for TopoScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let h = fbm(u * aspect * 2.6, v * 2.6, self.seed, 5);
        let contour = smoothstep(0.06, 0.0, ((h * 14.0).fract() - 0.5).abs() - 0.44);
        let index_line = smoothstep(0.03, 0.0, ((h * 2.8).fract() - 0.5).abs() - 0.47);
        let mut color = ctx.gradient(clamp01(0.82 - h * 0.25));
        color = color.lerp(ctx.gradient(0.30), contour * 0.8);
        color = color.lerp(ctx.gradient(0.12), index_line);
        color
    }
}

sdf_generator!(
    BubbleCluster,
    BubbleScene,
    info(
        "bubble-cluster",
        "Bubble Cluster",
        "abstract",
        "Glossy translucent bubble cluster sculpture.",
        "holographic-pearl",
        "Bubble Cluster Glossy Abstract 3D Background",
        &[
            "bubbles",
            "glossy",
            "abstract 3d",
            "spheres",
            "iridescent",
            "render"
        ]
    )
);
impl SdfSceneDef for BubbleScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = (p.y, Material::new(0.85, 0.7, 0.0));
        for i in 0..12i64 {
            let center = Vec3::new(
                (hash01(i, 67, self.seed) - 0.5) * 3.4,
                0.45 + hash01(i, 71, self.seed) * 1.9,
                (hash01(i, 73, self.seed) - 0.5) * 1.6,
            );
            let r = 0.28 + hash01(i, 79, self.seed) * 0.55;
            scene = smooth_union(
                scene,
                (
                    sd_sphere(p - center, r),
                    Material::new(0.35 + hash01(i, 83, self.seed) * 0.5, 0.08, 0.35),
                ),
                0.18,
            );
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.8, 6.0), Vec3::new(0.0, 1.05, 0.0), 42.0)
    }
}

simple_generator!(
    PrismRefraction,
    PrismScene,
    info(
        "prism-refraction",
        "Prism Refraction",
        "abstract",
        "Light beam dispersing through a glass prism into spectrum.",
        "black-ivory",
        "Prism Light Dispersion Spectrum Science Art",
        &[
            "prism",
            "refraction",
            "spectrum",
            "light",
            "physics",
            "rainbow"
        ]
    )
);
impl PreparedScene for PrismScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(0.04);
        // Incoming beam.
        let beam = smoothstep(0.012, 0.003, (v - 0.42 - (u - 0.42) * 0.18).abs())
            * smoothstep(0.42, 0.40, u);
        color = color + ctx.gradient(0.97) * beam * 1.2;
        // Triangle prism.
        let px = (u - 0.5) * aspect;
        let py = v - 0.52;
        let tri = (py + 0.22).max((px * 1.7 - py - 0.10).max(-px * 1.7 - py - 0.10));
        let glass = smoothstep(0.004, -0.004, tri);
        color = color.lerp(ctx.gradient(0.55), glass * 0.45);
        color = color + ctx.gradient(0.95) * smoothstep(0.006, 0.0, tri.abs()) * 0.7;
        // Dispersed fan.
        if u > 0.52 {
            let spread = (u - 0.52) * 0.55;
            let center = 0.50 + (u - 0.52) * 0.22;
            let local = (v - center) / spread.max(0.02);
            if local.abs() < 1.0 {
                let t = clamp01(local * 0.5 + 0.5);
                color = color.lerp(ctx.gradient(t), 0.75 * smoothstep(1.0, 0.85, local.abs()));
            }
        }
        let _ = self.seed;
        color
    }
}

particle_generator!(
    PaintSplash,
    SplashScene,
    info(
        "paint-splash",
        "Paint Splash",
        "abstract",
        "Explosive paint splash droplets radiating outward.",
        "neon-tangerine",
        "Paint Splash Explosion Colorful Abstract Art",
        &[
            "paint splash",
            "explosion",
            "droplets",
            "colorful",
            "abstract art",
            "dynamic"
        ]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        let aspect = ctx.aspect();
        for i in 0..700i64 {
            let angle = hash01(i, 89, ctx.particle_seed) * std::f32::consts::TAU;
            let speed = 0.004 + hash01(i, 97, ctx.particle_seed) * 0.010;
            let mut x = 0.5;
            let mut y = 0.5;
            let steps = 18 + (hash01(i, 101, ctx.particle_seed) * 30.0) as usize;
            for step in 0..steps {
                density.splat(x, y, 1.6, 0.09 * (1.0 - step as f32 / steps as f32));
                x += angle.cos() * speed / aspect.max(0.6);
                y += angle.sin() * speed + 0.0006 * step as f32;
            }
        }
    },
    |density: &Grid, seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(0.92);
        let d = density.sample(u, v);
        let tone = fbm(u * ctx.aspect() * 3.0, v * 3.0, seed ^ 0x70AE, 3);
        color.lerp(ctx.gradient(0.15 + tone * 0.65), clamp01(d * 1.6))
    }
);

simple_generator!(
    GradientMesh,
    MeshScene,
    info(
        "gradient-mesh",
        "Gradient Mesh",
        "abstract",
        "Soft multi-point gradient mesh in pastel tones.",
        "pastel-rainbow",
        "Gradient Mesh Pastel Soft Abstract Background",
        &[
            "gradient mesh",
            "pastel",
            "soft",
            "abstract",
            "modern",
            "background"
        ]
    )
);
impl PreparedScene for MeshScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(0.5);
        let mut total = 0.0f32;
        let mut acc = LinearRgb::new(0.0, 0.0, 0.0);
        for i in 0..7i64 {
            let cx = hash01(i, 103, self.seed);
            let cy = hash01(i, 107, self.seed);
            let d2 = ((u - cx) * aspect).powi(2) + (v - cy).powi(2);
            let w = (-d2 * 5.5).exp();
            acc = acc + ctx.gradient(i as f32 / 6.0) * w;
            total += w;
        }
        if total > 0.001 {
            color = acc * (1.0 / total);
        }
        color
    }
}

particle_generator!(
    ConfettiRibbons,
    ConfettiScene,
    info(
        "confetti-ribbons",
        "Confetti Ribbons",
        "abstract",
        "Celebration confetti ribbons swirling through air.",
        "pastel-rainbow",
        "Confetti Ribbons Celebration Party Background",
        &[
            "confetti",
            "ribbons",
            "celebration",
            "party",
            "colorful",
            "festive"
        ]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..160i64 {
            let mut x = hash01(i, 109, ctx.particle_seed);
            let mut y = hash01(i, 113, ctx.particle_seed) * 0.7;
            let phase = hash01(i, 127, ctx.particle_seed) * std::f32::consts::TAU;
            for step in 0..34 {
                density.splat(x, y, 1.7, 0.11);
                x += (step as f32 * 0.35 + phase).sin() * 0.004;
                y += 0.008;
            }
        }
    },
    |density: &Grid, seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.88 - v * 0.2));
        let d = density.sample(u, v);
        let tone = value_noise(u * ctx.aspect() * 9.0, v * 9.0, seed ^ 0x70AE);
        color.lerp(ctx.gradient(0.10 + tone * 0.8), clamp01(d * 1.5))
    }
);

simple_generator!(
    LiquidMetalWaves,
    LiquidMetalScene,
    info(
        "liquid-metal-waves",
        "Liquid Metal Waves",
        "abstract",
        "Liquid metal surface waves with mirror highlights.",
        "graphite-silver",
        "Liquid Metal Waves Chrome Abstract Background",
        &[
            "liquid metal",
            "chrome",
            "waves",
            "metallic",
            "abstract",
            "reflective"
        ]
    )
);
impl PreparedScene for LiquidMetalScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let h = fbm(u * aspect * 2.2, v * 2.2, self.seed, 5);
        let slope = fbm(u * aspect * 2.2 + 0.08, v * 2.2, self.seed, 5) - h;
        let env = clamp01(0.5 + slope * 9.0 + (v - 0.5) * 0.4);
        let mut color = ctx.gradient(env);
        color = color + ctx.gradient(0.99) * smoothstep(0.92, 1.0, env) * 0.6;
        color
    }
}

// --- Geometric --------------------------------------------------------------
simple_generator!(
    PenroseTiles,
    PenroseScene,
    info(
        "penrose-tiles",
        "Penrose Tiles",
        "geometric",
        "Aperiodic Penrose-style rhombus tiling pattern.",
        "japanese-indigo",
        "Penrose Tiling Aperiodic Geometric Pattern",
        &[
            "penrose",
            "tiling",
            "aperiodic",
            "geometric",
            "pattern",
            "mathematical"
        ]
    )
);
impl PreparedScene for PenroseScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        // Fivefold projection grid (de Bruijn multigrid approximation).
        let mut cell = 0.0f32;
        let mut edge = 1.0f32;
        for k in 0..5 {
            let angle = k as f32 * std::f32::consts::TAU / 5.0;
            let proj = (u - 0.5) * aspect * angle.cos() * 6.0 + (v - 0.5) * angle.sin() * 6.0;
            cell += proj.floor();
            edge = edge.min((proj.fract() - 0.5).abs());
        }
        let tone = hash01(cell as i64, 131, self.seed);
        let mut color = ctx.gradient(0.15 + tone * 0.65);
        color = color.lerp(ctx.gradient(0.95), smoothstep(0.03, 0.0, 0.5 - edge));
        color
    }
}

simple_generator!(
    HexMosaic,
    HexMosaicScene,
    info(
        "hex-mosaic",
        "Hex Mosaic",
        "geometric",
        "Hexagonal mosaic tiles in graduated color.",
        "mediterranean-coast",
        "Hexagonal Mosaic Tiles Geometric Pattern",
        &[
            "hexagon",
            "mosaic",
            "tiles",
            "geometric",
            "pattern",
            "decorative"
        ]
    )
);
impl PreparedScene for HexMosaicScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let scale = 8.0;
        let px = (u - 0.5) * aspect * scale;
        let py = (v - 0.5) * scale;
        let (rx, ry) = (1.0f32, 1.732_050_8f32);
        let ax = px.rem_euclid(rx) - rx * 0.5;
        let ay = py.rem_euclid(ry) - ry * 0.5;
        let bx = (px - rx * 0.5).rem_euclid(rx) - rx * 0.5;
        let by = (py - ry * 0.5).rem_euclid(ry) - ry * 0.5;
        let (gvx, gvy) = if ax * ax + ay * ay < bx * bx + by * by {
            (ax, ay)
        } else {
            (bx, by)
        };
        let d = (gvx.abs() * 0.866 + gvy.abs() * 0.5).max(gvy.abs());
        let cell = hash01(
            ((px - gvx) / rx).round() as i64,
            ((py - gvy) / ry).round() as i64,
            self.seed,
        );
        let grad = clamp01(u * 0.6 + v * 0.4);
        let mut color = ctx.gradient(clamp01(grad * 0.7 + cell * 0.3));
        color = color.lerp(ctx.gradient(0.95), smoothstep(0.03, 0.0, (d - 0.5).abs()));
        color
    }
}

simple_generator!(
    ConcentricArcs,
    ArcsScene,
    info(
        "concentric-arcs",
        "Concentric Arcs",
        "geometric",
        "Concentric arc segments in rhythmic geometric composition.",
        "terracotta-earth",
        "Concentric Arcs Geometric Abstract Poster",
        &[
            "concentric",
            "arcs",
            "geometric",
            "poster",
            "abstract",
            "rhythm"
        ]
    )
);
impl PreparedScene for ArcsScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        let r = px.hypot(py);
        let theta = py.atan2(px);
        let ring = (r * 9.0).floor();
        let segment = ((theta / std::f32::consts::TAU + 0.5) * (6.0 + ring)).floor();
        let tone = hash01(ring as i64, segment as i64, self.seed);
        let gap = smoothstep(0.04, 0.0, ((r * 9.0).fract() - 0.5).abs() - 0.46);
        let mut color = ctx.gradient(0.12 + tone * 0.72);
        color = color.lerp(ctx.gradient(0.92), gap);
        color
    }
}

simple_generator!(
    TriangleMesh,
    TriMeshScene,
    info(
        "triangle-mesh",
        "Triangle Mesh",
        "geometric",
        "Low-poly triangle mesh gradient surface.",
        "electric-cyan",
        "Low Poly Triangle Mesh Geometric Background",
        &[
            "low poly",
            "triangle mesh",
            "geometric",
            "faceted",
            "digital",
            "abstract"
        ]
    )
);
impl PreparedScene for TriMeshScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let scale = 9.0;
        let gx = u * aspect * scale;
        let gy = v * scale;
        let cx = gx.floor() as i64;
        let cy = gy.floor() as i64;
        let fx = gx.fract();
        let fy = gy.fract();
        let upper = if fx + fy > 1.0 { 1i64 } else { 0 };
        let tone = hash01(cx * 3 + upper, cy * 5, self.seed);
        let grad = fbm(u * aspect * 2.0, v * 2.0, self.seed ^ 0x62AD, 3);
        let edge = smoothstep(0.03, 0.0, (fx + fy - 1.0).abs())
            .max(smoothstep(0.03, 0.0, fx.min(1.0 - fx)))
            .max(smoothstep(0.03, 0.0, fy.min(1.0 - fy)));
        let mut color = ctx.gradient(clamp01(grad * 0.75 + tone * 0.35));
        color = color.lerp(ctx.gradient(0.95), edge * 0.5);
        color
    }
}

simple_generator!(
    PhyllotaxisSpiral,
    PhylloScene,
    info(
        "phyllotaxis-spiral",
        "Phyllotaxis Spiral",
        "geometric",
        "Golden-angle phyllotaxis seed spiral pattern.",
        "golden-hour",
        "Phyllotaxis Golden Angle Spiral Nature Pattern",
        &[
            "phyllotaxis",
            "golden angle",
            "spiral",
            "seeds",
            "nature pattern",
            "fibonacci"
        ]
    )
);
impl PreparedScene for PhylloScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        let mut best = f32::MAX;
        let mut best_i = 0usize;
        for i in 0..700 {
            let t = i as f32;
            let angle = t * 2.399_963 + hash01(3, 7, self.seed) * std::f32::consts::TAU;
            let r = 0.018 * t.sqrt();
            let dx = px - angle.cos() * r;
            let dy = py - angle.sin() * r;
            let d = dx * dx + dy * dy;
            if d < best {
                best = d;
                best_i = i;
            }
        }
        let seed_r = 0.010 + (best_i as f32).sqrt() * 0.0006;
        let disc = smoothstep(seed_r, seed_r * 0.75, best.sqrt());
        let t = clamp01(best_i as f32 / 700.0);
        let mut color = ctx.gradient(0.08);
        color = color.lerp(ctx.gradient(0.25 + t * 0.65), disc);
        color
    }
}

simple_generator!(
    OpArtWaves,
    OpArtScene,
    info(
        "op-art-waves",
        "Op Art Waves",
        "geometric",
        "Optical art wavy stripes creating motion illusion.",
        "black-ivory",
        "Op Art Wavy Stripes Optical Illusion Pattern",
        &[
            "op art",
            "optical illusion",
            "stripes",
            "waves",
            "pattern",
            "retro"
        ]
    )
);
impl PreparedScene for OpArtScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let warp = ((u * aspect * 2.2) * std::f32::consts::TAU).sin() * 0.06
            + fbm(u * aspect * 2.0, v * 2.0, self.seed, 3) * 0.05;
        let stripe = ((v + warp) * 22.0).fract();
        let ink = smoothstep(0.48, 0.52, stripe);
        ctx.gradient(0.06).lerp(ctx.gradient(0.94), ink)
    }
}

// --- Optical ----------------------------------------------------------------
simple_generator!(
    MoirePattern,
    MoireScene,
    info(
        "moire-pattern",
        "Moire Pattern",
        "optical",
        "Interfering concentric circle moire pattern.",
        "royal-amethyst",
        "Moire Interference Pattern Optical Art",
        &[
            "moire",
            "interference",
            "optical",
            "pattern",
            "circles",
            "abstract"
        ]
    )
);
impl PreparedScene for MoireScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let d1 = ((u - 0.42) * aspect).hypot(v - 0.5);
        let d2 = ((u - 0.58) * aspect).hypot(v - 0.5);
        let wave = ((d1 * 90.0).sin() + (d2 * 90.0).sin()) * 0.25 + 0.5;
        let _ = self.seed;
        ctx.gradient(clamp01(0.05 + wave * 0.9))
    }
}

simple_generator!(
    DiffractionGrating,
    DiffractionScene,
    info(
        "diffraction-grating",
        "Diffraction Grating",
        "optical",
        "Diffraction grating spectral bands on dark ground.",
        "holographic-pearl",
        "Diffraction Grating Spectral Bands Optical Art",
        &[
            "diffraction",
            "grating",
            "spectrum",
            "optical",
            "holographic",
            "bands"
        ]
    )
);
impl PreparedScene for DiffractionScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let warp = fbm(u * aspect * 2.0, v * 2.0, self.seed, 3);
        let phase = (u * aspect * 3.0 + v * 1.4 + warp * 1.5).fract();
        let band = (phase * std::f32::consts::TAU).sin() * 0.5 + 0.5;
        let mut color = ctx.gradient(clamp01(phase));
        color = color * (0.25 + band * 1.05);
        color
    }
}

simple_generator!(
    LensFlareAbstract,
    FlareScene,
    info(
        "lens-flare-abstract",
        "Lens Flare Abstract",
        "optical",
        "Cinematic lens flare orbs and anamorphic streak.",
        "golden-hour",
        "Lens Flare Cinematic Light Abstract Background",
        &[
            "lens flare",
            "cinematic",
            "light",
            "orbs",
            "anamorphic",
            "glow"
        ]
    )
);
impl PreparedScene for FlareScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.05 + v * 0.12));
        let sx = 0.68;
        let sy = 0.34;
        let d = ((u - sx) * aspect).hypot(v - sy);
        color = color + ctx.gradient(0.97) * (-d * d * 60.0).exp() * 1.6;
        color = color + ctx.gradient(0.85) * (-d * 4.5).exp() * 0.5;
        let streak = (-((v - sy) * 90.0).powi(2)).exp() * (-((u - sx) * 2.2).powi(2)).exp();
        color = color + ctx.gradient(0.90) * streak * 0.9;
        for i in 0..6i64 {
            let t = 0.25 + i as f32 * 0.22;
            let cx = sx + (0.5 - sx) * t;
            let cy = sy + (0.5 - sy) * t;
            let r = 0.03 + hash01(i, 137, self.seed) * 0.07;
            let dd = ((u - cx) * aspect).hypot(v - cy);
            let ring = smoothstep(0.008, 0.0, (dd - r).abs());
            color = color + ctx.gradient(0.35 + i as f32 * 0.1) * ring * 0.45;
        }
        color
    }
}

simple_generator!(
    CausticsPool,
    CausticsScene,
    info(
        "caustics-pool",
        "Caustics Pool",
        "optical",
        "Swimming pool caustics light patterns on blue floor.",
        "ocean-turquoise",
        "Pool Caustics Light Pattern Water Background",
        &[
            "caustics",
            "pool",
            "water light",
            "swimming",
            "pattern",
            "blue"
        ]
    )
);
impl PreparedScene for CausticsScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut p = (u * aspect * 3.0, v * 3.0);
        let mut caustic = 0.0f32;
        for i in 0..4 {
            let fi = i as f32;
            let warp = fbm(p.0 + fi * 3.1, p.1 + fi * 1.7, self.seed, 3);
            p.0 += (warp - 0.5) * 0.9;
            p.1 += (fbm(p.1, p.0, self.seed ^ 0xCA05, 3) - 0.5) * 0.9;
            let cell = voronoi_cell(p.0 * 1.6, p.1 * 1.6, self.seed ^ (0xCA05 + i as u64));
            caustic += smoothstep(0.10, 0.0, cell.1 - cell.0) * (1.0 - fi * 0.18);
        }
        let mut color = ctx.gradient(clamp01(0.45 - v * 0.2));
        color = color + ctx.gradient(0.97) * clamp01(caustic) * 0.75;
        color
    }
}

// --- Particles --------------------------------------------------------------
particle_generator!(
    Fireflies,
    FireflyScene,
    info(
        "fireflies",
        "Fireflies",
        "particles",
        "Glowing fireflies drifting over a dark meadow.",
        "botanical-green",
        "Fireflies Glowing Night Meadow Nature Background",
        &["fireflies", "glowing", "night", "meadow", "nature", "magic"]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..240i64 {
            let mut x = hash01(i, 139, ctx.particle_seed);
            let mut y = 0.35 + hash01(i, 149, ctx.particle_seed) * 0.6;
            for step in 0..20 {
                let pulse = (step as f32 * 0.55 + i as f32).sin() * 0.5 + 0.5;
                density.splat(x, y, 1.7, 0.13 * pulse);
                x += (hash01(i, step, ctx.particle_seed) - 0.5) * 0.008;
                y += (hash01(step, i, ctx.particle_seed) - 0.5) * 0.006;
            }
        }
    },
    |density: &Grid, _seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.06 + v * 0.10));
        let d = density.sample(u, v);
        color + ctx.gradient(0.92) * d * 1.9
    }
);

particle_generator!(
    SnowGlobe,
    SnowScene,
    info(
        "snow-globe",
        "Snow Globe",
        "particles",
        "Falling snowflakes over a winter night gradient.",
        "frozen-lake",
        "Falling Snow Winter Night Background",
        &["snow", "snowflakes", "winter", "falling", "night", "season"]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..900i64 {
            let mut x = hash01(i, 151, ctx.particle_seed);
            let mut y = hash01(i, 157, ctx.particle_seed);
            let size = 0.8 + hash01(i, 163, ctx.particle_seed) * 1.8;
            for _ in 0..7 {
                density.splat(x, y, size, 0.16);
                x += 0.0022;
                y += 0.006;
            }
        }
    },
    |density: &Grid, _seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.18 + v * 0.35));
        let d = density.sample(u, v);
        color.lerp(ctx.gradient(0.98), clamp01(d * 1.5))
    }
);

particle_generator!(
    PollenDrift,
    PollenScene,
    info(
        "pollen-drift",
        "Pollen Drift",
        "particles",
        "Golden pollen drifting in warm afternoon light.",
        "golden-hour",
        "Golden Pollen Drift Warm Light Nature Background",
        &["pollen", "golden", "drift", "warm light", "nature", "bokeh"]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        for i in 0..650i64 {
            let mut x = hash01(i, 167, ctx.particle_seed);
            let mut y = hash01(i, 173, ctx.particle_seed);
            for _ in 0..9 {
                density.splat(x, y, 1.4, 0.10);
                x += 0.004;
                y -= 0.0025;
            }
        }
    },
    |density: &Grid, _seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.30 + v * 0.35));
        let d = density.sample(u, v);
        color + ctx.gradient(0.95) * d * 1.5
    }
);

particle_generator!(
    EmberRise,
    EmberScene,
    info(
        "ember-rise",
        "Ember Rise",
        "particles",
        "Glowing embers rising from darkness with curl drift.",
        "volcanic-magma",
        "Rising Embers Fire Sparks Dark Background",
        &["embers", "sparks", "fire", "rising", "dark", "dramatic"]
    ),
    |density: &mut Grid, ctx: &RenderContext| {
        let aspect = ctx.aspect();
        for i in 0..520i64 {
            let mut x = 0.15 + hash01(i, 179, ctx.particle_seed) * 0.7;
            let mut y = 0.98;
            for step in 0..60 {
                let fade = 1.0 - step as f32 / 60.0;
                density.splat(x, y, 1.2, 0.12 * fade);
                let (cx, _cy) = curl(x * aspect * 3.0, y * 3.0, ctx.geometry_seed);
                x += cx * 0.004;
                y -= 0.011 + hash01(i, step, ctx.particle_seed) * 0.004;
                if y < 0.0 {
                    break;
                }
            }
        }
    },
    |density: &Grid, _seed: u64, ctx: &RenderContext, u: f32, v: f32| {
        let color = ctx.gradient(clamp01(0.02 + (1.0 - v) * 0.05));
        let d = density.sample(u, v);
        color + ctx.gradient(0.85) * d * 1.8 + ctx.gradient(0.99) * d.powf(2.0)
    }
);

// --- Architecture -----------------------------------------------------------
sdf_generator!(
    SpiralStaircase,
    StairScene,
    info(
        "spiral-staircase",
        "Spiral Staircase",
        "architecture",
        "Spiral staircase winding around a central column.",
        "warm-sandstone",
        "Spiral Staircase Architecture Interior Background",
        &[
            "spiral staircase",
            "architecture",
            "interior",
            "steps",
            "design",
            "building"
        ]
    )
);
impl SdfSceneDef for StairScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = (p.y, Material::new(0.70, 0.7, 0.0));
        let column = (
            sd_cylinder(p - Vec3::new(0.0, 1.9, -0.4), 1.9, 0.30),
            Material::new(0.78, 0.5, 0.05),
        );
        scene = union(scene, column);
        for i in 0..22 {
            let t = i as f32 / 21.0;
            let angle = t * std::f32::consts::TAU * 1.6;
            let center = Vec3::new(
                angle.cos() * 0.95,
                0.18 + t * 3.3,
                -0.4 + angle.sin() * 0.95,
            );
            let step = (
                sd_round_box(
                    rotate_y(p - center, -angle),
                    Vec3::new(0.72, 0.07, 0.34),
                    0.03,
                ),
                Material::new(0.55 + t * 0.3, 0.55, 0.05),
            );
            scene = union(scene, step);
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(3.2, 2.6, 5.6), Vec3::new(0.0, 1.7, -0.4), 44.0)
    }
}

sdf_generator!(
    GlassDome,
    DomeScene,
    info(
        "glass-dome",
        "Glass Dome",
        "architecture",
        "Geodesic glass dome pavilion at dusk.",
        "electric-cyan",
        "Glass Dome Pavilion Futuristic Architecture",
        &[
            "glass dome",
            "geodesic",
            "pavilion",
            "architecture",
            "futuristic",
            "building"
        ]
    )
);
impl SdfSceneDef for DomeScene {
    fn map(&self, p: Vec3) -> Hit {
        let ground_hit = (p.y, Material::new(0.12, 0.5, 0.2));
        let dome = (
            sd_sphere(p - Vec3::new(0.0, 0.0, -0.8), 2.1).max(-p.y),
            Material::new(0.55, 0.12, 0.55),
        );
        let base = (
            sd_cylinder(p - Vec3::new(0.0, 0.14, -0.8), 0.14, 2.3),
            Material::new(0.25, 0.5, 0.3),
        );
        union(ground_hit, union(dome, base))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.8, 6.6), Vec3::new(0.0, 1.0, -0.8), 44.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.08 + dir.y * 0.30))
    }
}

simple_generator!(
    BridgeCables,
    BridgeScene,
    info(
        "bridge-cables",
        "Bridge Cables",
        "architecture",
        "Suspension bridge cables and towers at sunset.",
        "sunset-coral",
        "Suspension Bridge Cables Sunset Architecture",
        &[
            "bridge",
            "suspension",
            "cables",
            "sunset",
            "architecture",
            "engineering"
        ]
    )
);
impl PreparedScene for BridgeScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.75 - v * 0.55));
        let sun_d = ((u - 0.72) * aspect).hypot(v - 0.30);
        color = color + ctx.gradient(0.98) * (-sun_d * sun_d * 18.0).exp() * 0.7;
        let deck = smoothstep(0.735, 0.745, v);
        color = color.lerp(ctx.gradient(0.10), deck);
        for tower_x in [0.28f32, 0.72] {
            let tower = smoothstep(0.016, 0.010, ((u - tower_x) * aspect).abs())
                * smoothstep(0.16, 0.18, v)
                * smoothstep(0.76, 0.74, v);
            color = color.lerp(ctx.gradient(0.08), tower);
        }
        // Main catenary cables.
        let cable_y = 0.20 + ((u - 0.5) * 2.0).powi(2) * 0.42;
        let cable = smoothstep(0.006, 0.002, (v - cable_y).abs());
        color = color.lerp(ctx.gradient(0.06), cable);
        let side_y = 0.20 + ((u.abs() - 0.28) * 1.4).powi(2) * 0.5;
        let side = smoothstep(0.005, 0.002, (v - side_y).abs())
            * smoothstep(0.28, 0.26, u).max(smoothstep(0.72, 0.74, u));
        color = color.lerp(ctx.gradient(0.06), side);
        // Hangers.
        let hangers = smoothstep(0.003, 0.001, ((u * aspect * 28.0).fract() - 0.5).abs())
            * smoothstep(cable_y, cable_y + 0.01, v)
            * smoothstep(0.75, 0.73, v);
        color = color.lerp(ctx.gradient(0.10), hangers * 0.8);
        let _ = self.seed;
        color
    }
}

simple_generator!(
    PagodaSilhouette,
    PagodaScene,
    info(
        "pagoda-silhouette",
        "Pagoda Silhouette",
        "architecture",
        "Tiered pagoda silhouette against a full moon.",
        "japanese-indigo",
        "Pagoda Silhouette Full Moon Japanese Architecture",
        &[
            "pagoda",
            "silhouette",
            "moon",
            "japanese",
            "architecture",
            "night"
        ]
    )
);
impl PreparedScene for PagodaScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.55 - v * 0.45));
        let moon_d = ((u - 0.68) * aspect).hypot(v - 0.26);
        color = color.lerp(ctx.gradient(0.95), smoothstep(0.13, 0.125, moon_d));
        color = color + ctx.gradient(0.90) * (-moon_d * moon_d * 22.0).exp() * 0.35;
        // Tiered roofs.
        let mut silhouette = 0.0f32;
        for i in 0..5 {
            let fi = i as f32;
            let roof_y = 0.78 - fi * 0.13;
            let half_w = (0.30 - fi * 0.045) / aspect.max(0.6);
            let roof = smoothstep(half_w, half_w - 0.01, (u - 0.42).abs())
                * smoothstep(roof_y, roof_y - 0.01, v)
                * smoothstep(roof_y - 0.075, roof_y - 0.065, v);
            let body = smoothstep(half_w * 0.62, half_w * 0.62 - 0.01, (u - 0.42).abs())
                * smoothstep(roof_y, roof_y - 0.01, v)
                * smoothstep(roof_y - 0.13, roof_y - 0.12, v);
            silhouette = silhouette.max(roof).max(body);
        }
        let spire = smoothstep(0.006, 0.003, ((u - 0.42) * aspect).abs())
            * smoothstep(0.26, 0.25, v)
            * smoothstep(0.10, 0.11, v);
        silhouette = silhouette.max(spire);
        color = color.lerp(ctx.gradient(0.04), silhouette);
        let ground = smoothstep(0.84, 0.85, v);
        color = color.lerp(ctx.gradient(0.03), ground);
        let _ = self.seed;
        color
    }
}

pub fn registry() -> Vec<Box<dyn Generator>> {
    vec![
        Box::new(VelvetDrape),
        Box::new(MarbleColumns),
        Box::new(DiamondSparkle),
        Box::new(ArtDecoSunburst),
        Box::new(LacquerWaves),
        Box::new(SilkGoldWaves),
        Box::new(PlanetRings),
        Box::new(EclipseCorona),
        Box::new(MeteorShower),
        Box::new(NebulaPillars),
        Box::new(SupernovaRemnant),
        Box::new(MilkyWayBand),
        Box::new(DnaHelix),
        Box::new(NeuralNetwork),
        Box::new(HologramGlobe),
        Box::new(QuantumWaves),
        Box::new(MicrochipMacro),
        Box::new(SatelliteOrbit),
        Box::new(WaterfallCliff),
        Box::new(AutumnForest),
        Box::new(CherryBlossom),
        Box::new(CoralReef),
        Box::new(LightningStorm),
        Box::new(RainbowValley),
        Box::new(BambooGrove),
        Box::new(TopographicLines),
        Box::new(BubbleCluster),
        Box::new(PrismRefraction),
        Box::new(PaintSplash),
        Box::new(GradientMesh),
        Box::new(ConfettiRibbons),
        Box::new(LiquidMetalWaves),
        Box::new(PenroseTiles),
        Box::new(HexMosaic),
        Box::new(ConcentricArcs),
        Box::new(TriangleMesh),
        Box::new(PhyllotaxisSpiral),
        Box::new(OpArtWaves),
        Box::new(MoirePattern),
        Box::new(DiffractionGrating),
        Box::new(LensFlareAbstract),
        Box::new(CausticsPool),
        Box::new(Fireflies),
        Box::new(SnowGlobe),
        Box::new(PollenDrift),
        Box::new(EmberRise),
        Box::new(SpiralStaircase),
        Box::new(GlassDome),
        Box::new(BridgeCables),
        Box::new(PagodaSilhouette),
    ]
}
