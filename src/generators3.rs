//! Phase 4 generators: particle systems, reaction diffusion, fractals,
//! geometric pattern work and twenty more designs (30 total).
//!
//! Simulation-based scenes (particles, Gray-Scott) run once in
//! `prepare` into an accumulation grid; shading stays a pure function
//! of position, so tiling and thread count cannot change the image.

use crate::color::LinearRgb;
use crate::engine::{Generator, GeneratorInfo, PreparedScene, RenderContext};
use crate::generators::star_field;
use crate::noise::{clamp01, curl, fbm, hash01, ridged, smoothstep, value_noise};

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

/// Bilinearly sampled scalar grid produced by a simulation.
pub(crate) struct Grid {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

impl Grid {
    pub(crate) fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0.0; width * height],
        }
    }

    pub(crate) fn splat(&mut self, u: f32, v: f32, radius: f32, amount: f32) {
        let cx = u * self.width as f32;
        let cy = v * self.height as f32;
        let r = radius.max(0.6);
        let x0 = (cx - r * 2.0).floor().max(0.0) as usize;
        let x1 = ((cx + r * 2.0).ceil() as usize).min(self.width - 1);
        let y0 = (cy - r * 2.0).floor().max(0.0) as usize;
        let y1 = ((cy + r * 2.0).ceil() as usize).min(self.height - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d2 = (x as f32 - cx).powi(2) + (y as f32 - cy).powi(2);
                self.data[y * self.width + x] += amount * (-d2 / (r * r)).exp();
            }
        }
    }

    pub(crate) fn sample(&self, u: f32, v: f32) -> f32 {
        let x = (u.clamp(0.0, 1.0) * (self.width - 1) as f32).max(0.0);
        let y = (v.clamp(0.0, 1.0) * (self.height - 1) as f32).max(0.0);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let top =
            self.data[y0 * self.width + x0] * (1.0 - fx) + self.data[y0 * self.width + x1] * fx;
        let bottom =
            self.data[y1 * self.width + x0] * (1.0 - fx) + self.data[y1 * self.width + x1] * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// Voronoi distances plus a stable hash of the nearest cell, so flat
/// per-cell shading follows the cell shape instead of the grid square.
pub(crate) fn voronoi_cell(x: f32, y: f32, seed: u64) -> (f32, f32, f32) {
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

pub(crate) fn grid_size(ctx: &RenderContext) -> (usize, usize) {
    let w = (ctx.settings.width / 2).clamp(320, 960) as usize;
    let h = ((w as f32 / ctx.aspect()) as usize).clamp(180, 960);
    (w, h)
}

// ---------------------------------------------------------------------------
// Champagne Foil — crumpled gold leaf facets
// ---------------------------------------------------------------------------
simple_generator!(
    ChampagneFoil,
    FoilScene,
    GeneratorInfo {
        id: "champagne-foil",
        name: "Champagne Foil",
        category: "luxury",
        description: "Crumpled champagne gold leaf with faceted reflections and dark seams, a luxury material background.",
        default_palette: "champagne-beige",
        title: "Crumpled Champagne Gold Foil Texture Background",
        keywords: &[
            "gold foil",
            "champagne-beige",
            "luxury texture",
            "metallic",
            "crumpled",
            "premium background"
        ],
    }
);

impl PreparedScene for FoilScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let (f1, f2, cell) = voronoi_cell(u * aspect * 5.0, v * 5.0, self.seed);
        let facet = 0.35 + cell * 0.65;
        let seam = smoothstep(0.02, 0.10, f2 - f1);
        let crease = ridged(u * aspect * 9.0, v * 9.0, self.seed ^ 0xC2EA, 4);
        let light = clamp01(facet * (0.55 + crease * 0.7));
        let mut color = ctx.gradient(0.18 + light * 0.72) * (0.35 + seam * 0.85);
        color = color + ctx.gradient(0.99) * smoothstep(0.86, 0.98, crease) * 0.35 * seam;
        color
    }
}

// ---------------------------------------------------------------------------
// Emerald Facets — cut gemstone planes
// ---------------------------------------------------------------------------
simple_generator!(
    EmeraldFacets,
    FacetScene,
    GeneratorInfo {
        id: "emerald-facets",
        name: "Emerald Facets",
        category: "luxury",
        description: "Cut emerald gemstone facets with deep green planes and bright edge reflections.",
        default_palette: "emerald-luxury",
        title: "Emerald Gemstone Facets Luxury Background",
        keywords: &[
            "emerald",
            "gemstone",
            "facets",
            "luxury",
            "green crystal",
            "jewelry background"
        ],
    }
);

impl PreparedScene for FacetScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let scale = 3.2;
        let (f1, f2, plane) = voronoi_cell(u * aspect * scale, v * scale, self.seed);
        let depth = fbm(u * aspect * 2.0, v * 2.0, self.seed ^ 0xDE97, 3);
        let edge = smoothstep(0.015, 0.07, f2 - f1);
        let t = clamp01(0.08 + plane * 0.62 + depth * 0.30);
        let mut color = ctx.gradient(t) * (0.30 + edge * 0.90);
        color = color + ctx.gradient(0.97) * smoothstep(0.75, 0.95, plane) * edge * 0.30;
        let sparkle = hash01((u * 900.0) as i64, (v * 900.0) as i64, self.seed ^ 0x59A2);
        color = color + ctx.gradient(1.0) * smoothstep(0.997, 1.0, sparkle) * 0.8;
        color
    }
}

// ---------------------------------------------------------------------------
// Pearl Iridescence — thin-film interference
// ---------------------------------------------------------------------------
simple_generator!(
    PearlIridescence,
    PearlScene,
    GeneratorInfo {
        id: "pearl-iridescence",
        name: "Pearl Iridescence",
        category: "luxury",
        description: "Mother-of-pearl thin-film iridescence with soft flowing color bands.",
        default_palette: "holographic-pearl",
        title: "Pearl Iridescent Mother of Pearl Background",
        keywords: &[
            "pearl",
            "iridescent",
            "mother of pearl",
            "opal",
            "pastel",
            "elegant background"
        ],
    }
);

impl PreparedScene for PearlScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let warp = fbm(px * 1.8 + 4.0, v * 1.8, self.seed, 4);
        let film = (px * 2.2 + v * 3.1 + warp * 5.0) * std::f32::consts::TAU;
        let band = 0.5 + 0.5 * film.sin();
        let sheen = (0.5 + 0.5 * (film * 0.5 + 1.3).sin()).powf(3.0);
        let mut color = ctx.gradient(0.25 + band * 0.62);
        color = color.lerp(ctx.gradient(0.98), sheen * 0.45);
        let grain = value_noise(u * aspect * 160.0, v * 160.0, self.seed ^ 0x62A1);
        color * (0.96 + grain * 0.07)
    }
}

// ---------------------------------------------------------------------------
// Galaxy Spiral — particle disc with dust lanes
// ---------------------------------------------------------------------------
pub struct GalaxySpiral;
struct GalaxyScene {
    density: Grid,
    core: Grid,
    seed: u64,
}

impl Generator for GalaxySpiral {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "galaxy-spiral",
            name: "Galaxy Spiral",
            category: "cosmic",
            description: "Spiral galaxy of accumulated star particles with dust lanes and a bright core.",
            default_palette: "cosmic-violet",
            title: "Spiral Galaxy Star Particles Space Background",
            keywords: &[
                "galaxy",
                "spiral",
                "stars",
                "space",
                "cosmic",
                "astronomy background",
            ],
        }
    }
    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        let (w, h) = grid_size(ctx);
        let mut density = Grid::new(w, h);
        let mut core = Grid::new(w, h);
        let aspect = ctx.aspect();
        let tilt = 0.42;
        let particles = 26_000;
        for i in 0..particles {
            let r = hash01(i, 3, ctx.particle_seed).powf(0.55);
            let arm = (i % 2) as f32 * std::f32::consts::PI;
            let angle = arm + r * 5.2 + (hash01(i, 5, ctx.particle_seed) - 0.5) * (0.9 - r * 0.55);
            let spread = (hash01(i, 7, ctx.particle_seed) - 0.5) * 0.05 * (0.3 + r);
            let x = 0.5 + (angle.cos() * r * 0.80) / aspect.max(0.6) + spread;
            let y = 0.5 + angle.sin() * r * 0.80 * tilt + spread * tilt;
            let brightness = (1.0 - r * 0.75) * (0.4 + hash01(i, 11, ctx.particle_seed));
            density.splat(x, y, 1.4, brightness * 0.11);
            if r < 0.30 {
                core.splat(x, y, 1.6, brightness * 0.08);
            }
        }
        Box::new(GalaxyScene {
            density,
            core,
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for GalaxyScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let mut color = ctx.gradient(0.01) * 0.7;
        color = color
            + ctx.gradient(0.95)
                * star_field(u, v, ctx.aspect(), 90.0, self.seed ^ 0x57A2, 0.985)
                * 0.8;
        let d = self.density.sample(u, v);
        let c = self.core.sample(u, v);
        let dust = fbm(u * ctx.aspect() * 6.0, v * 6.0, self.seed ^ 0xD057, 4);
        let lane = 0.45 + dust * 0.75;
        color = color + ctx.gradient(0.45) * d * lane * 1.6;
        color = color + ctx.gradient(0.72) * d.powf(1.6) * lane;
        color = color + ctx.gradient(0.97) * c * 1.4;
        color
    }
}

// ---------------------------------------------------------------------------
// Star Cluster — globular particle cluster
// ---------------------------------------------------------------------------
pub struct StarCluster;
struct ClusterScene {
    density: Grid,
    seed: u64,
}

impl Generator for StarCluster {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "star-cluster",
            name: "Star Cluster",
            category: "cosmic",
            description: "Dense globular star cluster of accumulated particles fading into deep space.",
            default_palette: "midnight-navy",
            title: "Globular Star Cluster Deep Space Background",
            keywords: &[
                "star cluster",
                "globular",
                "space",
                "stars",
                "deep space",
                "cosmic background",
            ],
        }
    }
    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        let (w, h) = grid_size(ctx);
        let mut density = Grid::new(w, h);
        let aspect = ctx.aspect();
        for i in 0..22_000i64 {
            // Plummer-like radial falloff.
            let t = hash01(i, 13, ctx.particle_seed);
            let r = 0.85 * (t / (1.0 - t * 0.92)).sqrt() / 3.2;
            let angle = hash01(i, 17, ctx.particle_seed) * std::f32::consts::TAU;
            let x = 0.5 + angle.cos() * r / aspect.max(0.6);
            let y = 0.5 + angle.sin() * r;
            let brightness = 0.3 + hash01(i, 19, ctx.particle_seed).powf(2.0) * 1.6;
            density.splat(x, y, 1.3, brightness * 0.10);
        }
        Box::new(ClusterScene {
            density,
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for ClusterScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let mut color = ctx.gradient(0.01) * 0.65;
        color = color
            + ctx.gradient(0.95)
                * star_field(u, v, ctx.aspect(), 70.0, self.seed ^ 0xC105, 0.99)
                * 0.7;
        let d = self.density.sample(u, v);
        color = color + ctx.gradient(0.55) * d * 1.5;
        color = color + ctx.gradient(0.95) * d.powf(1.8) * 1.2;
        color
    }
}

// ---------------------------------------------------------------------------
// Circuit Traces — PCB routing with vias
// ---------------------------------------------------------------------------
simple_generator!(
    CircuitTraces,
    CircuitScene,
    GeneratorInfo {
        id: "circuit-traces",
        name: "Circuit Traces",
        category: "technology",
        description: "Printed circuit board traces with glowing vias and pads on a dark substrate.",
        default_palette: "electric-cyan",
        title: "Circuit Board Traces Technology Background",
        keywords: &[
            "circuit board",
            "pcb",
            "technology",
            "electronics",
            "traces",
            "engineering background"
        ],
    }
);

impl PreparedScene for CircuitScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(0.05 + v * 0.05);
        // Two routing layers on offset grids, Manhattan traces.
        for layer in 0..2 {
            let fl = layer as f32;
            let cells = 14.0 + fl * 9.0;
            let gx = u * aspect * cells + fl * 0.37;
            let gy = v * cells + fl * 0.61;
            let cx = gx.floor() as i64;
            let cy = gy.floor() as i64;
            let fx = gx.fract();
            let fy = gy.fract();
            let route = hash01(cx, cy, self.seed ^ (0xC12C + layer as u64));
            let width = 0.055;
            let horizontal =
                smoothstep(width, width * 0.5, (fy - 0.5).abs()) * smoothstep(0.30, 0.45, route);
            let vertical =
                smoothstep(width, width * 0.5, (fx - 0.5).abs()) * smoothstep(0.62, 0.78, route);
            let trace = horizontal.max(vertical);
            let pad_d = ((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt();
            let pad = smoothstep(0.13, 0.10, pad_d) * smoothstep(0.80, 0.90, route);
            let glow = (trace * 0.75 + pad) * (1.0 - fl * 0.35);
            color = color.lerp(ctx.gradient(0.55 + fl * 0.18), clamp01(trace * 0.8));
            color = color + ctx.gradient(0.92) * glow * 0.55;
        }
        color
    }
}

// ---------------------------------------------------------------------------
// Hex Grid Glow — honeycomb energy cells
// ---------------------------------------------------------------------------
simple_generator!(
    HexGridGlow,
    HexScene,
    GeneratorInfo {
        id: "hex-grid-glow",
        name: "Hex Grid Glow",
        category: "technology",
        description: "Glowing hexagonal energy grid with pulsing cells over a dark technological ground.",
        default_palette: "electric-cyan",
        title: "Hexagonal Grid Technology Energy Background",
        keywords: &[
            "hexagon",
            "hex grid",
            "technology",
            "energy",
            "futuristic",
            "digital background"
        ],
    }
);

fn hex_distance(px: f32, py: f32) -> f32 {
    let (x, y) = (px.abs(), py.abs());
    (x * 0.866_025_4 + y * 0.5).max(y)
}

impl PreparedScene for HexScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let scale = 7.0;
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
        let best = hex_distance(gvx, gvy);
        let cell_id = (
            ((px - gvx) / rx).round() as i64,
            ((py - gvy) / ry).round() as i64,
        );
        let edge = smoothstep(0.045, 0.0, (best - 0.5).abs());
        let pulse = hash01(cell_id.0, cell_id.1, self.seed);
        let wave = fbm(u * 3.0, v * 3.0, self.seed ^ 0x9A7E, 3);
        let lit = smoothstep(0.55, 0.85, pulse * 0.6 + wave * 0.55);
        let mut color = ctx.gradient(0.04 + wave * 0.10);
        color = color.lerp(ctx.gradient(0.35), lit * 0.55);
        color = color + ctx.gradient(0.85) * edge * (0.35 + lit * 0.9);
        color
    }
}

// ---------------------------------------------------------------------------
// Wireframe Terrain — contour ridge lines
// ---------------------------------------------------------------------------
simple_generator!(
    WireframeTerrain,
    WireScene,
    GeneratorInfo {
        id: "wireframe-terrain",
        name: "Wireframe Terrain",
        category: "technology",
        description: "Retro wireframe mountain terrain with glowing contour lines and depth fog.",
        default_palette: "cyberpunk-neon",
        title: "Wireframe Terrain Retro Digital Landscape",
        keywords: &[
            "wireframe",
            "terrain",
            "retro",
            "digital landscape",
            "cyberpunk-neon",
            "grid mountains"
        ],
    }
);

impl PreparedScene for WireScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.06 + v * 0.35));
        color = color
            + ctx.gradient(0.95)
                * star_field(u, v, aspect, 80.0, self.seed ^ 0x912E, 0.99)
                * (1.0 - v);
        let horizon = 0.42;
        if v > horizon {
            let depth = (v - horizon) / (1.0 - horizon);
            let z = 1.0 / (depth * 3.2 + 0.12);
            let wx = (u - 0.5) * aspect * z * 1.6 + 0.5;
            let wz = z * 1.4;
            let height = fbm(wx * 0.55, wz * 0.55, self.seed, 4);
            let ridge = ridged(wx * 0.8, wz * 0.8, self.seed ^ 0x21D6, 3);
            let elevation = height * 0.7 + ridge * 0.45;
            let line_x = smoothstep(0.44, 0.5, (wx.rem_euclid(1.0) - 0.5).abs());
            let line_z = smoothstep(0.44, 0.5, (wz.rem_euclid(1.0) - 0.5).abs());
            let contour = smoothstep(0.93, 1.0, (elevation * 9.0).fract());
            let lines = line_x.max(line_z).max(contour);
            let fade = clamp01(depth * 2.2) * (1.0 - depth * 0.25);
            let ground = ctx.gradient(0.10 + elevation * 0.30);
            color = ground + ctx.gradient(0.85) * lines * fade * 0.9;
        }
        color
    }
}

// ---------------------------------------------------------------------------
// Ocean Waves — layered swell with foam crests
// ---------------------------------------------------------------------------
simple_generator!(
    OceanWaves,
    OceanScene,
    GeneratorInfo {
        id: "ocean-waves",
        name: "Ocean Waves",
        category: "nature",
        description: "Layered ocean swell with foam crests and sun glitter on deep water.",
        default_palette: "midnight-ocean",
        title: "Ocean Waves Deep Blue Sea Background",
        keywords: &[
            "ocean",
            "waves",
            "sea",
            "water",
            "foam",
            "marine background"
        ],
    }
);

impl PreparedScene for OceanScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.55 + v * 0.30));
        for i in 0..6 {
            let fi = i as f32;
            let base = 0.16 + fi * 0.14;
            let amp = 0.020 + fi * 0.008;
            let crest = base
                + (fbm(
                    u * (2.0 + fi * 0.7),
                    fi * 7.3,
                    self.seed ^ (0x0CEA + i as u64),
                    4,
                ) - 0.5)
                    * 2.0
                    * amp
                + ((u * aspect * (3.0 + fi) + fi * 2.0) * std::f32::consts::TAU).sin() * amp * 0.35;
            let cover = smoothstep(crest - 0.002, crest + 0.002, v);
            if cover <= 0.0 {
                continue;
            }
            let below = clamp01((v - crest) / 0.20);
            let t = clamp01(0.62 - fi * 0.055 - below * 0.22);
            let mut water = ctx.gradient(t);
            let foam_band = smoothstep(0.020, 0.0, v - crest);
            let foam_noise = fbm(u * aspect * 40.0, v * 40.0, self.seed ^ 0xF0A4, 3);
            let foam = foam_band * smoothstep(0.38, 0.72, foam_noise);
            water = water.lerp(ctx.gradient(0.98), foam * 0.85);
            color = color.lerp(water, cover);
        }
        let glitter = hash01((u * 1400.0) as i64, (v * 1400.0) as i64, self.seed ^ 0x6117);
        color = color + ctx.gradient(0.99) * smoothstep(0.996, 1.0, glitter) * v * 0.7;
        color
    }
}

// ---------------------------------------------------------------------------
// Forest Mist — layered conifer silhouettes in fog
// ---------------------------------------------------------------------------
simple_generator!(
    ForestMist,
    ForestScene,
    GeneratorInfo {
        id: "forest-mist",
        name: "Forest Mist",
        category: "nature",
        description: "Layered conifer forest ridges dissolving into morning mist.",
        default_palette: "forest-mist",
        title: "Misty Forest Layers Morning Fog Background",
        keywords: &[
            "forest",
            "mist",
            "fog",
            "pine trees",
            "mountains",
            "nature background"
        ],
    }
);

impl PreparedScene for ForestScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let mut color = ctx.gradient(clamp01(0.72 - v * 0.55));
        let sun_d = ((u - 0.30) * aspect).hypot(v - 0.22);
        color = color + ctx.gradient(0.98) * ((-sun_d * sun_d * 9.0).exp() * 0.35);
        for i in 0..5 {
            let fi = i as f32;
            let base = 0.34 + fi * 0.13;
            let ridge = base
                + (fbm(
                    u * (1.4 + fi * 0.6),
                    fi * 11.1,
                    self.seed ^ (0xF02E + i as u64),
                    4,
                ) - 0.5)
                    * 0.16;
            // Conifer teeth along the ridge.
            let cells = 46.0 + fi * 14.0;
            let cell = (u * aspect * cells).floor() as i64;
            let frac = (u * aspect * cells).fract();
            let tree_h = (0.035 + fi * 0.020) * (0.4 + hash01(cell, i as i64, self.seed ^ 0x72EE));
            let half = 0.42 * (1.0 - clamp01((ridge - v) / tree_h.max(0.001)));
            let tree = smoothstep(half, half * 0.6, (frac - 0.5).abs())
                * smoothstep(ridge - tree_h, ridge - tree_h + 0.004, v)
                * smoothstep(ridge + 0.004, ridge, v);
            let cover = smoothstep(ridge - 0.002, ridge + 0.002, v).max(tree);
            if cover <= 0.0 {
                continue;
            }
            let t = clamp01(0.50 - fi * 0.11);
            let layer = ctx.gradient(t);
            color = color.lerp(layer, cover);
            // Mist band hugging each ridge.
            let mist = (-((v - ridge).abs() * 26.0)).exp() * (0.20 - fi * 0.03);
            color = color.lerp(ctx.gradient(0.88), clamp01(mist));
        }
        color
    }
}

// ---------------------------------------------------------------------------
// Canyon Strata — sedimentary rock bands
// ---------------------------------------------------------------------------
simple_generator!(
    CanyonStrata,
    CanyonScene,
    GeneratorInfo {
        id: "canyon-strata",
        name: "Canyon Strata",
        category: "nature",
        description: "Sedimentary canyon rock strata with warped bands and granular texture.",
        default_palette: "terracotta-earth",
        title: "Canyon Rock Strata Layers Texture Background",
        keywords: &[
            "canyon",
            "strata",
            "rock layers",
            "sedimentary",
            "desert",
            "geology background"
        ],
    }
);

impl PreparedScene for CanyonScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let warp = fbm(u * aspect * 1.6, v * 1.6, self.seed, 4);
        let band_pos = v * 9.0 + (warp - 0.5) * 1.8 + (u - 0.5) * 0.7;
        let band = band_pos.floor();
        let frac = band_pos.fract();
        let tone = hash01(band as i64, 23, self.seed ^ 0x57A7);
        let t = clamp01(0.16 + tone * 0.68 + frac * 0.10);
        let mut color = ctx.gradient(t);
        let seam = smoothstep(0.05, 0.0, frac.min(1.0 - frac));
        color = color * (1.0 - seam * 0.45);
        let grain = value_noise(u * aspect * 220.0, v * 220.0, self.seed ^ 0x62A1);
        let streak = fbm(u * aspect * 30.0, v * 3.0, self.seed ^ 0x57EE, 3);
        color * (0.88 + grain * 0.18 + streak * 0.12)
    }
}

// ---------------------------------------------------------------------------
// Ink Reaction — Gray-Scott reaction diffusion
// ---------------------------------------------------------------------------
pub struct InkReaction;
struct ReactionScene {
    chemical: Grid,
    seed: u64,
}

impl Generator for InkReaction {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "ink-reaction",
            name: "Ink Reaction",
            category: "abstract",
            description: "Gray-Scott reaction-diffusion ink patterns grown by simulation.",
            default_palette: "japanese-indigo",
            title: "Reaction Diffusion Ink Pattern Abstract Background",
            keywords: &[
                "reaction diffusion",
                "ink",
                "organic pattern",
                "abstract",
                "simulation",
                "texture",
            ],
        }
    }
    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        let (w, h) = grid_size(ctx);
        let (w, h) = (w.min(480), h.min(480));
        let mut a = vec![1.0f32; w * h];
        let mut b = vec![0.0f32; w * h];
        for i in 0..110i64 {
            let cx = (hash01(i, 31, ctx.geometry_seed) * w as f32) as usize;
            let cy = (hash01(i, 37, ctx.geometry_seed) * h as f32) as usize;
            let r = 3 + (hash01(i, 41, ctx.geometry_seed) * 7.0) as usize;
            for y in cy.saturating_sub(r)..=(cy + r).min(h - 1) {
                for x in cx.saturating_sub(r)..=(cx + r).min(w - 1) {
                    b[y * w + x] = 0.9;
                    a[y * w + x] = 0.4;
                }
            }
        }
        let (feed, kill) = (0.0370f32, 0.0600f32);
        let (da, db) = (1.0f32, 0.5f32);
        let mut na = a.clone();
        let mut nb = b.clone();
        for _ in 0..1500 {
            for y in 0..h {
                let yu = if y == 0 { h - 1 } else { y - 1 };
                let yd = if y + 1 == h { 0 } else { y + 1 };
                for x in 0..w {
                    let xl = if x == 0 { w - 1 } else { x - 1 };
                    let xr = if x + 1 == w { 0 } else { x + 1 };
                    let i = y * w + x;
                    let lap_a =
                        a[y * w + xl] + a[y * w + xr] + a[yu * w + x] + a[yd * w + x] - 4.0 * a[i];
                    let lap_b =
                        b[y * w + xl] + b[y * w + xr] + b[yu * w + x] + b[yd * w + x] - 4.0 * b[i];
                    let reaction = a[i] * b[i] * b[i];
                    na[i] =
                        (a[i] + da * lap_a * 0.22 - reaction + feed * (1.0 - a[i])).clamp(0.0, 1.0);
                    nb[i] = (b[i] + db * lap_b * 0.22 + reaction - (kill + feed) * b[i])
                        .clamp(0.0, 1.0);
                }
            }
            std::mem::swap(&mut a, &mut na);
            std::mem::swap(&mut b, &mut nb);
        }
        let mut chemical = Grid::new(w, h);
        chemical.data = b;
        Box::new(ReactionScene {
            chemical,
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for ReactionScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let b = self.chemical.sample(u, v);
        let edge = smoothstep(0.08, 0.30, b) * smoothstep(0.62, 0.34, b);
        let paper = fbm(u * ctx.aspect() * 5.0, v * 5.0, self.seed ^ 0x9A9E, 3);
        let mut color = ctx.gradient(clamp01(0.88 - b * 1.15 + paper * 0.06));
        color = color + ctx.gradient(0.55) * edge * 0.35;
        color
    }
}

// ---------------------------------------------------------------------------
// Smoke Ribbons — curl-noise particle trails
// ---------------------------------------------------------------------------
pub struct SmokeRibbons;
struct SmokeScene {
    density: Grid,
    seed: u64,
}

impl Generator for SmokeRibbons {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "smoke-ribbons",
            name: "Smoke Ribbons",
            category: "abstract",
            description: "Curl-noise smoke ribbons accumulated from thousands of advected particles.",
            default_palette: "royal-amethyst",
            title: "Smoke Ribbons Curl Flow Abstract Background",
            keywords: &[
                "smoke",
                "ribbons",
                "curl noise",
                "flow",
                "abstract",
                "elegant background",
            ],
        }
    }
    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        let (w, h) = grid_size(ctx);
        let mut density = Grid::new(w, h);
        let aspect = ctx.aspect();
        for i in 0..900i64 {
            let mut x = hash01(i, 43, ctx.particle_seed);
            let mut y = 0.85 + hash01(i, 47, ctx.particle_seed) * 0.15;
            let strength = 0.5 + hash01(i, 53, ctx.particle_seed);
            for step in 0..170 {
                let (cx, cy) = curl(x * aspect * 2.2, y * 2.2, ctx.geometry_seed);
                x += cx * 0.0035;
                y += cy * 0.0035 - 0.0038;
                if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                    break;
                }
                let fade = 1.0 - step as f32 / 170.0;
                density.splat(x, y, 1.6, 0.034 * strength * fade);
            }
        }
        Box::new(SmokeScene {
            density,
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for SmokeScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let mut color = ctx.gradient(clamp01(0.05 + v * 0.10));
        let d = self.density.sample(u, v);
        let tone = fbm(u * ctx.aspect() * 4.0, v * 4.0, self.seed ^ 0x70AE, 3);
        color = color + ctx.gradient(0.35 + tone * 0.35) * d * 1.5;
        color = color + ctx.gradient(0.92) * d.powf(2.0) * 0.8;
        color
    }
}

// ---------------------------------------------------------------------------
// Fluid Ink Marble — double domain-warped ink
// ---------------------------------------------------------------------------
simple_generator!(
    FluidInkMarble,
    FluidScene,
    GeneratorInfo {
        id: "fluid-ink-marble",
        name: "Fluid Ink Marble",
        category: "abstract",
        description: "Double domain-warped fluid ink marble with fine filament detail.",
        default_palette: "peacock-blue",
        title: "Fluid Ink Marble Abstract Art Background",
        keywords: &[
            "ink marble",
            "fluid art",
            "abstract",
            "marbling",
            "swirl",
            "artistic background"
        ],
    }
);

impl PreparedScene for FluidScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = u * aspect * 2.6;
        let py = v * 2.6;
        let qx = fbm(px, py, self.seed, 5);
        let qy = fbm(px + 5.2, py + 1.3, self.seed, 5);
        let rx = fbm(
            px + 3.4 * qx + 1.7,
            py + 3.4 * qy + 9.2,
            self.seed ^ 0x2A9B,
            5,
        );
        let ry = fbm(
            px + 3.4 * qx + 8.3,
            py + 3.4 * qy + 2.8,
            self.seed ^ 0x2A9B,
            5,
        );
        let f = fbm(px + 3.2 * rx, py + 3.2 * ry, self.seed ^ 0xF17A, 5);
        let t = clamp01(f * 0.85 + rx * 0.35);
        let mut color = ctx.gradient(t);
        let filament = ridged(px + rx * 4.0, py + ry * 4.0, self.seed ^ 0xF11A, 4);
        color = color + ctx.gradient(0.97) * smoothstep(0.90, 0.99, filament) * 0.30;
        color
    }
}

// ---------------------------------------------------------------------------
// Bauhaus Composition — geometric shapes, flat color
// ---------------------------------------------------------------------------
simple_generator!(
    BauhausComposition,
    BauhausScene,
    GeneratorInfo {
        id: "bauhaus-composition",
        name: "Bauhaus Composition",
        category: "geometric",
        description: "Bauhaus-inspired geometric composition of circles, bars and semicircles in flat color.",
        default_palette: "royal-crimson",
        title: "Bauhaus Geometric Shapes Composition Poster",
        keywords: &[
            "royal-crimson",
            "geometric",
            "poster",
            "minimal",
            "shapes",
            "modernist design"
        ],
    }
);

impl PreparedScene for BauhausScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        let mut color = ctx.gradient(0.92);
        // Large circle.
        let d1 = (px + 0.42).hypot(py + 0.10);
        color = color.lerp(ctx.gradient(0.25), smoothstep(0.34, 0.335, d1));
        // Semicircle.
        let d2 = (px - 0.38).hypot(py - 0.18);
        let semi = smoothstep(0.30, 0.295, d2) * smoothstep(-0.005, 0.005, py - 0.18);
        color = color.lerp(ctx.gradient(0.55), semi);
        // Ring.
        let d3 = (px - 0.10).hypot(py + 0.28);
        let ring = smoothstep(0.020, 0.012, (d3 - 0.17).abs());
        color = color.lerp(ctx.gradient(0.08), ring);
        // Bars.
        let bar1 =
            smoothstep(0.045, 0.040, (py - 0.34).abs()) * smoothstep(0.62, 0.60, (px + 0.05).abs());
        color = color.lerp(ctx.gradient(0.78), bar1);
        let bar2 = smoothstep(0.035, 0.030, (px - 0.68).abs()) * smoothstep(0.42, 0.40, py.abs());
        color = color.lerp(ctx.gradient(0.08), bar2);
        // Small disc accent, seed-shifted.
        let ax = -0.05 + (hash01(3, 7, self.seed) - 0.5) * 0.3;
        let d4 = (px - ax).hypot(py - 0.02);
        color = color.lerp(ctx.gradient(0.97), smoothstep(0.075, 0.070, d4));
        let grain = value_noise(u * aspect * 300.0, v * 300.0, self.seed ^ 0x62A1);
        color * (0.985 + grain * 0.03)
    }
}

// ---------------------------------------------------------------------------
// Star Pattern — eight-fold geometric medallion lattice
// ---------------------------------------------------------------------------
simple_generator!(
    StarPattern,
    StarPatternScene,
    GeneratorInfo {
        id: "star-pattern",
        name: "Star Pattern",
        category: "geometric",
        description: "Eight-fold geometric star lattice pattern with gold linework on deep ground.",
        default_palette: "obsidian-gold",
        title: "Geometric Star Pattern Ornamental Background",
        keywords: &[
            "star pattern",
            "geometric",
            "ornamental",
            "lattice",
            "gold pattern",
            "decorative"
        ],
    }
);

impl PreparedScene for StarPatternScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let scale = 4.0;
        let px = ((u * aspect * scale).fract() - 0.5) * 2.0;
        let py = ((v * scale).fract() - 0.5) * 2.0;
        let r = px.hypot(py);
        let theta = py.atan2(px);
        let star = (theta * 4.0).cos().abs();
        let star_r = 0.42 + star * 0.30;
        let outline = smoothstep(0.035, 0.012, (r - star_r).abs());
        let inner = smoothstep(0.03, 0.01, (r - 0.30).abs());
        let diamond = smoothstep(0.03, 0.01, ((px.abs() + py.abs()) - 0.95).abs());
        let dot = smoothstep(0.07, 0.05, r);
        let lines = outline.max(inner).max(diamond * 0.8).max(dot);
        let cell = hash01(
            (u * aspect * scale).floor() as i64,
            (v * scale).floor() as i64,
            self.seed,
        );
        let mut color = ctx.gradient(0.04 + cell * 0.05);
        color = color.lerp(
            ctx.gradient(0.30),
            smoothstep(star_r, star_r - 0.05, r) * 0.5,
        );
        color = color + ctx.gradient(0.88) * lines * 0.85;
        color
    }
}

// ---------------------------------------------------------------------------
// Stained Glass — voronoi panes with lead came
// ---------------------------------------------------------------------------
simple_generator!(
    StainedGlass,
    GlassScene,
    GeneratorInfo {
        id: "stained-glass",
        name: "Stained Glass",
        category: "geometric",
        description: "Stained glass voronoi panes with dark lead lines and luminous color variation.",
        default_palette: "orchid-bloom",
        title: "Stained Glass Colorful Window Pattern Background",
        keywords: &[
            "stained glass",
            "voronoi",
            "colorful",
            "window",
            "mosaic",
            "decorative background"
        ],
    }
);

impl PreparedScene for GlassScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let scale = 6.0;
        let gx = u * aspect * scale;
        let gy = v * scale;
        let (f1, f2, cell) = voronoi_cell(gx, gy, self.seed);
        let glow = fbm(u * aspect * 2.0, v * 2.0, self.seed ^ 0x6109, 3);
        let t = clamp01(0.08 + cell * 0.84);
        let lead = smoothstep(0.018, 0.045, f2 - f1);
        let mut color = ctx.gradient(t) * (0.35 + lead * 0.85) * (0.75 + glow * 0.55);
        color = color + ctx.gradient(t) * smoothstep(0.25, 0.0, f1) * 0.35;
        color
    }
}

// ---------------------------------------------------------------------------
// Mandelbrot Gold — escape-time fractal
// ---------------------------------------------------------------------------
simple_generator!(
    MandelbrotGold,
    MandelScene,
    GeneratorInfo {
        id: "mandelbrot-gold",
        name: "Mandelbrot Gold",
        category: "optical",
        description: "Mandelbrot set escape-time fractal with gold filaments on deep sapphire.",
        default_palette: "sapphire-gold",
        title: "Mandelbrot Fractal Gold Mathematical Art",
        keywords: &[
            "mandelbrot",
            "fractal",
            "mathematical art",
            "gold",
            "abstract",
            "science background"
        ],
    }
);

impl PreparedScene for MandelScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let zoom = 0.88 + hash01(9, 3, self.seed) * 0.20;
        let center_x = -0.55 + (hash01(9, 5, self.seed) - 0.5) * 0.10;
        let center_y = (hash01(9, 7, self.seed) - 0.5) * 0.14;
        let cx = center_x + (u - 0.5) * aspect * 2.0 * zoom;
        let cy = center_y + (v - 0.5) * 2.0 * zoom;
        let (mut zx, mut zy) = (0.0f32, 0.0f32);
        let mut iter = 0;
        let max_iter = 220;
        let mut trap = f32::MAX;
        while iter < max_iter && zx * zx + zy * zy < 64.0 {
            let next_x = zx * zx - zy * zy + cx;
            zy = 2.0 * zx * zy + cy;
            zx = next_x;
            trap = trap.min(zx.hypot(zy));
            iter += 1;
        }
        if iter >= max_iter {
            let rim = smoothstep(0.25, 0.0, trap);
            return ctx.gradient(0.04) + ctx.gradient(0.62) * rim * 0.35;
        }
        let mag = (zx * zx + zy * zy).sqrt();
        let smooth = iter as f32 + 1.0 - (mag.ln() / 8.0f32.ln()).log2();
        let band = (smooth * 0.045).fract();
        let depth = clamp01((smooth / 60.0).powf(0.55));
        let t = clamp01(0.05 + depth * 0.55 + band * 0.36);
        ctx.gradient(t) * (0.55 + depth * 0.85)
    }
}

// ---------------------------------------------------------------------------
// Kaleidoscope — mirrored folded noise mandala
// ---------------------------------------------------------------------------
simple_generator!(
    Kaleidoscope,
    KaleidoScene,
    GeneratorInfo {
        id: "kaleidoscope",
        name: "Kaleidoscope",
        category: "optical",
        description: "Kaleidoscope mandala of folded mirrored noise with jewel tones.",
        default_palette: "tropical-paradise",
        title: "Kaleidoscope Mandala Jewel Pattern Background",
        keywords: &[
            "kaleidoscope",
            "mandala",
            "symmetry",
            "jewel",
            "pattern",
            "psychedelic background"
        ],
    }
);

impl PreparedScene for KaleidoScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let aspect = ctx.aspect();
        let px = (u - 0.5) * aspect;
        let py = v - 0.5;
        let r = px.hypot(py);
        let segments = 12.0;
        let sector = std::f32::consts::TAU / segments;
        let mut theta = py.atan2(px).rem_euclid(sector);
        if theta > sector * 0.5 {
            theta = sector - theta;
        }
        let fx = r * theta.cos();
        let fy = r * theta.sin();
        let n = fbm(fx * 6.0 + 3.0, fy * 6.0, self.seed, 5);
        let ridges = ridged(fx * 9.0, fy * 9.0 + 7.0, self.seed ^ 0x21D6, 4);
        let t = clamp01(n * 0.75 + ridges * 0.45 - r * 0.25);
        let mut color = ctx.gradient(t);
        color = color + ctx.gradient(0.97) * smoothstep(0.88, 0.98, ridges) * 0.35;
        color * (1.05 - r * 0.35)
    }
}

// ---------------------------------------------------------------------------
// Flow Field — streamline particle ribbons
// ---------------------------------------------------------------------------
pub struct FlowField;
struct FlowScene {
    density: Grid,
    seed: u64,
}

impl Generator for FlowField {
    fn info(&self) -> GeneratorInfo {
        GeneratorInfo {
            id: "flow-field",
            name: "Flow Field",
            category: "particles",
            description: "Thousands of particles advected through a curl flow field, leaving luminous streamlines.",
            default_palette: "aurora-borealis",
            title: "Flow Field Particle Streamlines Abstract Background",
            keywords: &[
                "flow field",
                "particles",
                "streamlines",
                "generative art",
                "abstract",
                "motion",
            ],
        }
    }
    fn prepare(&self, ctx: &RenderContext) -> Box<dyn PreparedScene> {
        let (w, h) = grid_size(ctx);
        let mut density = Grid::new(w, h);
        let aspect = ctx.aspect();
        for i in 0..2600i64 {
            let mut x = hash01(i, 59, ctx.particle_seed);
            let mut y = hash01(i, 61, ctx.particle_seed);
            let strength = 0.4 + hash01(i, 67, ctx.particle_seed);
            for step in 0..130 {
                let (cx, cy) = curl(x * aspect * 1.7, y * 1.7, ctx.geometry_seed);
                x += cx * 0.0042;
                y += cy * 0.0042;
                if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                    break;
                }
                let fade = (step as f32 / 130.0 * std::f32::consts::PI).sin();
                density.splat(x, y, 1.1, 0.020 * strength * fade);
            }
        }
        Box::new(FlowScene {
            density,
            seed: ctx.geometry_seed,
        })
    }
}

impl PreparedScene for FlowScene {
    fn shade(&self, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
        let mut color = ctx.gradient(clamp01(0.03 + v * 0.08));
        let d = self.density.sample(u, v);
        let tone = fbm(u * ctx.aspect() * 3.0, v * 3.0, self.seed ^ 0x70AE, 3);
        color = color + ctx.gradient(0.30 + tone * 0.45) * d * 1.7;
        color = color + ctx.gradient(0.95) * d.powf(2.2) * 0.9;
        color
    }
}

pub fn registry() -> Vec<Box<dyn Generator>> {
    vec![
        Box::new(ChampagneFoil),
        Box::new(EmeraldFacets),
        Box::new(PearlIridescence),
        Box::new(GalaxySpiral),
        Box::new(StarCluster),
        Box::new(CircuitTraces),
        Box::new(HexGridGlow),
        Box::new(WireframeTerrain),
        Box::new(OceanWaves),
        Box::new(ForestMist),
        Box::new(CanyonStrata),
        Box::new(InkReaction),
        Box::new(SmokeRibbons),
        Box::new(FluidInkMarble),
        Box::new(BauhausComposition),
        Box::new(StarPattern),
        Box::new(StainedGlass),
        Box::new(MandelbrotGold),
        Box::new(Kaleidoscope),
        Box::new(FlowField),
    ]
}
