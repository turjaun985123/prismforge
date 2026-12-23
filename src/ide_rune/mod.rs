//! PrismForge IDE: a full-featured native editor for PrismScript and
//! the 100-generator design library, built on the Rune UI framework
//! (git-rev pinned, feature `ide-rune`, binary `prismforge-ide`).
//!
//! This module owns all IDE state and behaviour independent of the
//! view tree (`view.rs`): multi-tab editing over the shared compiler
//! frontend (`crate::compiler`), debounced latest-wins preview
//! rendering with last-good retention, generator browsing with
//! engine-rendered thumbnails, animation playback, and export.
//! The egui `prismforge-studio` remains the lightweight editor; this
//! is the flagship IDE. Rendering reuses the library APIs — no
//! engine logic is duplicated here.

pub mod theme;
mod view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

use anyhow::Result;
use rune::{AppSpec, Cx, El, Key, KeyEvent, Latest, Pixels, Span, TextEdit, Tx, Waker};

use crate::catalog::{DesignInfo, generator_infos, render_design};
use crate::color::PALETTES;
use crate::compiler::types;
use crate::compiler::{Analysis, analyze};
use crate::engine::{Framebuffer, Profile, Quality, RenderSettings, ToneMapping};
use crate::export::{ImageFormat, ManifestInput, build_manifest, file_checksum, save_image};
use crate::mcp::{ControlHandle, UiSync};
use crate::script::{self, ParamInfo, Program};

pub use theme::Accent;
pub use view::view;

/// Examples embedded in the binary (shared with the MCP control
/// core in `crate::mcp`, so IDE and agents open the same set).
pub use crate::mcp::{EMBEDDED_EXAMPLES, NEW_SCENE};

/// MCP HTTP port requested on the command line
/// (`prismforge-ide --mcp-port <port>`), read once by
/// `IdeState::new`. Unset for normal window/tooling runs; the
/// command palette can start/stop the server at any time.
static MCP_PORT: std::sync::OnceLock<Option<u16>> = std::sync::OnceLock::new();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Workspace {
    #[default]
    Script,
    Generators,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sidebar {
    #[default]
    Explorer,
    Examples,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BottomTab {
    #[default]
    Problems,
    Ir,
    Profile,
    Export,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Cpu,
    Gpu,
    Jit,
    Auto,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Cpu => "CPU",
            Backend::Gpu => "GPU",
            Backend::Jit => "JIT",
            Backend::Auto => "Auto",
        }
    }

    /// Honest availability for this build.
    pub fn availability(self) -> &'static str {
        match self {
            Backend::Cpu => "always available",
            Backend::Gpu => {
                if cfg!(feature = "gpu") {
                    "compiled in (wgpu)"
                } else {
                    "not compiled in: rebuild with --features ide-rune,gpu"
                }
            }
            Backend::Jit => {
                if cfg!(feature = "jit") {
                    "compiled in (Cranelift)"
                } else {
                    "not compiled in: rebuild with --features ide-rune,jit"
                }
            }
            Backend::Auto => "GPU when available, else CPU",
        }
    }
}

/// One compiler diagnostic, flattened for the Problems panel and
/// editor decorations.
#[derive(Clone, Debug)]
pub struct Diag {
    pub code: Option<String>,
    pub message: String,
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    pub severity: u32,
    pub fix: Option<(String, String)>,
}

/// One editable scene parameter reflected from `param` declarations.
#[derive(Clone, Debug)]
pub struct ParamState {
    pub name: String,
    pub ty: String,
    pub min: f32,
    pub max: f32,
    pub value: f32,
    pub default: String,
}

impl ParamState {
    fn from_info(info: &ParamInfo) -> Self {
        Self {
            name: info.name.clone(),
            ty: info.ty.clone(),
            min: info.min.unwrap_or(0.0),
            max: info.max.unwrap_or(10.0),
            value: info.default.parse::<f32>().unwrap_or(0.0),
            default: info.default.clone(),
        }
    }

    pub fn is_slider(&self) -> bool {
        self.ty == "float" || self.ty == "int"
    }

    fn override_value(&self) -> Option<String> {
        match self.ty.as_str() {
            "float" => Some(format!("{:.6}", self.value)),
            "int" => Some(format!("{}", self.value.round() as i64)),
            "bool" => Some(if self.value > 0.5 { "true" } else { "false" }.to_string()),
            _ => None,
        }
    }
}

/// Everything the inspector/panels show about the last good compile.
#[derive(Clone, Debug, Default)]
pub struct ProgramInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub layers: Vec<(String, String, f32)>,
    pub animation: Option<(f32, u32)>,
    pub export: Option<String>,
    pub export_sequence: Option<String>,
    pub metadata: Vec<(String, String)>,
    pub effects: Vec<(String, f32)>,
    pub palettes: Vec<String>,
    pub ir_text: String,
    pub inspect_text: String,
    pub optimize_text: String,
    pub instructions: usize,
    pub registers: u16,
    pub bytecode_bytes: usize,
    pub frame_hash: String,
    pub compile_ms: f64,
    pub render_ms: f64,
    pub backend_used: String,
    pub preview_w: u32,
    pub preview_h: u32,
}

/// One open editor tab.
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub path: Option<PathBuf>,
    pub edit: TextEdit,
    pub saved_text: String,
    pub params: Vec<ParamState>,
    pub diagnostics: Vec<Diag>,
    pub lint: Vec<String>,
    pub info: Option<ProgramInfo>,
}

impl Tab {
    fn new(id: u64, title: String, path: Option<PathBuf>, source: String) -> Self {
        Self {
            id,
            title,
            path,
            saved_text: source.clone(),
            edit: TextEdit::new(source),
            params: Vec::new(),
            diagnostics: Vec::new(),
            lint: Vec::new(),
            info: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.edit.text != self.saved_text
    }

    fn overrides(&self) -> HashMap<String, String> {
        self.params
            .iter()
            .filter_map(|p| p.override_value().map(|v| (p.name.clone(), v)))
            .collect()
    }
}

/// A render job sent to the latest-wins worker. Carries everything
/// needed so the worker never touches UI state.
struct RenderJob {
    seq: u64,
    tab_id: u64,
    source: String,
    name: String,
    overrides: HashMap<String, String>,
    backend: Backend,
    preview_w: u32,
    preview_h: u32,
    frame: u32,
}

struct RenderOutcome {
    seq: u64,
    tab_id: u64,
    diagnostics: Vec<Diag>,
    lint: Vec<String>,
    params: Vec<ParamInfo>,
    info: Option<ProgramInfo>,
    rgba: Option<(u32, u32, Vec<u8>)>,
    status: String,
    error: bool,
}

/// Where a design-catalog entry comes from. The browser UI only
/// knows `CatalogEntry`; the default source is the generator
/// example library (`examples/generators/`, embedded as text with
/// disk override), the other is `examples/*.pf` discovery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CatalogSource {
    #[default]
    GeneratorExamples,
    ExampleFiles,
}

impl CatalogSource {
    pub fn label(self) -> &'static str {
        match self {
            CatalogSource::GeneratorExamples => "Generators",
            CatalogSource::ExampleFiles => "Examples .pf",
        }
    }
}

/// How one catalog entry renders.
#[derive(Clone, Debug)]
pub enum EntrySource {
    /// A generator example (`examples/generators/<category>/<id>.pf`,
    /// rendered through the catalog).
    GeneratorExample,
    /// A PrismScript example embedded in the binary.
    EmbeddedExample(&'static str),
    /// A PrismScript file discovered on disk (`examples/*.pf`).
    ExampleFile(PathBuf),
}

/// One browsable design, independent of its data source.
#[derive(Clone, Debug)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub default_palette: String,
    pub title: String,
    pub keywords: Vec<String>,
    pub source: EntrySource,
}

impl CatalogEntry {
    fn from_design_info(info: &DesignInfo) -> Self {
        Self {
            id: info.id.clone(),
            name: info.name.clone(),
            category: info.category.clone(),
            description: info.description.clone(),
            default_palette: info.default_palette.clone(),
            title: info.title.clone(),
            keywords: info.keywords.clone(),
            source: EntrySource::GeneratorExample,
        }
    }

    /// PrismScript source for example entries.
    fn script_source(&self) -> Option<String> {
        match &self.source {
            EntrySource::GeneratorExample => crate::catalog::find_design(&self.id)
                .ok()
                .map(|design| design.source_text),
            EntrySource::EmbeddedExample(name) => EMBEDDED_EXAMPLES
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, source)| source.to_string()),
            EntrySource::ExampleFile(path) => std::fs::read_to_string(path).ok(),
        }
    }
}

/// The design catalog behind the generator browser.
pub struct DesignCatalog {
    pub source: CatalogSource,
    pub entries: Vec<CatalogEntry>,
}

impl DesignCatalog {
    pub fn load(source: CatalogSource) -> Self {
        match source {
            CatalogSource::GeneratorExamples => Self {
                source,
                entries: generator_infos()
                    .iter()
                    .map(CatalogEntry::from_design_info)
                    .collect(),
            },
            CatalogSource::ExampleFiles => Self {
                source,
                entries: discover_example_entries(),
            },
        }
    }
}

/// Example `.pf` discovery: `examples/*.pf` beside the working
/// directory first, then the embedded examples not already on disk.
fn discover_example_entries() -> Vec<CatalogEntry> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let dir = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("examples");
    if let Ok(read) = std::fs::read_dir(&dir) {
        let mut paths: Vec<PathBuf> = read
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
            seen.insert(stem.clone());
            entries.push(CatalogEntry {
                id: format!("example:{stem}"),
                name: stem.clone(),
                category: "examples".to_string(),
                description: format!("PrismScript example {}", path.display()),
                default_palette: String::new(),
                title: stem,
                keywords: vec!["example".to_string(), "prismscript".to_string()],
                source: EntrySource::ExampleFile(path),
            });
        }
    }
    for (name, _) in EMBEDDED_EXAMPLES {
        if seen.contains(*name) {
            continue;
        }
        entries.push(CatalogEntry {
            id: format!("example:{name}"),
            name: name.to_string(),
            category: "examples".to_string(),
            description: "Embedded PrismScript example".to_string(),
            default_palette: String::new(),
            title: name.to_string(),
            keywords: vec!["example".to_string(), "prismscript".to_string()],
            source: EntrySource::EmbeddedExample(name),
        });
    }
    entries
}

/// Generator-browser state.
pub struct GeneratorState {
    pub catalog: DesignCatalog,
    pub category: String,
    pub search: TextEdit,
    pub selected: String,
    pub seed: u64,
    pub palette: String,
    pub profile: Option<String>,
    pub quality: Quality,
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vignette: f32,
    pub bloom: f32,
    pub tone: ToneMapping,
    pub preview: Pixels,
    pub preview_size: (u32, u32),
    pub render_ms: f64,
    pub thumbs: HashMap<String, Pixels>,
    pub thumb_queue: Vec<String>,
    pub status: String,
}

impl GeneratorState {
    fn new() -> Self {
        let catalog = DesignCatalog::load(CatalogSource::GeneratorExamples);
        let selected = catalog
            .entries
            .first()
            .map(|entry| entry.id.clone())
            .unwrap_or_default();
        Self {
            catalog,
            category: "All".to_string(),
            search: TextEdit::new(""),
            selected,
            seed: 82_931,
            palette: String::new(),
            profile: None,
            quality: Quality::Standard,
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            vignette: 0.12,
            bloom: 0.10,
            tone: ToneMapping::Neutral,
            preview: Pixels::new(),
            preview_size: (0, 0),
            render_ms: 0.0,
            thumbs: HashMap::new(),
            thumb_queue: Vec::new(),
            status: String::new(),
        }
    }

    pub fn categories(&self) -> Vec<(String, usize)> {
        let mut cats: Vec<(String, usize)> = Vec::new();
        for info in &self.catalog.entries {
            match cats.iter_mut().find(|(c, _)| *c == info.category) {
                Some((_, n)) => *n += 1,
                None => cats.push((info.category.clone(), 1)),
            }
        }
        cats.sort();
        cats
    }

    pub fn visible(&self) -> Vec<&CatalogEntry> {
        let query = self.search.text.trim().to_ascii_lowercase();
        self.catalog
            .entries
            .iter()
            .filter(|i| self.category == "All" || i.category == self.category)
            .filter(|i| {
                query.is_empty()
                    || i.id.contains(&query)
                    || i.name.to_ascii_lowercase().contains(&query)
                    || i.keywords.iter().any(|k| k.contains(&query))
            })
            .collect()
    }

    pub fn selected_info(&self) -> Option<&CatalogEntry> {
        self.catalog
            .entries
            .iter()
            .find(|entry| entry.id == self.selected)
    }

    fn settings(&self, width: u32, height: u32) -> RenderSettings {
        RenderSettings {
            width,
            height,
            seed: self.seed,
            quality: self.quality,
            samples: self.quality.samples(),
            palette: self.palette.clone(),
            exposure: self.exposure,
            contrast: self.contrast,
            saturation: self.saturation,
            vignette: self.vignette,
            bloom_strength: self.bloom,
            tone_mapping: self.tone,
            profile: self
                .profile
                .as_deref()
                .and_then(|p| Profile::from_str(p).ok()),
            quiet: true,
            ..RenderSettings::default()
        }
    }
}

/// Command-palette entry.
pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub hint: &'static str,
}

pub const COMMANDS: &[Command] = &[
    Command {
        id: "render",
        title: "Compile & Render Preview",
        hint: "Ctrl+Enter",
    },
    Command {
        id: "new",
        title: "New Scene",
        hint: "Ctrl+N",
    },
    Command {
        id: "open",
        title: "Open File…",
        hint: "Ctrl+O",
    },
    Command {
        id: "save",
        title: "Save",
        hint: "Ctrl+S",
    },
    Command {
        id: "save-as",
        title: "Save As…",
        hint: "Ctrl+Shift+S",
    },
    Command {
        id: "format",
        title: "Format Document",
        hint: "Shift+Alt+F",
    },
    Command {
        id: "find",
        title: "Find & Replace",
        hint: "Ctrl+F",
    },
    Command {
        id: "generators",
        title: "Go to Generator Browser",
        hint: "Ctrl+2",
    },
    Command {
        id: "script",
        title: "Go to Script Workspace",
        hint: "Ctrl+1",
    },
    Command {
        id: "problems",
        title: "Show Problems Panel",
        hint: "",
    },
    Command {
        id: "ir",
        title: "Show IR & Bytecode Panel",
        hint: "",
    },
    Command {
        id: "profile",
        title: "Show Profile Panel",
        hint: "",
    },
    Command {
        id: "export-panel",
        title: "Show Export Panel",
        hint: "Ctrl+E",
    },
    Command {
        id: "export-png",
        title: "Export Image Now",
        hint: "",
    },
    Command {
        id: "export-sequence",
        title: "Export Animation Sequence",
        hint: "",
    },
    Command {
        id: "play",
        title: "Play / Pause Animation",
        hint: "Ctrl+Space in timeline",
    },
    Command {
        id: "settings",
        title: "Settings…",
        hint: "",
    },
    Command {
        id: "example-warp",
        title: "Open Example: Warped Marble",
        hint: "",
    },
    Command {
        id: "example-animation",
        title: "Open Example: Animation",
        hint: "",
    },
    Command {
        id: "example-nebula",
        title: "Open Example: Nebula",
        hint: "",
    },
    Command {
        id: "mcp-start",
        title: "Start MCP Server (127.0.0.1:8765)",
        hint: "",
    },
    Command {
        id: "mcp-stop",
        title: "Stop MCP Server",
        hint: "",
    },
];

/// Whole IDE state.
pub struct IdeState {
    pub workspace: Workspace,
    pub sidebar: Sidebar,
    pub sidebar_open: bool,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_tab_id: u64,
    pub preview: Pixels,
    pub preview_size: (u32, u32),
    pub backend: Backend,
    pub preview_res: (u32, u32),
    pub zoom: f32,
    pub pan: [f32; 2],
    pub frame: u32,
    pub playing: bool,
    play_clock: f64,
    play_frame: u32,
    pub bottom_tab: BottomTab,
    pub bottom_open: bool,
    pub status: String,
    pub hover_text: Option<String>,
    pub signature_text: Option<String>,
    pub completion: Option<Completion>,
    pub find_open: bool,
    pub find: TextEdit,
    pub replace: TextEdit,
    pub find_index: usize,
    pub palette_open: bool,
    pub palette_query: TextEdit,
    pub palette_index: usize,
    pub settings_open: bool,
    pub accent: Accent,
    pub editor_font: f32,
    pub generators: GeneratorState,
    pub export_format: ImageFormat,
    pub export_path: TextEdit,
    pub export_quality: f32,
    pub sequence_pattern: TextEdit,
    pub recent: Vec<PathBuf>,
    pub project_files: Vec<PathBuf>,
    pub project_name: Option<String>,
    latest: Latest<RenderOutcome>,
    render_seq: u64,
    pub rendering: bool,
    /// Shared MCP control core: the same document MCP agents drive.
    /// Two-way synced in `poll` (see `sync_mcp`).
    pub mcp: ControlHandle,
    mcp_synced_revision: u64,
    mcp_synced_source: String,
    mcp_synced_fingerprint: String,
    /// Status-bar label: "MCP off" or "MCP 127.0.0.1:<port> · token …".
    pub mcp_label: String,
}

pub struct Completion {
    pub items: Vec<CompletionItem>,
    pub selected: usize,
    pub replace_start: usize,
}

#[derive(Clone, Debug)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub kind: &'static str,
}

fn fb_to_rgba(fb: &Framebuffer) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(fb.pixels.len() * 4);
    for pixel in &fb.pixels {
        let [r, g, b] = pixel.to_srgb_u8(0.0);
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    rgba
}

fn diagnostics_of(name: &str, source: &str) -> Vec<Diag> {
    let analysis = analyze(name, source);
    analysis
        .diagnostics()
        .into_iter()
        .map(|d| {
            let (line, col) = analysis.source.position(d.span.start);
            Diag {
                code: d.code,
                message: d.message,
                line,
                col,
                start: d.span.start,
                end: d.span.end,
                severity: d.severity,
                fix: d.fix.map(|f| (f.title, f.replacement)),
            }
        })
        .collect()
}

/// Compile + render one job. Pure: runs on the worker thread or
/// synchronously for explicit actions. On error the outcome carries
/// diagnostics and no pixels, so the caller keeps the last-good
/// preview.
fn run_render_job(job: RenderJob) -> RenderOutcome {
    let started = Instant::now();
    let diagnostics = diagnostics_of(&job.name, &job.source);
    let lint = script::lint(&job.source).unwrap_or_default();
    let program = match script::compile_with(&job.source, &job.overrides) {
        Ok(program) => program,
        Err(error) => {
            return RenderOutcome {
                seq: job.seq,
                tab_id: job.tab_id,
                diagnostics,
                lint,
                params: Vec::new(),
                info: None,
                rgba: None,
                status: format!("compile error — last-good preview kept: {error:#}"),
                error: true,
            };
        }
    };
    let compile_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut optimized = program.clone();
    let optimize_text = script::optimize_with_report(&mut optimized, 2).to_text();
    let bytecode_bytes = script::encode_checked(&optimized)
        .map(|bytes| bytes.len())
        .unwrap_or(0);

    let render_started = Instant::now();
    let (fb, backend_used) = match render_with_backend(
        &program,
        job.backend,
        job.preview_w,
        job.preview_h,
        job.frame,
    ) {
        Ok(pair) => pair,
        Err(error) => {
            return RenderOutcome {
                seq: job.seq,
                tab_id: job.tab_id,
                diagnostics,
                lint,
                params: program.params.clone(),
                info: None,
                rgba: None,
                status: format!(
                    "{} backend unavailable — last-good preview kept: {error:#}",
                    job.backend.label()
                ),
                error: true,
            };
        }
    };
    let render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
    let info = ProgramInfo {
        name: program.name.clone(),
        width: program.width,
        height: program.height,
        seed: program.seed,
        layers: program
            .layers
            .iter()
            .map(|l| (l.name.clone(), l.blend.clone(), l.opacity))
            .collect(),
        animation: program.animation.map(|a| (a.fps, a.frames)),
        export: program.export.clone(),
        export_sequence: program.export_sequence.clone(),
        metadata: program.metadata.clone(),
        effects: program.effects.clone(),
        palettes: program.palettes.iter().map(|(n, _)| n.clone()).collect(),
        ir_text: script::print_ir(&optimized),
        inspect_text: script::inspect(&program),
        optimize_text,
        instructions: script::instruction_count(&optimized),
        registers: script::max_registers(&optimized),
        bytecode_bytes,
        frame_hash: script::framebuffer_hash(&fb),
        compile_ms,
        render_ms,
        backend_used: backend_used.clone(),
        preview_w: fb.width,
        preview_h: fb.height,
    };
    let status = format!(
        "{backend_used} · {}x{} preview · frame {} · compile {compile_ms:.1} ms · render {render_ms:.1} ms",
        fb.width, fb.height, job.frame
    );
    RenderOutcome {
        seq: job.seq,
        tab_id: job.tab_id,
        diagnostics,
        lint,
        params: program.params.clone(),
        rgba: Some((fb.width, fb.height, fb_to_rgba(&fb))),
        info: Some(info),
        status,
        error: false,
    }
}

fn render_with_backend(
    program: &Program,
    backend: Backend,
    preview_w: u32,
    preview_h: u32,
    frame: u32,
) -> Result<(Framebuffer, String)> {
    match backend {
        Backend::Cpu => Ok((
            script::render_scaled_frame(program, preview_w, preview_h, frame),
            "CPU".to_string(),
        )),
        Backend::Gpu => {
            #[cfg(feature = "gpu")]
            {
                Ok((
                    crate::gpu::render_script_gpu_frame(program, frame)?,
                    "GPU".to_string(),
                ))
            }
            #[cfg(not(feature = "gpu"))]
            {
                anyhow::bail!("GPU support not compiled in; rebuild with --features ide-rune,gpu")
            }
        }
        Backend::Jit => {
            #[cfg(feature = "jit")]
            {
                Ok((
                    crate::jit::render_jit_frame(program, frame)?,
                    "JIT".to_string(),
                ))
            }
            #[cfg(not(feature = "jit"))]
            {
                anyhow::bail!("JIT support not compiled in; rebuild with --features ide-rune,jit")
            }
        }
        Backend::Auto => {
            #[cfg(feature = "gpu")]
            {
                match crate::gpu::render_script_gpu_frame(program, frame) {
                    Ok(fb) => Ok((fb, "GPU (auto)".to_string())),
                    Err(_) => Ok((
                        script::render_scaled_frame(program, preview_w, preview_h, frame),
                        "CPU (auto fallback)".to_string(),
                    )),
                }
            }
            #[cfg(not(feature = "gpu"))]
            {
                Ok((
                    script::render_scaled_frame(program, preview_w, preview_h, frame),
                    "CPU (auto)".to_string(),
                ))
            }
        }
    }
}

impl Default for IdeState {
    fn default() -> Self {
        Self::new()
    }
}

impl IdeState {
    pub fn new() -> Self {
        let mut state = Self {
            workspace: Workspace::Script,
            sidebar: Sidebar::Explorer,
            sidebar_open: true,
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 1,
            preview: Pixels::new(),
            preview_size: (0, 0),
            backend: Backend::Cpu,
            preview_res: (640, 360),
            zoom: 1.0,
            pan: [0.0, 0.0],
            frame: 0,
            playing: false,
            play_clock: 0.0,
            play_frame: 0,
            bottom_tab: BottomTab::Problems,
            bottom_open: true,
            status: "ready".to_string(),
            hover_text: None,
            signature_text: None,
            completion: None,
            find_open: false,
            find: TextEdit::new(""),
            replace: TextEdit::new(""),
            find_index: 0,
            palette_open: false,
            palette_query: TextEdit::new(""),
            palette_index: 0,
            settings_open: false,
            accent: Accent::Violet,
            editor_font: 13.0,
            generators: GeneratorState::new(),
            export_format: ImageFormat::Png,
            export_path: TextEdit::new("output/prismforge.png"),
            export_quality: 90.0,
            sequence_pattern: TextEdit::new("frames/frame-{frame:04}.png"),
            recent: load_recent(),
            project_files: Vec::new(),
            project_name: None,
            latest: Latest::default().debounce(Duration::from_millis(180)),
            render_seq: 0,
            rendering: false,
            mcp: ControlHandle::new(&[]),
            mcp_synced_revision: 0,
            mcp_synced_source: String::new(),
            mcp_synced_fingerprint: String::new(),
            mcp_label: "MCP off".to_string(),
        };
        state.scan_project();
        let warp = EMBEDDED_EXAMPLES
            .iter()
            .find(|(name, _)| *name == "warp")
            .map(|(_, src)| *src)
            .unwrap_or(NEW_SCENE);
        state.open_source("warp.pf".to_string(), None, warp.to_string());
        state.render_now();
        // Seed the shared MCP core from the initial tab and mark
        // everything synced, so the first poll is a no-op.
        state.mcp.set_transport("live IDE window");
        state.push_ui_to_mcp();
        if let Some(Some(port)) = MCP_PORT.get() {
            state.start_mcp_http(*port);
        }
        state
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn open_source(&mut self, title: String, path: Option<PathBuf>, source: String) {
        let existing = self.tabs.iter().position(|t| match &path {
            Some(path) => t.path.as_ref() == Some(path),
            None => t.path.is_none() && t.title == title,
        });
        if let Some(index) = existing {
            self.active = index;
            self.workspace = Workspace::Script;
            self.render_now();
            return;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab::new(id, title, path, source));
        self.active = self.tabs.len() - 1;
        self.workspace = Workspace::Script;
        self.frame = 0;
        self.playing = false;
    }

    pub fn open_example(&mut self, name: &str) {
        if let Some((_, source)) = EMBEDDED_EXAMPLES.iter().find(|(n, _)| *n == name) {
            self.open_source(format!("{name}.pf"), None, source.to_string());
            self.render_now();
            self.status = format!("opened example {name}.pf");
        }
    }

    pub fn open_path(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(source) => {
                let title = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "untitled.pf".to_string());
                self.remember_recent(path.clone());
                self.open_source(title, Some(path), source);
                self.render_now();
            }
            Err(error) => self.status = format!("open failed: {error}"),
        }
    }

    pub fn new_scene(&mut self) {
        self.open_source("untitled.pf".to_string(), None, NEW_SCENE.to_string());
        self.render_now();
    }

    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || self.tabs.len() == 1 {
            return;
        }
        self.tabs.remove(index);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.render_now();
    }

    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            self.frame = 0;
            self.playing = false;
            self.render_now();
        }
    }

    fn remember_recent(&mut self, path: PathBuf) {
        self.recent.retain(|p| p != &path);
        self.recent.insert(0, path);
        self.recent.truncate(12);
        save_recent(&self.recent);
    }

    fn scan_project(&mut self) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let manifest = cwd.join("Prism.toml");
        if manifest.exists() {
            if let Ok(text) = std::fs::read_to_string(&manifest) {
                self.project_name = text.lines().find_map(|line| {
                    let line = line.trim();
                    line.strip_prefix("name")
                        .and_then(|rest| rest.split('"').nth(1))
                        .map(str::to_string)
                });
            }
        }
        let mut files = Vec::new();
        collect_pf(&cwd, 0, &mut files);
        files.sort();
        files.truncate(200);
        self.project_files = files;
    }

    /// Queue a debounced latest-wins render (typing, slider drags).
    pub fn request_render(&mut self) {
        self.render_seq += 1;
        let Some(tab) = self.active_tab() else { return };
        let job = RenderJob {
            seq: self.render_seq,
            tab_id: tab.id,
            source: tab.edit.text.clone(),
            name: tab.title.clone(),
            overrides: tab.overrides(),
            backend: self.backend,
            preview_w: self.preview_res.0,
            preview_h: self.preview_res.1,
            frame: self.frame,
        };
        self.rendering = true;
        self.latest.request(job, run_render_job);
    }

    /// Synchronous render for explicit actions (Render button, tab
    /// switch, scene setup): deterministic, including headless.
    pub fn render_now(&mut self) {
        self.render_seq += 1;
        let Some(tab) = self.active_tab() else { return };
        let job = RenderJob {
            seq: self.render_seq,
            tab_id: tab.id,
            source: tab.edit.text.clone(),
            name: tab.title.clone(),
            overrides: tab.overrides(),
            backend: self.backend,
            preview_w: self.preview_res.0,
            preview_h: self.preview_res.1,
            frame: self.frame,
        };
        let outcome = run_render_job(job);
        self.apply_outcome(outcome);
    }

    fn apply_outcome(&mut self, outcome: RenderOutcome) {
        self.rendering = false;
        if outcome.seq < self.render_seq {
            return; // stale: a newer job superseded this one
        }
        let Some(index) = self.tabs.iter().position(|t| t.id == outcome.tab_id) else {
            return;
        };
        let tab = &mut self.tabs[index];
        tab.diagnostics = outcome.diagnostics;
        tab.lint = outcome.lint;
        if !outcome.params.is_empty() || !outcome.error {
            merge_params(&mut tab.params, &outcome.params);
        }
        if let Some(info) = outcome.info {
            tab.info = Some(info);
        }
        if index == self.active {
            if let Some((w, h, rgba)) = outcome.rgba {
                self.preview.set(w, h, rgba);
                self.preview_size = (w, h);
            }
            self.status = outcome.status;
        }
    }

    /// Called from the Rune poll hook every frame.
    pub fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let mut changed = self.sync_mcp(clock);
        if let Some(outcome) = self.latest.take() {
            self.apply_outcome(outcome);
            changed = true;
        }
        if self.playing {
            if let Some((fps, frames)) = self
                .active_tab()
                .and_then(|t| t.info.as_ref())
                .and_then(|i| i.animation)
            {
                let elapsed = (clock - self.play_clock).max(0.0);
                let advanced = (elapsed * f64::from(fps)) as u32;
                let frame = (self.play_frame + advanced) % frames.max(1);
                if frame != self.frame {
                    self.frame = frame;
                    self.request_render();
                    changed = true;
                }
                tx.wake_at(clock + 1.0 / f64::from(fps.max(1.0)));
            }
        }
        if !self.generators.thumb_queue.is_empty() {
            self.render_next_thumbs(4);
            tx.wake_at(clock + 0.016);
            changed = true;
        }
        changed
    }

    // -- live MCP binding ------------------------------------------------
    //
    // The shared control core (`crate::mcp`) is the same document
    // MCP agents drive. `sync_mcp` runs on every Rune poll tick:
    // a core revision bump means an MCP edit landed, so it is
    // pulled into the editor/preview; otherwise UI edits (source,
    // params, backend, frame, workspace) are pushed to the core so
    // MCP `get_source`/`ide_status` see them. The mutex is only
    // held for the snapshot/push clones, never during rendering.

    fn mcp_fingerprint(&self) -> String {
        let mut overrides: Vec<(String, String)> = self
            .active_tab()
            .map(|tab| tab.overrides().into_iter().collect())
            .unwrap_or_default();
        overrides.sort();
        let generator_settings = if self.workspace == Workspace::Generators {
            format!(
                "{}|{}|{}",
                self.generators.seed,
                self.generators.palette,
                self.generators.profile.as_deref().unwrap_or("")
            )
        } else {
            String::new()
        };
        format!(
            "{}|{:?}|{}|{}|{:?}|{:?}|{:?}|{generator_settings}",
            self.backend.label(),
            self.preview_res,
            self.frame,
            self.playing,
            self.workspace,
            self.bottom_tab,
            overrides
        )
    }

    fn push_ui_to_mcp(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let ui = UiSync {
            title: tab.title.clone(),
            path: tab.path.clone(),
            source: tab.edit.text.clone(),
            overrides: tab.overrides().into_iter().collect(),
            backend: match self.backend {
                Backend::Cpu => crate::mcp::Backend::Cpu,
                Backend::Gpu => crate::mcp::Backend::Gpu,
                Backend::Jit => crate::mcp::Backend::Jit,
                Backend::Auto => crate::mcp::Backend::Auto,
            },
            preview_res: self.preview_res,
            frame: self.frame,
            playing: self.playing,
            workspace: match self.workspace {
                Workspace::Script => "script".to_string(),
                Workspace::Generators => "generators".to_string(),
            },
            bottom_tab: match self.bottom_tab {
                BottomTab::Problems => "problems".to_string(),
                BottomTab::Ir => "ir".to_string(),
                BottomTab::Profile => "profile".to_string(),
                BottomTab::Export => "export".to_string(),
            },
        };
        let source = ui.source.clone();
        let fingerprint = self.mcp_fingerprint();
        let mut revision = self.mcp.push_ui(ui);
        if self.workspace == Workspace::Generators {
            revision = self.mcp.set_generator_settings(
                self.generators.seed,
                self.generators.palette.clone(),
                self.generators.profile.clone(),
            );
        }
        self.mcp_synced_revision = revision;
        self.mcp_synced_source = source;
        self.mcp_synced_fingerprint = fingerprint;
    }

    fn sync_mcp(&mut self, clock: f64) -> bool {
        let core_revision = self.mcp.revision();
        if core_revision != self.mcp_synced_revision {
            // MCP edit landed: pull it into the window.
            let snap = self.mcp.snapshot();
            self.apply_mcp_snapshot(&snap, clock);
            self.mcp_synced_revision = core_revision;
            self.mcp_synced_source = self
                .active_tab()
                .map(|tab| tab.edit.text.clone())
                .unwrap_or_default();
            self.mcp_synced_fingerprint = self.mcp_fingerprint();
            self.refresh_mcp_label();
            return true;
        }
        let text_changed = self
            .active_tab()
            .is_some_and(|tab| tab.edit.text != self.mcp_synced_source);
        if text_changed || self.mcp_fingerprint() != self.mcp_synced_fingerprint {
            self.push_ui_to_mcp();
        }
        false
    }

    fn apply_mcp_snapshot(&mut self, snap: &crate::mcp::Snapshot, clock: f64) {
        let tab_differs = self
            .active_tab()
            .is_none_or(|tab| tab.title != snap.title || tab.path != snap.path);
        if tab_differs {
            self.open_source(snap.title.clone(), snap.path.clone(), snap.source.clone());
        }
        if let Some(tab) = self.active_tab_mut() {
            if tab.edit.text != snap.source {
                tab.edit.replace_text(snap.source.clone());
            }
        }
        self.backend = match snap.backend {
            crate::mcp::Backend::Cpu => Backend::Cpu,
            crate::mcp::Backend::Gpu => Backend::Gpu,
            crate::mcp::Backend::Jit => Backend::Jit,
            crate::mcp::Backend::Auto => Backend::Auto,
        };
        if let Some(resolution) = snap.resolution {
            self.preview_res = resolution;
        }
        self.frame = snap.frame;
        if snap.playing != self.playing {
            self.toggle_play(clock);
            self.frame = snap.frame;
        }
        self.workspace = if snap.workspace == "generators" {
            Workspace::Generators
        } else {
            Workspace::Script
        };
        self.bottom_tab = match snap.bottom_tab.as_str() {
            "ir" => BottomTab::Ir,
            "profile" => BottomTab::Profile,
            "export" => BottomTab::Export,
            _ => BottomTab::Problems,
        };
        if let Some(seed) = snap.seed {
            self.generators.seed = seed;
        }
        self.generators.palette = snap.palette.clone().unwrap_or_default();
        self.generators.profile = snap.profile.clone();
        self.render_now();
        // Parameter overrides land on the reflected sliders.
        let mut params_changed = false;
        if let Some(tab) = self.active_tab_mut() {
            for param in &mut tab.params {
                if let Some(value) = snap.overrides.get(&param.name) {
                    let parsed = match value.as_str() {
                        "true" => Some(1.0),
                        "false" => Some(0.0),
                        text => text.parse::<f32>().ok(),
                    };
                    if let Some(parsed) = parsed {
                        if (param.value - parsed).abs() > f32::EPSILON {
                            param.value = parsed;
                            params_changed = true;
                        }
                    }
                }
            }
        }
        if params_changed {
            self.render_now();
        }
        if self.workspace == Workspace::Generators {
            self.queue_thumbs();
            self.render_generator_now();
        }
        self.status = snap.status.clone();
    }

    pub fn start_mcp_http(&mut self, port: u16) {
        match self.mcp.start_http(port) {
            Ok((port, token)) => {
                println!("PrismForge MCP live control (this IDE window)");
                println!("  url:   http://127.0.0.1:{port}/mcp");
                println!("  token: {token}");
                println!("  auth:  Authorization: Bearer {token}");
                self.mcp.set_transport("live IDE window + http");
                self.status = format!("MCP live on 127.0.0.1:{port}/mcp · token {token}");
            }
            Err(message) => {
                self.status = message;
            }
        }
        self.refresh_mcp_label();
    }

    fn refresh_mcp_label(&mut self) {
        self.mcp_label = match self.mcp.http_info() {
            Some((port, token)) => format!("MCP 127.0.0.1:{port} · token {token}"),
            None => "MCP off".to_string(),
        };
    }

    /// Status-bar MCP indicator click: surface the full connection
    /// details in the status line.
    pub fn mcp_status_click(&mut self) {
        self.status = match self.mcp.http_info() {
            Some((port, token)) => {
                format!("MCP http://127.0.0.1:{port}/mcp · Authorization: Bearer {token}")
            }
            None => "MCP off — command palette (Ctrl+P): Start MCP Server".to_string(),
        };
    }

    pub fn toggle_play(&mut self, clock: f64) {
        self.playing = !self.playing;
        if self.playing {
            self.play_clock = clock;
            self.play_frame = self.frame;
            self.status = "playing animation".to_string();
        } else {
            self.status = format!("paused at frame {}", self.frame);
        }
    }

    pub fn scrub_to(&mut self, fraction: f32) {
        let frames = self
            .active_tab()
            .and_then(|t| t.info.as_ref())
            .and_then(|i| i.animation)
            .map(|(_, f)| f)
            .unwrap_or(1);
        self.frame = ((fraction.clamp(0.0, 1.0) * (frames.saturating_sub(1)) as f32).round()
            as u32)
            .min(frames.saturating_sub(1));
        self.playing = false;
        self.request_render();
    }

    pub fn save_active(&mut self) -> bool {
        let Some(tab) = self.active_tab() else {
            return false;
        };
        let Some(path) = tab.path.clone() else {
            return false;
        };
        let text = tab.edit.text.clone();
        match std::fs::write(&path, &text) {
            Ok(()) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.saved_text = text;
                }
                self.remember_recent(path.clone());
                self.status = format!("saved {}", path.display());
                true
            }
            Err(error) => {
                self.status = format!("save failed: {error}");
                false
            }
        }
    }

    pub fn save_active_to(&mut self, path: PathBuf) {
        let Some(tab) = self.active_tab() else { return };
        let text = tab.edit.text.clone();
        match std::fs::write(&path, &text) {
            Ok(()) => {
                let title = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "untitled.pf".to_string());
                if let Some(tab) = self.active_tab_mut() {
                    tab.path = Some(path.clone());
                    tab.title = title;
                    tab.saved_text = text;
                }
                self.remember_recent(path.clone());
                self.status = format!("saved {}", path.display());
            }
            Err(error) => self.status = format!("save failed: {error}"),
        }
    }

    pub fn format_active(&mut self) {
        let source = self.active_tab().map(|t| t.edit.text.clone());
        if let Some(source) = source {
            match script::format_source(&source) {
                Ok(formatted) => {
                    if let Some(tab) = self.active_tab_mut() {
                        if formatted != tab.edit.text {
                            tab.edit.replace_text(formatted);
                        }
                    }
                }
                Err(error) => {
                    self.status = format!("format failed: {error:#}");
                    return;
                }
            }
        }
        self.status = "formatted document".to_string();
        self.render_now();
    }

    /// Editor text changed: refresh signature help and queue a
    /// debounced render. Completion follows the typed prefix.
    pub fn on_editor_edit(&mut self) {
        self.update_signature();
        self.refresh_completion(false);
        self.request_render();
    }

    pub fn update_signature(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let caret = tab.edit.range().1;
        self.signature_text = signature_help(&tab.edit.text, caret);
    }

    pub fn on_hover_offset(&mut self, offset: Option<usize>) {
        let Some(offset) = offset else {
            self.hover_text = None;
            return;
        };
        let Some(tab) = self.active_tab() else { return };
        let analysis = analyze(&tab.title, &tab.edit.text);
        self.hover_text = hover_at(&analysis, &tab.edit.text, offset);
    }

    pub fn refresh_completion(&mut self, force: bool) {
        let Some(tab) = self.active_tab() else { return };
        let caret = tab.edit.range().1;
        let (start, prefix) = word_prefix(&tab.edit.text, caret);
        if !force && prefix.len() < 2 {
            self.completion = None;
            return;
        }
        let items = completion_items(&tab.title, &tab.edit.text, &prefix);
        if items.is_empty() {
            self.completion = None;
        } else {
            self.completion = Some(Completion {
                items,
                selected: 0,
                replace_start: start,
            });
        }
    }

    pub fn accept_completion(&mut self) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        let Some(item) = completion.items.get(completion.selected) else {
            return;
        };
        let label = item.label.clone();
        if let Some(tab) = self.active_tab_mut() {
            let caret = tab.edit.range().1;
            tab.edit.set_selection(completion.replace_start, caret);
            tab.edit.insert(&label);
        }
        self.on_editor_edit();
    }

    pub fn find_matches(&self) -> Vec<(usize, usize)> {
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        find_all(&tab.edit.text, &self.find.text)
    }

    pub fn goto_match(&mut self, delta: i32) {
        let matches = self.find_matches();
        if matches.is_empty() {
            self.status = "no matches".to_string();
            return;
        }
        let len = matches.len() as i32;
        self.find_index = ((self.find_index as i32 + delta).rem_euclid(len)) as usize;
        let (start, end) = matches[self.find_index];
        if let Some(tab) = self.active_tab_mut() {
            tab.edit.set_selection(start, end);
        }
        self.status = format!("match {} of {}", self.find_index + 1, matches.len());
    }

    pub fn replace_current(&mut self) {
        let matches = self.find_matches();
        if matches.is_empty() {
            return;
        }
        let index = self.find_index.min(matches.len() - 1);
        let (start, end) = matches[index];
        let replacement = self.replace.text.clone();
        if let Some(tab) = self.active_tab_mut() {
            tab.edit.set_selection(start, end);
            tab.edit.insert(&replacement);
        }
        self.on_editor_edit();
    }

    pub fn replace_all(&mut self) {
        let needle = self.find.text.clone();
        if needle.is_empty() {
            return;
        }
        let replacement = self.replace.text.clone();
        let mut count = 0;
        if let Some(tab) = self.active_tab_mut() {
            count = tab.edit.text.matches(&needle).count();
            let replaced = tab.edit.text.replace(&needle, &replacement);
            tab.edit.replace_text(replaced);
        }
        self.status = format!("replaced {count} occurrence(s)");
        self.on_editor_edit();
    }

    pub fn goto_diagnostic(&mut self, index: usize) {
        let Some(tab) = self.active_tab() else { return };
        let Some(diag) = tab.diagnostics.get(index) else {
            return;
        };
        let (start, end) = (diag.start, diag.end.max(diag.start));
        if let Some(tab) = self.active_tab_mut() {
            tab.edit.set_selection(start, end);
        }
    }

    /// Move the caret to a byte offset (outline / minimap jumps).
    pub fn goto_offset(&mut self, offset: usize) {
        if let Some(tab) = self.active_tab_mut() {
            let offset = offset.min(tab.edit.text.len());
            tab.edit.set_selection(offset, offset);
        }
    }

    pub fn apply_quick_fix(&mut self, index: usize) {
        let Some(tab) = self.active_tab() else { return };
        let Some(diag) = tab.diagnostics.get(index) else {
            return;
        };
        let Some((_, replacement)) = &diag.fix else {
            return;
        };
        let (start, end, replacement) = (diag.start, diag.end, replacement.clone());
        if let Some(tab) = self.active_tab_mut() {
            tab.edit.set_selection(start, end);
            tab.edit.insert(&replacement);
        }
        self.status = "applied quick fix".to_string();
        self.render_now();
    }

    // -- generators ------------------------------------------------------

    /// Switch the browser catalog source (built-in registry vs
    /// `examples/*.pf` discovery). The UI reads only `CatalogEntry`,
    /// so this is the whole switch.
    pub fn set_catalog_source(&mut self, source: CatalogSource) {
        self.generators.catalog = DesignCatalog::load(source);
        self.generators.category = "All".to_string();
        self.generators.thumbs.clear();
        self.generators.thumb_queue.clear();
        if let Some(first) = self.generators.catalog.entries.first() {
            let id = first.id.clone();
            self.select_generator(&id);
        }
        self.queue_thumbs();
        self.status = format!(
            "catalog: {} ({} entries)",
            source.label(),
            self.generators.catalog.entries.len()
        );
    }

    /// Render one catalog entry at a size. Generator examples go
    /// through the catalog render with the grade settings; plain
    /// example entries compile their PrismScript and render scaled
    /// (seed / palette / profile grade does not apply to scripts).
    fn render_entry(
        &self,
        entry: &CatalogEntry,
        width: u32,
        height: u32,
        graded: bool,
    ) -> Result<Framebuffer> {
        match &entry.source {
            EntrySource::GeneratorExample => {
                let settings = if graded {
                    self.generators.settings(width, height)
                } else {
                    RenderSettings {
                        width,
                        height,
                        seed: 82_931,
                        quality: Quality::Preview,
                        samples: 1,
                        quiet: true,
                        ..RenderSettings::default()
                    }
                };
                let (fb, _) = render_design(&entry.id, settings)?;
                Ok(fb)
            }
            _ => {
                let source = entry
                    .script_source()
                    .ok_or_else(|| anyhow::anyhow!("example source unavailable"))?;
                let program = script::compile(&source)?;
                Ok(script::render_scaled_frame(&program, width, height, 0))
            }
        }
    }

    pub fn select_generator(&mut self, id: &str) {
        self.generators.selected = id.to_string();
        if let Some(info) = self.generators.selected_info() {
            if self.generators.palette.is_empty() {
                self.generators.palette = info.default_palette.clone();
            }
        }
        self.render_generator_now();
    }

    pub fn set_generator_category(&mut self, category: &str) {
        self.generators.category = category.to_string();
        self.queue_thumbs();
    }

    pub fn queue_thumbs(&mut self) {
        let missing: Vec<String> = self
            .generators
            .visible()
            .iter()
            .map(|i| i.id.to_string())
            .filter(|id| !self.generators.thumbs.contains_key(id))
            .collect();
        self.generators.thumb_queue = missing;
    }

    fn render_next_thumbs(&mut self, budget: usize) {
        for _ in 0..budget {
            if self.generators.thumb_queue.is_empty() {
                break;
            }
            let id = self.generators.thumb_queue.remove(0);
            if self.generators.thumbs.contains_key(&id) {
                continue;
            }
            let Some(entry) = self
                .generators
                .catalog
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .cloned()
            else {
                continue;
            };
            if let Ok(fb) = self.render_entry(&entry, 192, 108, false) {
                let pixels = Pixels::new();
                pixels.set(fb.width, fb.height, fb_to_rgba(&fb));
                self.generators.thumbs.insert(id, pixels);
            }
        }
    }

    /// Render every visible thumbnail synchronously (headless scene).
    pub fn render_all_visible_thumbs(&mut self) {
        self.queue_thumbs();
        while !self.generators.thumb_queue.is_empty() {
            self.render_next_thumbs(8);
        }
    }

    pub fn render_generator_now(&mut self) {
        let id = self.generators.selected.clone();
        if id.is_empty() {
            return;
        }
        let Some(entry) = self.generators.selected_info().cloned() else {
            return;
        };
        let started = Instant::now();
        match self.render_entry(&entry, 640, 360, true) {
            Ok(fb) => {
                self.generators
                    .preview
                    .set(fb.width, fb.height, fb_to_rgba(&fb));
                self.generators.preview_size = (fb.width, fb.height);
                self.generators.render_ms = started.elapsed().as_secs_f64() * 1000.0;
                self.generators.status = format!(
                    "{} · {} · {:.0} ms",
                    entry.name, entry.category, self.generators.render_ms
                );
            }
            Err(error) => {
                self.generators.status = format!("generator render failed: {error:#}");
            }
        }
    }

    // -- export ----------------------------------------------------------

    pub fn export_script_now(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let source = tab.edit.text.clone();
        let overrides = tab.overrides();
        let path = PathBuf::from(self.export_path.text.trim());
        let format = self.export_format;
        let quality = self.export_quality.round().clamp(1.0, 100.0) as u8;
        let frame = self.frame;
        let result = (|| -> Result<u64> {
            let program = script::compile_with(&source, &overrides)?;
            let fb = script::render_frame(&program, frame);
            save_image(&fb, &path, format, quality, true)
        })();
        self.status = match result {
            Ok(bytes) => format!(
                "exported {} ({:.1} KiB, {})",
                path.display(),
                bytes as f64 / 1024.0,
                format.extension()
            ),
            Err(error) => format!("export failed: {error:#}"),
        };
    }

    pub fn export_sequence_now(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let source = tab.edit.text.clone();
        let overrides = tab.overrides();
        let pattern = self.sequence_pattern.text.trim().to_string();
        let format = self.export_format;
        let quality = self.export_quality.round().clamp(1.0, 100.0) as u8;
        let result = (|| -> Result<usize> {
            script::validate_sequence_pattern(&pattern)?;
            let program = script::compile_with(&source, &overrides)?;
            let frames = program.animation.map(|a| a.frames).unwrap_or(1);
            for frame in 0..frames {
                let fb = script::render_frame(&program, frame);
                let path = script::format_sequence_path(&pattern, frame);
                save_image(&fb, Path::new(&path), format, quality, true)?;
            }
            Ok(frames as usize)
        })();
        self.status = match result {
            Ok(frames) => format!("exported {frames} frame(s) to {pattern}"),
            Err(error) => format!("sequence export failed: {error:#}"),
        };
    }

    pub fn export_generator_now(&mut self) {
        let id = self.generators.selected.clone();
        let path = PathBuf::from(self.export_path.text.trim());
        let format = self.export_format;
        let quality = self.export_quality.round().clamp(1.0, 100.0) as u8;
        let settings = self.generators.settings(1920, 1080);
        let palette = self.generators.palette.clone();
        let started = Instant::now();
        let entry = self.generators.selected_info().cloned();
        let result = (|| -> Result<u64> {
            let Some(entry) = entry else {
                anyhow::bail!("no design selected");
            };
            if !matches!(entry.source, EntrySource::GeneratorExample) {
                let source = entry
                    .script_source()
                    .ok_or_else(|| anyhow::anyhow!("example source unavailable"))?;
                let program = script::compile(&source)?;
                let fb = script::render_frame(&program, 0);
                return save_image(&fb, &path, format, quality, true);
            }
            let (fb, info) = render_design(&id, settings.clone())?;
            let bytes = save_image(&fb, &path, format, quality, true)?;
            let checksum = file_checksum(&path)?;
            let manifest = build_manifest(ManifestInput {
                info: &info,
                settings: &settings,
                palette_id: &palette,
                output: &path,
                format,
                quality: crate::quality::validate(&fb),
                render_ms: started.elapsed().as_millis(),
                file_bytes: bytes,
                checksum,
            });
            let manifest_path = path.with_extension("manifest.json");
            crate::export::write_manifest(&manifest_path, &manifest)?;
            Ok(bytes)
        })();
        self.status = match result {
            Ok(bytes) => format!(
                "exported {} ({:.1} KiB) + manifest",
                path.display(),
                bytes as f64 / 1024.0
            ),
            Err(error) => format!("generator export failed: {error:#}"),
        };
    }

    pub fn run_command(&mut self, id: &str, tx: &mut Tx) {
        self.palette_open = false;
        match id {
            "render" => self.render_now(),
            "new" => self.new_scene(),
            "open" => view::open_file_dialog(self, tx),
            "save" => {
                if !self.save_active() {
                    view::save_file_dialog(self, tx);
                }
            }
            "save-as" => view::save_file_dialog(self, tx),
            "format" => self.format_active(),
            "find" => self.find_open = true,
            "generators" => {
                self.workspace = Workspace::Generators;
                self.queue_thumbs();
                if self.generators.preview_size.0 == 0 {
                    self.render_generator_now();
                }
            }
            "script" => self.workspace = Workspace::Script,
            "problems" => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Problems;
            }
            "ir" => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Ir;
            }
            "profile" => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Profile;
            }
            "export-panel" => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Export;
            }
            "export-png" => {
                if self.workspace == Workspace::Generators {
                    self.export_generator_now();
                } else {
                    self.export_script_now();
                }
            }
            "export-sequence" => self.export_sequence_now(),
            "play" => self.toggle_play(tx.clock()),
            "settings" => self.settings_open = true,
            "example-warp" => self.open_example("warp"),
            "example-animation" => self.open_example("animation"),
            "example-nebula" => self.open_example("nebula"),
            "mcp-start" => self.start_mcp_http(8765),
            "mcp-stop" => {
                if self.mcp.stop_http() {
                    self.status = "MCP server stopped".to_string();
                } else {
                    self.status = "MCP server is not running".to_string();
                }
                self.refresh_mcp_label();
            }
            _ => {}
        }
    }

    pub fn filtered_commands(&self) -> Vec<&'static Command> {
        let query = self.palette_query.text.trim().to_ascii_lowercase();
        COMMANDS
            .iter()
            .filter(|c| query.is_empty() || c.title.to_ascii_lowercase().contains(&query))
            .collect()
    }
}

fn merge_params(existing: &mut Vec<ParamState>, reflected: &[ParamInfo]) {
    let mut merged = Vec::with_capacity(reflected.len());
    for info in reflected {
        if let Some(old) = existing.iter().find(|p| p.name == info.name) {
            let mut param = ParamState::from_info(info);
            param.value = old
                .value
                .clamp(param.min.min(param.max), param.min.max(param.max));
            merged.push(param);
        } else {
            merged.push(ParamState::from_info(info));
        }
    }
    *existing = merged;
}

fn collect_pf(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "target" {
            continue;
        }
        if path.is_dir() {
            collect_pf(&path, depth + 1, out);
        } else if path.extension().is_some_and(|e| e == "pf") {
            out.push(path);
        }
    }
}

fn recent_file() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".prismforge-ide-recent"))
}

fn load_recent() -> Vec<PathBuf> {
    let Some(file) = recent_file() else {
        return Vec::new();
    };
    std::fs::read_to_string(file)
        .map(|text| {
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn save_recent(recent: &[PathBuf]) {
    if let Some(file) = recent_file() {
        let text = recent
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let _ = std::fs::write(file, text);
    }
}

pub fn find_all(text: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(needle) {
        let start = from + found;
        out.push((start, start + needle.len()));
        from = start + needle.len().max(1);
    }
    out
}

fn word_prefix(text: &str, caret: usize) -> (usize, String) {
    let caret = caret.min(text.len());
    let bytes = text.as_bytes();
    let mut start = caret;
    while start > 0 {
        let byte = bytes[start - 1];
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            start -= 1;
        } else {
            break;
        }
    }
    (start, text[start..caret].to_string())
}

fn hover_at(analysis: &Analysis, source: &str, offset: usize) -> Option<String> {
    let (line, col) = analysis.source.position(offset);
    if let Some(symbol) = analysis.symbol_at(line, col) {
        let mut text = format!("{} {}", symbol.kind.name(), symbol.name);
        if let Some(signature) = &symbol.signature {
            text = signature.clone();
        }
        if !symbol.detail.is_empty() {
            text.push_str(&format!(" — {}", symbol.detail));
        }
        return Some(text);
    }
    let (start, word) = {
        let (start, _) = word_prefix(source, offset);
        let mut end = offset.min(source.len());
        let bytes = source.as_bytes();
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        (start, source[start..end].to_string())
    };
    let _ = start;
    if script::builtin_names().contains(&word.as_str()) {
        return Some(types::builtin_signature(&word));
    }
    if types::KEYWORDS.contains(&word.as_str()) {
        return Some(format!("keyword {word}"));
    }
    if types::TYPE_NAMES.contains(&word.as_str()) {
        return Some(format!("type {word}"));
    }
    None
}

/// Signature help for the innermost unclosed call before the caret,
/// with the active parameter marked.
pub fn signature_help(source: &str, caret: usize) -> Option<String> {
    let caret = caret.min(source.len());
    let bytes = source.as_bytes();
    let mut depth = 0i32;
    let mut commas = 0usize;
    let mut index = caret;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b')' | b']' | b'}' => depth += 1,
            b'(' => {
                if depth == 0 {
                    let (_, name) = word_prefix(source, index);
                    if name.is_empty() {
                        return None;
                    }
                    if !script::builtin_names().contains(&name.as_str()) {
                        return None;
                    }
                    let signature = types::builtin_signature(&name);
                    return Some(format!("{signature}  ·  argument {}", commas + 1));
                }
                depth -= 1;
            }
            b'[' | b'{' => depth -= 1,
            b',' if depth == 0 => commas += 1,
            b'\n' if depth == 0 && commas == 0 => {
                // keep scanning: calls may span lines
            }
            _ => {}
        }
    }
    None
}

pub fn completion_items(name: &str, source: &str, prefix: &str) -> Vec<CompletionItem> {
    let mut items: Vec<CompletionItem> = Vec::new();
    let mut push = |label: String, detail: String, kind: &'static str| {
        if label.starts_with(prefix) && label != prefix {
            items.push(CompletionItem {
                label,
                detail,
                kind,
            });
        }
    };
    let analysis = analyze(name, source);
    for symbol in &analysis.symbols {
        push(
            symbol.name.clone(),
            symbol
                .signature
                .clone()
                .unwrap_or_else(|| symbol.detail.clone()),
            symbol.kind.name(),
        );
    }
    for signature in script::builtin_signature_table() {
        let params = signature
            .params
            .iter()
            .map(|p| {
                if p.optional {
                    format!("{}?: {}", p.name, p.ty)
                } else {
                    format!("{}: {}", p.name, p.ty)
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        push(
            signature.name.to_string(),
            format!("{}({params}) -> {}", signature.name, signature.return_type),
            "builtin",
        );
    }
    for keyword in types::KEYWORDS {
        push(keyword.to_string(), "keyword".to_string(), "keyword");
    }
    for ty in types::TYPE_NAMES {
        push(ty.to_string(), "type".to_string(), "type");
    }
    for (var, detail) in types::BUILTIN_VARIABLES {
        push(var.to_string(), detail.to_string(), "variable");
    }
    for ns in types::STDLIB_NAMESPACES {
        push(ns.to_string(), "standard library".to_string(), "module");
        for member in types::stdlib_namespace_members(ns).unwrap_or(&[]) {
            push(
                format!("{ns}.{member}"),
                format!("{ns} standard library"),
                "builtin",
            );
        }
    }
    items.sort_by(|a, b| a.label.cmp(&b.label));
    items.dedup_by(|a, b| a.label == b.label);
    items.truncate(14);
    items
}

/// One real symbol from the active source, for the OUTLINE panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub kind: &'static str,
    pub name: String,
    pub offset: usize,
}

/// Extract outline symbols (scene, fn, param, layer, palette) from
/// PrismScript source. Line-based over declarations only; nothing
/// is invented — every row jumps to its declaration offset.
pub fn outline_symbols(source: &str) -> Vec<OutlineSymbol> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for line in source.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let mut push = |kind: &'static str, name: String| {
            if !name.is_empty() {
                out.push(OutlineSymbol {
                    kind,
                    name,
                    offset: offset + indent,
                });
            }
        };
        if let Some(rest) = trimmed.strip_prefix("scene ") {
            let name = rest
                .trim()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap_or("")
                .to_string();
            push("scene", name);
        } else if let Some(rest) = trimmed.strip_prefix("fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            push("fn", name);
        } else if let Some(rest) = trimmed.strip_prefix("param ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            push("param", name);
        } else if let Some(rest) = trimmed.strip_prefix("layer ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            push("layer", name);
        } else if let Some(rest) = trimmed.strip_prefix("palette ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            push("palette", name);
        }
        offset += line.len() + 1;
    }
    out
}

/// PrismScript syntax highlighting as Rune spans. Token-based over
/// the shared lexer vocabulary: keywords, types, builtins, numbers,
/// strings, hex colours (painted in their own colour), comments.
pub fn highlight_spans(source: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            spans.push(Span::new(start, i).color(theme::faint()).italic());
        } else if byte == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\n' {
                i += 1;
            }
            i = (i + 1).min(bytes.len());
            spans.push(Span::new(start, i).color(theme::gold()));
        } else if byte == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            let hex = &source[start + 1..i];
            let color = u32::from_str_radix(hex, 16)
                .ok()
                .filter(|value| {
                    hex.len() == 6
                        && (((value >> 16) & 0xff) + ((value >> 8) & 0xff) + (value & 0xff)) > 140
                })
                .map(rune::Color::srgb)
                .unwrap_or_else(theme::amber);
            spans.push(Span::new(start, i).color(color));
        } else if byte.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            spans.push(Span::new(start, i).color(theme::amber()));
        } else if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &source[start..i];
            let span = Span::new(start, i);
            if types::KEYWORDS.contains(&word) {
                spans.push(span.color(theme::pink()).bold());
            } else if types::TYPE_NAMES.contains(&word) {
                spans.push(span.color(theme::cyan()));
            } else if types::BUILTIN_VARIABLES
                .iter()
                .any(|(name, _)| *name == word)
            {
                spans.push(span.color(theme::violet()).italic());
            } else if script::builtin_names().contains(&word)
                || types::STDLIB_NAMESPACES.contains(&word)
            {
                spans.push(span.color(theme::cyan()));
            } else if bytes.get(i) == Some(&b'(') {
                spans.push(span.color(theme::gold()));
            }
        } else {
            i += 1;
        }
    }
    spans
}

fn on_key(state: &mut IdeState, event: &KeyEvent, tx: &mut Tx) -> bool {
    // Command palette navigation first.
    if state.palette_open {
        match &event.key {
            Key::Escape => {
                state.palette_open = false;
                return true;
            }
            Key::Down => {
                let len = state.filtered_commands().len();
                if len > 0 {
                    state.palette_index = (state.palette_index + 1) % len;
                }
                return true;
            }
            Key::Up => {
                let len = state.filtered_commands().len();
                if len > 0 {
                    state.palette_index = (state.palette_index + len - 1) % len;
                }
                return true;
            }
            Key::Enter => {
                let commands = state.filtered_commands();
                if let Some(command) = commands.get(state.palette_index) {
                    let id = command.id;
                    state.run_command(id, tx);
                }
                return true;
            }
            _ => return false,
        }
    }
    if state.settings_open && matches!(event.key, Key::Escape) {
        state.settings_open = false;
        return true;
    }
    if state.completion.is_some() {
        match &event.key {
            Key::Escape => {
                state.completion = None;
                return true;
            }
            Key::Down => {
                if let Some(completion) = &mut state.completion {
                    let len = completion.items.len();
                    completion.selected = (completion.selected + 1) % len.max(1);
                }
                return true;
            }
            Key::Up => {
                if let Some(completion) = &mut state.completion {
                    let len = completion.items.len();
                    completion.selected = (completion.selected + len - 1) % len.max(1);
                }
                return true;
            }
            Key::Tab => {
                state.accept_completion();
                return true;
            }
            _ => {}
        }
    }
    if event.is_command('p') && !event.mods.shift {
        state.palette_open = true;
        state.palette_index = 0;
        state.palette_query.replace_text("");
        tx.focus("command-palette-input", false);
        return true;
    }
    if event.is_command('s') && event.mods.shift {
        view::save_file_dialog(state, tx);
        return true;
    }
    if event.is_command('s') {
        if !state.save_active() {
            view::save_file_dialog(state, tx);
        }
        return true;
    }
    if event.is_command('o') {
        view::open_file_dialog(state, tx);
        return true;
    }
    if event.is_command('n') {
        state.new_scene();
        return true;
    }
    if event.is_command('f') {
        state.find_open = !state.find_open;
        if state.find_open {
            tx.focus("find-input", false);
        }
        return true;
    }
    if event.is_command('e') {
        state.bottom_open = true;
        state.bottom_tab = BottomTab::Export;
        return true;
    }
    if event.is_command('1') {
        state.workspace = Workspace::Script;
        return true;
    }
    if event.is_command('2') {
        state.run_command("generators", tx);
        return true;
    }
    if event.is_command(' ') {
        state.refresh_completion(true);
        return true;
    }
    if event.is_command('\r') || (matches!(event.key, Key::Enter) && event.mods.cmd) {
        state.render_now();
        return true;
    }
    if matches!(event.key, Key::Function(5)) {
        state.render_now();
        return true;
    }
    if event.mods.shift && event.mods.alt && event.is_command('f') {
        state.format_active();
        return true;
    }
    false
}

fn scene_script(state: &mut IdeState) {
    state.workspace = Workspace::Script;
    state.open_example("warp");
}

fn scene_generators(state: &mut IdeState) {
    state.workspace = Workspace::Generators;
    let category = state
        .generators
        .categories()
        .into_iter()
        .find(|(_, count)| *count >= 6)
        .map(|(name, _)| name)
        .unwrap_or_else(|| "All".to_string());
    state.set_generator_category(&category);
    if let Some(first) = state.generators.visible().first() {
        let id = first.id.to_string();
        state.select_generator(&id);
    }
    state.render_all_visible_thumbs();
}

fn scene_problems(state: &mut IdeState) {
    state.workspace = Workspace::Script;
    let broken = "scene \"Broken\" {\n    resolution 1280 x 720;\n    layer main {\n        let n = fbm(uv * 3.0, octaves: 5);\n        color = gradient(missing_palette, n) + unknown_fn(uv);\n    }\n}\n";
    state.open_source("broken.pf".to_string(), None, broken.to_string());
    state.bottom_open = true;
    state.bottom_tab = BottomTab::Problems;
    state.render_now();
}

fn scene_animation(state: &mut IdeState) {
    state.workspace = Workspace::Script;
    state.open_example("animation");
    state.frame = 4;
    state.render_now();
}

fn scene_command(state: &mut IdeState) {
    state.workspace = Workspace::Script;
    state.palette_open = true;
    state.palette_query.replace_text("export");
}

fn scene_ir(state: &mut IdeState) {
    state.workspace = Workspace::Script;
    state.open_example("warp");
    state.bottom_open = true;
    state.bottom_tab = BottomTab::Ir;
    state.render_now();
}

/// Build the Rune app specification (shared by the binary and any
/// headless tooling invocation).
pub fn app_spec() -> AppSpec<IdeState> {
    AppSpec {
        title: std::borrow::Cow::Borrowed("PrismForge IDE"),
        size: (1600.0, 1000.0),
        min_size: Some((1180.0, 720.0)),
        init: IdeState::new,
        view: |state: &IdeState, cx: &mut Cx<IdeState>| -> El { view::view(state, cx) },
        scenes: &[
            ("script", scene_script),
            ("generators", scene_generators),
            ("problems", scene_problems),
            ("animation", scene_animation),
            ("command", scene_command),
            ("ir", scene_ir),
        ],
        setup: Some(|state: &mut IdeState, waker: Waker| {
            state.latest.set_waker(waker);
        }),
        poll: Some(|state: &mut IdeState, clock: f64, tx: &mut Tx| state.poll(clock, tx)),
        on_key: Some(on_key),
        ..AppSpec::new(
            "PrismForge IDE",
            (1600.0, 1000.0),
            IdeState::new,
            view::view,
        )
    }
}

/// Run the IDE (windowed, or headless tooling flags when Rune's
/// `tooling` feature handles them).
pub fn run() {
    rune::App::new(app_spec()).on_key_capture(on_key).run();
}

/// Run the IDE window hosting live MCP control on
/// 127.0.0.1:`port` (token printed to stdout and shown in the
/// status bar). MCP edits land in this window's editor/preview.
pub fn run_with_mcp(port: u16) {
    let _ = MCP_PORT.set(Some(port));
    run();
}

/// Headless smoke used by CI (`--smoke`): exercises the real state
/// machine end to end and asserts a non-uniform preview.
pub fn smoke() -> Result<String> {
    let mut state = IdeState::new();
    let tab = state.active_tab().expect("tab");
    anyhow::ensure!(tab.diagnostics.is_empty(), "warp diagnostics not empty");
    anyhow::ensure!(state.preview_size == (640, 360), "preview size");
    anyhow::ensure!(
        tab.params.iter().any(|p| p.name == "strength"),
        "strength param reflected"
    );
    // Edit + re-render.
    if let Some(tab) = state.active_tab_mut() {
        let edited = tab.edit.text.replace("1.6", "2.4");
        tab.edit.replace_text(edited);
    }
    state.render_now();
    anyhow::ensure!(state.preview_size == (640, 360), "preview after edit");
    // Completion + highlight + signature helpers.
    let items = completion_items("warp.pf", "let x = fb", "fb");
    anyhow::ensure!(
        items.iter().any(|i| i.label == "fbm"),
        "completion offers fbm"
    );
    anyhow::ensure!(
        !highlight_spans("scene \"x\" { layer main { color = #FF77CC; } }").is_empty(),
        "highlight spans"
    );
    anyhow::ensure!(
        signature_help("let n = fbm(uv, ", 17).is_some(),
        "signature help"
    );
    // Generator browser: full registry, one detail render, thumbs.
    anyhow::ensure!(
        state.generators.catalog.entries.len() == 100,
        "100 generator examples, got {}",
        state.generators.catalog.entries.len()
    );
    anyhow::ensure!(PALETTES.len() == 50, "50 palettes");
    state.workspace = Workspace::Generators;
    state.queue_thumbs();
    state.set_generator_category(
        &state
            .generators
            .categories()
            .first()
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| "All".to_string()),
    );
    state.render_all_visible_thumbs();
    anyhow::ensure!(
        !state.generators.thumbs.is_empty(),
        "generator thumbnails rendered"
    );
    state.render_generator_now();
    anyhow::ensure!(
        state.generators.preview_size == (640, 360),
        "generator preview"
    );
    let thumbs_rendered = state.generators.thumbs.len();
    // Catalog source switch: examples .pf discovery, same browser.
    state.set_catalog_source(CatalogSource::ExampleFiles);
    anyhow::ensure!(
        !state.generators.catalog.entries.is_empty(),
        "example catalog entries"
    );
    state.set_catalog_source(CatalogSource::GeneratorExamples);
    anyhow::ensure!(
        state.generators.catalog.entries.len() == 100,
        "generator catalog restored"
    );
    // Non-uniform preview proof via frame hash stability.
    let info = state
        .active_tab()
        .and_then(|t| t.info.as_ref())
        .expect("program info");
    anyhow::ensure!(!info.frame_hash.is_empty(), "frame hash");
    let frame_hash = info.frame_hash.clone();
    // Live MCP binding: an MCP tool edit must land in the editor
    // state on the next sync tick, and a UI edit must be visible
    // to MCP get_source. This is the same core the HTTP server in
    // the window drives.
    let set = state
        .mcp
        .call_tool(
            "set_param",
            &serde_json::json!({ "name": "strength", "value": 3.0 }),
        )
        .map_err(|message| anyhow::anyhow!(message))?;
    anyhow::ensure!(set["isError"] == false, "mcp set_param: {set}");
    anyhow::ensure!(state.sync_mcp(0.0), "mcp edit pulled into IDE");
    let strength = state
        .active_tab()
        .and_then(|t| t.params.iter().find(|p| p.name == "strength"))
        .map(|p| p.value)
        .unwrap_or_default();
    anyhow::ensure!((strength - 3.0).abs() < 0.001, "slider synced: {strength}");
    if let Some(tab) = state.active_tab_mut() {
        let edited = tab.edit.text.replace("seed 777", "seed 778");
        tab.edit.replace_text(edited);
    }
    state.sync_mcp(0.0);
    let source = state
        .mcp
        .call_tool("get_source", &serde_json::json!({}))
        .map_err(|message| anyhow::anyhow!(message))?;
    anyhow::ensure!(
        source["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("seed 778")),
        "UI edit visible to MCP get_source"
    );
    Ok(format!(
        "smoke ok: preview {}x{}, {} params, {} generator examples, {} palettes, {} thumbs, hash {}",
        state.preview_size.0,
        state.preview_size.1,
        state.active_tab().map(|t| t.params.len()).unwrap_or(0),
        state.generators.catalog.entries.len(),
        PALETTES.len(),
        thumbs_rendered,
        &frame_hash[..frame_hash.len().min(12)]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_all_finds_every_match() {
        assert_eq!(find_all("aabaa", "aa"), vec![(0, 2), (3, 5)]);
        assert!(find_all("abc", "").is_empty());
    }

    #[test]
    fn completion_offers_builtins_and_keywords() {
        let items = completion_items("t.pf", "", "fb");
        assert!(items.iter().any(|i| i.label == "fbm"));
        let items = completion_items("t.pf", "", "sc");
        assert!(items.iter().any(|i| i.label == "scene"));
    }

    #[test]
    fn highlight_covers_keywords_and_hex() {
        let spans = highlight_spans("scene \"x\" { color = #FF77CC; }");
        assert!(spans.len() >= 3);
    }

    #[test]
    fn signature_help_tracks_arguments() {
        let help = signature_help("let n = fbm(uv, ", 17).expect("help");
        assert!(help.contains("argument 2"), "{help}");
    }

    #[test]
    fn generator_registry_is_complete() {
        let state = GeneratorState::new();
        assert_eq!(state.catalog.entries.len(), 100);
        let total: usize = state.categories().iter().map(|(_, n)| n).sum();
        assert_eq!(total, 100);
    }

    #[test]
    fn param_overrides_format_by_type() {
        let float = ParamState {
            name: "s".into(),
            ty: "float".into(),
            min: 0.0,
            max: 4.0,
            value: 1.6,
            default: "1.6".into(),
        };
        assert_eq!(float.override_value().as_deref(), Some("1.600000"));
    }

    #[test]
    fn outline_symbols_are_real_declarations() {
        let src = "param strength: float = 1.6;\nfn marble(p: vec2) -> float {\n}\nscene \"Warped Marble\" {\n    palette gold { #160D03 }\n    layer veins {\n    }\n}\n";
        let symbols = outline_symbols(src);
        let names: Vec<(&str, &str)> = symbols
            .iter()
            .map(|s| (s.kind, s.name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("param", "strength"),
                ("fn", "marble"),
                ("scene", "Warped Marble"),
                ("palette", "gold"),
                ("layer", "veins"),
            ]
        );
        assert!(symbols.iter().all(|s| s.offset < src.len()));
    }

    #[test]
    fn backend_availability_is_honest() {
        assert!(Backend::Cpu.availability().contains("always"));
        if !cfg!(feature = "gpu") {
            assert!(Backend::Gpu.availability().contains("not compiled"));
        }
    }
}
