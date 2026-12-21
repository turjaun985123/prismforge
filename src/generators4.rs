//! Phase 5 generators: SDF ray-marched 3D scenes (50 designs total).

use crate::color::LinearRgb;
use crate::engine::{Generator, GeneratorInfo, PreparedScene, RenderContext};
use crate::noise::{clamp01, fbm, hash01};
use crate::sdf::{
    Hit, Material, SdfSceneDef, Vec3, render, rotate_x, rotate_y, rotate_z, sd_box, sd_capsule,
    sd_cone, sd_cylinder, sd_octahedron, sd_round_box, sd_sphere, sd_torus, smooth_union, subtract,
    union,
};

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

fn ground(p: Vec3, t: f32) -> Hit {
    (p.y, Material::new(t, 0.85, 0.0))
}

// ---------------------------------------------------------------------------
// Studio Podium — product backdrop
// ---------------------------------------------------------------------------
sdf_generator!(
    StudioPodium,
    PodiumScene,
    GeneratorInfo {
        id: "studio-podium",
        name: "Studio Podium",
        category: "architecture",
        description: "Minimal studio podium with a display sphere, soft shadows and seamless backdrop for product presentation.",
        default_palette: "pearl-white",
        title: "Minimal Studio Podium Product Display Background",
        keywords: &[
            "podium",
            "product display",
            "studio",
            "minimal",
            "backdrop",
            "presentation"
        ],
    }
);

impl SdfSceneDef for PodiumScene {
    fn map(&self, p: Vec3) -> Hit {
        let backdrop = ground(p, 0.86);
        let podium = (
            sd_cylinder(p - Vec3::new(0.0, 0.42, 0.0), 0.42, 0.95),
            Material::new(0.78, 0.55, 0.0),
        );
        let step = (
            sd_cylinder(p - Vec3::new(0.0, 0.09, 0.0), 0.09, 1.45),
            Material::new(0.70, 0.65, 0.0),
        );
        let orb = (
            sd_sphere(p - Vec3::new(0.0, 1.42, 0.0), 0.58),
            Material::new(0.22, 0.18, 0.85),
        );
        let accent = (
            sd_torus(rotate_x(p - Vec3::new(1.35, 0.55, -0.4), 1.2), 0.42, 0.09),
            Material::new(0.30, 0.25, 0.9),
        );
        union(union(backdrop, podium), union(step, union(orb, accent)))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 5.6), Vec3::new(0.0, 0.85, 0.0), 40.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.82 + dir.y * 0.18))
    }
}

// ---------------------------------------------------------------------------
// Arch Colonnade
// ---------------------------------------------------------------------------
sdf_generator!(
    ArchColonnade,
    ColonnadeScene,
    GeneratorInfo {
        id: "arch-colonnade",
        name: "Arch Colonnade",
        category: "architecture",
        description: "Repeating stone arches receding into warm light, classical architectural background.",
        default_palette: "warm-sandstone",
        title: "Stone Arch Colonnade Architecture Background",
        keywords: &[
            "arches",
            "colonnade",
            "architecture",
            "stone",
            "classical",
            "corridor"
        ],
    }
);

impl SdfSceneDef for ColonnadeScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = ground(p, 0.55);
        for i in 0..6 {
            let z = -i as f32 * 1.9;
            let frame = (
                sd_box(p - Vec3::new(0.0, 1.55, z), Vec3::new(1.9, 1.55, 0.22)),
                Material::new(0.62 - i as f32 * 0.03, 0.8, 0.0),
            );
            let opening = (
                sd_capsule(p, Vec3::new(0.0, 0.0, z), Vec3::new(0.0, 1.75, z), 1.05),
                Material::new(0.5, 0.8, 0.0),
            );
            scene = union(scene, subtract(frame, opening));
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.55, 1.45, 4.6), Vec3::new(0.0, 1.25, -3.0), 46.0)
    }
    fn fog(&self) -> f32 {
        0.030
    }
}

// ---------------------------------------------------------------------------
// Abstract Towers
// ---------------------------------------------------------------------------
sdf_generator!(
    AbstractTowers,
    TowersScene,
    GeneratorInfo {
        id: "abstract-towers",
        name: "Abstract Towers",
        category: "architecture",
        description: "Minimal abstract tower blocks with soft shadows on a studio ground.",
        default_palette: "industrial-steel",
        title: "Abstract Architecture Towers Minimal Background",
        keywords: &[
            "architecture",
            "towers",
            "minimal",
            "blocks",
            "geometric",
            "city abstract"
        ],
    }
);

impl SdfSceneDef for TowersScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = ground(p, 0.80);
        for i in 0..14i64 {
            let x = (hash01(i, 3, self.seed) - 0.5) * 7.0;
            let z = -hash01(i, 5, self.seed) * 5.0 + 0.5;
            let h = 0.6 + hash01(i, 7, self.seed) * 2.6;
            let w = 0.32 + hash01(i, 11, self.seed) * 0.4;
            let tower = (
                sd_round_box(p - Vec3::new(x, h * 0.5, z), Vec3::new(w, h * 0.5, w), 0.03),
                Material::new(0.25 + hash01(i, 13, self.seed) * 0.45, 0.6, 0.1),
            );
            scene = union(scene, tower);
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(2.6, 2.4, 6.4), Vec3::new(0.0, 1.0, -1.0), 42.0)
    }
}

// ---------------------------------------------------------------------------
// Infinite Corridor
// ---------------------------------------------------------------------------
sdf_generator!(
    InfiniteCorridor,
    CorridorScene,
    GeneratorInfo {
        id: "infinite-corridor",
        name: "Infinite Corridor",
        category: "architecture",
        description: "Endless glowing rectangular frames receding into darkness.",
        default_palette: "electric-cyan",
        title: "Infinite Corridor Glowing Frames Futuristic Background",
        keywords: &[
            "corridor",
            "infinite",
            "frames",
            "futuristic",
            "tunnel",
            "neon"
        ],
    }
);

impl SdfSceneDef for CorridorScene {
    fn map(&self, p: Vec3) -> Hit {
        let period = 1.15;
        let z = p.z.rem_euclid(period);
        let q = Vec3::new(p.x, p.y, z - period * 0.5);
        let outer = sd_box(q, Vec3::new(1.65, 1.15, 0.10));
        let inner = sd_box(q, Vec3::new(1.42, 0.92, 0.30));
        let frame = (outer.max(-inner), Material::glowing(0.85, 0.55));
        let floor = (p.y + 1.15, Material::new(0.10, 0.35, 0.4));
        union(frame, floor)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 0.05, 3.4), Vec3::new(0.0, 0.0, -4.0), 52.0)
    }
    fn background(&self, ctx: &RenderContext, _dir: Vec3) -> LinearRgb {
        ctx.gradient(0.02)
    }
    fn fog(&self) -> f32 {
        0.055
    }
}

// ---------------------------------------------------------------------------
// Chrome Orbs
// ---------------------------------------------------------------------------
sdf_generator!(
    ChromeOrbs,
    OrbsScene,
    GeneratorInfo {
        id: "chrome-orbs",
        name: "Chrome Orbs",
        category: "luxury",
        description: "Polished chrome spheres resting on a reflective studio floor.",
        default_palette: "graphite-silver",
        title: "Chrome Spheres Luxury Studio Background",
        keywords: &[
            "chrome",
            "spheres",
            "metallic",
            "luxury",
            "reflective",
            "studio"
        ],
    }
);

impl SdfSceneDef for OrbsScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = (p.y, Material::new(0.22, 0.30, 0.55));
        let orbs = [
            (Vec3::new(-1.15, 0.62, 0.2), 0.62),
            (Vec3::new(0.15, 0.92, -0.35), 0.92),
            (Vec3::new(1.35, 0.45, 0.45), 0.45),
            (Vec3::new(0.75, 0.28, 1.05), 0.28),
        ];
        for (center, r) in orbs {
            scene = union(
                scene,
                (sd_sphere(p - center, r), Material::new(0.72, 0.08, 1.0)),
            );
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.5, 5.4), Vec3::new(0.0, 0.65, 0.0), 40.0)
    }
}

// ---------------------------------------------------------------------------
// Gold Torus
// ---------------------------------------------------------------------------
sdf_generator!(
    GoldTorus,
    TorusScene,
    GeneratorInfo {
        id: "gold-torus",
        name: "Gold Torus",
        category: "luxury",
        description: "Polished gold torus sculpture floating above a dark reflective plinth.",
        default_palette: "obsidian-gold",
        title: "Gold Torus Sculpture Luxury Background",
        keywords: &[
            "gold",
            "torus",
            "sculpture",
            "luxury",
            "metallic ring",
            "premium"
        ],
    }
);

impl SdfSceneDef for TorusScene {
    fn map(&self, p: Vec3) -> Hit {
        let floor = (p.y, Material::new(0.06, 0.28, 0.5));
        let plinth = (
            sd_cylinder(p - Vec3::new(0.0, 0.22, 0.0), 0.22, 1.25),
            Material::new(0.12, 0.45, 0.2),
        );
        let ring = (
            sd_torus(
                rotate_x(rotate_y(p - Vec3::new(0.0, 1.75, 0.0), 0.5), 1.05),
                1.05,
                0.34,
            ),
            Material::new(0.72, 0.12, 1.0),
        );
        union(floor, union(plinth, ring))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 5.8), Vec3::new(0.0, 1.25, 0.0), 40.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.03 + dir.y * 0.10))
    }
}

// ---------------------------------------------------------------------------
// Crystal Cluster
// ---------------------------------------------------------------------------
sdf_generator!(
    CrystalCluster,
    CrystalScene,
    GeneratorInfo {
        id: "crystal-cluster",
        name: "Crystal Cluster",
        category: "luxury",
        description: "Cluster of faceted crystal shards rising from dark rock.",
        default_palette: "royal-amethyst",
        title: "Crystal Cluster Gemstone Luxury Background",
        keywords: &[
            "crystal", "gemstone", "cluster", "amethyst", "luxury", "mineral"
        ],
    }
);

impl SdfSceneDef for CrystalScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = (p.y + 0.15, Material::new(0.08, 0.9, 0.0));
        for i in 0..11i64 {
            let angle = hash01(i, 17, self.seed) * std::f32::consts::TAU;
            let dist = hash01(i, 19, self.seed) * 1.15;
            let cx = angle.cos() * dist;
            let cz = angle.sin() * dist * 0.8;
            let h = 1.1 + hash01(i, 23, self.seed) * 2.4;
            let tilt = (hash01(i, 29, self.seed) - 0.5) * 0.65;
            let q = rotate_z(rotate_x(p - Vec3::new(cx, h * 0.42, cz), tilt), tilt * 0.7);
            let shard = (
                sd_octahedron(Vec3::new(q.x * 2.6, q.y / (h * 0.62), q.z * 2.6), 0.62) * 0.42,
                Material::new(0.35 + hash01(i, 31, self.seed) * 0.5, 0.15, 0.25),
            );
            scene = union(scene, shard);
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 6.2), Vec3::new(0.0, 1.05, 0.0), 42.0)
    }
}

// ---------------------------------------------------------------------------
// Perfume Podium
// ---------------------------------------------------------------------------
sdf_generator!(
    PerfumePodium,
    PerfumeScene,
    GeneratorInfo {
        id: "perfume-podium",
        name: "Perfume Podium",
        category: "luxury",
        description: "Elegant perfume-bottle silhouette on a tiered podium with soft studio light.",
        default_palette: "rose-gold",
        title: "Perfume Bottle Podium Luxury Product Background",
        keywords: &[
            "perfume",
            "podium",
            "luxury product",
            "cosmetics",
            "elegant",
            "advertising"
        ],
    }
);

impl SdfSceneDef for PerfumeScene {
    fn map(&self, p: Vec3) -> Hit {
        let floor = ground(p, 0.88);
        let tier = (
            sd_round_box(
                p - Vec3::new(0.0, 0.18, 0.0),
                Vec3::new(1.25, 0.18, 0.95),
                0.05,
            ),
            Material::new(0.80, 0.5, 0.05),
        );
        let bottle = (
            sd_round_box(
                p - Vec3::new(0.0, 1.05, 0.0),
                Vec3::new(0.52, 0.68, 0.30),
                0.10,
            ),
            Material::new(0.42, 0.12, 0.35),
        );
        let neck = (
            sd_cylinder(p - Vec3::new(0.0, 1.86, 0.0), 0.14, 0.16),
            Material::new(0.72, 0.15, 0.95),
        );
        let cap = (
            sd_round_box(
                p - Vec3::new(0.0, 2.18, 0.0),
                Vec3::new(0.30, 0.24, 0.30),
                0.05,
            ),
            Material::new(0.78, 0.12, 1.0),
        );
        let orb = (
            sd_sphere(p - Vec3::new(1.35, 0.42, 0.55), 0.42),
            Material::new(0.55, 0.15, 0.9),
        );
        union(
            floor,
            union(tier, union(bottle, union(neck, union(cap, orb)))),
        )
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 5.8), Vec3::new(0.0, 1.15, 0.0), 40.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.84 + dir.y * 0.16))
    }
}

// ---------------------------------------------------------------------------
// Metaball Sculpture
// ---------------------------------------------------------------------------
sdf_generator!(
    MetaballSculpture,
    MetaballScene,
    GeneratorInfo {
        id: "metaball-sculpture",
        name: "Metaball Sculpture",
        category: "abstract",
        description: "Smooth-blended metaball sculpture with glossy ceramic finish.",
        default_palette: "frozen-lake",
        title: "Metaball Sculpture Glossy Abstract 3D Background",
        keywords: &[
            "metaball",
            "sculpture",
            "3d abstract",
            "glossy",
            "organic form",
            "render"
        ],
    }
);

impl SdfSceneDef for MetaballScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut blob = (
            sd_sphere(p - Vec3::new(-0.75, 0.95, 0.0), 0.78),
            Material::new(0.55, 0.16, 0.1),
        );
        for i in 0..7i64 {
            let center = Vec3::new(
                (hash01(i, 37, self.seed) - 0.5) * 2.6,
                0.55 + hash01(i, 41, self.seed) * 1.5,
                (hash01(i, 43, self.seed) - 0.5) * 1.4,
            );
            let r = 0.38 + hash01(i, 47, self.seed) * 0.5;
            blob = smooth_union(
                blob,
                (sd_sphere(p - center, r), Material::new(0.55, 0.16, 0.1)),
                0.55,
            );
        }
        union((p.y, Material::new(0.85, 0.7, 0.0)), blob)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.8, 5.6), Vec3::new(0.0, 0.95, 0.0), 42.0)
    }
}

// ---------------------------------------------------------------------------
// Gyroid Lattice
// ---------------------------------------------------------------------------
sdf_generator!(
    GyroidLattice,
    GyroidScene,
    GeneratorInfo {
        id: "gyroid-lattice",
        name: "Gyroid Lattice",
        category: "abstract",
        description: "Gyroid triply-periodic minimal surface lattice in a rounded volume.",
        default_palette: "copper-bronze",
        title: "Gyroid Lattice Minimal Surface 3D Background",
        keywords: &[
            "gyroid",
            "lattice",
            "minimal surface",
            "3d print",
            "mathematical",
            "structure"
        ],
    }
);

impl SdfSceneDef for GyroidScene {
    fn map(&self, p: Vec3) -> Hit {
        let q = rotate_y(p - Vec3::new(0.0, 1.25, 0.0), 0.6);
        let s = 2.6;
        let gyroid = ((q.x * s).sin() * (q.y * s).cos()
            + (q.y * s).sin() * (q.z * s).cos()
            + (q.z * s).sin() * (q.x * s).cos())
        .abs()
            / s
            - 0.055;
        let bounds = sd_round_box(q, Vec3::new(1.15, 1.15, 1.15), 0.25);
        let lattice = (gyroid.max(bounds), Material::new(0.62, 0.30, 0.75));
        union((p.y, Material::new(0.10, 0.8, 0.0)), lattice)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 5.6), Vec3::new(0.0, 1.15, 0.0), 42.0)
    }
}

// ---------------------------------------------------------------------------
// Menger Sponge
// ---------------------------------------------------------------------------
sdf_generator!(
    MengerSponge,
    MengerScene,
    GeneratorInfo {
        id: "menger-sponge",
        name: "Menger Sponge",
        category: "geometric",
        description: "Menger sponge fractal cube with recursive square tunnels.",
        default_palette: "amber-glass",
        title: "Menger Sponge Fractal Cube Mathematical Art",
        keywords: &[
            "menger sponge",
            "fractal",
            "cube",
            "mathematical",
            "geometry",
            "3d"
        ],
    }
);

fn menger(p: Vec3) -> f32 {
    let mut d = sd_box(p, Vec3::new(1.0, 1.0, 1.0));
    let mut scale = 1.0;
    for _ in 0..3 {
        let a = Vec3::new(
            (p.x * scale).rem_euclid(2.0) - 1.0,
            (p.y * scale).rem_euclid(2.0) - 1.0,
            (p.z * scale).rem_euclid(2.0) - 1.0,
        );
        scale *= 3.0;
        let r = Vec3::new(
            (1.0 - 3.0 * a.x.abs()).abs(),
            (1.0 - 3.0 * a.y.abs()).abs(),
            (1.0 - 3.0 * a.z.abs()).abs(),
        );
        let da = r.x.max(r.y);
        let db = r.y.max(r.z);
        let dc = r.z.max(r.x);
        let c = (da.min(db).min(dc) - 1.0) / scale;
        d = d.max(c);
    }
    d
}

impl SdfSceneDef for MengerScene {
    fn map(&self, p: Vec3) -> Hit {
        let q = rotate_y(rotate_x(p - Vec3::new(0.0, 1.35, 0.0), 0.35), 0.7);
        let sponge = (menger(q * 0.85) / 0.85, Material::new(0.60, 0.45, 0.15));
        union((p.y, Material::new(0.12, 0.85, 0.0)), sponge)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 2.0, 5.8), Vec3::new(0.0, 1.2, 0.0), 42.0)
    }
}

// ---------------------------------------------------------------------------
// Wave Surface
// ---------------------------------------------------------------------------
sdf_generator!(
    WaveSurface,
    WaveScene,
    GeneratorInfo {
        id: "wave-surface",
        name: "Wave Surface",
        category: "abstract",
        description: "Undulating mathematical wave surface with satin sheen.",
        default_palette: "mediterranean-coast",
        title: "Wave Surface Mathematical 3D Abstract Background",
        keywords: &[
            "wave surface",
            "mathematical",
            "3d abstract",
            "undulating",
            "satin",
            "form"
        ],
    }
);

impl SdfSceneDef for WaveScene {
    fn map(&self, p: Vec3) -> Hit {
        let h = 0.55
            + (p.x * 1.5 + self.seed as f32 * 0.0).sin() * 0.28
            + (p.z * 1.9).cos() * 0.22
            + ((p.x + p.z) * 0.8).sin() * 0.18;
        let surface = ((p.y - h) * 0.62, Material::new(0.55, 0.32, 0.25));
        let bounds = sd_box(p - Vec3::new(0.0, 0.4, 0.0), Vec3::new(3.4, 1.6, 2.6));
        (surface.0.max(bounds), surface.1)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 3.0, 6.0), Vec3::new(0.0, 0.35, 0.0), 44.0)
    }
}

// ---------------------------------------------------------------------------
// Ribbon Wave
// ---------------------------------------------------------------------------
sdf_generator!(
    RibbonWave,
    RibbonScene,
    GeneratorInfo {
        id: "ribbon-wave",
        name: "Ribbon Wave",
        category: "abstract",
        description: "Flowing ribbon sculpture twisting through studio space.",
        default_palette: "orchid-bloom",
        title: "Ribbon Sculpture Flowing Abstract 3D Background",
        keywords: &[
            "ribbon",
            "sculpture",
            "flowing",
            "abstract 3d",
            "elegant",
            "form"
        ],
    }
);

impl SdfSceneDef for RibbonScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut ribbon = (f32::MAX, Material::new(0.6, 0.25, 0.4));
        let steps = 26;
        let nearest = (((p.x / 5.2) + 0.5) * (steps - 1) as f32).round() as i64;
        for i in (nearest - 3).max(0)..=(nearest + 3).min(steps - 1) {
            let t = i as f32 / (steps - 1) as f32;
            let x = (t - 0.5) * 5.2;
            let y = 1.25 + (t * std::f32::consts::TAU * 1.35).sin() * 0.75;
            let z = (t * std::f32::consts::TAU * 0.9).cos() * 0.55;
            let q = rotate_z(p - Vec3::new(x, y, z), t * 2.4);
            let segment = (
                sd_round_box(q, Vec3::new(0.16, 0.52, 0.045), 0.04),
                Material::new(0.35 + t * 0.5, 0.22, 0.45),
            );
            ribbon = smooth_union(ribbon, segment, 0.22);
        }
        union((p.y, Material::new(0.10, 0.8, 0.0)), ribbon)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 6.2), Vec3::new(0.0, 1.15, 0.0), 42.0)
    }
}

// ---------------------------------------------------------------------------
// Terrain Peaks — heightfield SDF
// ---------------------------------------------------------------------------
sdf_generator!(
    TerrainPeaks,
    TerrainScene,
    GeneratorInfo {
        id: "terrain-peaks",
        name: "Terrain Peaks",
        category: "nature",
        description: "Ray-marched mountain terrain with snow line and atmospheric fog.",
        default_palette: "arctic-crystal",
        title: "Mountain Terrain Peaks Snow Landscape 3D",
        keywords: &[
            "mountains",
            "terrain",
            "peaks",
            "snow",
            "landscape",
            "3d nature"
        ],
    }
);

impl TerrainScene {
    fn height(&self, x: f32, z: f32) -> f32 {
        let base = fbm(x * 0.32 + 7.0, z * 0.32, self.seed, 5);
        let ridge = crate::noise::ridged(x * 0.45, z * 0.45 + 3.0, self.seed ^ 0x21D6, 4);
        (base * 0.8 + ridge * 1.05 - 0.50) * 1.45
    }
}

impl SdfSceneDef for TerrainScene {
    fn map(&self, p: Vec3) -> Hit {
        let h = self.height(p.x, p.z);
        let d = (p.y - h) * 0.55;
        let snow = clamp01((h - 1.15) * 1.6);
        let t = 0.30 + snow * 0.62;
        (d, Material::new(t, 0.85, 0.0))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 2.6, 7.5), Vec3::new(0.0, 0.9, -3.0), 46.0)
    }
    fn fog(&self) -> f32 {
        0.028
    }
}

// ---------------------------------------------------------------------------
// Desert Arch
// ---------------------------------------------------------------------------
sdf_generator!(
    DesertArch,
    ArchScene,
    GeneratorInfo {
        id: "desert-arch",
        name: "Desert Arch",
        category: "nature",
        description: "Natural sandstone arch over desert ground at golden hour.",
        default_palette: "desert-sunset",
        title: "Desert Sandstone Arch Golden Hour Landscape",
        keywords: &[
            "desert arch",
            "sandstone",
            "natural arch",
            "golden hour",
            "landscape",
            "canyon"
        ],
    }
);

impl SdfSceneDef for ArchScene {
    fn map(&self, p: Vec3) -> Hit {
        let ground_hit = (
            p.y - fbm(p.x * 0.4, p.z * 0.4, self.seed, 3) * 0.25,
            Material::new(0.55, 0.95, 0.0),
        );
        let rock = (
            sd_round_box(
                rotate_z(p - Vec3::new(0.0, 1.35, -0.6), 0.06),
                Vec3::new(2.3, 1.45, 0.55),
                0.35,
            ),
            Material::new(0.48, 0.9, 0.0),
        );
        let opening = (
            sd_capsule(
                p,
                Vec3::new(0.1, -0.2, -0.6),
                Vec3::new(0.1, 1.55, -0.6),
                0.95,
            ),
            Material::new(0.5, 0.9, 0.0),
        );
        union(ground_hit, subtract(rock, opening))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.5, 1.6, 6.6), Vec3::new(0.0, 1.15, -0.6), 44.0)
    }
}

// ---------------------------------------------------------------------------
// Icebergs
// ---------------------------------------------------------------------------
sdf_generator!(
    Icebergs,
    IcebergScene,
    GeneratorInfo {
        id: "icebergs",
        name: "Icebergs",
        category: "nature",
        description: "Faceted icebergs floating on calm arctic water.",
        default_palette: "frozen-lake",
        title: "Icebergs Arctic Water Cold Landscape Background",
        keywords: &["iceberg", "arctic", "ice", "cold", "water", "landscape"],
    }
);

impl SdfSceneDef for IcebergScene {
    fn map(&self, p: Vec3) -> Hit {
        let water = (p.y, Material::new(0.35, 0.18, 0.35));
        let mut scene = water;
        for i in 0..7i64 {
            let x = (hash01(i, 53, self.seed) - 0.5) * 7.5;
            let z = -hash01(i, 59, self.seed) * 4.5;
            let s = 0.55 + hash01(i, 61, self.seed) * 1.15;
            let q = rotate_y(
                p - Vec3::new(x, s * 0.28, z),
                hash01(i, 67, self.seed) * 3.0,
            );
            let berg = (
                sd_octahedron(Vec3::new(q.x / s, q.y / (s * 0.85), q.z / s), 1.0) * s * 0.8,
                Material::new(0.82, 0.35, 0.05),
            );
            scene = union(scene, berg);
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.7, 6.8), Vec3::new(0.0, 0.55, -1.5), 44.0)
    }
    fn fog(&self) -> f32 {
        0.022
    }
}

// ---------------------------------------------------------------------------
// Volcanic Island
// ---------------------------------------------------------------------------
sdf_generator!(
    VolcanicIsland,
    VolcanoScene,
    GeneratorInfo {
        id: "volcanic-island",
        name: "Volcanic Island",
        category: "nature",
        description: "Volcanic cone island with glowing crater in a dark sea.",
        default_palette: "volcanic-magma",
        title: "Volcanic Island Glowing Crater Seascape",
        keywords: &[
            "volcano",
            "island",
            "lava",
            "crater",
            "seascape",
            "dramatic landscape"
        ],
    }
);

impl SdfSceneDef for VolcanoScene {
    fn map(&self, p: Vec3) -> Hit {
        let sea = (p.y, Material::new(0.12, 0.25, 0.3));
        let cone = (
            sd_cone(p - Vec3::new(0.0, 1.35, -1.2), 1.35, 3.1),
            Material::new(0.20, 0.92, 0.0),
        );
        let crater = (
            sd_sphere(p - Vec3::new(0.0, 2.85, -1.2), 0.78),
            Material::new(0.2, 0.9, 0.0),
        );
        let lava = (
            sd_cylinder(p - Vec3::new(0.0, 2.52, -1.2), 0.06, 0.60),
            Material::glowing(0.92, 1.6),
        );
        union(sea, union(subtract(cone, crater), lava))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(2.0, 2.4, 7.2), Vec3::new(0.0, 1.2, -1.2), 44.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.10 + dir.y * 0.35))
    }
}

// ---------------------------------------------------------------------------
// Tunnel Rings
// ---------------------------------------------------------------------------
sdf_generator!(
    TunnelRings,
    TunnelScene,
    GeneratorInfo {
        id: "tunnel-rings",
        name: "Tunnel Rings",
        category: "technology",
        description: "Concentric glowing rings forming a futuristic tunnel.",
        default_palette: "cyberpunk-neon",
        title: "Glowing Rings Tunnel Futuristic Technology Background",
        keywords: &[
            "tunnel",
            "rings",
            "futuristic",
            "neon",
            "technology",
            "portal"
        ],
    }
);

impl SdfSceneDef for TunnelScene {
    fn map(&self, p: Vec3) -> Hit {
        let period = 0.85;
        let z = p.z.rem_euclid(period) - period * 0.5;
        let q = Vec3::new(p.x, p.y, z);
        let ring = (
            sd_torus(rotate_x(q, std::f32::consts::FRAC_PI_2), 1.45, 0.075),
            Material::glowing(0.88, 0.9),
        );
        let floor = (p.y + 1.55, Material::new(0.08, 0.3, 0.5));
        union(ring, floor)
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 0.0, 3.2), Vec3::new(0.0, 0.0, -4.0), 54.0)
    }
    fn background(&self, ctx: &RenderContext, _dir: Vec3) -> LinearRgb {
        ctx.gradient(0.02)
    }
    fn fog(&self) -> f32 {
        0.045
    }
}

// ---------------------------------------------------------------------------
// Neon Grid City
// ---------------------------------------------------------------------------
sdf_generator!(
    NeonGridCity,
    CityScene,
    GeneratorInfo {
        id: "neon-grid-city",
        name: "Neon Grid City",
        category: "technology",
        description: "Night city blocks with emissive windows over a reflective grid plain.",
        default_palette: "midnight-navy",
        title: "Neon City Night Blocks Futuristic Skyline",
        keywords: &["city", "neon", "night", "skyline", "futuristic", "urban"],
    }
);

impl SdfSceneDef for CityScene {
    fn map(&self, p: Vec3) -> Hit {
        let mut scene = (p.y, Material::new(0.06, 0.25, 0.5));
        let cell_x = (p.x / 1.35).round() as i64;
        let cell_z = ((p.z + 0.6) / 1.35).round() as i64;
        for gx in (cell_x - 1).max(-3)..=(cell_x + 1).min(3) {
            for gz in (cell_z - 1).max(-4)..=(cell_z + 1).min(0) {
                let h = 0.5 + hash01(gx * 7 + gz, gz * 13, self.seed).powf(1.6) * 2.8;
                let center = Vec3::new(gx as f32 * 1.35, h * 0.5, gz as f32 * 1.35 - 0.6);
                let window_glow = {
                    let wx = (p.x * 6.0).fract();
                    let wy = (p.y * 6.0).fract();
                    let cell = hash01(
                        (p.x * 6.0).floor() as i64,
                        (p.y * 6.0).floor() as i64,
                        self.seed ^ 0x9117,
                    );
                    if wx > 0.25 && wx < 0.75 && wy > 0.3 && wy < 0.8 && cell > 0.55 {
                        0.85
                    } else {
                        0.0
                    }
                };
                let building = (
                    sd_box(p - center, Vec3::new(0.52, h * 0.5, 0.52)),
                    Material {
                        t: 0.30,
                        roughness: 0.5,
                        metalness: 0.2,
                        emissive: window_glow,
                    },
                );
                scene = union(scene, building);
            }
        }
        scene
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(3.4, 2.6, 7.2), Vec3::new(0.0, 0.9, -2.0), 44.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        ctx.gradient(clamp01(0.04 + dir.y * 0.22))
    }
    fn fog(&self) -> f32 {
        0.020
    }
}

// ---------------------------------------------------------------------------
// Torus Sculpture — interlocked rings
// ---------------------------------------------------------------------------
sdf_generator!(
    TorusSculpture,
    RingsScene,
    GeneratorInfo {
        id: "torus-sculpture",
        name: "Torus Sculpture",
        category: "abstract",
        description: "Three interlocked metallic rings as a gallery sculpture.",
        default_palette: "copper-bronze",
        title: "Interlocked Rings Metal Sculpture Abstract Background",
        keywords: &[
            "rings",
            "sculpture",
            "metal",
            "interlocked",
            "gallery",
            "abstract"
        ],
    }
);

impl SdfSceneDef for RingsScene {
    fn map(&self, p: Vec3) -> Hit {
        let floor = (p.y, Material::new(0.10, 0.6, 0.1));
        let a = (
            sd_torus(rotate_x(p - Vec3::new(-0.62, 1.35, 0.0), 1.25), 0.82, 0.20),
            Material::new(0.70, 0.16, 0.95),
        );
        let b = (
            sd_torus(
                rotate_y(rotate_x(p - Vec3::new(0.62, 1.35, 0.0), 1.35), 0.7),
                0.82,
                0.20,
            ),
            Material::new(0.45, 0.16, 0.95),
        );
        let c = (
            sd_torus(rotate_x(p - Vec3::new(0.0, 2.05, -0.35), 1.1), 0.62, 0.16),
            Material::new(0.88, 0.16, 0.95),
        );
        union(floor, union(a, union(b, c)))
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.9, 6.0), Vec3::new(0.0, 1.25, 0.0), 42.0)
    }
}

pub fn registry() -> Vec<Box<dyn Generator>> {
    vec![
        Box::new(StudioPodium),
        Box::new(ArchColonnade),
        Box::new(AbstractTowers),
        Box::new(InfiniteCorridor),
        Box::new(ChromeOrbs),
        Box::new(GoldTorus),
        Box::new(CrystalCluster),
        Box::new(PerfumePodium),
        Box::new(MetaballSculpture),
        Box::new(GyroidLattice),
        Box::new(MengerSponge),
        Box::new(WaveSurface),
        Box::new(RibbonWave),
        Box::new(TerrainPeaks),
        Box::new(DesertArch),
        Box::new(Icebergs),
        Box::new(VolcanicIsland),
        Box::new(TunnelRings),
        Box::new(NeonGridCity),
        Box::new(TorusSculpture),
    ]
}
