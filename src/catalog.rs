//! The generator example library: 100 designs as editable
//! PrismScript programs under `examples/generators/<category>/`.
//!
//! Decision (generator migration): the engine binary carries no
//! hardcoded design code. The example sources are embedded as
//! text assets (`include_str!`) so a single binary still works
//! anywhere, and an `examples/generators/` directory on disk
//! overrides/adds designs at runtime. Metadata lives in each
//! `.pf` file's `metadata {}` block (single source of truth);
//! `examples/generators/index.toml` is the category index and is
//! checked against the embedded metadata in tests.
//!
//! Rendering an example goes through the same pipeline the
//! built-in generators used: supersampled jittered samples,
//! bloom, then grade (exposure/saturation/contrast/tonemap/
//! vignette). Seed semantics: the scene seed is the master seed;
//! noise/hash streams salt from it directly and field splat
//! blocks run on the derived particle stream, so
//! `prismforge run <id>.pf` and `prismforge generate <id>` with
//! the same seed produce the same design.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::color::{LinearRgb, resolve_palette};
use crate::engine::{CopySpace, Framebuffer, RenderSettings, apply_bloom, apply_grade};
use crate::noise::derive_seed;
use crate::script;

/// One design in the example library (metadata from its `.pf`).
#[derive(Clone, Debug, serde::Serialize)]
pub struct DesignInfo {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub default_palette: String,
    pub title: String,
    pub keywords: Vec<String>,
    /// Where the source came from: "embedded" or a file path.
    pub source: String,
}

/// A design plus its PrismScript source.
#[derive(Clone, Debug)]
pub struct CatalogDesign {
    pub info: DesignInfo,
    pub source_text: String,
}

/// Embedded example pack: (id, category, source). Text assets,
/// not built-in generator code.
pub static EMBEDDED_GENERATORS: &[(&str, &str, &str)] = &[
    (
        "obsidian-gold",
        "luxury",
        include_str!("../examples/generators/luxury/obsidian-gold.pf"),
    ),
    (
        "emerald-aurora",
        "cosmic",
        include_str!("../examples/generators/cosmic/emerald-aurora.pf"),
    ),
    (
        "sunset-mountains",
        "nature",
        include_str!("../examples/generators/nature/sunset-mountains.pf"),
    ),
    (
        "rose-gold-silk",
        "luxury",
        include_str!("../examples/generators/luxury/rose-gold-silk.pf"),
    ),
    (
        "violet-nebula",
        "cosmic",
        include_str!("../examples/generators/cosmic/violet-nebula.pf"),
    ),
    (
        "cyberpunk-horizon",
        "technology",
        include_str!("../examples/generators/technology/cyberpunk-horizon.pf"),
    ),
    (
        "desert-dunes",
        "nature",
        include_str!("../examples/generators/nature/desert-dunes.pf"),
    ),
    (
        "liquid-chrome",
        "abstract",
        include_str!("../examples/generators/abstract/liquid-chrome.pf"),
    ),
    (
        "golden-guilloche",
        "geometric",
        include_str!("../examples/generators/geometric/golden-guilloche.pf"),
    ),
    (
        "julia-sapphire",
        "optical",
        include_str!("../examples/generators/optical/julia-sapphire.pf"),
    ),
    (
        "champagne-foil",
        "luxury",
        include_str!("../examples/generators/luxury/champagne-foil.pf"),
    ),
    (
        "emerald-facets",
        "luxury",
        include_str!("../examples/generators/luxury/emerald-facets.pf"),
    ),
    (
        "pearl-iridescence",
        "luxury",
        include_str!("../examples/generators/luxury/pearl-iridescence.pf"),
    ),
    (
        "galaxy-spiral",
        "cosmic",
        include_str!("../examples/generators/cosmic/galaxy-spiral.pf"),
    ),
    (
        "star-cluster",
        "cosmic",
        include_str!("../examples/generators/cosmic/star-cluster.pf"),
    ),
    (
        "circuit-traces",
        "technology",
        include_str!("../examples/generators/technology/circuit-traces.pf"),
    ),
    (
        "hex-grid-glow",
        "technology",
        include_str!("../examples/generators/technology/hex-grid-glow.pf"),
    ),
    (
        "wireframe-terrain",
        "technology",
        include_str!("../examples/generators/technology/wireframe-terrain.pf"),
    ),
    (
        "ocean-waves",
        "nature",
        include_str!("../examples/generators/nature/ocean-waves.pf"),
    ),
    (
        "forest-mist",
        "nature",
        include_str!("../examples/generators/nature/forest-mist.pf"),
    ),
    (
        "canyon-strata",
        "nature",
        include_str!("../examples/generators/nature/canyon-strata.pf"),
    ),
    (
        "ink-reaction",
        "abstract",
        include_str!("../examples/generators/abstract/ink-reaction.pf"),
    ),
    (
        "smoke-ribbons",
        "abstract",
        include_str!("../examples/generators/abstract/smoke-ribbons.pf"),
    ),
    (
        "fluid-ink-marble",
        "abstract",
        include_str!("../examples/generators/abstract/fluid-ink-marble.pf"),
    ),
    (
        "bauhaus-composition",
        "geometric",
        include_str!("../examples/generators/geometric/bauhaus-composition.pf"),
    ),
    (
        "star-pattern",
        "geometric",
        include_str!("../examples/generators/geometric/star-pattern.pf"),
    ),
    (
        "stained-glass",
        "geometric",
        include_str!("../examples/generators/geometric/stained-glass.pf"),
    ),
    (
        "mandelbrot-gold",
        "optical",
        include_str!("../examples/generators/optical/mandelbrot-gold.pf"),
    ),
    (
        "kaleidoscope",
        "optical",
        include_str!("../examples/generators/optical/kaleidoscope.pf"),
    ),
    (
        "flow-field",
        "particles",
        include_str!("../examples/generators/particles/flow-field.pf"),
    ),
    (
        "studio-podium",
        "architecture",
        include_str!("../examples/generators/architecture/studio-podium.pf"),
    ),
    (
        "arch-colonnade",
        "architecture",
        include_str!("../examples/generators/architecture/arch-colonnade.pf"),
    ),
    (
        "abstract-towers",
        "architecture",
        include_str!("../examples/generators/architecture/abstract-towers.pf"),
    ),
    (
        "infinite-corridor",
        "architecture",
        include_str!("../examples/generators/architecture/infinite-corridor.pf"),
    ),
    (
        "chrome-orbs",
        "luxury",
        include_str!("../examples/generators/luxury/chrome-orbs.pf"),
    ),
    (
        "gold-torus",
        "luxury",
        include_str!("../examples/generators/luxury/gold-torus.pf"),
    ),
    (
        "crystal-cluster",
        "luxury",
        include_str!("../examples/generators/luxury/crystal-cluster.pf"),
    ),
    (
        "perfume-podium",
        "luxury",
        include_str!("../examples/generators/luxury/perfume-podium.pf"),
    ),
    (
        "metaball-sculpture",
        "abstract",
        include_str!("../examples/generators/abstract/metaball-sculpture.pf"),
    ),
    (
        "gyroid-lattice",
        "abstract",
        include_str!("../examples/generators/abstract/gyroid-lattice.pf"),
    ),
    (
        "menger-sponge",
        "geometric",
        include_str!("../examples/generators/geometric/menger-sponge.pf"),
    ),
    (
        "wave-surface",
        "abstract",
        include_str!("../examples/generators/abstract/wave-surface.pf"),
    ),
    (
        "ribbon-wave",
        "abstract",
        include_str!("../examples/generators/abstract/ribbon-wave.pf"),
    ),
    (
        "terrain-peaks",
        "nature",
        include_str!("../examples/generators/nature/terrain-peaks.pf"),
    ),
    (
        "desert-arch",
        "nature",
        include_str!("../examples/generators/nature/desert-arch.pf"),
    ),
    (
        "icebergs",
        "nature",
        include_str!("../examples/generators/nature/icebergs.pf"),
    ),
    (
        "volcanic-island",
        "nature",
        include_str!("../examples/generators/nature/volcanic-island.pf"),
    ),
    (
        "tunnel-rings",
        "technology",
        include_str!("../examples/generators/technology/tunnel-rings.pf"),
    ),
    (
        "neon-grid-city",
        "technology",
        include_str!("../examples/generators/technology/neon-grid-city.pf"),
    ),
    (
        "torus-sculpture",
        "abstract",
        include_str!("../examples/generators/abstract/torus-sculpture.pf"),
    ),
    (
        "velvet-drape",
        "luxury",
        include_str!("../examples/generators/luxury/velvet-drape.pf"),
    ),
    (
        "marble-columns",
        "luxury",
        include_str!("../examples/generators/luxury/marble-columns.pf"),
    ),
    (
        "diamond-sparkle",
        "luxury",
        include_str!("../examples/generators/luxury/diamond-sparkle.pf"),
    ),
    (
        "art-deco-sunburst",
        "luxury",
        include_str!("../examples/generators/luxury/art-deco-sunburst.pf"),
    ),
    (
        "lacquer-waves",
        "luxury",
        include_str!("../examples/generators/luxury/lacquer-waves.pf"),
    ),
    (
        "silk-gold-waves",
        "luxury",
        include_str!("../examples/generators/luxury/silk-gold-waves.pf"),
    ),
    (
        "planet-rings",
        "cosmic",
        include_str!("../examples/generators/cosmic/planet-rings.pf"),
    ),
    (
        "eclipse-corona",
        "cosmic",
        include_str!("../examples/generators/cosmic/eclipse-corona.pf"),
    ),
    (
        "meteor-shower",
        "cosmic",
        include_str!("../examples/generators/cosmic/meteor-shower.pf"),
    ),
    (
        "nebula-pillars",
        "cosmic",
        include_str!("../examples/generators/cosmic/nebula-pillars.pf"),
    ),
    (
        "supernova-remnant",
        "cosmic",
        include_str!("../examples/generators/cosmic/supernova-remnant.pf"),
    ),
    (
        "milky-way-band",
        "cosmic",
        include_str!("../examples/generators/cosmic/milky-way-band.pf"),
    ),
    (
        "dna-helix",
        "technology",
        include_str!("../examples/generators/technology/dna-helix.pf"),
    ),
    (
        "neural-network",
        "technology",
        include_str!("../examples/generators/technology/neural-network.pf"),
    ),
    (
        "hologram-globe",
        "technology",
        include_str!("../examples/generators/technology/hologram-globe.pf"),
    ),
    (
        "quantum-waves",
        "technology",
        include_str!("../examples/generators/technology/quantum-waves.pf"),
    ),
    (
        "microchip-macro",
        "technology",
        include_str!("../examples/generators/technology/microchip-macro.pf"),
    ),
    (
        "satellite-orbit",
        "technology",
        include_str!("../examples/generators/technology/satellite-orbit.pf"),
    ),
    (
        "waterfall-cliff",
        "nature",
        include_str!("../examples/generators/nature/waterfall-cliff.pf"),
    ),
    (
        "autumn-forest",
        "nature",
        include_str!("../examples/generators/nature/autumn-forest.pf"),
    ),
    (
        "cherry-blossom",
        "nature",
        include_str!("../examples/generators/nature/cherry-blossom.pf"),
    ),
    (
        "coral-reef",
        "nature",
        include_str!("../examples/generators/nature/coral-reef.pf"),
    ),
    (
        "lightning-storm",
        "nature",
        include_str!("../examples/generators/nature/lightning-storm.pf"),
    ),
    (
        "rainbow-valley",
        "nature",
        include_str!("../examples/generators/nature/rainbow-valley.pf"),
    ),
    (
        "bamboo-grove",
        "nature",
        include_str!("../examples/generators/nature/bamboo-grove.pf"),
    ),
    (
        "topographic-lines",
        "abstract",
        include_str!("../examples/generators/abstract/topographic-lines.pf"),
    ),
    (
        "bubble-cluster",
        "abstract",
        include_str!("../examples/generators/abstract/bubble-cluster.pf"),
    ),
    (
        "prism-refraction",
        "abstract",
        include_str!("../examples/generators/abstract/prism-refraction.pf"),
    ),
    (
        "paint-splash",
        "abstract",
        include_str!("../examples/generators/abstract/paint-splash.pf"),
    ),
    (
        "gradient-mesh",
        "abstract",
        include_str!("../examples/generators/abstract/gradient-mesh.pf"),
    ),
    (
        "confetti-ribbons",
        "abstract",
        include_str!("../examples/generators/abstract/confetti-ribbons.pf"),
    ),
    (
        "liquid-metal-waves",
        "abstract",
        include_str!("../examples/generators/abstract/liquid-metal-waves.pf"),
    ),
    (
        "penrose-tiles",
        "geometric",
        include_str!("../examples/generators/geometric/penrose-tiles.pf"),
    ),
    (
        "hex-mosaic",
        "geometric",
        include_str!("../examples/generators/geometric/hex-mosaic.pf"),
    ),
    (
        "concentric-arcs",
        "geometric",
        include_str!("../examples/generators/geometric/concentric-arcs.pf"),
    ),
    (
        "triangle-mesh",
        "geometric",
        include_str!("../examples/generators/geometric/triangle-mesh.pf"),
    ),
    (
        "phyllotaxis-spiral",
        "geometric",
        include_str!("../examples/generators/geometric/phyllotaxis-spiral.pf"),
    ),
    (
        "op-art-waves",
        "geometric",
        include_str!("../examples/generators/geometric/op-art-waves.pf"),
    ),
    (
        "moire-pattern",
        "optical",
        include_str!("../examples/generators/optical/moire-pattern.pf"),
    ),
    (
        "diffraction-grating",
        "optical",
        include_str!("../examples/generators/optical/diffraction-grating.pf"),
    ),
    (
        "lens-flare-abstract",
        "optical",
        include_str!("../examples/generators/optical/lens-flare-abstract.pf"),
    ),
    (
        "caustics-pool",
        "optical",
        include_str!("../examples/generators/optical/caustics-pool.pf"),
    ),
    (
        "fireflies",
        "particles",
        include_str!("../examples/generators/particles/fireflies.pf"),
    ),
    (
        "snow-globe",
        "particles",
        include_str!("../examples/generators/particles/snow-globe.pf"),
    ),
    (
        "pollen-drift",
        "particles",
        include_str!("../examples/generators/particles/pollen-drift.pf"),
    ),
    (
        "ember-rise",
        "particles",
        include_str!("../examples/generators/particles/ember-rise.pf"),
    ),
    (
        "spiral-staircase",
        "architecture",
        include_str!("../examples/generators/architecture/spiral-staircase.pf"),
    ),
    (
        "glass-dome",
        "architecture",
        include_str!("../examples/generators/architecture/glass-dome.pf"),
    ),
    (
        "bridge-cables",
        "architecture",
        include_str!("../examples/generators/architecture/bridge-cables.pf"),
    ),
    (
        "pagoda-silhouette",
        "architecture",
        include_str!("../examples/generators/architecture/pagoda-silhouette.pf"),
    ),
];

fn metadata_value<'a>(metadata: &'a [(String, String)], key: &str) -> Option<&'a str> {
    metadata
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

/// Parse design metadata out of a `.pf` source by compiling it
/// (metadata is part of the program). Falls back to the file
/// stem for id/name when metadata is absent.
pub fn design_from_source(
    source_text: &str,
    source: &str,
    fallback_id: &str,
) -> Result<CatalogDesign> {
    let program = script::compile(source_text)
        .with_context(|| format!("compiling design example '{fallback_id}' from {source}"))?;
    let get = |key: &str| {
        metadata_value(&program.metadata, key)
            .unwrap_or("")
            .to_string()
    };
    let id = {
        let id = get("id");
        if id.is_empty() {
            fallback_id.to_string()
        } else {
            id
        }
    };
    let name = {
        let name = get("name");
        if name.is_empty() {
            program.name.clone()
        } else {
            name
        }
    };
    let keywords = get("keywords")
        .split(',')
        .map(|keyword| keyword.trim().to_string())
        .filter(|keyword| !keyword.is_empty())
        .collect();
    Ok(CatalogDesign {
        info: DesignInfo {
            id,
            name,
            category: {
                let category = get("category");
                if category.is_empty() {
                    "examples".to_string()
                } else {
                    category
                }
            },
            description: get("description"),
            default_palette: get("default_palette"),
            title: get("title"),
            keywords,
            source: source.to_string(),
        },
        source_text: source_text.to_string(),
    })
}

/// All embedded designs, metadata parsed.
pub fn embedded_designs() -> Result<Vec<CatalogDesign>> {
    let mut designs = Vec::new();
    let mut errors = Vec::new();
    for (id, _category, source) in EMBEDDED_GENERATORS {
        match design_from_source(source, "embedded", id) {
            Ok(design) => designs.push(design),
            Err(error) => errors.push(format!("{error:#}")),
        }
    }
    if errors.is_empty() {
        Ok(designs)
    } else {
        bail!(
            "{} embedded design(s) failed to compile:\n{}",
            errors.len(),
            errors.join("\n")
        )
    }
}

/// Discover `examples/generators/<category>/*.pf` under `root`
/// (the working directory by default). Disk designs override
/// embedded ones with the same id and may add new designs.
pub fn discover_designs(root: &Path) -> Vec<CatalogDesign> {
    let base = root.join("examples").join("generators");
    let mut designs = Vec::new();
    let Ok(categories) = std::fs::read_dir(&base) else {
        return designs;
    };
    let mut category_dirs: Vec<PathBuf> = categories
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    category_dirs.sort();
    for dir in category_dirs {
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = files
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "pf"))
            .collect();
        paths.sort();
        for path in paths {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(design) = design_from_source(&text, &path.display().to_string(), &stem)
            {
                designs.push(design);
            }
        }
    }
    designs
}

/// The full catalog: embedded designs with disk overrides/additions
/// from `./examples/generators/` when present.
pub fn catalog() -> Result<Vec<CatalogDesign>> {
    let mut designs = embedded_designs()?;
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for disk in discover_designs(&root) {
        if let Some(slot) = designs.iter_mut().find(|d| d.info.id == disk.info.id) {
            *slot = disk;
        } else {
            designs.push(disk);
        }
    }
    Ok(designs)
}

pub fn design_infos() -> Result<Vec<DesignInfo>> {
    Ok(catalog()?.into_iter().map(|design| design.info).collect())
}

pub fn find_design(id: &str) -> Result<CatalogDesign> {
    let wanted = id.to_ascii_lowercase().replace('_', "-");
    let designs = catalog()?;
    if let Some(design) = designs.iter().find(|d| d.info.id == wanted) {
        return Ok(design.clone());
    }
    let known: Vec<&str> = designs.iter().map(|d| d.info.id.as_str()).collect();
    bail!("unknown design '{id}'. Available: {}", known.join(", "))
}

fn copy_mode(settings: &RenderSettings) -> f32 {
    match settings.copy_space {
        CopySpace::None => 0.0,
        CopySpace::Left => 1.0,
        CopySpace::Right => 2.0,
        CopySpace::Center => 3.0,
        CopySpace::Top => 4.0,
        CopySpace::Bottom => 5.0,
    }
}

/// Compile a design example for a render: seed, palette stops and
/// copy-space params wired from the settings.
pub fn compile_design(
    design: &CatalogDesign,
    settings: &RenderSettings,
) -> Result<script::Program> {
    // Only the designs that use copy-space declare these params;
    // compile_with rejects overrides for undeclared params.
    let mut overrides = HashMap::new();
    if design.source_text.contains("param copy_mode") {
        overrides.insert("copy_mode".to_string(), copy_mode(settings).to_string());
        overrides.insert(
            "copy_ratio".to_string(),
            settings.copy_space_ratio.to_string(),
        );
    }
    let mut program = script::compile_with(&design.source_text, &overrides)
        .with_context(|| format!("compiling design '{}'", design.info.id))?;
    program.seed = settings.seed;
    program.particle_seed = derive_seed(settings.seed, "particle");
    if let Some(simulation) = &mut program.simulation {
        simulation.seed = settings.seed;
    }
    program.width = settings.width;
    program.height = settings.height;
    // Palette: the design declares `palette main` with its default
    // stops; swap in the resolved palette (explicit --palette or
    // the design default) so palette switching works by id.
    let spec = if settings.palette.is_empty() {
        design.info.default_palette.as_str()
    } else {
        settings.palette.as_str()
    };
    if !spec.is_empty() {
        let (_id, stops) = resolve_palette(spec)?;
        if let Some((_, main)) = program.palettes.iter_mut().find(|(name, _)| name == "main") {
            *main = stops.iter().map(|c| [c.r, c.g, c.b]).collect();
        }
    }
    Ok(program)
}

/// Render one design example end to end: supersampled script
/// evaluation, bloom, grade — the built-in pipeline.
pub fn render_design_example(
    design: &CatalogDesign,
    settings: RenderSettings,
) -> Result<(Framebuffer, DesignInfo)> {
    settings.validate()?;
    let program = compile_design(design, &settings)?;
    let mut fb = script::render_supersampled(
        &program,
        settings.width,
        settings.height,
        settings.samples.max(1),
        derive_seed(settings.seed, "geometry"),
        derive_seed(settings.seed, "material"),
    );
    if settings.bloom_strength > 0.0 {
        apply_bloom(&mut fb, settings.bloom_strength);
    }
    apply_grade(&mut fb, &settings);
    Ok((fb, design.info.clone()))
}

pub fn render_catalog_design(
    id: &str,
    settings: RenderSettings,
) -> Result<(Framebuffer, DesignInfo)> {
    let design = find_design(id)?;
    render_design_example(&design, settings)
}

/// LinearRgb helper kept for callers building palette stops.
pub fn palette_stops(spec: &str) -> Result<Vec<LinearRgb>> {
    Ok(resolve_palette(spec)?.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_library_is_complete_and_indexed() {
        let designs = embedded_designs().unwrap();
        assert_eq!(designs.len(), 100);
        let mut ids: Vec<&str> = designs.iter().map(|d| d.info.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 100, "design ids must be unique");
        for design in &designs {
            assert!(!design.info.name.is_empty(), "{}", design.info.id);
            assert!(!design.info.category.is_empty(), "{}", design.info.id);
            assert!(
                !design.info.default_palette.is_empty(),
                "{}",
                design.info.id
            );
            assert!(!design.info.keywords.is_empty(), "{}", design.info.id);
        }
        // index.toml categories match embedded metadata.
        let index = include_str!("../examples/generators/index.toml");
        for design in &designs {
            assert!(
                index.contains(&format!("\"{}\"", design.info.id)),
                "index.toml missing {}",
                design.info.id
            );
        }
        let categories: std::collections::HashSet<&str> =
            designs.iter().map(|d| d.info.category.as_str()).collect();
        assert_eq!(categories.len(), 9);
    }

    #[test]
    fn debug_perfume() {
        // Minimal SDF: ground + box + sphere union, raymarch.
        let source = r#"
struct Hit { d: float, t: float, roughness: float, metalness: float, emissive: float }
fn hit(d: float, t: float, r: float, m: float) -> Hit {
    return Hit { d: d, t: t, roughness: r, metalness: m, emissive: 0.0 };
}
fn union_hit(a: Hit, b: Hit) -> Hit { if a.d < b.d { return a; } return b; }
fn box3(p: vec3, b: vec3) -> float {
    let q = vec3(abs(p.x), abs(p.y), abs(p.z)) - b;
    return length(vec3(max(q.x, 0.0), max(q.y, 0.0), max(q.z, 0.0)))
        + min(max(max(q.x, q.y), q.z), 0.0);
}
fn map_scene(p: vec3) -> Hit {
    let floor_hit = hit(p.y, 0.88, 0.85, 0.0);
    let bottle = hit(box3(p - vec3(0.0, 1.05, 0.0), vec3(0.52, 0.68, 0.30)), 0.42, 0.12, 0.35);
    let orb = hit(length(p - vec3(1.35, 0.42, 0.55)) - 0.42, 0.55, 0.15, 0.9);
    return union_hit(floor_hit, union_hit(bottle, orb));
}
fn shade(u: float, v: float) -> color {
    let eye = vec3(0.0, 1.9, 5.8);
    let target = vec3(0.0, 1.15, 0.0);
    let forward = normalize(target - eye);
    let right = normalize(cross(forward, vec3(0.0, 1.0, 0.0)));
    let up = cross(right, forward);
    let focal = 1.0 / tan(40.0 * 0.008726646);
    let dir = normalize(forward * focal + right * (u - 0.5) * 2.0 * aspect + up * (0.5 - v) * 2.0);
    var t = 0.05;
    var found = 0.0;
    var mat_t = 0.0;
    for i in 0..88 {
        let h = map_scene(eye + dir * t);
        if h.d < 0.0012 * max(t, 1.0) { found = 1.0; mat_t = h.t; break; }
        t += h.d * 0.92;
        if t > 40.0 { break; }
    }
    return rgb(t * 0.1, mat_t, found);
}
scene "t" { resolution 320 x 180; layer m { color = rgb(map_scene(vec3(0.0, 1.73, 4.51)).d * 0.1, map_scene(vec3(0.0, 1.05, 0.3)).d, map_scene(vec3(0.0, 1.9, 5.8)).d * 0.1); } }
"#;
        let program = script::compile(source).unwrap();
        let fb = script::render_scaled(&program, 320, 180);
        eprintln!("center {:?}", fb.pixels[90 * 320 + 160]);
        eprintln!("corner {:?}", fb.pixels[0]);
        panic!("debug");
    }

    #[test]
    fn every_example_compiles_and_varies() {
        // Compile-check all 100 and assert a meaningful image
        // (luminance stddev) at a small size, deterministically.
        for design in embedded_designs().unwrap() {
            let settings = RenderSettings {
                width: 192,
                height: 108,
                samples: 4,
                quiet: true,
                ..RenderSettings::default()
            };
            let (fb, _) = render_design_example(&design, settings.clone())
                .unwrap_or_else(|error| panic!("{}: {error}", design.info.id));
            let mean =
                fb.pixels.iter().map(|p| p.luminance()).sum::<f32>() / fb.pixels.len() as f32;
            let variance = fb
                .pixels
                .iter()
                .map(|p| {
                    let d = p.luminance() - mean;
                    d * d
                })
                .sum::<f32>()
                / fb.pixels.len() as f32;
            // Dark designs (obsidian-gold) have low linear-luminance
            // stddev; pair it with a range check so a truly flat
            // render still fails.
            let lo = fb
                .pixels
                .iter()
                .map(|p| p.luminance())
                .fold(f32::INFINITY, f32::min);
            let hi = fb
                .pixels
                .iter()
                .map(|p| p.luminance())
                .fold(f32::NEG_INFINITY, f32::max);
            assert!(
                variance.sqrt() > 0.0015 && hi - lo > 0.005,
                "{} looks flat (mean {}, stddev {}, range {})",
                design.info.id,
                mean,
                variance.sqrt(),
                hi - lo
            );
            let (again, _) = render_design_example(&design, settings).unwrap();
            for (a, b) in fb.pixels.iter().zip(&again.pixels) {
                assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b), "{}", design.info.id);
            }
        }
    }
}
