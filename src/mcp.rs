//! Live MCP (Model Context Protocol) control for PrismForge.
//!
//! Architecture: the Rune IDE state (`crate::ide_rune::IdeState`) is
//! feature-gated and owns UI types, so the shared document/control
//! state lives here in a feature-independent core. One
//! [`ControlHandle`] (`Arc<Mutex<ControlCore>>`) is the single
//! source of truth for the open document: source, parameter
//! overrides, seed/palette/profile/resolution/backend, animation
//! frame, diagnostics and last-preview metadata.
//!
//! - Headless agents use stdio (`prismforge mcp`,
//!   `prismforge-ide --mcp`) or loopback HTTP
//!   (`prismforge mcp --http-port <port>`).
//! - The live IDE window hosts the same core over loopback HTTP
//!   (`prismforge-ide --mcp-port <port>` or the command palette)
//!   and two-way syncs its editor state with the core on every
//!   Rune poll tick, so MCP edits appear in the editor/preview and
//!   UI edits are visible to MCP `get_source`/`ide_status`.
//!
//! Threading model: the mutex is only held for short state reads
//! and writes. Compilation, diagnostics analysis, rendering and
//! file export run on a cloned snapshot *outside* the lock, then
//! results are stored back only if the document revision is
//! unchanged, so a slow render never blocks the UI or other MCP
//! calls, and last-good preview metadata survives compile errors.
//!
//! Transport subset (honest): JSON-RPC 2.0, MCP protocol
//! 2025-03-26 (also accepts 2025-06-18 / 2024-11-05 clients):
//! `initialize`, `notifications/initialized`, `ping`, `tools/list`,
//! `tools/call`, `resources/list`, `resources/read`,
//! `resources/templates/list` (empty), `prompts/list` (empty).
//! HTTP is streamable-HTTP style single-endpoint `POST /mcp`
//! returning one JSON response per request; there is no SSE
//! stream, no server-initiated notifications, no batching, and no
//! sampling/elicitation. Stdio is newline-delimited JSON-RPC.
//!
//! Security: HTTP binds 127.0.0.1 only, requires a per-session
//! bearer token, rejects non-loopback `Host`/`Origin` headers
//! (DNS-rebinding defence), and caps payload size. File tools are
//! confined to allowed roots (the working directory plus any
//! `--root` directories): traversal and symlink escapes outside
//! those roots are rejected. Source size is capped. No new
//! dependencies: std networking + serde_json only.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{Value, json};

use crate::catalog::{find_design, generator_infos};
use crate::color::{PALETTES, resolve_palette};
use crate::compiler::analyze;
use crate::engine::{
    Framebuffer, Profile, Quality, RenderSettings, ToneMapping, apply_bloom, apply_grade,
};
use crate::export::{ImageFormat, encode_bytes, save_image};
use crate::noise::derive_seed;
use crate::script::{self, ParamInfo, Program};

pub const PROTOCOL_VERSION: &str = "2025-03-26";
const SUPPORTED_PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
/// Hard cap on document source accepted through MCP.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
/// Hard cap on one JSON-RPC payload (HTTP body / stdio line).
pub const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
const MAX_DIMENSION: u32 = 16_384;
const MAX_PIXELS: u64 = 67_108_864; // 8192x8192 framebuffer ceiling
const MAX_SEQUENCE_FRAMES: u32 = 600;

/// Examples embedded in the binary so MCP/IDE work from any
/// directory. Disk `examples/*.pf` beside the working directory
/// are merged in and take precedence by name.
pub const EMBEDDED_EXAMPLES: &[(&str, &str)] = &[
    ("first", include_str!("../examples/first.pf")),
    ("warp", include_str!("../examples/warp.pf")),
    ("nebula", include_str!("../examples/nebula.pf")),
    ("aurora", include_str!("../examples/aurora.pf")),
    ("liquid", include_str!("../examples/liquid.pf")),
    ("marble", include_str!("../examples/marble.pf")),
    ("prism", include_str!("../examples/prism.pf")),
    ("sunset", include_str!("../examples/sunset.pf")),
    (
        "galaxy-particles",
        include_str!("../examples/galaxy-particles.pf"),
    ),
    ("animation", include_str!("../examples/animation.pf")),
    ("studio-gold", include_str!("../examples/studio-gold.pf")),
    ("geometry", include_str!("../examples/geometry.pf")),
];

pub const NEW_SCENE: &str = "scene \"Untitled\" {\n    resolution 1280 x 720;\n    seed 82931;\n    background #070812;\n    palette prism { #070812, #2A1A5E, #FF77CC, #FFCE62, #00DAFF }\n    layer main {\n        let p = domain_warp(centered_uv * 2.0, 1.4);\n        let n = fbm(p * 1.8, octaves: 6);\n        color = gradient(prism, clamp(n * 1.15, 0.0, 1.0));\n    }\n    effects { vignette(0.22); }\n    export \"untitled.png\";\n}\n";

/// Render backend selection, mirroring the IDE's backend menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Cpu,
    Gpu,
    Jit,
    Auto,
}

impl Backend {
    pub fn parse(spec: &str) -> std::result::Result<Self, String> {
        match spec.to_ascii_lowercase().as_str() {
            "cpu" => Ok(Self::Cpu),
            "gpu" => Ok(Self::Gpu),
            "jit" => Ok(Self::Jit),
            "auto" => Ok(Self::Auto),
            other => Err(format!("unknown backend '{other}' (cpu|gpu|jit|auto)")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Jit => "jit",
            Self::Auto => "auto",
        }
    }

    /// Honest availability for this build.
    pub fn availability(self) -> &'static str {
        match self {
            Self::Cpu => "always available",
            Self::Gpu => {
                if cfg!(feature = "gpu") {
                    "compiled in (wgpu)"
                } else {
                    "not compiled in: rebuild with --features gpu"
                }
            }
            Self::Jit => {
                if cfg!(feature = "jit") {
                    "compiled in (Cranelift)"
                } else {
                    "not compiled in: rebuild with --features jit"
                }
            }
            Self::Auto => "GPU when compiled in and usable, else CPU",
        }
    }
}

/// One compiler diagnostic, flattened for MCP consumers.
#[derive(Clone, Debug)]
pub struct Diag {
    pub code: Option<String>,
    pub message: String,
    /// 0-based line/column, like the compiler frontend reports.
    pub line: u32,
    pub col: u32,
    pub start: usize,
    pub end: usize,
    /// 1 = error, 2 = warning.
    pub severity: u32,
    pub fix: Option<(String, String)>,
}

impl Diag {
    fn to_json(&self) -> Value {
        json!({
            "code": self.code,
            "message": self.message,
            "severity": if self.severity == 1 { "error" } else { "warning" },
            "line": self.line,
            "column": self.col,
            "span": { "start": self.start, "end": self.end },
            "quick_fix": self.fix.as_ref().map(|(title, replacement)| json!({
                "title": title,
                "replacement": replacement,
            })),
        })
    }
}

/// Summary of the last successfully compiled program.
#[derive(Clone, Debug)]
pub struct ProgramSummary {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub layers: Vec<String>,
    pub effects: Vec<(String, f32)>,
    pub palettes: Vec<String>,
    pub animation: Option<(f32, u32)>,
    pub export: Option<String>,
    pub export_sequence: Option<String>,
    pub metadata: Vec<(String, String)>,
}

impl ProgramSummary {
    fn of(program: &Program) -> Self {
        Self {
            name: program.name.clone(),
            width: program.width,
            height: program.height,
            seed: program.seed,
            layers: program.layers.iter().map(|l| l.name.clone()).collect(),
            effects: program.effects.clone(),
            palettes: program.palettes.iter().map(|(n, _)| n.clone()).collect(),
            animation: program.animation.map(|a| (a.fps, a.frames)),
            export: program.export.clone(),
            export_sequence: program.export_sequence.clone(),
            metadata: program.metadata.clone(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "width": self.width,
            "height": self.height,
            "seed": self.seed,
            "layers": self.layers,
            "effects": self.effects.iter().map(|(n, v)| json!({"name": n, "value": v})).collect::<Vec<_>>(),
            "palettes": self.palettes,
            "animation": self.animation.map(|(fps, frames)| json!({"fps": fps, "frames": frames})),
            "export": self.export,
            "export_sequence": self.export_sequence,
            "metadata": self.metadata.iter().map(|(k, v)| json!({"key": k, "value": v})).collect::<Vec<_>>(),
        })
    }
}

/// Metadata of the most recent successful preview render. Kept
/// across compile errors (last-good), tagged with the revision it
/// was rendered from.
#[derive(Clone, Debug)]
pub struct PreviewMeta {
    pub width: u32,
    pub height: u32,
    pub frame: u32,
    pub backend_used: String,
    pub compile_ms: f64,
    pub render_ms: f64,
    pub frame_hash: String,
    pub luminance_stddev: f32,
    pub revision: u64,
}

impl PreviewMeta {
    fn to_json(&self) -> Value {
        json!({
            "width": self.width,
            "height": self.height,
            "frame": self.frame,
            "backend_used": self.backend_used,
            "compile_ms": self.compile_ms,
            "render_ms": self.render_ms,
            "frame_hash": self.frame_hash,
            "luminance_stddev": self.luminance_stddev,
            "non_uniform": self.luminance_stddev > 0.001,
            "source_revision": self.revision,
        })
    }
}

/// Gallery grade applied after rendering (the IDE generator-browser
/// grade sliders): exposure/contrast/saturation/vignette/bloom,
/// tone mapping and quality samples. `None` in the core means no
/// grade pass at all (plain script render, profile aside); a set
/// grade merges over a set profile's params, field by field, so
/// both IDEs grade generator and plain example entries alike.
/// Samples supersample on the CPU backend at frame 0 (the catalog
/// pipeline shape); other backends/frames render scaled and the
/// grade pass still applies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct McpGrade {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vignette: f32,
    pub bloom: f32,
    pub tone: ToneMapping,
    pub quality: Quality,
    pub samples: u32,
}

impl Default for McpGrade {
    /// Rune/Blood gallery defaults.
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            vignette: 0.12,
            bloom: 0.10,
            tone: ToneMapping::Neutral,
            quality: Quality::Standard,
            samples: Quality::Standard.samples(),
        }
    }
}

impl McpGrade {
    fn to_json(self) -> Value {
        json!({
            "exposure": self.exposure,
            "contrast": self.contrast,
            "saturation": self.saturation,
            "vignette": self.vignette,
            "bloom": self.bloom,
            "tone": match self.tone {
                ToneMapping::Neutral => "neutral",
                ToneMapping::Reinhard => "reinhard",
                ToneMapping::Aces => "aces",
                ToneMapping::None => "none",
            },
            "quality": match self.quality {
                Quality::Preview => "preview",
                Quality::Standard => "standard",
                Quality::High => "high",
                Quality::Ultra => "ultra",
            },
            "samples": self.samples,
        })
    }
}

/// The shared document/control state. See the module docs for the
/// threading model; never compile or render while holding it.
pub struct ControlCore {
    pub title: String,
    pub path: Option<PathBuf>,
    /// Where the document came from: `example:<name>`,
    /// `generator:<id>`, `file:<path>` or `untitled`.
    pub origin: String,
    pub source: String,
    saved_source: String,
    pub overrides: BTreeMap<String, String>,
    /// Parameter reflection from the last successful compile.
    pub reflected_params: Vec<ParamInfo>,
    pub params_known: bool,
    pub seed: Option<u64>,
    pub palette: Option<String>,
    pub profile: Option<String>,
    pub grade: Option<McpGrade>,
    pub resolution: Option<(u32, u32)>,
    pub backend: Backend,
    pub frame: u32,
    pub playing: bool,
    pub workspace: String,
    pub bottom_tab: String,
    pub diagnostics: Vec<Diag>,
    pub lint: Vec<String>,
    pub compile_error: Option<String>,
    pub program: Option<ProgramSummary>,
    pub last_preview: Option<PreviewMeta>,
    pub status: String,
    /// Bumped on every document/settings mutation, from MCP or UI.
    pub revision: u64,
    diagnostics_stale: bool,
    roots: Vec<PathBuf>,
    transport: String,
    http: Option<HttpServer>,
    started: Instant,
}

struct HttpServer {
    port: u16,
    token: String,
    stop: Arc<AtomicBool>,
}

/// Cloned state for work outside the lock (compile/render/export).
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub title: String,
    pub path: Option<PathBuf>,
    pub origin: String,
    pub source: String,
    pub dirty: bool,
    pub overrides: BTreeMap<String, String>,
    pub reflected_params: Vec<ParamInfo>,
    pub params_known: bool,
    pub seed: Option<u64>,
    pub palette: Option<String>,
    pub profile: Option<String>,
    pub grade: Option<McpGrade>,
    pub resolution: Option<(u32, u32)>,
    pub backend: Backend,
    pub frame: u32,
    pub playing: bool,
    pub workspace: String,
    pub bottom_tab: String,
    pub status: String,
    pub revision: u64,
    pub roots: Vec<PathBuf>,
}

/// UI state pushed into the core by the live IDE binding.
pub struct UiSync {
    pub title: String,
    pub path: Option<PathBuf>,
    pub source: String,
    pub overrides: BTreeMap<String, String>,
    pub backend: Backend,
    pub preview_res: (u32, u32),
    pub frame: u32,
    pub playing: bool,
    pub workspace: String,
    pub bottom_tab: String,
}

/// Thread-safe handle to the shared control core. Clone freely;
/// every clone drives the same document.
#[derive(Clone)]
pub struct ControlHandle {
    inner: Arc<Mutex<ControlCore>>,
}

impl ControlHandle {
    /// New core rooted at the working directory (plus `extra_roots`
    /// for file tools), opening the embedded `warp` example.
    pub fn new(extra_roots: &[PathBuf]) -> Self {
        let mut roots = Vec::new();
        if let Ok(cwd) = std::env::current_dir() {
            roots.push(canonical_or(&cwd));
        }
        for root in extra_roots {
            let root = canonical_or(root);
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        if roots.is_empty() {
            roots.push(PathBuf::from("."));
        }
        let warp = EMBEDDED_EXAMPLES
            .iter()
            .find(|(name, _)| *name == "warp")
            .map(|(_, source)| *source)
            .unwrap_or(NEW_SCENE);
        let handle = Self {
            inner: Arc::new(Mutex::new(ControlCore {
                title: "warp.pf".to_string(),
                path: None,
                origin: "example:warp".to_string(),
                source: warp.to_string(),
                saved_source: warp.to_string(),
                overrides: BTreeMap::new(),
                reflected_params: Vec::new(),
                params_known: false,
                seed: None,
                palette: None,
                profile: None,
                grade: None,
                resolution: None,
                backend: Backend::Cpu,
                frame: 0,
                playing: false,
                workspace: "script".to_string(),
                bottom_tab: "problems".to_string(),
                diagnostics: Vec::new(),
                lint: Vec::new(),
                compile_error: None,
                program: None,
                last_preview: None,
                status: "ready".to_string(),
                revision: 1,
                diagnostics_stale: true,
                roots,
                transport: "headless".to_string(),
                http: None,
                started: Instant::now(),
            })),
        };
        handle.ensure_fresh();
        handle
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ControlCore> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    pub fn snapshot(&self) -> Snapshot {
        let core = self.lock();
        Snapshot {
            title: core.title.clone(),
            path: core.path.clone(),
            origin: core.origin.clone(),
            source: core.source.clone(),
            dirty: core.source != core.saved_source,
            overrides: core.overrides.clone(),
            reflected_params: core.reflected_params.clone(),
            params_known: core.params_known,
            seed: core.seed,
            palette: core.palette.clone(),
            profile: core.profile.clone(),
            grade: core.grade,
            resolution: core.resolution,
            backend: core.backend,
            frame: core.frame,
            playing: core.playing,
            workspace: core.workspace.clone(),
            bottom_tab: core.bottom_tab.clone(),
            status: core.status.clone(),
            revision: core.revision,
            roots: core.roots.clone(),
        }
    }

    /// Label reported in `ide_status` (e.g. "stdio", "http",
    /// "live IDE window + http").
    pub fn set_transport(&self, label: &str) {
        self.lock().transport = label.to_string();
    }

    /// Replace document/settings from the live IDE. Returns the
    /// new revision. Diagnostics are marked stale and refreshed
    /// lazily by the next MCP call that needs them, so typing in
    /// the editor never pays for a compile inside the UI tick.
    pub fn push_ui(&self, ui: UiSync) -> u64 {
        let mut core = self.lock();
        core.title = ui.title;
        core.path = ui.path;
        core.origin = match &core.path {
            Some(path) => format!("file:{}", path.display()),
            None => "ide-tab".to_string(),
        };
        if core.source != ui.source {
            core.source = ui.source;
            core.diagnostics_stale = true;
        }
        core.overrides = ui.overrides;
        core.backend = ui.backend;
        core.resolution = Some(ui.preview_res);
        core.frame = ui.frame;
        core.playing = ui.playing;
        core.workspace = ui.workspace;
        core.bottom_tab = ui.bottom_tab;
        // Seed/palette/profile are shared render settings pushed
        // separately (set_generator_settings) so script-workspace
        // typing never clobbers an MCP set_seed/set_palette.
        core.revision += 1;
        core.status = "edited in IDE".to_string();
        core.revision
    }

    /// Push generator-browser render settings from the live IDE
    /// (seed/palette/profile are shared with MCP renders).
    pub fn set_generator_settings(
        &self,
        seed: u64,
        palette: String,
        profile: Option<String>,
    ) -> u64 {
        let mut core = self.lock();
        core.seed = Some(seed);
        core.palette = if palette.is_empty() {
            None
        } else {
            Some(palette)
        };
        core.profile = profile;
        core.revision += 1;
        core.status = "generator settings edited in IDE".to_string();
        core.revision
    }

    /// Recompute diagnostics/lint/param reflection if the source
    /// changed since the last analysis. Analysis runs outside the
    /// lock on a snapshot and is stored only if still current.
    pub fn ensure_fresh(&self) {
        let snap = {
            let core = self.lock();
            if !core.diagnostics_stale {
                return;
            }
            Snapshot {
                title: core.title.clone(),
                path: core.path.clone(),
                origin: core.origin.clone(),
                source: core.source.clone(),
                dirty: core.source != core.saved_source,
                overrides: core.overrides.clone(),
                reflected_params: Vec::new(),
                params_known: false,
                seed: None,
                palette: None,
                profile: None,
                grade: None,
                resolution: None,
                backend: Backend::Cpu,
                frame: 0,
                playing: false,
                workspace: String::new(),
                bottom_tab: String::new(),
                status: String::new(),
                revision: core.revision,
                roots: Vec::new(),
            }
        };
        let analysis_name = snap
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| snap.title.clone());
        let analysis = analyze(&analysis_name, &snap.source);
        let diagnostics: Vec<Diag> = analysis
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
            .collect();
        let lint = script::lint(&snap.source).unwrap_or_default();
        let overrides: HashMap<String, String> = snap.overrides.clone().into_iter().collect();
        let compiled = script::compile_with(&snap.source, &overrides);
        let mut core = self.lock();
        if core.revision != snap.revision {
            return; // superseded while analyzing; next call refreshes
        }
        core.diagnostics = diagnostics;
        core.lint = lint;
        match compiled {
            Ok(program) => {
                core.reflected_params = program.params.clone();
                core.params_known = true;
                core.program = Some(ProgramSummary::of(&program));
                core.compile_error = None;
            }
            Err(error) => {
                // Keep last-good params/program summary, like the IDE.
                core.compile_error = Some(format!("{error:#}"));
            }
        }
        core.diagnostics_stale = false;
    }

    /// Full status object (also the `prismforge://status` resource).
    pub fn status_json(&self) -> Value {
        self.ensure_fresh();
        let core = self.lock();
        let errors = core.diagnostics.iter().filter(|d| d.severity == 1).count();
        let warnings = core.diagnostics.iter().filter(|d| d.severity != 1).count();
        let http = match &core.http {
            Some(http) => json!({
                "running": true,
                "bind": "127.0.0.1",
                "port": http.port,
                "url": format!("http://127.0.0.1:{}/mcp", http.port),
                "auth": "Authorization: Bearer <session token> (shown in the IDE / printed at startup, never returned by tools)",
            }),
            None => json!({ "running": false }),
        };
        json!({
            "server": {
                "name": "prismforge-mcp",
                "version": env!("CARGO_PKG_VERSION"),
                "protocol_version": PROTOCOL_VERSION,
                "transport": core.transport,
                "http": http,
                "uptime_secs": core.started.elapsed().as_secs(),
            },
            "document": {
                "title": core.title,
                "path": core.path.as_ref().map(|p| p.display().to_string()),
                "origin": core.origin,
                "dirty": core.source != core.saved_source,
                "revision": core.revision,
                "source_bytes": core.source.len(),
                "lines": core.source.lines().count(),
            },
            "settings": {
                "seed": core.seed,
                "palette": core.palette,
                "profile": core.profile,
                "grade": core.grade.map(|g| g.to_json()),
                "resolution": core.resolution.map(|(w, h)| json!({"width": w, "height": h})),
                "backend": core.backend.label(),
                "backend_availability": core.backend.availability(),
                "frame": core.frame,
                "playing": core.playing,
                "workspace": core.workspace,
                "bottom_tab": core.bottom_tab,
            },
            "program": core.program.as_ref().map(|p| p.to_json()),
            "compile_error": core.compile_error,
            "diagnostics": { "errors": errors, "warnings": warnings, "lint": core.lint.len() },
            "params": {
                "reflected": core.reflected_params.len(),
                "overrides": core.overrides,
            },
            "last_preview": core.last_preview.as_ref().map(|p| p.to_json()),
            "status": core.status,
            "allowed_roots": core.roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>(),
            "limits": {
                "max_source_bytes": MAX_SOURCE_BYTES,
                "max_payload_bytes": MAX_PAYLOAD_BYTES,
                "max_dimension": MAX_DIMENSION,
                "max_pixels": MAX_PIXELS,
                "max_sequence_frames": MAX_SEQUENCE_FRAMES,
            },
        })
    }

    fn mutate<R>(&self, status: &str, f: impl FnOnce(&mut ControlCore) -> R) -> R {
        let mut core = self.lock();
        let out = f(&mut core);
        core.revision += 1;
        core.status = status.to_string();
        out
    }

    fn set_source_inner(&self, source: String, status: &str) {
        self.mutate(status, |core| {
            core.source = source;
            core.diagnostics_stale = true;
        });
    }

    fn open_document(
        &self,
        title: String,
        path: Option<PathBuf>,
        origin: String,
        source: String,
        status: &str,
    ) {
        self.mutate(status, |core| {
            core.title = title;
            core.path = path;
            core.origin = origin;
            core.saved_source = source.clone();
            core.source = source;
            core.overrides.clear();
            core.frame = 0;
            core.playing = false;
            core.diagnostics_stale = true;
        });
    }
}

// ---------------------------------------------------------------------------
// Path confinement
// ---------------------------------------------------------------------------

fn canonical_or(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Resolve `raw` (relative to the working directory) and confine
/// it to `roots`. Lexical `..` is normalized away, then the
/// longest existing ancestor is canonicalized so symlinks inside a
/// root cannot smuggle the path outside it. The result need not
/// exist (export targets), but every existing ancestor is real.
fn guard_path(roots: &[PathBuf], raw: &str) -> std::result::Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("path must not be empty".to_string());
    }
    if raw.contains('\0') {
        return Err("path must not contain NUL bytes".to_string());
    }
    let given = Path::new(raw);
    let absolute = if given.is_absolute() {
        given.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("cannot resolve working directory: {e}"))?
            .join(given)
    };
    // Lexical normalization: fold `.` and `..` without touching fs.
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::RootDir => normalized.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    // Canonicalize the longest existing ancestor (symlink defence),
    // then re-append the not-yet-existing tail.
    let mut ancestor = normalized.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !ancestor.exists() {
        match ancestor.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                ancestor = ancestor.parent().unwrap_or_else(|| Path::new("/"));
            }
            None => break,
        }
    }
    let mut resolved = canonical_or(ancestor);
    for part in tail.iter().rev() {
        resolved.push(part);
    }
    if roots.iter().any(|root| resolved.starts_with(root)) {
        Ok(resolved)
    } else {
        Err(format!(
            "path '{}' is outside the allowed roots [{}]; \
             start the server with --root <dir> to allow another directory",
            resolved.display(),
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

// ---------------------------------------------------------------------------
// Compile + render pipeline (snapshot in, pixels out; no lock held)
// ---------------------------------------------------------------------------

struct Rendered {
    fb: Framebuffer,
    backend_used: String,
    compile_ms: f64,
    render_ms: f64,
    program: ProgramSummary,
    params: Vec<ParamInfo>,
    palette_applied: Option<bool>,
}

/// Compile the snapshot, applying seed/palette overrides the same
/// way the catalog pipeline does (`compile_design`): seed replaces
/// the scene seed (particle stream re-derived), palette replaces
/// the `main` palette stops (or the first declared palette when
/// there is no `main`).
fn compile_snapshot(snap: &Snapshot) -> std::result::Result<(Program, Option<bool>), String> {
    let overrides: HashMap<String, String> = snap.overrides.clone().into_iter().collect();
    let mut program = script::compile_with(&snap.source, &overrides)
        .map_err(|e| format!("compile error: {e:#}"))?;
    if let Some(seed) = snap.seed {
        program.seed = seed;
        program.particle_seed = derive_seed(seed, "particle");
        if let Some(simulation) = &mut program.simulation {
            simulation.seed = seed;
        }
    }
    let mut palette_applied = None;
    if let Some(spec) = &snap.palette {
        let (_id, stops) = resolve_palette(spec).map_err(|e| format!("palette '{spec}': {e:#}"))?;
        let target = if program.palettes.iter().any(|(name, _)| name == "main") {
            Some("main".to_string())
        } else {
            program.palettes.first().map(|(name, _)| name.clone())
        };
        match target {
            Some(name) => {
                if let Some((_, slot)) = program.palettes.iter_mut().find(|(n, _)| *n == name) {
                    *slot = stops.iter().map(|c| [c.r, c.g, c.b]).collect();
                }
                palette_applied = Some(true);
            }
            None => palette_applied = Some(false),
        }
    }
    Ok((program, palette_applied))
}

fn check_dimensions(width: u32, height: u32) -> std::result::Result<(), String> {
    if width == 0 || height == 0 {
        return Err("width and height must be greater than zero".to_string());
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!(
            "dimensions above {MAX_DIMENSION} are not supported (got {width}x{height})"
        ));
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!(
            "{width}x{height} exceeds the {MAX_PIXELS}-pixel ceiling"
        ));
    }
    Ok(())
}

fn render_program(
    program: &Program,
    backend: Backend,
    width: u32,
    height: u32,
    frame: u32,
) -> std::result::Result<(Framebuffer, String), String> {
    match backend {
        Backend::Cpu => Ok((
            script::render_scaled_frame(program, width, height, frame),
            "cpu".to_string(),
        )),
        Backend::Gpu => {
            #[cfg(feature = "gpu")]
            {
                let fb = crate::gpu::render_script_gpu_frame(program, frame)
                    .map_err(|e| format!("gpu backend: {e:#}"))?;
                Ok((fb, "gpu".to_string()))
            }
            #[cfg(not(feature = "gpu"))]
            {
                let _ = (program, width, height, frame);
                Err("gpu backend not compiled in; rebuild with --features gpu \
                     (or set_backend cpu/auto)"
                    .to_string())
            }
        }
        Backend::Jit => {
            #[cfg(feature = "jit")]
            {
                let fb = crate::jit::render_jit_frame(program, frame)
                    .map_err(|e| format!("jit backend: {e:#}"))?;
                Ok((fb, "jit".to_string()))
            }
            #[cfg(not(feature = "jit"))]
            {
                let _ = (program, width, height, frame);
                Err("jit backend not compiled in; rebuild with --features jit \
                     (or set_backend cpu/auto)"
                    .to_string())
            }
        }
        Backend::Auto => {
            #[cfg(feature = "gpu")]
            {
                match crate::gpu::render_script_gpu_frame(program, frame) {
                    Ok(fb) => Ok((fb, "gpu (auto)".to_string())),
                    Err(_) => Ok((
                        script::render_scaled_frame(program, width, height, frame),
                        "cpu (auto fallback)".to_string(),
                    )),
                }
            }
            #[cfg(not(feature = "gpu"))]
            {
                Ok((
                    script::render_scaled_frame(program, width, height, frame),
                    "cpu (auto)".to_string(),
                ))
            }
        }
    }
}

/// Grade pass settings for a snapshot: a set profile fills the
/// art-director params first, a set grade then overrides every
/// field (tone/quality/samples included). `None` = no grade pass.
fn grade_settings(
    snap: &Snapshot,
    fb: &Framebuffer,
) -> std::result::Result<Option<RenderSettings>, String> {
    if snap.profile.is_none() && snap.grade.is_none() {
        return Ok(None);
    }
    let mut settings = RenderSettings {
        width: fb.width,
        height: fb.height,
        quiet: true,
        ..RenderSettings::default()
    };
    if let Some(spec) = &snap.profile {
        let profile = Profile::from_str(spec).map_err(|e| format!("profile '{spec}': {e:#}"))?;
        let params = profile.params();
        settings.profile = Some(profile);
        settings.saturation = params.saturation;
        settings.contrast = params.contrast;
        settings.exposure = params.exposure;
        settings.bloom_strength = params.bloom_strength;
        settings.vignette = params.vignette;
    }
    if let Some(grade) = &snap.grade {
        settings.exposure = grade.exposure;
        settings.contrast = grade.contrast;
        settings.saturation = grade.saturation;
        settings.vignette = grade.vignette;
        settings.bloom_strength = grade.bloom;
        settings.tone_mapping = grade.tone;
        settings.quality = grade.quality;
        settings.samples = grade.samples;
    }
    Ok(Some(settings))
}

fn apply_grade_pass(snap: &Snapshot, fb: &mut Framebuffer) -> std::result::Result<(), String> {
    if let Some(settings) = grade_settings(snap, fb)? {
        if settings.bloom_strength > 0.0 {
            apply_bloom(fb, settings.bloom_strength);
        }
        apply_grade(fb, &settings);
    }
    Ok(())
}

/// Full render of a snapshot at `width`x`height`. A set profile
/// and/or grade applies bloom + exposure/contrast/saturation/
/// vignette/tone after the script render, exactly like the CLI
/// fills `RenderSettings` from `Profile::params`; grade quality
/// samples supersample the CPU render at frame 0.
fn render_snapshot(
    snap: &Snapshot,
    width: u32,
    height: u32,
    frame: u32,
) -> std::result::Result<Rendered, String> {
    check_dimensions(width, height)?;
    let started = Instant::now();
    let (program, palette_applied) = compile_snapshot(snap)?;
    let compile_ms = started.elapsed().as_secs_f64() * 1000.0;
    let summary = ProgramSummary::of(&program);
    let params = program.params.clone();
    let render_started = Instant::now();
    let samples = snap.grade.map(|g| g.samples).unwrap_or(1);
    let (mut fb, backend_used) =
        if samples > 1 && frame == 0 && matches!(snap.backend, Backend::Cpu | Backend::Auto) {
            let seed = snap.seed.unwrap_or(program.seed);
            (
                script::render_supersampled(
                    &program,
                    width,
                    height,
                    samples,
                    derive_seed(seed, "geometry"),
                    derive_seed(seed, "material"),
                ),
                format!("cpu (supersampled {samples}x)"),
            )
        } else {
            render_program(&program, snap.backend, width, height, frame)?
        };
    apply_grade_pass(snap, &mut fb)?;
    Ok(Rendered {
        fb,
        backend_used,
        compile_ms,
        render_ms: render_started.elapsed().as_secs_f64() * 1000.0,
        program: summary,
        params,
        palette_applied,
    })
}

fn luminance_stddev(fb: &Framebuffer) -> f32 {
    if fb.pixels.is_empty() {
        return 0.0;
    }
    let n = fb.pixels.len() as f64;
    let mean = fb
        .pixels
        .iter()
        .map(|p| f64::from(p.luminance()))
        .sum::<f64>()
        / n;
    let variance = fb
        .pixels
        .iter()
        .map(|p| {
            let d = f64::from(p.luminance()) - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    variance.sqrt() as f32
}

impl ControlHandle {
    /// Store a successful render as last-preview + last-good
    /// program/params, if the document has not moved on.
    fn record_render(&self, snap: &Snapshot, rendered: &Rendered, frame: u32) {
        let meta = PreviewMeta {
            width: rendered.fb.width,
            height: rendered.fb.height,
            frame,
            backend_used: rendered.backend_used.clone(),
            compile_ms: rendered.compile_ms,
            render_ms: rendered.render_ms,
            frame_hash: script::framebuffer_hash(&rendered.fb),
            luminance_stddev: luminance_stddev(&rendered.fb),
            revision: snap.revision,
        };
        let mut core = self.lock();
        if core.revision == snap.revision {
            core.program = Some(rendered.program.clone());
            core.reflected_params = rendered.params.clone();
            core.params_known = true;
            core.compile_error = None;
        }
        core.last_preview = Some(meta);
        core.status = format!(
            "{} · {}x{} · frame {} · compile {:.1} ms · render {:.1} ms",
            rendered.backend_used,
            rendered.fb.width,
            rendered.fb.height,
            frame,
            rendered.compile_ms,
            rendered.render_ms
        );
    }
}

// ---------------------------------------------------------------------------
// Tool argument helpers (bad input -> tool error, never panic)
// ---------------------------------------------------------------------------

type ToolResult = std::result::Result<Value, String>;

fn arg<'a>(args: &'a Value, name: &str) -> Option<&'a Value> {
    args.get(name).filter(|v| !v.is_null())
}

fn req_str(args: &Value, name: &str) -> std::result::Result<String, String> {
    arg(args, name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("argument '{name}' (string) is required"))
}

fn opt_str(args: &Value, name: &str) -> std::result::Result<Option<String>, String> {
    match arg(args, name) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(|s| Some(s.to_string()))
            .ok_or_else(|| format!("argument '{name}' must be a string")),
    }
}

fn opt_u64(args: &Value, name: &str) -> std::result::Result<Option<u64>, String> {
    match arg(args, name) {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("argument '{name}' must be a non-negative integer")),
    }
}

fn opt_u32(args: &Value, name: &str) -> std::result::Result<Option<u32>, String> {
    match opt_u64(args, name)? {
        None => Ok(None),
        Some(v) => u32::try_from(v)
            .map(Some)
            .map_err(|_| format!("argument '{name}' is too large")),
    }
}

fn opt_f64(args: &Value, name: &str) -> std::result::Result<Option<f64>, String> {
    match arg(args, name) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|f| f.is_finite())
            .map(Some)
            .ok_or_else(|| format!("argument '{name}' must be a finite number")),
    }
}

fn opt_bool(args: &Value, name: &str) -> std::result::Result<Option<bool>, String> {
    match arg(args, name) {
        None => Ok(None),
        Some(v) => v
            .as_bool()
            .map(Some)
            .ok_or_else(|| format!("argument '{name}' must be a boolean")),
    }
}

fn check_source_size(source: &str) -> std::result::Result<(), String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "source is {} bytes, over the {MAX_SOURCE_BYTES}-byte limit",
            source.len()
        ));
    }
    Ok(())
}

/// Text + structuredContent result (MCP 2025-03-26 shape).
fn structured(value: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default() }],
        "structuredContent": value,
        "isError": false,
    })
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

// ---------------------------------------------------------------------------
// Tool catalogue
// ---------------------------------------------------------------------------

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

/// Every tool the server implements, with input schemas. This list
/// is the contract `tools/list` returns and `tools/call` enforces.
pub fn tool_definitions() -> Vec<Value> {
    let no_args = || schema(json!({}), &[]);
    vec![
        tool(
            "ide_status",
            "Full live status: document, settings, program summary, diagnostics counts, last preview, transport and limits.",
            no_args(),
        ),
        tool(
            "list_examples",
            "List openable examples: embedded PrismScript examples, examples/*.pf on disk, with kind and name for open_example.",
            no_args(),
        ),
        tool(
            "list_generators",
            "List the 100 generator examples with categories and counts. Optional category filter.",
            schema(
                json!({
                    "category": {"type": "string", "description": "Only this category"}
                }),
                &[],
            ),
        ),
        tool(
            "list_palettes",
            "List the 50 built-in palettes (id, name, hex stops) for set_palette.",
            no_args(),
        ),
        tool(
            "list_profiles",
            "List creative profiles for set_profile.",
            no_args(),
        ),
        tool(
            "open_example",
            "Open an embedded example by name (warp, nebula, animation, ...), a generator example by id (obsidian-gold, ...), or examples/<name>.pf on disk. Replaces the current document, clears param overrides.",
            schema(
                json!({
                    "name": {"type": "string"}
                }),
                &["name"],
            ),
        ),
        tool(
            "open_file",
            "Open a .pf file inside the allowed roots as the current document.",
            schema(
                json!({
                    "path": {"type": "string"}
                }),
                &["path"],
            ),
        ),
        tool(
            "new_scene",
            "Start a fresh untitled scene from the starter template.",
            no_args(),
        ),
        tool(
            "get_source",
            "Return the current document source plus title/path/origin/dirty/revision.",
            no_args(),
        ),
        tool(
            "set_source",
            "Replace the whole document source. Returns fresh diagnostics counts; broken source is kept (last-good preview retained) so get_diagnostics can explain it.",
            schema(
                json!({
                    "source": {"type": "string"}
                }),
                &["source"],
            ),
        ),
        tool(
            "apply_patch",
            "Exact find/replace in the source. Errors when find is absent or matches more than once (pass occurrence to pick one, 0-based).",
            schema(
                json!({
                    "find": {"type": "string"},
                    "replace": {"type": "string"},
                    "occurrence": {"type": "integer", "minimum": 0}
                }),
                &["find", "replace"],
            ),
        ),
        tool(
            "insert_text",
            "Insert text at a byte offset, or at 1-based line + 0-based column. Must land on a char boundary.",
            schema(
                json!({
                    "text": {"type": "string"},
                    "offset": {"type": "integer", "minimum": 0},
                    "line": {"type": "integer", "minimum": 1},
                    "column": {"type": "integer", "minimum": 0}
                }),
                &["text"],
            ),
        ),
        tool(
            "save_file",
            "Save the document. With path: save-as inside the allowed roots (adopts the path). Without: save to the document's current path.",
            schema(
                json!({
                    "path": {"type": "string"}
                }),
                &[],
            ),
        ),
        tool(
            "list_params",
            "Reflected scene parameters (name, type, default, range) merged with current overrides.",
            no_args(),
        ),
        tool(
            "set_param",
            "Set one parameter override (number, bool or string; clamped to the declared range like the IDE sliders). value null clears the override.",
            schema(
                json!({
                    "name": {"type": "string"},
                    "value": {"description": "number | boolean | string | null (clear)"}
                }),
                &["name"],
            ),
        ),
        tool(
            "set_seed",
            "Override the scene seed for renders/exports. seed null clears back to the scene's declared seed.",
            schema(
                json!({
                    "seed": {"type": ["integer", "null"], "minimum": 0}
                }),
                &[],
            ),
        ),
        tool(
            "set_palette",
            "Override the palette: a built-in palette id or custom \"#111111,#222222,...\" stops. Replaces the scene's main palette (else first declared). palette null clears.",
            schema(
                json!({
                    "palette": {"type": ["string", "null"]}
                }),
                &[],
            ),
        ),
        tool(
            "set_profile",
            "Apply a creative profile grade (bloom + exposure/contrast/saturation/vignette) after rendering. profile null clears.",
            schema(
                json!({
                    "profile": {"type": ["string", "null"]}
                }),
                &[],
            ),
        ),
        tool(
            "set_grade",
            "Apply the gallery grade after rendering: exposure (-2..2), contrast (0.4..1.8), saturation (0..2), vignette (0..0.8), bloom (0..0.8), tone (neutral|reinhard|aces|none), quality (preview|standard|high|ultra) and samples (1..16, CPU supersampling at frame 0). Partial updates merge over the current grade (gallery defaults first); values clamp to the IDE slider ranges. Overrides a set profile field by field. clear:true (or grade:null) removes the grade pass.",
            schema(
                json!({
                    "exposure": {"type": "number"},
                    "contrast": {"type": "number"},
                    "saturation": {"type": "number"},
                    "vignette": {"type": "number"},
                    "bloom": {"type": "number"},
                    "tone": {"type": "string", "enum": ["neutral", "reinhard", "aces", "none"]},
                    "quality": {"type": "string", "enum": ["preview", "standard", "high", "ultra"]},
                    "samples": {"type": "integer", "minimum": 1, "maximum": 16},
                    "grade": {"type": ["object", "null"]},
                    "clear": {"type": "boolean"}
                }),
                &[],
            ),
        ),
        tool(
            "set_resolution",
            "Set the default preview/export resolution. width+height, or clear:true to return to scene/preview defaults.",
            schema(
                json!({
                    "width": {"type": "integer", "minimum": 1},
                    "height": {"type": "integer", "minimum": 1},
                    "clear": {"type": "boolean"}
                }),
                &[],
            ),
        ),
        tool(
            "set_backend",
            "Select render backend: cpu, gpu, jit or auto. Reports honest availability for this build.",
            schema(
                json!({
                    "backend": {"type": "string", "enum": ["cpu", "gpu", "jit", "auto"]}
                }),
                &["backend"],
            ),
        ),
        tool(
            "render_preview",
            "Compile and render the current document, returning a PNG image content block plus timings, frame hash, luminance stddev and diagnostics. Defaults: set_resolution size or 640x360, current animation frame.",
            schema(
                json!({
                    "width": {"type": "integer", "minimum": 1},
                    "height": {"type": "integer", "minimum": 1},
                    "frame": {"type": "integer", "minimum": 0}
                }),
                &[],
            ),
        ),
        tool(
            "get_diagnostics",
            "Compiler diagnostics (code, message, 0-based line/column, span, quick fix), lint notes and compile error for the current source.",
            no_args(),
        ),
        tool(
            "inspect_ir",
            "Compile the current document and return real IR data for the IR & Bytecode / Profile panels: optimized register IR text (content block), typed HIR streams with CFG blocks and register types, verifier verdict, program inspect text, instruction/register/bytecode counts and the optimizer report. opt_level 0-3, default 2 (the IDE panel level).",
            schema(
                json!({
                    "opt_level": {"type": "integer", "minimum": 0, "maximum": 3}
                }),
                &[],
            ),
        ),
        tool(
            "optimize_report",
            "Per-pass optimizer statistics (name, before, after, changed) plus HIR summary/verifier. With opt_level: that level only. Without: all levels O0, O1, O2, O3, each from a fresh compile of the current document.",
            schema(
                json!({
                    "opt_level": {"type": "integer", "minimum": 0, "maximum": 3}
                }),
                &[],
            ),
        ),
        tool(
            "bytecode_info",
            "Encode the optimized program as .pfc bytecode and report its real structure: byte size, v4 header (features, target, compiler/language versions, payload), section table (id, name, offset, bytes), typed constant table, string table, opcode and builtin histograms, and disassembly text. format v4 (default) or v3; opt_level 0-3, default 2.",
            schema(
                json!({
                    "opt_level": {"type": "integer", "minimum": 0, "maximum": 3},
                    "format": {"type": "string", "enum": ["v3", "v4"]}
                }),
                &[],
            ),
        ),
        tool(
            "format_source",
            "Format the document with the PrismScript formatter. Source unchanged on format error.",
            no_args(),
        ),
        tool(
            "export_image",
            "Render and write an image file inside the allowed roots at a custom size. format: png|jpg|webp|tiff|bmp (default from extension, else png). Defaults: set_resolution size or the scene's declared resolution.",
            schema(
                json!({
                    "path": {"type": "string"},
                    "format": {"type": "string"},
                    "width": {"type": "integer", "minimum": 1},
                    "height": {"type": "integer", "minimum": 1},
                    "quality": {"type": "integer", "minimum": 1, "maximum": 100},
                    "overwrite": {"type": "boolean", "default": true}
                }),
                &["path"],
            ),
        ),
        tool(
            "export_sequence",
            "Render an animation frame sequence. pattern like frames/frame-{frame:04}.png (or dir + prefix), frames/fps/width/height optional; defaults from the scene's animation declaration.",
            schema(
                json!({
                    "pattern": {"type": "string"},
                    "dir": {"type": "string"},
                    "prefix": {"type": "string"},
                    "frames": {"type": "integer", "minimum": 1},
                    "fps": {"type": "number", "exclusiveMinimum": 0},
                    "width": {"type": "integer", "minimum": 1},
                    "height": {"type": "integer", "minimum": 1},
                    "format": {"type": "string"},
                    "overwrite": {"type": "boolean", "default": true}
                }),
                &[],
            ),
        ),
        tool(
            "animation_seek",
            "Seek the animation playhead by frame number or fraction (0..1 of declared frames). Pauses playback.",
            schema(
                json!({
                    "frame": {"type": "integer", "minimum": 0},
                    "fraction": {"type": "number", "minimum": 0, "maximum": 1}
                }),
                &[],
            ),
        ),
        tool(
            "animation_play",
            "Set playing state. In the live IDE window playback advances frames; headless it records state and render_preview uses the current frame.",
            no_args(),
        ),
        tool(
            "animation_pause",
            "Pause playback at the current frame.",
            no_args(),
        ),
        tool(
            "list_commands",
            "List IDE commands runnable via run_command, marking ones that need the IDE window.",
            no_args(),
        ),
        tool(
            "run_command",
            "Run an IDE command by id (render, format, export-png, play, example-warp, ...). Dialog/UI-only commands return an honest error headless.",
            schema(
                json!({
                    "id": {"type": "string"}
                }),
                &["id"],
            ),
        ),
        tool(
            "screenshot_ide",
            "Screenshot the IDE window. Not available through MCP: the window is rendered by Rune tooling (prismforge-ide --snap out.png --scene script). Returns that guidance as an error; use render_preview for the scene image.",
            no_args(),
        ),
    ]
}

pub fn tool_names() -> Vec<String> {
    tool_definitions()
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
        .collect()
}

/// IDE commands exposed to MCP. `requires_ide` commands exist in
/// the window (dialogs, overlays) and error honestly headless.
const COMMANDS: &[(&str, &str, bool)] = &[
    ("render", "Compile & Render Preview", false),
    ("new", "New Scene", false),
    ("open", "Open File… (IDE dialog; use open_file tool)", true),
    (
        "save",
        "Save (to current path; use save_file tool for save-as)",
        false,
    ),
    ("save-as", "Save As… (IDE dialog; use save_file tool)", true),
    ("format", "Format Document", false),
    ("find", "Find & Replace (IDE overlay)", true),
    ("generators", "Go to Generator Browser", false),
    ("script", "Go to Script Workspace", false),
    ("problems", "Show Problems Panel", false),
    ("ir", "Show IR & Bytecode Panel", false),
    ("profile", "Show Profile Panel", false),
    ("export-panel", "Show Export Panel", false),
    (
        "export-png",
        "Export Image Now (scene export path or output/prismforge.png)",
        false,
    ),
    (
        "export-sequence",
        "Export Animation Sequence (scene pattern or frames/frame-{frame:04}.png)",
        false,
    ),
    ("play", "Play / Pause Animation", false),
    ("settings", "Settings… (IDE overlay)", true),
    ("example-warp", "Open Example: Warped Marble", false),
    ("example-animation", "Open Example: Animation", false),
    ("example-nebula", "Open Example: Nebula", false),
    ("mcp-start", "Start MCP HTTP Server (IDE window only)", true),
    ("mcp-stop", "Stop MCP HTTP Server (IDE window only)", true),
];

const PROFILES: &[&str] = &[
    "luxury",
    "cinematic",
    "minimalist",
    "corporate",
    "futuristic",
    "nature",
    "editorial",
    "elegant",
    "pastel",
    "vibrant",
    "dark-premium",
    "high-key",
    "low-key",
    "scientific",
    "abstract-math",
    "product-display",
    "organic",
    "experimental",
];

// ---------------------------------------------------------------------------
// Tool implementations
// ---------------------------------------------------------------------------

impl ControlHandle {
    fn diagnostics_json(&self) -> Value {
        self.ensure_fresh();
        let core = self.lock();
        json!({
            "title": core.title,
            "revision": core.revision,
            "compile_error": core.compile_error,
            "diagnostics": core.diagnostics.iter().map(|d| d.to_json()).collect::<Vec<_>>(),
            "lint": core.lint,
            "errors": core.diagnostics.iter().filter(|d| d.severity == 1).count(),
            "warnings": core.diagnostics.iter().filter(|d| d.severity != 1).count(),
        })
    }

    fn params_json(&self) -> Value {
        self.ensure_fresh();
        let core = self.lock();
        json!({
            "params_known": core.params_known,
            "compile_error": core.compile_error,
            "params": core.reflected_params.iter().map(|p| json!({
                "name": p.name,
                "type": p.ty,
                "public": p.public,
                "default": p.default,
                "min": p.min,
                "max": p.max,
                "override": core.overrides.get(&p.name),
                "value": core.overrides.get(&p.name).cloned().unwrap_or_else(|| p.default.clone()),
            })).collect::<Vec<_>>(),
            "overrides": core.overrides,
        })
    }

    fn document_json(&self, include_source: bool) -> Value {
        let snap = self.snapshot();
        let mut value = json!({
            "title": snap.title,
            "path": snap.path.as_ref().map(|p| p.display().to_string()),
            "origin": snap.origin,
            "dirty": snap.dirty,
            "revision": snap.revision,
            "source_bytes": snap.source.len(),
            "lines": snap.source.lines().count(),
        });
        if include_source {
            value["source"] = json!(snap.source);
        }
        value
    }

    fn open_example_impl(&self, name: &str) -> ToolResult {
        let wanted = name.trim().trim_end_matches(".pf");
        if wanted.is_empty() {
            return Err("example name must not be empty".to_string());
        }
        // Disk examples/<name>.pf wins over the embedded copy,
        // matching the IDE browser.
        let snap = self.snapshot();
        let disk = format!("examples/{wanted}.pf");
        if let Ok(path) = guard_path(&snap.roots, &disk) {
            if path.is_file() {
                let source = std::fs::read_to_string(&path)
                    .map_err(|e| format!("reading {}: {e}", path.display()))?;
                check_source_size(&source)?;
                self.open_document(
                    format!("{wanted}.pf"),
                    Some(path),
                    format!("example:{wanted}"),
                    source,
                    &format!("opened example {wanted}.pf"),
                );
                return Ok(self.opened_json());
            }
        }
        if let Some((_, source)) = EMBEDDED_EXAMPLES.iter().find(|(n, _)| *n == wanted) {
            self.open_document(
                format!("{wanted}.pf"),
                None,
                format!("example:{wanted}"),
                source.to_string(),
                &format!("opened example {wanted}.pf"),
            );
            return Ok(self.opened_json());
        }
        if let Ok(design) = find_design(wanted) {
            let id = design.info.id.clone();
            self.open_document(
                format!("{id}.pf"),
                None,
                format!("generator:{id}"),
                design.source_text,
                &format!("opened generator {id}"),
            );
            return Ok(self.opened_json());
        }
        let examples: Vec<&str> = EMBEDDED_EXAMPLES.iter().map(|(n, _)| *n).collect();
        Err(format!(
            "unknown example '{name}'. Embedded examples: {}. \
             Generator ids: see list_generators. Disk: examples/<name>.pf",
            examples.join(", ")
        ))
    }

    fn opened_json(&self) -> Value {
        self.ensure_fresh();
        let mut value = self.document_json(false);
        let core = self.lock();
        value["program"] = json!(core.program.as_ref().map(|p| p.to_json()));
        value["compile_error"] = json!(core.compile_error);
        value["diagnostics"] = json!({
            "errors": core.diagnostics.iter().filter(|d| d.severity == 1).count(),
            "warnings": core.diagnostics.iter().filter(|d| d.severity != 1).count(),
        });
        value["params"] = json!(
            core.reflected_params
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        );
        structured(value)
    }

    fn export_image_impl(
        &self,
        raw_path: &str,
        format_spec: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        quality: Option<u32>,
        overwrite: bool,
    ) -> ToolResult {
        let snap = self.snapshot();
        let path = guard_path(&snap.roots, raw_path)?;
        if path.is_dir() {
            return Err(format!("export path {} is a directory", path.display()));
        }
        let format = match &format_spec {
            Some(spec) => ImageFormat::parse(spec).map_err(|e| format!("{e:#}"))?,
            None => path
                .extension()
                .and_then(|ext| ext.to_str())
                .and_then(|ext| ImageFormat::parse(ext).ok())
                .unwrap_or(ImageFormat::Png),
        };
        // Default size: explicit > set_resolution > scene declared.
        let (mut w, mut h) = (width, height);
        if w.is_none() || h.is_none() {
            let fallback = match snap.resolution {
                Some(size) => size,
                None => {
                    self.ensure_fresh();
                    let core = self.lock();
                    core.program
                        .as_ref()
                        .map(|p| (p.width, p.height))
                        .unwrap_or((1280, 720))
                }
            };
            w = w.or(Some(fallback.0));
            h = h.or(Some(fallback.1));
        }
        let (w, h) = (w.unwrap_or(1280), h.unwrap_or(720));
        check_dimensions(w, h)?;
        let quality = quality.unwrap_or(90).clamp(1, 100) as u8;
        let rendered = render_snapshot(&snap, w, h, snap.frame)?;
        let bytes = save_image(&rendered.fb, &path, format, quality, overwrite)
            .map_err(|e| format!("export failed: {e:#}"))?;
        self.record_render(&snap, &rendered, snap.frame);
        Ok(structured(json!({
            "path": path.display().to_string(),
            "format": format.extension(),
            "width": rendered.fb.width,
            "height": rendered.fb.height,
            "bytes": bytes,
            "frame": snap.frame,
            "backend_used": rendered.backend_used,
            "compile_ms": rendered.compile_ms,
            "render_ms": rendered.render_ms,
            "frame_hash": script::framebuffer_hash(&rendered.fb),
            "palette_applied": rendered.palette_applied,
        })))
    }

    fn export_sequence_impl(&self, args: &Value) -> ToolResult {
        let snap = self.snapshot();
        self.ensure_fresh();
        let (declared_frames, declared_fps, declared_pattern, declared_size) = {
            let core = self.lock();
            match &core.program {
                Some(p) => (
                    p.animation.map(|(_, f)| f),
                    p.animation.map(|(fps, _)| fps),
                    p.export_sequence.clone(),
                    (p.width, p.height),
                ),
                None => (None, None, None, (1280, 720)),
            }
        };
        let pattern = match opt_str(args, "pattern")? {
            Some(pattern) => pattern,
            None => match (opt_str(args, "dir")?, opt_str(args, "prefix")?) {
                (Some(dir), prefix) => format!(
                    "{}/{}-{{frame:04}}.png",
                    dir.trim_end_matches('/'),
                    prefix.unwrap_or_else(|| "frame".to_string())
                ),
                (None, _) => {
                    declared_pattern.unwrap_or_else(|| "frames/frame-{frame:04}.png".to_string())
                }
            },
        };
        script::validate_sequence_pattern(&pattern)
            .map_err(|e| format!("invalid sequence pattern: {e:#}"))?;
        let frames = opt_u32(args, "frames")?.or(declared_frames).unwrap_or(1);
        if frames == 0 || frames > MAX_SEQUENCE_FRAMES {
            return Err(format!(
                "frames must be between 1 and {MAX_SEQUENCE_FRAMES} (got {frames})"
            ));
        }
        let fps = opt_f64(args, "fps")?.map(|f| f as f32).or(declared_fps);
        if let Some(fps) = fps {
            if !(fps > 0.0 && fps <= 240.0) {
                return Err(format!("fps must be in (0, 240] (got {fps})"));
            }
        }
        let fallback = snap.resolution.unwrap_or(declared_size);
        let width = opt_u32(args, "width")?.unwrap_or(fallback.0);
        let height = opt_u32(args, "height")?.unwrap_or(fallback.1);
        check_dimensions(width, height)?;
        let format = match opt_str(args, "format")? {
            Some(spec) => ImageFormat::parse(&spec).map_err(|e| format!("{e:#}"))?,
            None => ImageFormat::Png,
        };
        let overwrite = opt_bool(args, "overwrite")?.unwrap_or(true);
        // Guard every target path before writing anything.
        let mut paths = Vec::with_capacity(frames as usize);
        for frame in 0..frames {
            let raw = script::format_sequence_path(&pattern, frame);
            paths.push(guard_path(&snap.roots, &raw)?);
        }
        // Compile once; an fps override rewrites the animation spec
        // so frame time = frame / fps exactly, like the scene.
        let started = Instant::now();
        let (mut program, palette_applied) = compile_snapshot(&snap)?;
        if let Some(fps) = fps {
            program.animation = Some(script::AnimationSpec { fps, frames });
        }
        let compile_ms = started.elapsed().as_secs_f64() * 1000.0;
        let render_started = Instant::now();
        let mut written = Vec::new();
        for (frame, path) in paths.iter().enumerate() {
            let (mut fb, _backend) =
                render_program(&program, snap.backend, width, height, frame as u32)?;
            apply_grade_pass(&snap, &mut fb)?;
            let bytes = save_image(&fb, path, format, 90, overwrite)
                .map_err(|e| format!("export frame {frame} failed: {e:#}"))?;
            written.push(json!({
                "frame": frame,
                "path": path.display().to_string(),
                "bytes": bytes,
            }));
        }
        let render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
        self.mutate(&format!("exported {frames} frame(s) to {pattern}"), |_| {});
        Ok(structured(json!({
            "pattern": pattern,
            "frames_written": written.len(),
            "fps": fps,
            "width": width,
            "height": height,
            "format": format.extension(),
            "compile_ms": compile_ms,
            "render_ms": render_ms,
            "palette_applied": palette_applied,
            "files": written,
        })))
    }

    fn run_command_impl(&self, id: &str) -> ToolResult {
        let Some((_, title, requires_ide)) = COMMANDS.iter().find(|(c, _, _)| *c == id) else {
            let known: Vec<&str> = COMMANDS.iter().map(|(c, _, _)| *c).collect();
            return Err(format!(
                "unknown command '{id}'. Known: {}",
                known.join(", ")
            ));
        };
        if *requires_ide {
            return Err(format!(
                "command '{id}' ({title}) needs the live IDE window and cannot run \
                 through MCP; use the dedicated tool instead where one exists \
                 (open_file, save_file)"
            ));
        }
        match id {
            "render" => self.call_tool("render_preview", &json!({})),
            "new" => self.call_tool("new_scene", &json!({})),
            "format" => self.call_tool("format_source", &json!({})),
            "save" => self.call_tool("save_file", &json!({})),
            "generators" | "script" => {
                let workspace = if id == "generators" {
                    "generators"
                } else {
                    "script"
                };
                self.mutate(&format!("workspace: {workspace}"), |core| {
                    core.workspace = workspace.to_string();
                });
                Ok(structured(json!({"command": id, "workspace": workspace})))
            }
            "problems" | "ir" | "profile" | "export-panel" => {
                let tab = match id {
                    "problems" => "problems",
                    "ir" => "ir",
                    "profile" => "profile",
                    _ => "export",
                };
                self.mutate(&format!("panel: {tab}"), |core| {
                    core.bottom_tab = tab.to_string();
                });
                Ok(structured(json!({"command": id, "bottom_tab": tab})))
            }
            "export-png" => {
                self.ensure_fresh();
                let declared = {
                    let core = self.lock();
                    core.program.as_ref().and_then(|p| p.export.clone())
                };
                let path = declared.unwrap_or_else(|| "output/prismforge.png".to_string());
                self.export_image_impl(&path, None, None, None, None, true)
            }
            "export-sequence" => self.export_sequence_impl(&json!({})),
            "play" => {
                let playing = self.mutate("toggled playback", |core| {
                    core.playing = !core.playing;
                    core.playing
                });
                let snap = self.snapshot();
                Ok(structured(json!({
                    "command": id,
                    "playing": playing,
                    "frame": snap.frame,
                })))
            }
            "example-warp" => self.open_example_impl("warp"),
            "example-animation" => self.open_example_impl("animation"),
            "example-nebula" => self.open_example_impl("nebula"),
            _ => Err(format!("command '{id}' is not implemented")),
        }
    }
}

// ---------------------------------------------------------------------------
// IR / optimizer / bytecode inspection (inspect_ir, optimize_report,
// bytecode_info). These compile the current snapshot outside the lock
// exactly like render_preview, and mirror the Rune IDE panels: IR and
// bytecode counts come from the O2-optimized program, inspect text
// from the unoptimized program (src/ide_rune/mod.rs run_render_job).
// ---------------------------------------------------------------------------

/// `opt_level` argument: absent -> `default`, present must be 0..=3.
fn opt_level_arg(args: &Value, default: u8) -> std::result::Result<u8, String> {
    match opt_u64(args, "opt_level")? {
        None => Ok(default),
        Some(level) if level <= 3 => Ok(level as u8),
        Some(level) => Err(format!("opt_level must be 0..=3 (got {level})")),
    }
}

fn optimize_report_json(report: &script::OptimizeReport) -> Value {
    json!({
        "level": report.level,
        "before": report.before,
        "after": report.after,
        "removed": report.before.saturating_sub(report.after),
        "passes": report.passes.iter().map(|pass| json!({
            "name": pass.name,
            "before": pass.before,
            "after": pass.after,
            "changed": pass.changed,
        })).collect::<Vec<_>>(),
        "hir_summary": report.hir_summary,
        "hir_verify": report.hir_verify,
        "text": report.to_text(),
    })
}

fn hir_stream_json(kind: &str, stream: &crate::compiler::hir::HirStream) -> Value {
    json!({
        "name": stream.name,
        "kind": kind,
        "instructions": stream.instructions,
        "registers": stream.registers,
        "blocks": stream.cfg.blocks.iter().map(|block| json!({
            "id": block.id,
            "start": block.start,
            "end": block.end,
            "successors": block.successors,
            "predecessors": block.predecessors,
        })).collect::<Vec<_>>(),
        "values": stream.values.iter().map(|value| json!({
            "register": value.register,
            "type": value.ty.name(),
            "def": value.def,
        })).collect::<Vec<_>>(),
    })
}

/// Panel-ready HIR/CFG text: summary, verifier verdict, then one
/// section per stream with its CFG blocks and typed registers.
fn hir_text(
    hir: &crate::compiler::hir::HirProgram,
    verify: &crate::compiler::VerifyReport,
) -> String {
    let mut out = format!("{}\n{}\n", hir.summary(), verify.summary());
    for error in &verify.errors {
        out.push_str(&format!("  error: {error}\n"));
    }
    let streams = hir
        .layers
        .iter()
        .map(|stream| ("layer", stream))
        .chain(hir.textures.iter().map(|stream| ("texture", stream)));
    for (kind, stream) in streams {
        out.push_str(&format!(
            "\n{kind} {}: {} instructions, {} registers, {} cfg block(s)\n",
            stream.name,
            stream.instructions,
            stream.registers,
            stream.cfg.blocks.len()
        ));
        for block in &stream.cfg.blocks {
            let successors = block
                .successors
                .iter()
                .map(|id| format!("bb{id}"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "  bb{} [{}..{}) -> {}\n",
                block.id,
                block.start,
                block.end,
                if successors.is_empty() {
                    "exit".to_string()
                } else {
                    successors
                }
            ));
        }
        for value in &stream.values {
            let def = value
                .def
                .map(|index| format!("def @{index}"))
                .unwrap_or_else(|| "no def".to_string());
            out.push_str(&format!(
                "  r{}: {} ({def})\n",
                value.register,
                value.ty.name()
            ));
        }
    }
    out
}

/// Stable .pfc opcode id + name for one instruction
/// (docs/bytecode-specification.md, never reused).
fn opcode_of(instr: script::Instr) -> (u8, &'static str) {
    use script::Instr::*;
    match instr {
        ConstFloat(..) => (1, "ConstFloat"),
        ConstColor(..) => (2, "ConstColor"),
        LoadUv(_) => (3, "LoadUv"),
        LoadCenteredUv(_) => (4, "LoadCenteredUv"),
        Move(..) => (5, "Move"),
        Neg(..) => (6, "Neg"),
        Add(..) => (7, "Add"),
        Sub(..) => (8, "Sub"),
        Mul(..) => (9, "Mul"),
        Div(..) => (10, "Div"),
        Mod(..) => (11, "Mod"),
        Member(..) => (12, "Member"),
        CallBuiltin(..) => (14, "CallBuiltin"),
        StoreColor(_) => (15, "StoreColor"),
        LoadSeed(_) => (16, "LoadSeed"),
        Not(..) => (17, "Not"),
        Cmp(..) => (18, "Cmp"),
        And(..) => (19, "And"),
        Or(..) => (20, "Or"),
        PaletteSample(..) => (21, "PaletteSample"),
        SampleField(..) => (22, "SampleField"),
        Jump(_) => (23, "Jump"),
        JumpIfFalse(..) => (24, "JumpIfFalse"),
        StoreAlpha(_) => (25, "StoreAlpha"),
        StoreOutput(..) => (26, "StoreOutput"),
        LoadSurfacePos(_) => (27, "LoadSurfacePos"),
        LoadSurfaceNormal(_) => (28, "LoadSurfaceNormal"),
        LoadTime(..) => (29, "LoadTime"),
        SampleTexture(..) => (30, "SampleTexture"),
        SampleTarget(..) => (31, "SampleTarget"),
        Splat(..) => (32, "Splat"),
        SampleNamedField(..) => (33, "SampleNamedField"),
    }
}

/// Every instruction stream the bytecode encoder writes: layers,
/// density fields and material texture programs.
fn program_instrs(program: &Program) -> Vec<script::Instr> {
    let mut instrs: Vec<script::Instr> = Vec::new();
    for layer in &program.layers {
        instrs.extend_from_slice(&layer.instrs);
    }
    for field in &program.fields {
        instrs.extend_from_slice(&field.instrs);
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                instrs.extend_from_slice(&texture.instrs);
            }
        }
    }
    instrs
}

fn section_name(id: u32) -> &'static str {
    match id {
        1 => "meta",
        2 => "constants",
        3 => "strings",
        4 => "palettes",
        5 => "params",
        6 => "effects",
        7 => "metadata",
        8 => "resources",
        9 => "scene3d",
        10 => "layers",
        11 => "functions",
        12 => "modules",
        13 => "debug",
        14 => "limits",
        15 => "animation",
        16 => "textures",
        17 => "render targets",
        18 => "pass info",
        19 => "fields",
        _ => "unknown",
    }
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64(bytes: &[u8], at: usize) -> Option<u64> {
    bytes.get(at..at + 8).map(|slice| {
        u64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ])
    })
}

fn read_f32(bytes: &[u8], at: usize) -> Option<f32> {
    read_u32(bytes, at).map(f32::from_bits)
}

/// One parsed v4 section: (id, offset of its header, body range).
struct BytecodeSection {
    id: u32,
    offset: usize,
    body_start: usize,
    body_len: usize,
}

/// Parse the v4 header + section table of bytes our own encoder
/// produced. Bounds-checked throughout; malformed input is an
/// error string, never a panic.
fn parse_bytecode_v4(bytes: &[u8]) -> std::result::Result<(Value, Vec<BytecodeSection>), String> {
    if bytes.len() < 64 || &bytes[..4] != b"PFBC" {
        return Err("encoded bytecode is not a .pfc v4 file".to_string());
    }
    let version = read_u16(bytes, 4).unwrap_or(0);
    let header_bytes = read_u16(bytes, 6).unwrap_or(0);
    if version != script::BYTECODE_V4 || header_bytes != 32 {
        return Err(format!(
            "encoded bytecode header is v{version}/{header_bytes} bytes, expected v4/32"
        ));
    }
    let features = read_u32(bytes, 8).unwrap_or(0);
    let feature_names: Vec<&str> = [
        (script::FEATURE_ANIMATION, "animation"),
        (script::FEATURE_TEXTURES, "textures"),
        (script::FEATURE_RENDER_GRAPH, "render_graph"),
        (script::FEATURE_GEOMETRY, "geometry"),
        (script::FEATURE_FIELDS, "fields"),
    ]
    .iter()
    .filter(|(bit, _)| features & bit != 0)
    .map(|(_, name)| *name)
    .collect();
    let payload_bytes = read_u64(bytes, 24).unwrap_or(0);
    let payload_end = 32usize
        .checked_add(payload_bytes as usize)
        .filter(|end| end.checked_add(32) == Some(bytes.len()))
        .ok_or_else(|| "encoded bytecode payload length does not match its size".to_string())?;
    let mut sections = Vec::new();
    let mut pos = 32usize;
    while pos < payload_end {
        if pos + 8 > payload_end {
            return Err("truncated bytecode section header".to_string());
        }
        let id = read_u32(bytes, pos).unwrap_or(0);
        let body_len = read_u32(bytes, pos + 4).unwrap_or(0) as usize;
        let body_start = pos + 8;
        if body_len > payload_end - body_start {
            return Err(format!("bytecode section {id} runs past the payload"));
        }
        sections.push(BytecodeSection {
            id,
            offset: pos,
            body_start,
            body_len,
        });
        pos = body_start + body_len;
    }
    let header = json!({
        "magic": "PFBC",
        "version": version,
        "header_bytes": header_bytes,
        "features": features,
        "feature_names": feature_names,
        "target_requirements": read_u32(bytes, 12).unwrap_or(0),
        "compiler_version": read_u32(bytes, 16).unwrap_or(0),
        "language_version": read_u32(bytes, 20).unwrap_or(0),
        "payload_bytes": payload_bytes,
        "checksum": "blake3 (32-byte trailer)",
    });
    Ok((header, sections))
}

/// Typed constant table (v4 section 2). Values are capped for the
/// wire; `count` and `truncated` always tell the whole truth.
fn constants_json(bytes: &[u8], section: &BytecodeSection) -> Value {
    const MAX_VALUES: usize = 256;
    let body = &bytes[section.body_start..section.body_start + section.body_len];
    let count = read_u32(body, 0).unwrap_or(0) as usize;
    let mut values: Vec<Value> = Vec::new();
    let mut floats = 0usize;
    let mut colors = 0usize;
    let mut pos = 4usize;
    for index in 0..count {
        match body.get(pos) {
            Some(1) => {
                let value = read_f32(body, pos + 1).unwrap_or(f32::NAN);
                floats += 1;
                if values.len() < MAX_VALUES {
                    values.push(json!({"index": index, "type": "float", "value": value}));
                }
                pos += 5;
            }
            Some(2) => {
                let rgb = [
                    read_f32(body, pos + 1).unwrap_or(f32::NAN),
                    read_f32(body, pos + 5).unwrap_or(f32::NAN),
                    read_f32(body, pos + 9).unwrap_or(f32::NAN),
                ];
                colors += 1;
                if values.len() < MAX_VALUES {
                    values.push(json!({"index": index, "type": "color", "value": rgb}));
                }
                pos += 13;
            }
            _ => break,
        }
    }
    json!({
        "count": count,
        "floats": floats,
        "colors": colors,
        "values": values,
        "truncated": count > values.len(),
    })
}

/// String table (v4 section 3), values capped like constants.
fn strings_json(bytes: &[u8], section: &BytecodeSection) -> Value {
    const MAX_VALUES: usize = 128;
    let body = &bytes[section.body_start..section.body_start + section.body_len];
    let count = read_u32(body, 0).unwrap_or(0) as usize;
    let mut values: Vec<Value> = Vec::new();
    let mut total_bytes = 0usize;
    let mut pos = 4usize;
    for index in 0..count {
        let Some(len) = read_u32(body, pos).map(|len| len as usize) else {
            break;
        };
        let Some(slice) = body.get(pos + 4..pos + 4 + len) else {
            break;
        };
        total_bytes += len;
        if values.len() < MAX_VALUES {
            values.push(json!({
                "index": index,
                "value": String::from_utf8_lossy(slice),
            }));
        }
        pos += 4 + len;
    }
    json!({
        "count": count,
        "total_bytes": total_bytes,
        "values": values,
        "truncated": count > values.len(),
    })
}

impl ControlHandle {
    /// Compile the snapshot for an inspection tool, surfacing
    /// diagnostics alongside a compile failure like render_preview.
    fn compile_for_inspect(&self) -> std::result::Result<(Snapshot, Program), String> {
        let snap = self.snapshot();
        let (program, _palette_applied) = compile_snapshot(&snap).map_err(|error| {
            let diagnostics = self.diagnostics_json();
            format!(
                "{error}\ndiagnostics: {}",
                serde_json::to_string_pretty(&diagnostics).unwrap_or_default()
            )
        })?;
        Ok((snap, program))
    }

    fn inspect_ir_impl(&self, args: &Value) -> ToolResult {
        let level = opt_level_arg(args, 2)?;
        let (snap, program) = self.compile_for_inspect()?;
        let inspect_text = script::inspect(&program);
        let mut optimized = program.clone();
        let report = script::optimize_with_report(&mut optimized, level);
        let ir_text = script::print_ir(&optimized);
        let hir = crate::compiler::hir::lower(&optimized);
        let verify = crate::compiler::hir::verify(&optimized);
        let bytecode_bytes = script::encode_checked(&optimized)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        let streams: Vec<Value> = hir
            .layers
            .iter()
            .map(|stream| hir_stream_json("layer", stream))
            .chain(
                hir.textures
                    .iter()
                    .map(|stream| hir_stream_json("texture", stream)),
            )
            .collect();
        let value = json!({
            "title": snap.title,
            "revision": snap.revision,
            "opt_level": level,
            "program": {
                "name": program.name,
                "width": program.width,
                "height": program.height,
                "seed": program.seed,
            },
            "instructions": script::instruction_count(&optimized),
            "registers": script::max_registers(&optimized),
            "bytecode_bytes": bytecode_bytes,
            "layers": optimized.layers.iter().map(|layer| json!({
                "name": layer.name,
                "blend": layer.blend,
                "opacity": layer.opacity,
                "instructions": layer.instrs.len(),
                "registers": layer.registers,
            })).collect::<Vec<_>>(),
            "ir": ir_text.clone(),
            "ir_text": ir_text,
            "hir": {
                "summary": hir.summary(),
                "verify": verify.summary(),
                "verify_ok": verify.is_ok(),
                "verify_errors": verify.errors,
                "possibly_undefined": verify.possibly_undefined,
                "unreachable_blocks": verify.unreachable_blocks,
                "layer_streams": hir.layers.len(),
                "texture_streams": hir.textures.len(),
                "cfg_blocks": hir.block_count(),
                "typed_values": hir.typed_value_count(),
                "streams": streams,
                "text": hir_text(&hir, &verify),
            },
            "inspect_text": inspect_text,
            "optimize": { "text": report.to_text(), "level": level },
            "optimize_report": optimize_report_json(&report),
        });
        // Text block is the IR itself, like get_source returns the
        // document; structuredContent carries everything.
        Ok(json!({
            "content": [{ "type": "text", "text": value["ir_text"] }],
            "structuredContent": value,
            "isError": false,
        }))
    }

    fn optimize_report_impl(&self, args: &Value) -> ToolResult {
        let levels: Vec<u8> = match opt_u64(args, "opt_level")? {
            Some(_) => vec![opt_level_arg(args, 2)?],
            None => vec![0, 1, 2, 3],
        };
        let (snap, program) = self.compile_for_inspect()?;
        let mut reports: Vec<Value> = Vec::new();
        let mut text = String::new();
        for level in levels {
            let mut optimized = program.clone();
            let report = script::optimize_with_report(&mut optimized, level);
            text.push_str(&report.to_text());
            reports.push(optimize_report_json(&report));
        }
        Ok(structured(json!({
            "title": snap.title,
            "revision": snap.revision,
            "program": program.name,
            "levels": reports,
            "text": text,
        })))
    }

    fn bytecode_info_impl(&self, args: &Value) -> ToolResult {
        let level = opt_level_arg(args, 2)?;
        let format = match opt_str(args, "format")?.as_deref() {
            None | Some("v4") | Some("4") => script::BYTECODE_V4,
            Some("v3") | Some("3") => script::BYTECODE_V3,
            Some(other) => {
                return Err(format!("unknown bytecode format '{other}' (v3|v4)"));
            }
        };
        let (snap, program) = self.compile_for_inspect()?;
        let mut optimized = program.clone();
        let report = script::optimize_with_report(&mut optimized, level);
        let bytes = script::encode_format(&optimized, format)
            .map_err(|error| format!("encoding .pfc v{format}: {error:#}"))?;

        // Opcode + builtin histograms over the encoded program.
        let instrs = program_instrs(&optimized);
        let mut opcode_counts: BTreeMap<u8, (&'static str, usize)> = BTreeMap::new();
        let mut builtin_counts: BTreeMap<u8, usize> = BTreeMap::new();
        for instr in &instrs {
            let (opcode, name) = opcode_of(*instr);
            opcode_counts.entry(opcode).or_insert((name, 0)).1 += 1;
            if let script::Instr::CallBuiltin(_, builtin, _, _) = instr {
                *builtin_counts.entry(*builtin).or_default() += 1;
            }
        }
        let mut opcodes: Vec<Value> = opcode_counts
            .iter()
            .map(|(opcode, (name, count))| json!({"opcode": opcode, "name": name, "count": count}))
            .collect();
        opcodes.sort_by(|a, b| {
            b["count"]
                .as_u64()
                .cmp(&a["count"].as_u64())
                .then_with(|| a["opcode"].as_u64().cmp(&b["opcode"].as_u64()))
        });
        let signatures = script::builtin_signature_table();
        let mut builtins: Vec<Value> = builtin_counts
            .iter()
            .map(|(id, count)| {
                json!({
                    "id": id,
                    "name": signatures.get(*id as usize).map(|sig| sig.name),
                    "count": count,
                })
            })
            .collect();
        builtins.sort_by(|a, b| {
            b["count"]
                .as_u64()
                .cmp(&a["count"].as_u64())
                .then_with(|| a["id"].as_u64().cmp(&b["id"].as_u64()))
        });

        // v4 carries a section table; v3 is a flat legacy layout
        // with no sections/constants/strings tables to report.
        let (header, sections, constants, strings) = if format == script::BYTECODE_V4 {
            let (header, parsed) = parse_bytecode_v4(&bytes)?;
            let sections: Vec<Value> = parsed
                .iter()
                .map(|section| {
                    json!({
                        "id": section.id,
                        "name": section_name(section.id),
                        "offset": section.offset,
                        "bytes": section.body_len,
                    })
                })
                .collect();
            let constants = parsed
                .iter()
                .find(|section| section.id == 2)
                .map(|section| constants_json(&bytes, section));
            let strings = parsed
                .iter()
                .find(|section| section.id == 3)
                .map(|section| strings_json(&bytes, section));
            (header, sections, constants, strings)
        } else {
            (Value::Null, Vec::new(), None, None)
        };

        // Panel-ready text: header, section table, tables, histograms.
        let mut text = format!(
            ".pfc v{format}: {} bytes (optimized -O{level}: {} -> {} instructions)\n",
            bytes.len(),
            report.before,
            report.after
        );
        if format == script::BYTECODE_V4 {
            text.push_str(&format!(
                "header 32 B, payload {} B, blake3 checksum 32 B, features [{}]\n",
                header["payload_bytes"],
                header["feature_names"]
                    .as_array()
                    .map(|names| names
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", "))
                    .unwrap_or_default()
            ));
            text.push_str("\nsections:\n");
            for section in &sections {
                text.push_str(&format!(
                    "  {:>2} {:<15} offset {:>6}  {} B\n",
                    section["id"],
                    section["name"].as_str().unwrap_or(""),
                    section["offset"],
                    section["bytes"]
                ));
            }
        } else {
            text.push_str("legacy flat layout: no section, constant or string tables\n");
        }
        if let Some(constants) = &constants {
            text.push_str(&format!(
                "\nconstants: {} ({} float, {} color)\n",
                constants["count"], constants["floats"], constants["colors"]
            ));
        }
        if let Some(strings) = &strings {
            text.push_str(&format!(
                "strings: {} ({} bytes)\n",
                strings["count"], strings["total_bytes"]
            ));
        }
        text.push_str("\nopcodes:\n");
        for opcode in &opcodes {
            text.push_str(&format!(
                "  {:>2} {:<16} {}\n",
                opcode["opcode"],
                opcode["name"].as_str().unwrap_or(""),
                opcode["count"]
            ));
        }
        if !builtins.is_empty() {
            text.push_str("\nbuiltins:\n");
            for builtin in &builtins {
                text.push_str(&format!(
                    "  {:>3} {:<24} {}\n",
                    builtin["id"],
                    builtin["name"].as_str().unwrap_or("?"),
                    builtin["count"]
                ));
            }
        }

        Ok(structured(json!({
            "title": snap.title,
            "revision": snap.revision,
            "opt_level": level,
            "format": format!("v{format}"),
            "version": format,
            "bytes": bytes.len(),
            "program": program.name,
            "instructions": script::instruction_count(&optimized),
            "instructions_before_optimize": report.before,
            "registers": script::max_registers(&optimized),
            "header": header,
            "sections": sections,
            "constants": constants,
            "strings": strings,
            "opcodes": opcodes,
            "builtins": builtins,
            "disassembly_text": script::disassemble(&optimized),
            "text": text,
        })))
    }
}

impl ControlHandle {
    /// Execute one tool. `Err(message)` becomes an MCP tool error
    /// (`isError: true`); it never panics on bad input.
    pub fn call_tool(&self, name: &str, args: &Value) -> ToolResult {
        let empty = json!({});
        let args = if args.is_object() { args } else { &empty };
        match name {
            "ide_status" => Ok(structured(self.status_json())),
            "list_examples" => {
                let snap = self.snapshot();
                let mut examples: Vec<Value> = Vec::new();
                let mut seen = std::collections::HashSet::new();
                if let Ok(dir) = guard_path(&snap.roots, "examples") {
                    if let Ok(read) = std::fs::read_dir(&dir) {
                        let mut names: Vec<String> = read
                            .flatten()
                            .map(|entry| entry.path())
                            .filter(|path| path.extension().is_some_and(|ext| ext == "pf"))
                            .filter_map(|path| {
                                path.file_stem()
                                    .map(|stem| stem.to_string_lossy().into_owned())
                            })
                            .collect();
                        names.sort();
                        for name in names {
                            seen.insert(name.clone());
                            examples.push(json!({
                                "name": name, "kind": "disk",
                                "path": format!("examples/{name}.pf"),
                            }));
                        }
                    }
                }
                for (name, _) in EMBEDDED_EXAMPLES {
                    if !seen.contains(*name) {
                        examples.push(json!({"name": name, "kind": "embedded"}));
                    }
                }
                Ok(structured(json!({
                    "examples": examples,
                    "count": examples.len(),
                    "note": "open_example also accepts any generator id from list_generators",
                })))
            }
            "list_generators" => {
                let category = opt_str(args, "category")?;
                let infos = generator_infos();
                let mut categories: BTreeMap<String, usize> = BTreeMap::new();
                for info in &infos {
                    *categories.entry(info.category.clone()).or_default() += 1;
                }
                let designs: Vec<Value> = infos
                    .iter()
                    .filter(|info| category.as_deref().is_none_or(|c| info.category == c))
                    .map(|info| {
                        json!({
                            "id": info.id,
                            "name": info.name,
                            "category": info.category,
                            "description": info.description,
                            "default_palette": info.default_palette,
                            "title": info.title,
                            "keywords": info.keywords,
                        })
                    })
                    .collect();
                Ok(structured(json!({
                    "total": infos.len(),
                    "categories": categories.iter()
                        .map(|(name, count)| json!({"category": name, "count": count}))
                        .collect::<Vec<_>>(),
                    "designs": designs,
                    "shown": designs.len(),
                })))
            }
            "list_palettes" => Ok(structured(json!({
                "palettes": PALETTES.iter().map(|p| json!({
                    "id": p.id, "name": p.name, "stops": p.hex,
                })).collect::<Vec<_>>(),
                "count": PALETTES.len(),
                "custom": "set_palette also accepts \"#111111,#222222,...\"",
            }))),
            "list_profiles" => Ok(structured(json!({ "profiles": PROFILES }))),
            "open_example" => self.open_example_impl(&req_str(args, "name")?),
            "open_file" => {
                let raw = req_str(args, "path")?;
                let snap = self.snapshot();
                let path = guard_path(&snap.roots, &raw)?;
                if path.extension().is_none_or(|ext| ext != "pf") {
                    return Err(format!(
                        "open_file only opens .pf PrismScript files (got {})",
                        path.display()
                    ));
                }
                let source = std::fs::read_to_string(&path)
                    .map_err(|e| format!("reading {}: {e}", path.display()))?;
                check_source_size(&source)?;
                let title = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "untitled.pf".to_string());
                let origin = format!("file:{}", path.display());
                self.open_document(title, Some(path), origin, source, &format!("opened {raw}"));
                Ok(self.opened_json())
            }
            "new_scene" => {
                self.open_document(
                    "untitled.pf".to_string(),
                    None,
                    "untitled".to_string(),
                    NEW_SCENE.to_string(),
                    "new scene",
                );
                Ok(self.opened_json())
            }
            "get_source" => {
                let snap = self.snapshot();
                let mut value = self.document_json(true);
                value["settings"] = json!({
                    "seed": snap.seed,
                    "palette": snap.palette,
                    "profile": snap.profile,
                    "resolution": snap.resolution.map(|(w, h)| json!({"width": w, "height": h})),
                    "backend": snap.backend.label(),
                    "frame": snap.frame,
                    "playing": snap.playing,
                    "overrides": snap.overrides,
                });
                Ok(json!({
                    "content": [{ "type": "text", "text": snap.source }],
                    "structuredContent": value,
                    "isError": false,
                }))
            }
            "set_source" => {
                let source = req_str(args, "source")?;
                check_source_size(&source)?;
                self.set_source_inner(source, "source replaced via MCP");
                let mut value = self.document_json(false);
                value["diagnostics"] = self.diagnostics_json();
                Ok(structured(value))
            }
            "apply_patch" => {
                let find = req_str(args, "find")?;
                let replace = req_str(args, "replace")?;
                if find.is_empty() {
                    return Err("find must not be empty".to_string());
                }
                let occurrence = opt_u64(args, "occurrence")?;
                let snap = self.snapshot();
                let matches: Vec<usize> = snap
                    .source
                    .match_indices(&find)
                    .map(|(index, _)| index)
                    .collect();
                let at = match (matches.len(), occurrence) {
                    (0, _) => {
                        return Err(format!(
                            "find text not present in {} ({} bytes); \
                             get_source to see the current document",
                            snap.title,
                            snap.source.len()
                        ));
                    }
                    (1, _) => matches[0],
                    (_, Some(index)) => {
                        let index = index as usize;
                        *matches.get(index).ok_or_else(|| {
                            format!("occurrence {index} out of range: {} matches", matches.len())
                        })?
                    }
                    (count, None) => {
                        return Err(format!(
                            "find text matches {count} times; pass occurrence \
                             (0-based) or a longer unique find string"
                        ));
                    }
                };
                let mut source = snap.source.clone();
                source.replace_range(at..at + find.len(), &replace);
                check_source_size(&source)?;
                self.set_source_inner(source, "patch applied via MCP");
                let mut value = self.document_json(false);
                value["patched_at"] = json!(at);
                value["matches"] = json!(matches.len());
                value["diagnostics"] = self.diagnostics_json();
                Ok(structured(value))
            }
            "insert_text" => {
                let text = req_str(args, "text")?;
                let snap = self.snapshot();
                let offset = if let Some(offset) = opt_u64(args, "offset")? {
                    offset as usize
                } else if let Some(line) = opt_u64(args, "line")? {
                    if line == 0 {
                        return Err("line is 1-based".to_string());
                    }
                    let column = opt_u64(args, "column")?.unwrap_or(0) as usize;
                    let mut starts = vec![0usize];
                    for (index, byte) in snap.source.bytes().enumerate() {
                        if byte == b'\n' {
                            starts.push(index + 1);
                        }
                    }
                    let line_index = (line - 1) as usize;
                    let start = *starts.get(line_index).ok_or_else(|| {
                        format!(
                            "line {line} out of range: document has {} lines",
                            starts.len()
                        )
                    })?;
                    let line_end = snap.source[start..]
                        .find('\n')
                        .map(|i| start + i)
                        .unwrap_or(snap.source.len());
                    // Column counts characters, like editor columns.
                    let mut offset = start;
                    for (count, (index, _)) in
                        snap.source[start..line_end].char_indices().enumerate()
                    {
                        if count == column {
                            offset = start + index;
                            break;
                        }
                        offset = line_end;
                    }
                    if column == 0 {
                        offset = start;
                    }
                    offset
                } else {
                    return Err("insert_text needs offset, or line (+ optional column)".to_string());
                };
                if offset > snap.source.len() {
                    return Err(format!(
                        "offset {offset} beyond end of document ({} bytes)",
                        snap.source.len()
                    ));
                }
                if !snap.source.is_char_boundary(offset) {
                    return Err(format!("offset {offset} is not a UTF-8 char boundary"));
                }
                let mut source = snap.source.clone();
                source.insert_str(offset, &text);
                check_source_size(&source)?;
                self.set_source_inner(source, "text inserted via MCP");
                let mut value = self.document_json(false);
                value["inserted_at"] = json!(offset);
                value["diagnostics"] = self.diagnostics_json();
                Ok(structured(value))
            }
            "save_file" => {
                let snap = self.snapshot();
                let path = match opt_str(args, "path")? {
                    Some(raw) => guard_path(&snap.roots, &raw)?,
                    None => snap.path.clone().ok_or_else(|| {
                        "document has no path yet; pass path to save_file".to_string()
                    })?,
                };
                if path.extension().is_none_or(|ext| ext != "pf") {
                    return Err(format!(
                        "save_file only writes .pf PrismScript files (got {})",
                        path.display()
                    ));
                }
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
                    }
                }
                std::fs::write(&path, &snap.source)
                    .map_err(|e| format!("writing {}: {e}", path.display()))?;
                let bytes = snap.source.len();
                self.mutate(&format!("saved {}", path.display()), |core| {
                    core.saved_source = core.source.clone();
                    core.path = Some(path.clone());
                    core.origin = format!("file:{}", path.display());
                    if let Some(name) = path.file_name() {
                        core.title = name.to_string_lossy().into_owned();
                    }
                });
                Ok(structured(json!({
                    "path": path.display().to_string(),
                    "bytes": bytes,
                    "dirty": false,
                })))
            }
            "list_params" => Ok(structured(self.params_json())),
            "set_param" => {
                let name = req_str(args, "name")?;
                self.ensure_fresh();
                let (known, reflected) = {
                    let core = self.lock();
                    (core.params_known, core.reflected_params.clone())
                };
                let info = reflected.iter().find(|p| p.name == name);
                if known && info.is_none() {
                    let names: Vec<&str> = reflected.iter().map(|p| p.name.as_str()).collect();
                    return Err(format!(
                        "unknown param '{name}'. Reflected params: [{}]",
                        names.join(", ")
                    ));
                }
                let raw = args.get("value").cloned().unwrap_or(Value::Null);
                if raw.is_null() {
                    self.mutate(&format!("cleared param {name}"), |core| {
                        core.overrides.remove(&name);
                        core.diagnostics_stale = true;
                    });
                    return Ok(structured(json!({
                        "name": name, "override": null, "params": self.params_json(),
                    })));
                }
                let (value, clamped) = format_param_value(info, &name, &raw)?;
                self.mutate(&format!("set param {name} = {value}"), |core| {
                    core.overrides.insert(name.clone(), value.clone());
                    core.diagnostics_stale = true;
                });
                Ok(structured(json!({
                    "name": name,
                    "override": value,
                    "clamped_to_range": clamped,
                    "params": self.params_json(),
                })))
            }
            "set_seed" => {
                let seed = opt_u64(args, "seed")?;
                self.mutate("seed updated via MCP", |core| core.seed = seed);
                Ok(structured(json!({ "seed": seed })))
            }
            "set_palette" => {
                let palette = opt_str(args, "palette")?;
                if let Some(spec) = &palette {
                    resolve_palette(spec).map_err(|e| format!("palette '{spec}': {e:#}"))?;
                }
                self.mutate("palette updated via MCP", |core| {
                    core.palette = palette.clone();
                });
                Ok(structured(json!({ "palette": palette })))
            }
            "set_profile" => {
                let profile = opt_str(args, "profile")?;
                if let Some(spec) = &profile {
                    Profile::from_str(spec).map_err(|_| {
                        format!(
                            "unknown profile '{spec}'. Profiles: {}",
                            PROFILES.join(", ")
                        )
                    })?;
                }
                self.mutate("profile updated via MCP", |core| {
                    core.profile = profile.clone();
                });
                Ok(structured(json!({ "profile": profile })))
            }
            "set_grade" => {
                if opt_bool(args, "clear")?.unwrap_or(false)
                    || matches!(args.get("grade"), Some(Value::Null))
                {
                    self.mutate("grade cleared via MCP", |core| core.grade = None);
                    return Ok(structured(json!({ "grade": null })));
                }
                let mut grade = self.lock().grade.unwrap_or_default();
                let clamp =
                    |name: &str, lo: f32, hi: f32| -> std::result::Result<Option<f32>, String> {
                        Ok(opt_f64(args, name)?.map(|v| (v as f32).clamp(lo, hi)))
                    };
                if let Some(v) = clamp("exposure", -2.0, 2.0)? {
                    grade.exposure = v;
                }
                if let Some(v) = clamp("contrast", 0.4, 1.8)? {
                    grade.contrast = v;
                }
                if let Some(v) = clamp("saturation", 0.0, 2.0)? {
                    grade.saturation = v;
                }
                if let Some(v) = clamp("vignette", 0.0, 0.8)? {
                    grade.vignette = v;
                }
                if let Some(v) = clamp("bloom", 0.0, 0.8)? {
                    grade.bloom = v;
                }
                if let Some(tone) = opt_str(args, "tone")? {
                    grade.tone = ToneMapping::from_str(&tone)
                        .map_err(|e| format!("tone '{tone}': {e:#}"))?;
                }
                if let Some(quality) = opt_str(args, "quality")? {
                    grade.quality = Quality::from_str(&quality)
                        .map_err(|e| format!("quality '{quality}': {e:#}"))?;
                    grade.samples = grade.quality.samples();
                }
                if let Some(samples) = opt_u32(args, "samples")? {
                    if !(1..=16).contains(&samples) {
                        return Err(format!("samples must be 1..=16 (got {samples})"));
                    }
                    grade.samples = samples;
                }
                self.mutate("grade updated via MCP", |core| core.grade = Some(grade));
                Ok(structured(json!({ "grade": grade.to_json() })))
            }
            "set_resolution" => {
                if opt_bool(args, "clear")?.unwrap_or(false) {
                    self.mutate("resolution cleared via MCP", |core| {
                        core.resolution = None;
                    });
                    return Ok(structured(json!({ "resolution": null })));
                }
                let width = opt_u32(args, "width")?
                    .ok_or_else(|| "width is required (or clear:true)".to_string())?;
                let height = opt_u32(args, "height")?
                    .ok_or_else(|| "height is required (or clear:true)".to_string())?;
                check_dimensions(width, height)?;
                self.mutate("resolution updated via MCP", |core| {
                    core.resolution = Some((width, height));
                });
                Ok(structured(json!({
                    "resolution": { "width": width, "height": height },
                })))
            }
            "set_backend" => {
                let backend = Backend::parse(&req_str(args, "backend")?)?;
                self.mutate("backend updated via MCP", |core| {
                    core.backend = backend;
                });
                Ok(structured(json!({
                    "backend": backend.label(),
                    "availability": backend.availability(),
                })))
            }
            "render_preview" => {
                let snap = self.snapshot();
                let (default_w, default_h) = snap.resolution.unwrap_or((640, 360));
                let width = opt_u32(args, "width")?.unwrap_or(default_w);
                let height = opt_u32(args, "height")?.unwrap_or(default_h);
                let frame = opt_u32(args, "frame")?.unwrap_or(snap.frame);
                let rendered = render_snapshot(&snap, width, height, frame).map_err(|error| {
                    // Surface diagnostics alongside the failure.
                    let diagnostics = self.diagnostics_json();
                    format!(
                        "{error}\ndiagnostics: {}",
                        serde_json::to_string_pretty(&diagnostics).unwrap_or_default()
                    )
                })?;
                let png = encode_bytes(&rendered.fb, ImageFormat::Png, 90)
                    .map_err(|e| format!("encoding preview PNG: {e:#}"))?;
                self.record_render(&snap, &rendered, frame);
                let meta = json!({
                    "width": rendered.fb.width,
                    "height": rendered.fb.height,
                    "frame": frame,
                    "backend_used": rendered.backend_used,
                    "compile_ms": rendered.compile_ms,
                    "render_ms": rendered.render_ms,
                    "frame_hash": script::framebuffer_hash(&rendered.fb),
                    "luminance_stddev": luminance_stddev(&rendered.fb),
                    "non_uniform": luminance_stddev(&rendered.fb) > 0.001,
                    "palette_applied": rendered.palette_applied,
                    "program": rendered.program.to_json(),
                    "diagnostics": self.diagnostics_json(),
                });
                Ok(json!({
                    "content": [
                        { "type": "image", "data": base64_encode(&png), "mimeType": "image/png" },
                        { "type": "text", "text": serde_json::to_string_pretty(&meta).unwrap_or_default() },
                    ],
                    "structuredContent": meta,
                    "isError": false,
                }))
            }
            "get_diagnostics" => Ok(structured(self.diagnostics_json())),
            "inspect_ir" => self.inspect_ir_impl(args),
            "optimize_report" => self.optimize_report_impl(args),
            "bytecode_info" => self.bytecode_info_impl(args),
            "format_source" => {
                let snap = self.snapshot();
                let formatted = script::format_source(&snap.source)
                    .map_err(|e| format!("format failed (source unchanged): {e:#}"))?;
                let changed = formatted != snap.source;
                if changed {
                    check_source_size(&formatted)?;
                    self.set_source_inner(formatted, "formatted via MCP");
                }
                let mut value = self.document_json(false);
                value["changed"] = json!(changed);
                value["diagnostics"] = self.diagnostics_json();
                Ok(structured(value))
            }
            "export_image" => self.export_image_impl(
                &req_str(args, "path")?,
                opt_str(args, "format")?,
                opt_u32(args, "width")?,
                opt_u32(args, "height")?,
                opt_u32(args, "quality")?,
                opt_bool(args, "overwrite")?.unwrap_or(true),
            ),
            "export_sequence" => self.export_sequence_impl(args),
            "animation_seek" => {
                self.ensure_fresh();
                let declared = {
                    let core = self.lock();
                    core.program.as_ref().and_then(|p| p.animation)
                };
                let frame = if let Some(frame) = opt_u32(args, "frame")? {
                    frame
                } else if let Some(fraction) = opt_f64(args, "fraction")? {
                    let frames = declared.map(|(_, f)| f).unwrap_or(1);
                    ((fraction.clamp(0.0, 1.0) * f64::from(frames.saturating_sub(1))).round()
                        as u32)
                        .min(frames.saturating_sub(1))
                } else {
                    return Err("animation_seek needs frame or fraction".to_string());
                };
                let frame = match declared {
                    Some((_, frames)) if frames > 0 => frame.min(frames - 1),
                    _ => frame,
                };
                self.mutate(&format!("seeked to frame {frame}"), |core| {
                    core.frame = frame;
                    core.playing = false;
                });
                Ok(structured(json!({
                    "frame": frame,
                    "playing": false,
                    "animation": declared.map(|(fps, frames)| json!({
                        "fps": fps, "frames": frames,
                    })),
                })))
            }
            "animation_play" | "animation_pause" => {
                let playing = name == "animation_play";
                self.mutate(
                    if playing {
                        "playing animation"
                    } else {
                        "paused animation"
                    },
                    |core| core.playing = playing,
                );
                let snap = self.snapshot();
                self.ensure_fresh();
                let declared = {
                    let core = self.lock();
                    core.program.as_ref().and_then(|p| p.animation)
                };
                Ok(structured(json!({
                    "playing": playing,
                    "frame": snap.frame,
                    "animation": declared.map(|(fps, frames)| json!({
                        "fps": fps, "frames": frames,
                    })),
                    "note": "live IDE window advances frames while playing; \
                             headless render_preview renders the current frame",
                })))
            }
            "list_commands" => Ok(structured(json!({
                "commands": COMMANDS.iter().map(|(id, title, requires_ide)| json!({
                    "id": id, "title": title, "requires_ide_window": requires_ide,
                })).collect::<Vec<_>>(),
            }))),
            "run_command" => self.run_command_impl(&req_str(args, "id")?),
            "screenshot_ide" => Err(
                "screenshot_ide is not available through MCP: the IDE window is \
                 rendered by Rune headless tooling, not by the control core. \
                 Run: prismforge-ide --snap ide.png --scene script --size 1600x1000 --settle \
                 (scenes: script, generators, problems, animation, command, ir). \
                 For the scene image itself use render_preview."
                    .to_string(),
            ),
            other => Err(format!("unknown tool '{other}'")),
        }
    }
}

/// Format a set_param value the way the IDE sliders do (float
/// fixed-6, int rounded, bool literal), clamping numerics to the
/// declared range and reporting the clamp.
fn format_param_value(
    info: Option<&ParamInfo>,
    name: &str,
    raw: &Value,
) -> std::result::Result<(String, bool), String> {
    let ty = info.map(|p| p.ty.as_str()).unwrap_or("");
    match ty {
        "float" | "int" | "" => {
            if let Some(number) = raw.as_f64() {
                if !number.is_finite() {
                    return Err(format!("param '{name}' must be a finite number"));
                }
                let mut value = number as f32;
                let mut clamped = false;
                if let Some(info) = info {
                    let lo = info.min.unwrap_or(f32::MIN);
                    let hi = info.max.unwrap_or(f32::MAX);
                    let bounded = value.clamp(lo.min(hi), lo.max(hi));
                    clamped = bounded != value;
                    value = bounded;
                }
                if ty == "int" {
                    Ok((format!("{}", value.round() as i64), clamped))
                } else {
                    Ok((format!("{value:.6}"), clamped))
                }
            } else if let Some(text) = raw.as_str() {
                text.parse::<f64>()
                    .map(|_| (text.to_string(), false))
                    .map_err(|_| format!("param '{name}' expects a number, got '{text}'"))
            } else {
                Err(format!("param '{name}' expects a number"))
            }
        }
        "bool" => raw
            .as_bool()
            .map(|b| (b.to_string(), false))
            .ok_or_else(|| format!("param '{name}' expects a boolean")),
        _ => match raw {
            Value::String(text) => Ok((text.clone(), false)),
            Value::Number(number) => Ok((number.to_string(), false)),
            Value::Bool(b) => Ok((b.to_string(), false)),
            _ => Err(format!(
                "param '{name}' of type {ty} expects a string/number/boolean"
            )),
        },
    }
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 / MCP dispatch (shared by stdio and HTTP)
// ---------------------------------------------------------------------------

fn result_response(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

const RESOURCES: &[(&str, &str, &str, &str)] = &[
    (
        "prismforge://source",
        "Current PrismScript source",
        "The live document source (same as get_source).",
        "text/plain",
    ),
    (
        "prismforge://diagnostics",
        "Compiler diagnostics",
        "Diagnostics, lint and compile error for the current source.",
        "application/json",
    ),
    (
        "prismforge://preview",
        "Last preview metadata",
        "Size, frame, backend, timings, hash and stddev of the last successful preview (last-good across compile errors).",
        "application/json",
    ),
    (
        "prismforge://status",
        "IDE status",
        "Full status object (same as ide_status).",
        "application/json",
    ),
];

impl ControlHandle {
    fn read_resource(&self, uri: &str) -> std::result::Result<Value, (i64, String)> {
        let (mime, text) = match uri {
            "prismforge://source" => ("text/plain", self.snapshot().source),
            "prismforge://diagnostics" => (
                "application/json",
                serde_json::to_string_pretty(&self.diagnostics_json()).unwrap_or_default(),
            ),
            "prismforge://preview" => {
                let core = self.lock();
                let value = match &core.last_preview {
                    Some(meta) => meta.to_json(),
                    None => json!({
                        "last_preview": null,
                        "note": "no preview rendered yet; call render_preview",
                    }),
                };
                (
                    "application/json",
                    serde_json::to_string_pretty(&value).unwrap_or_default(),
                )
            }
            "prismforge://status" => (
                "application/json",
                serde_json::to_string_pretty(&self.status_json()).unwrap_or_default(),
            ),
            other => {
                return Err((
                    -32002,
                    format!(
                        "resource not found: {other}. Available: {}",
                        RESOURCES
                            .iter()
                            .map(|(uri, _, _, _)| *uri)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
        };
        Ok(json!({
            "contents": [{ "uri": uri, "mimeType": mime, "text": text }],
        }))
    }

    /// Dispatch one JSON-RPC message. Returns `None` for
    /// notifications (no response), `Some(response)` otherwise.
    pub fn dispatch(&self, message: &Value) -> Option<Value> {
        if message.is_array() {
            return Some(error_response(
                &Value::Null,
                -32600,
                "batch requests are not supported (removed in MCP 2025-03-26); send one message per request",
            ));
        }
        let Some(object) = message.as_object() else {
            return Some(error_response(
                &Value::Null,
                -32600,
                "invalid request: expected a JSON-RPC object",
            ));
        };
        let id = object.get("id").cloned();
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return id.map(|id| error_response(&id, -32600, "invalid request: missing method"));
        };
        let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
        // Notifications never get a response.
        let id = id?;
        let response = match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(PROTOCOL_VERSION);
                let negotiated = if SUPPORTED_PROTOCOLS.contains(&requested) {
                    requested
                } else {
                    PROTOCOL_VERSION
                };
                result_response(
                    &id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": { "listChanged": false },
                            "resources": { "subscribe": false, "listChanged": false },
                            "prompts": { "listChanged": false },
                        },
                        "serverInfo": {
                            "name": "prismforge-mcp",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                        "instructions": "Live control of the PrismForge IDE/document. \
                            Start with ide_status, open_example or open_file, edit with \
                            set_source/apply_patch/insert_text, check get_diagnostics, \
                            render_preview to see the image, export_image/export_sequence \
                            to write files. File tools are confined to the allowed roots \
                            reported by ide_status.",
                    }),
                )
            }
            "ping" => result_response(&id, json!({})),
            "tools/list" => result_response(&id, json!({ "tools": tool_definitions() })),
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Some(error_response(
                        &id,
                        -32602,
                        "tools/call requires params.name",
                    ));
                };
                if !tool_names().iter().any(|known| known == name) {
                    return Some(error_response(
                        &id,
                        -32602,
                        &format!(
                            "unknown tool '{name}'. Available: {}",
                            tool_names().join(", ")
                        ),
                    ));
                }
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match self.call_tool(name, &arguments) {
                    Ok(result) => result_response(&id, result),
                    Err(message) => result_response(&id, tool_error(message)),
                }
            }
            "resources/list" => result_response(
                &id,
                json!({
                    "resources": RESOURCES.iter().map(|(uri, name, description, mime)| json!({
                        "uri": uri,
                        "name": name,
                        "description": description,
                        "mimeType": mime,
                    })).collect::<Vec<_>>(),
                }),
            ),
            "resources/templates/list" => result_response(&id, json!({ "resourceTemplates": [] })),
            "resources/read" => {
                let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                    return Some(error_response(
                        &id,
                        -32602,
                        "resources/read requires params.uri",
                    ));
                };
                match self.read_resource(uri) {
                    Ok(result) => result_response(&id, result),
                    Err((code, message)) => error_response(&id, code, &message),
                }
            }
            "prompts/list" => result_response(&id, json!({ "prompts": [] })),
            "prompts/get" => error_response(&id, -32602, "this server provides no prompts"),
            "logging/setLevel" => result_response(&id, json!({})),
            other => error_response(&id, -32601, &format!("method not found: {other}")),
        };
        Some(response)
    }
}

// ---------------------------------------------------------------------------
// Encoding helpers
// ---------------------------------------------------------------------------

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out.push(BASE64[(b[0] >> 2) as usize] as char);
        out.push(BASE64[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Per-session bearer token: OS randomness when available, hashed
/// with blake3 (already a dependency) to 32 hex chars.
fn generate_token() -> String {
    let mut seed = Vec::new();
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let mut bytes = [0u8; 32];
        if file.read_exact(&mut bytes).is_ok() {
            seed.extend_from_slice(&bytes);
        }
    }
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    seed.extend_from_slice(
        &std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            .to_le_bytes(),
    );
    blake3::hash(&seed).to_hex()[..32].to_string()
}

fn token_matches(expected: &str, presented: &str) -> bool {
    let (a, b) = (expected.as_bytes(), presented.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u8;
    for i in 0..a.len().max(b.len()) {
        diff |= a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0);
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// Stdio transport (newline-delimited JSON-RPC)
// ---------------------------------------------------------------------------

/// Serve MCP over stdin/stdout until EOF. All logging goes to
/// stderr; stdout carries only JSON-RPC messages.
pub fn serve_stdio(handle: &ControlHandle) -> Result<()> {
    handle.set_transport("stdio");
    eprintln!(
        "prismforge-mcp {} ready on stdio ({} tools)",
        env!("CARGO_PKG_VERSION"),
        tool_names().len()
    );
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = std::io::BufWriter::new(stdout.lock());
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break; // EOF: client closed the pipe
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = if trimmed.len() > MAX_PAYLOAD_BYTES {
            Some(error_response(
                &Value::Null,
                -32600,
                &format!("payload exceeds {MAX_PAYLOAD_BYTES} bytes"),
            ))
        } else {
            match serde_json::from_str::<Value>(trimmed) {
                Ok(message) => handle.dispatch(&message),
                Err(error) => Some(error_response(
                    &Value::Null,
                    -32700,
                    &format!("parse error: {error}"),
                )),
            }
        };
        if let Some(response) = response {
            writeln!(writer, "{response}")?;
            writer.flush()?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Loopback HTTP transport (streamable-HTTP style, single endpoint)
// ---------------------------------------------------------------------------

impl ControlHandle {
    /// Start the loopback HTTP MCP server on 127.0.0.1:`port`
    /// (0 = OS-assigned). Returns (actual port, session token).
    /// The token is required as `Authorization: Bearer <token>`
    /// on every `POST /mcp`; it is shown in the IDE / printed by
    /// the CLI at startup and never returned by tools.
    pub fn start_http(&self, port: u16) -> std::result::Result<(u16, String), String> {
        {
            let core = self.lock();
            if let Some(http) = &core.http {
                return Err(format!(
                    "MCP HTTP server already running on 127.0.0.1:{}",
                    http.port
                ));
            }
        }
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("binding 127.0.0.1:{port}: {e}"))?;
        let actual_port = listener
            .local_addr()
            .map_err(|e| format!("reading bound address: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("setting nonblocking listener: {e}"))?;
        let token = generate_token();
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut core = self.lock();
            core.http = Some(HttpServer {
                port: actual_port,
                token: token.clone(),
                stop: stop.clone(),
            });
            core.status = format!("MCP HTTP on 127.0.0.1:{actual_port}/mcp");
        }
        let handle = self.clone();
        std::thread::Builder::new()
            .name("prismforge-mcp-http".to_string())
            .spawn(move || accept_loop(listener, handle, stop))
            .map_err(|e| format!("spawning HTTP thread: {e}"))?;
        Ok((actual_port, token))
    }

    /// Stop the HTTP server. Returns true when one was running.
    /// In-flight requests finish; the accept loop exits promptly.
    pub fn stop_http(&self) -> bool {
        let server = {
            let mut core = self.lock();
            let server = core.http.take();
            if server.is_some() {
                core.status = "MCP HTTP stopped".to_string();
            }
            server
        };
        match server {
            Some(server) => {
                server.stop.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// (port, token) of the running HTTP server, for the IDE
    /// status bar. Not exposed through MCP tools.
    pub fn http_info(&self) -> Option<(u16, String)> {
        self.lock()
            .http
            .as_ref()
            .map(|http| (http.port, http.token.clone()))
    }

    fn http_token(&self) -> Option<String> {
        self.lock().http.as_ref().map(|http| http.token.clone())
    }
}

fn accept_loop(listener: TcpListener, handle: ControlHandle, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let _ = stream.set_nonblocking(false);
                let handle = handle.clone();
                std::thread::spawn(move || {
                    let _ = handle_http_connection(stream, &handle);
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }
}

fn http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

fn http_json_error(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    message: &str,
) -> std::io::Result<()> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": { "code": -32000, "message": message },
    })
    .to_string();
    http_response(stream, status, reason, "application/json", body.as_bytes())
}

/// Host part of a Host/Origin header value, without port/brackets.
fn header_host(value: &str) -> String {
    let rest = value
        .split("://")
        .nth(1)
        .unwrap_or(value)
        .split('/')
        .next()
        .unwrap_or("");
    if let Some(end) = rest.find(']') {
        return rest[..=end].trim_matches(['[', ']']).to_string();
    }
    rest.split(':').next().unwrap_or("").to_string()
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn handle_http_connection(mut stream: TcpStream, handle: &ControlHandle) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    // Request line + headers, capped.
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers: HashMap<String, String> = HashMap::new();
    let mut header_bytes = request_line.len();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        header_bytes += line.len();
        if header_bytes > 16 * 1024 {
            return http_json_error(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                "headers too large",
            );
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    // DNS-rebinding defence: Host and Origin, when present, must
    // be loopback (MCP streamable-HTTP security guidance).
    for name in ["host", "origin"] {
        if let Some(value) = headers.get(name) {
            if !is_loopback_host(&header_host(value)) {
                return http_json_error(
                    &mut stream,
                    403,
                    "Forbidden",
                    &format!("non-loopback {name} header rejected"),
                );
            }
        }
    }
    let route = path.split('?').next().unwrap_or("");
    if route == "/health" && method == "GET" {
        let body = json!({ "ok": true, "service": "prismforge-mcp" }).to_string();
        return http_response(&mut stream, 200, "OK", "application/json", body.as_bytes());
    }
    if route != "/mcp" {
        return http_json_error(
            &mut stream,
            404,
            "Not Found",
            "only POST /mcp (and GET /health) exist on this server",
        );
    }
    if method != "POST" {
        return http_json_error(
            &mut stream,
            405,
            "Method Not Allowed",
            "this server implements POST /mcp only; there is no SSE GET stream",
        );
    }
    let Some(expected_token) = handle.http_token() else {
        return http_json_error(
            &mut stream,
            503,
            "Service Unavailable",
            "MCP HTTP server is stopping",
        );
    };
    let presented = headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if !token_matches(&expected_token, presented) {
        return http_json_error(
            &mut stream,
            401,
            "Unauthorized",
            "missing or wrong session token: send Authorization: Bearer <token> \
             (shown in the IDE status bar / printed at startup)",
        );
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    if content_length > MAX_PAYLOAD_BYTES {
        return http_json_error(
            &mut stream,
            413,
            "Payload Too Large",
            &format!("payload exceeds {MAX_PAYLOAD_BYTES} bytes"),
        );
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;
    let message: Value = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(error) => {
            let response =
                error_response(&Value::Null, -32700, &format!("parse error: {error}")).to_string();
            return http_response(
                &mut stream,
                200,
                "OK",
                "application/json",
                response.as_bytes(),
            );
        }
    };
    match handle.dispatch(&message) {
        Some(response) => http_response(
            &mut stream,
            200,
            "OK",
            "application/json",
            response.to_string().as_bytes(),
        ),
        // Notification: accepted, no body (streamable HTTP).
        None => http_response(&mut stream, 202, "Accepted", "application/json", b""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rpc(handle: &ControlHandle, method: &str, params: Value) -> Value {
        handle
            .dispatch(&json!({
                "jsonrpc": "2.0", "id": 1, "method": method, "params": params,
            }))
            .expect("response")
    }

    fn call(handle: &ControlHandle, name: &str, args: Value) -> Value {
        let response = rpc(
            handle,
            "tools/call",
            json!({ "name": name, "arguments": args }),
        );
        response["result"].clone()
    }

    #[test]
    fn base64_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(&[0x89, b'P', b'N', b'G']), "iVBORw==");
    }

    #[test]
    fn initialize_and_tool_catalogue() {
        let handle = ControlHandle::new(&[]);
        let init = rpc(
            &handle,
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "capabilities": {} }),
        );
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "prismforge-mcp");
        // Notification: no response.
        assert!(
            handle
                .dispatch(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .is_none()
        );
        let listed = rpc(&handle, "tools/list", json!({}));
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "ide_status",
            "list_examples",
            "list_generators",
            "open_example",
            "open_file",
            "get_source",
            "set_source",
            "apply_patch",
            "insert_text",
            "set_param",
            "set_seed",
            "set_palette",
            "set_profile",
            "set_grade",
            "set_resolution",
            "set_backend",
            "render_preview",
            "get_diagnostics",
            "inspect_ir",
            "optimize_report",
            "bytecode_info",
            "format_source",
            "list_params",
            "export_image",
            "export_sequence",
            "animation_seek",
            "animation_play",
            "animation_pause",
            "list_commands",
            "run_command",
            "screenshot_ide",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        for tool in listed["result"]["tools"].as_array().expect("tools") {
            assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
            assert!(
                tool["description"].as_str().is_some_and(|d| !d.is_empty()),
                "{}",
                tool["name"]
            );
        }
        let unknown = rpc(
            &handle,
            "tools/call",
            json!({ "name": "nope", "arguments": {} }),
        );
        assert_eq!(unknown["error"]["code"], -32602);
        let prompts = rpc(&handle, "prompts/list", json!({}));
        assert_eq!(
            prompts["result"]["prompts"].as_array().map(Vec::len),
            Some(0)
        );
    }

    const INSPECT_SCENE: &str = "scene \"Inspect\" {\n    resolution 64 x 36;\n    seed 7;\n    palette ocean { #041122, #00DDEE }\n    layer main {\n        var t = fbm(uv);\n        if t > 0.5 {\n            t = t * 0.5;\n        } else {\n            t = t + 0.25;\n        }\n        for i in 0..3 {\n            t += sin(float(i));\n        }\n        color = gradient(ocean, t);\n    }\n}\n";

    fn inspect_handle() -> ControlHandle {
        let handle = ControlHandle::new(&[]);
        let set = call(&handle, "set_source", json!({ "source": INSPECT_SCENE }));
        assert_eq!(set["isError"], false, "{set}");
        handle
    }

    #[test]
    fn inspect_ir_returns_real_ir_hir_and_counts() {
        let handle = inspect_handle();
        let result = call(&handle, "inspect_ir", json!({}));
        assert_eq!(result["isError"], false, "{result}");
        let data = &result["structuredContent"];
        assert_eq!(data["opt_level"], 2);
        assert_eq!(data["program"]["name"], "Inspect");
        assert!(data["instructions"].as_u64().unwrap_or(0) > 0, "{data}");
        assert!(data["registers"].as_u64().unwrap_or(0) > 0, "{data}");
        assert!(data["bytecode_bytes"].as_u64().unwrap_or(0) > 64, "{data}");
        let ir_text = data["ir_text"].as_str().expect("ir_text");
        assert!(ir_text.contains("layer main"), "{ir_text}");
        assert!(ir_text.contains("hir:"), "{ir_text}");
        // Text content block is the IR itself.
        assert_eq!(result["content"][0]["text"], ir_text);
        assert!(
            data["inspect_text"]
                .as_str()
                .is_some_and(|text| text.contains("scene: Inspect")),
            "{data}"
        );
        let hir = &data["hir"];
        assert_eq!(hir["verify_ok"], true, "{hir}");
        assert_eq!(hir["layer_streams"], 1, "{hir}");
        // if/for in the scene must produce several CFG blocks.
        assert!(hir["cfg_blocks"].as_u64().unwrap_or(0) >= 3, "{hir}");
        assert!(hir["typed_values"].as_u64().unwrap_or(0) > 0, "{hir}");
        let stream = &hir["streams"][0];
        assert_eq!(stream["kind"], "layer");
        assert_eq!(stream["name"], "main");
        assert!(
            stream["blocks"].as_array().is_some_and(|b| b.len() >= 3),
            "{stream}"
        );
        assert!(
            stream["values"].as_array().is_some_and(|v| !v.is_empty()),
            "{stream}"
        );
        assert!(
            hir["text"]
                .as_str()
                .is_some_and(|text| text.contains("bb0") && text.contains("hir-verify: ok")),
            "{hir}"
        );
        assert_eq!(data["ir"], ir_text);
        assert!(
            data["optimize"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("optimize-report -O2")),
            "{data}"
        );
        assert_eq!(data["optimize_report"]["level"], 2);
        // Explicit level is honoured; a bad level is a tool error.
        let o0 = call(&handle, "inspect_ir", json!({ "opt_level": 0 }));
        assert_eq!(o0["structuredContent"]["opt_level"], 0, "{o0}");
        let bad = call(&handle, "inspect_ir", json!({ "opt_level": 9 }));
        assert_eq!(bad["isError"], true, "{bad}");
    }

    #[test]
    fn optimize_report_covers_o0_to_o3_and_single_level() {
        let handle = inspect_handle();
        let result = call(&handle, "optimize_report", json!({}));
        assert_eq!(result["isError"], false, "{result}");
        let levels = result["structuredContent"]["levels"]
            .as_array()
            .expect("levels");
        assert_eq!(levels.len(), 4, "{result}");
        for (index, level) in levels.iter().enumerate() {
            assert_eq!(level["level"], index, "{level}");
            assert!(level["before"].as_u64().unwrap_or(0) > 0, "{level}");
            assert!(level["after"].as_u64().unwrap_or(0) > 0, "{level}");
            assert!(
                level["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(&format!("optimize-report -O{index}"))),
                "{level}"
            );
        }
        // O0 rewrites nothing; O2 runs named passes with real counts.
        assert_eq!(levels[0]["before"], levels[0]["after"]);
        let passes = levels[2]["passes"].as_array().expect("passes");
        assert!(!passes.is_empty(), "{}", levels[2]);
        for pass in passes {
            assert!(
                pass["name"].as_str().is_some_and(|name| !name.is_empty()),
                "{pass}"
            );
            assert!(pass["before"].is_u64() && pass["after"].is_u64(), "{pass}");
            assert!(pass["changed"].is_u64(), "{pass}");
        }
        assert!(
            result["structuredContent"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("-O0") && text.contains("-O3")),
            "{result}"
        );
        let single = call(&handle, "optimize_report", json!({ "opt_level": 3 }));
        let single_levels = single["structuredContent"]["levels"]
            .as_array()
            .expect("levels");
        assert_eq!(single_levels.len(), 1, "{single}");
        assert_eq!(single_levels[0]["level"], 3);
        let bad = call(&handle, "optimize_report", json!({ "opt_level": 4 }));
        assert_eq!(bad["isError"], true, "{bad}");
    }

    #[test]
    fn bytecode_info_reports_v4_sections_tables_and_opcodes() {
        let handle = inspect_handle();
        let result = call(&handle, "bytecode_info", json!({}));
        assert_eq!(result["isError"], false, "{result}");
        let data = &result["structuredContent"];
        assert_eq!(data["format"], "v4");
        assert_eq!(data["version"], 4);
        assert_eq!(data["opt_level"], 2);
        let bytes = data["bytes"].as_u64().expect("bytes");
        assert!(bytes > 64, "{data}");
        assert_eq!(data["header"]["magic"], "PFBC");
        assert_eq!(data["header"]["header_bytes"], 32);
        // 32 header + payload + 32 checksum; sections tile the payload.
        let payload = data["header"]["payload_bytes"].as_u64().expect("payload");
        assert_eq!(bytes, 32 + payload + 32, "{data}");
        let sections = data["sections"].as_array().expect("sections");
        assert!(!sections.is_empty(), "{data}");
        let tiled: u64 = sections
            .iter()
            .map(|section| 8 + section["bytes"].as_u64().unwrap_or(0))
            .sum();
        assert_eq!(tiled, payload, "{data}");
        for (id, name) in [
            (1, "meta"),
            (2, "constants"),
            (3, "strings"),
            (10, "layers"),
        ] {
            assert!(
                sections.iter().any(|s| s["id"] == id && s["name"] == name),
                "missing section {id} {name}: {data}"
            );
        }
        let constants = &data["constants"];
        assert!(constants["count"].as_u64().unwrap_or(0) > 0, "{data}");
        assert_eq!(
            constants["count"].as_u64().unwrap_or(0),
            constants["floats"].as_u64().unwrap_or(0) + constants["colors"].as_u64().unwrap_or(0),
            "{data}"
        );
        assert_eq!(constants["truncated"], false, "{data}");
        assert!(data["strings"]["count"].as_u64().unwrap_or(0) > 0, "{data}");
        // Opcode histogram accounts for every instruction.
        let instructions = data["instructions"].as_u64().expect("instructions");
        let counted: u64 = data["opcodes"]
            .as_array()
            .expect("opcodes")
            .iter()
            .map(|opcode| opcode["count"].as_u64().unwrap_or(0))
            .sum();
        assert_eq!(counted, instructions, "{data}");
        assert!(
            data["opcodes"]
                .as_array()
                .expect("opcodes")
                .iter()
                .any(|opcode| opcode["name"] == "StoreColor"),
            "{data}"
        );
        assert!(
            data["builtins"]
                .as_array()
                .expect("builtins")
                .iter()
                .any(|builtin| builtin["name"] == "fbm"),
            "{data}"
        );
        assert!(
            data["disassembly_text"]
                .as_str()
                .is_some_and(|text| text.contains("layer main")),
            "{data}"
        );
        assert!(
            data["text"]
                .as_str()
                .is_some_and(|text| text.contains("sections:") && text.contains("opcodes:")),
            "{data}"
        );
    }

    #[test]
    fn bytecode_info_v3_is_honest_and_bad_args_error() {
        let handle = inspect_handle();
        let v3 = call(&handle, "bytecode_info", json!({ "format": "v3" }));
        assert_eq!(v3["isError"], false, "{v3}");
        let data = &v3["structuredContent"];
        assert_eq!(data["format"], "v3");
        assert!(data["bytes"].as_u64().unwrap_or(0) > 0, "{data}");
        assert!(data["header"].is_null(), "{data}");
        assert_eq!(data["sections"].as_array().map(Vec::len), Some(0));
        assert!(
            data["constants"].is_null() && data["strings"].is_null(),
            "{data}"
        );
        // Histogram/disassembly are still real for v3.
        assert!(
            data["opcodes"].as_array().is_some_and(|o| !o.is_empty()),
            "{data}"
        );
        let bad_format = call(&handle, "bytecode_info", json!({ "format": "v9" }));
        assert_eq!(bad_format["isError"], true, "{bad_format}");
        let bad_level = call(&handle, "bytecode_info", json!({ "opt_level": 7 }));
        assert_eq!(bad_level["isError"], true, "{bad_level}");
    }

    #[test]
    fn inspect_tools_surface_compile_errors() {
        let handle = ControlHandle::new(&[]);
        let set = call(
            &handle,
            "set_source",
            json!({ "source": "scene \"Broken\" { layer main { color = nope; } }\n" }),
        );
        assert_eq!(set["isError"], false, "{set}");
        for name in ["inspect_ir", "optimize_report", "bytecode_info"] {
            let result = call(&handle, name, json!({}));
            assert_eq!(result["isError"], true, "{name}: {result}");
            assert!(
                result["content"][0]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("diagnostics")),
                "{name}: {result}"
            );
        }
    }

    #[test]
    fn set_grade_changes_pixels_and_clear_reverts() {
        let handle = ControlHandle::new(&[]);
        let hash = |handle: &ControlHandle| {
            let preview = call(
                handle,
                "render_preview",
                json!({ "width": 160, "height": 90 }),
            );
            assert_eq!(preview["isError"], false, "{preview}");
            preview["structuredContent"]["frame_hash"]
                .as_str()
                .expect("frame_hash")
                .to_string()
        };
        let plain = hash(&handle);
        let graded = call(
            &handle,
            "set_grade",
            json!({ "exposure": 1.2, "contrast": 1.4, "saturation": 1.6,
                    "vignette": 0.5, "bloom": 0.4, "tone": "aces",
                    "quality": "high" }),
        );
        assert_eq!(graded["isError"], false, "{graded}");
        assert_eq!(graded["structuredContent"]["grade"]["samples"], 9);
        assert_ne!(hash(&handle), plain, "grade must change pixels");
        // Partial merge keeps the rest; bad values error.
        let partial = call(&handle, "set_grade", json!({ "exposure": 99.0 }));
        assert_eq!(partial["structuredContent"]["grade"]["exposure"], 2.0);
        assert_eq!(partial["structuredContent"]["grade"]["tone"], "aces");
        assert_eq!(
            call(&handle, "set_grade", json!({ "tone": "bogus" }))["isError"],
            true
        );
        assert_eq!(
            call(&handle, "set_grade", json!({ "samples": 99 }))["isError"],
            true
        );
        let cleared = call(&handle, "set_grade", json!({ "clear": true }));
        assert_eq!(cleared["structuredContent"]["grade"], Value::Null);
        assert_eq!(hash(&handle), plain, "clearing grade reverts pixels");
    }

    #[test]
    fn edit_diagnose_fix_render_flow() {
        let handle = ControlHandle::new(&[]);
        let opened = call(&handle, "open_example", json!({ "name": "warp" }));
        assert_eq!(opened["isError"], false, "{opened}");
        let source = call(&handle, "get_source", json!({}));
        assert!(
            source["content"][0]["text"]
                .as_str()
                .is_some_and(|s| s.contains("Warped Marble"))
        );
        // Break it: diagnostics must explain, preview keeps last-good.
        let broken = call(
            &handle,
            "set_source",
            json!({ "source": "scene \"Broken\" {\n    layer main {\n        color = gradient(missing_palette, 0.5);\n    }\n}\n" }),
        );
        assert_eq!(broken["isError"], false, "{broken}");
        let diagnostics = call(&handle, "get_diagnostics", json!({}));
        let errors = diagnostics["structuredContent"]["errors"]
            .as_u64()
            .unwrap_or(0);
        assert!(errors >= 1, "{diagnostics}");
        let failed = call(
            &handle,
            "render_preview",
            json!({ "width": 160, "height": 90 }),
        );
        assert_eq!(failed["isError"], true, "{failed}");
        // Fix via patch, then render a non-uniform PNG.
        let patched = call(
            &handle,
            "apply_patch",
            json!({
                "find": "gradient(missing_palette, 0.5)",
                "replace": "mix(#041122, #00DDEE, uv.x)",
            }),
        );
        assert_eq!(patched["isError"], false, "{patched}");
        let preview = call(
            &handle,
            "render_preview",
            json!({ "width": 160, "height": 90 }),
        );
        assert_eq!(preview["isError"], false, "{preview}");
        assert_eq!(preview["content"][0]["type"], "image");
        assert_eq!(preview["content"][0]["mimeType"], "image/png");
        assert_eq!(preview["structuredContent"]["width"], 160);
        assert_eq!(preview["structuredContent"]["non_uniform"], true);
        // Ambiguous and absent patches error without touching source.
        let ambiguous = call(
            &handle,
            "apply_patch",
            json!({ "find": "scene", "replace": "scene" }),
        );
        assert_eq!(
            ambiguous["isError"], false,
            "single match patches: {ambiguous}"
        );
        let absent = call(
            &handle,
            "apply_patch",
            json!({ "find": "not-present-anywhere", "replace": "x" }),
        );
        assert_eq!(absent["isError"], true);
    }

    #[test]
    fn params_settings_and_animation_state() {
        let handle = ControlHandle::new(&[]);
        call(&handle, "open_example", json!({ "name": "warp" }));
        let params = call(&handle, "list_params", json!({}));
        assert!(
            params["structuredContent"]["params"]
                .as_array()
                .is_some_and(|list| list.iter().any(|p| p["name"] == "strength")),
            "{params}"
        );
        let set = call(
            &handle,
            "set_param",
            json!({ "name": "strength", "value": 99.0 }),
        );
        assert_eq!(set["structuredContent"]["clamped_to_range"], true, "{set}");
        assert_eq!(set["structuredContent"]["override"], "4.000000");
        let unknown = call(&handle, "set_param", json!({ "name": "nope", "value": 1 }));
        assert_eq!(unknown["isError"], true);
        assert_eq!(
            call(&handle, "set_seed", json!({ "seed": 42 }))["structuredContent"]["seed"],
            42
        );
        assert_eq!(
            call(
                &handle,
                "set_palette",
                json!({ "palette": "obsidian-gold" })
            )["isError"],
            false
        );
        assert_eq!(
            call(&handle, "set_palette", json!({ "palette": "no-such" }))["isError"],
            true
        );
        assert_eq!(
            call(&handle, "set_profile", json!({ "profile": "cinematic" }))["isError"],
            false
        );
        assert_eq!(
            call(
                &handle,
                "set_resolution",
                json!({ "width": 320, "height": 180 })
            )["isError"],
            false
        );
        let backend = call(&handle, "set_backend", json!({ "backend": "cpu" }));
        assert_eq!(backend["structuredContent"]["backend"], "cpu");
        call(&handle, "open_example", json!({ "name": "animation" }));
        let seek = call(&handle, "animation_seek", json!({ "frame": 3 }));
        assert_eq!(seek["structuredContent"]["frame"], 3, "{seek}");
        let play = call(&handle, "animation_play", json!({}));
        assert_eq!(play["structuredContent"]["playing"], true);
        let pause = call(&handle, "animation_pause", json!({}));
        assert_eq!(pause["structuredContent"]["playing"], false);
        let status = call(&handle, "ide_status", json!({}));
        assert_eq!(status["structuredContent"]["settings"]["frame"], 3);
    }

    #[test]
    fn path_guard_confines_to_roots() {
        let dir = tempfile::tempdir().expect("tempdir");
        let roots = vec![canonical_or(dir.path())];
        assert!(
            guard_path(&roots, "out.png").is_err(),
            "cwd-relative outside root"
        );
        let inside = dir.path().join("sub/out.png");
        assert!(guard_path(&roots, inside.to_str().expect("utf8")).is_ok());
        let escape = dir.path().join("../escape.png");
        assert!(guard_path(&roots, escape.to_str().expect("utf8")).is_err());
        assert!(guard_path(&roots, "/etc/passwd").is_err());
        assert!(guard_path(&roots, "").is_err());
    }

    #[test]
    fn resources_read_all_four() {
        let handle = ControlHandle::new(&[]);
        let listed = rpc(&handle, "resources/list", json!({}));
        assert_eq!(
            listed["result"]["resources"].as_array().map(Vec::len),
            Some(4)
        );
        for uri in [
            "prismforge://source",
            "prismforge://diagnostics",
            "prismforge://preview",
            "prismforge://status",
        ] {
            let read = rpc(&handle, "resources/read", json!({ "uri": uri }));
            assert!(
                read["result"]["contents"][0]["text"]
                    .as_str()
                    .is_some_and(|t| !t.is_empty()),
                "{uri}: {read}"
            );
        }
        let missing = rpc(
            &handle,
            "resources/read",
            json!({ "uri": "prismforge://nope" }),
        );
        assert_eq!(missing["error"]["code"], -32002);
    }

    #[test]
    fn http_requires_token_and_serves_tools() {
        let handle = ControlHandle::new(&[]);
        let (port, token) = handle.start_http(0).expect("start http");
        assert!(port > 0);
        let request = |auth: Option<&str>| -> String {
            let body = json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/list", "params": {},
            })
            .to_string();
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
            let auth_line = auth
                .map(|t| format!("Authorization: Bearer {t}\r\n"))
                .unwrap_or_default();
            write!(
                stream,
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth_line}\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .expect("write");
            let mut response = String::new();
            stream.read_to_string(&mut response).expect("read");
            response
        };
        let denied = request(None);
        assert!(denied.contains("401"), "{denied}");
        let wrong = request(Some("wrong-token"));
        assert!(wrong.contains("401"), "{wrong}");
        let allowed = request(Some(&token));
        assert!(allowed.contains("200"), "{allowed}");
        assert!(allowed.contains("render_preview"), "{allowed}");
        assert!(handle.stop_http());
        assert!(!handle.stop_http());
    }
}
