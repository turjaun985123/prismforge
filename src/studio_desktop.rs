//! Desktop Studio: a native egui/eframe editor for PrismScript,
//! mirroring the web studio served by `prismforge serve` (`/studio`).
//!
//! Feature-gated behind `studio-desktop` (off by default); the binary is
//! `prismforge-studio`. The app state ([`StudioState`]) is independent of
//! egui so it can be unit-tested and driven headlessly via `--smoke`.
//! Window interaction itself is not exercised by CI (no display there);
//! that verdict belongs to a human on a real machine.

use crate::export::{ImageFormat, save_image};
use crate::script::{ParamInfo, compile_with, optimize_with_report, render, render_scaled};
use anyhow::Result;
use eframe::egui;
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

/// Preview render size used by the Studio (matches the web studio feel).
pub const PREVIEW_WIDTH: u32 = 640;
pub const PREVIEW_HEIGHT: u32 = 360;

/// Examples embedded in the binary so the app works from any directory.
/// At runtime, `examples/*.pf` next to the working directory are merged
/// into the browser list and take precedence over the embedded copies.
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
    ("studio-gold", include_str!("../examples/studio-gold.pf")),
];

/// One editable parameter, generated from the program's [`ParamInfo`].
#[derive(Clone, Debug)]
pub struct ParamState {
    pub name: String,
    pub ty: String,
    pub min: f32,
    pub max: f32,
    pub value: f32,
}

impl ParamState {
    fn from_info(info: &ParamInfo) -> Self {
        let value = info.default.parse::<f32>().unwrap_or(0.0);
        Self {
            name: info.name.clone(),
            ty: info.ty.clone(),
            min: info.min.unwrap_or(0.0),
            max: info.max.unwrap_or(10.0),
            value,
        }
    }

    pub fn is_float(&self) -> bool {
        self.ty == "float"
    }
}

/// A rendered preview frame as 8-bit RGBA (sRGB), ready for a texture.
#[derive(Clone, Debug)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// All Studio state and behaviour, independent of the GUI toolkit.
#[derive(Clone, Debug)]
pub struct StudioState {
    pub source: String,
    pub example_name: String,
    pub params: Vec<ParamState>,
    pub diagnostics: Option<String>,
    pub status: String,
    pub preview: Option<Preview>,
    pub export_path: String,
    pub last_render_ms: f64,
    pub last_compile_ms: f64,
    /// Backend selector: cpu (always), gpu/jit/auto (honest
    /// availability errors when not compiled in / unsupported;
    /// last-good preview is kept on error).
    pub backend: String,
    pub optimize_report: Option<String>,
}

impl Default for StudioState {
    fn default() -> Self {
        let mut state = Self {
            source: String::new(),
            example_name: String::new(),
            params: Vec::new(),
            diagnostics: None,
            status: "not rendered yet".to_string(),
            preview: None,
            export_path: "prismforge-studio.png".to_string(),
            last_render_ms: 0.0,
            last_compile_ms: 0.0,
            backend: "cpu".to_string(),
            optimize_report: None,
        };
        state.load_example("first");
        state
    }
}

impl StudioState {
    /// Example names for the browser: embedded plus any `examples/*.pf`
    /// found in the working directory, sorted and deduplicated.
    pub fn example_names() -> Vec<String> {
        let mut names: Vec<String> = EMBEDDED_EXAMPLES
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect();
        if let Ok(entries) = std::fs::read_dir("examples") {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "pf")
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    names.push(stem.to_string());
                }
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Load an example by name (disk `examples/<name>.pf` first, then the
    /// embedded copy), reset parameters and render the preview.
    /// Returns false when the name is unknown.
    pub fn load_example(&mut self, name: &str) -> bool {
        let disk = std::fs::read_to_string(format!("examples/{name}.pf")).ok();
        let embedded = EMBEDDED_EXAMPLES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, src)| (*src).to_string());
        let Some(source) = disk.or(embedded) else {
            return false;
        };
        self.source = source;
        self.example_name = name.to_string();
        self.params.clear();
        self.run();
        true
    }

    fn overrides(&self) -> HashMap<String, String> {
        self.params
            .iter()
            .filter(|p| p.is_float())
            .map(|p| (p.name.clone(), p.value.to_string()))
            .collect()
    }

    /// Compile the current source (with parameter overrides) and render
    /// the preview. On a compile error the diagnostics are captured and
    /// the previous preview is kept. Parameter sliders are refreshed
    /// from the compiled program, preserving values the user already set.
    pub fn run(&mut self) {
        let started = Instant::now();
        match compile_with(&self.source, &self.overrides()) {
            Ok(program) => {
                self.last_compile_ms = started.elapsed().as_secs_f64() * 1000.0;
                let render_started = Instant::now();
                let previous: HashMap<String, f32> = self
                    .params
                    .iter()
                    .map(|p| (p.name.clone(), p.value))
                    .collect();
                self.params = program
                    .params
                    .iter()
                    .map(|info| {
                        let mut param = ParamState::from_info(info);
                        if let Some(value) = previous.get(&param.name) {
                            param.value = *value;
                        }
                        param
                    })
                    .collect();
                let fb = match self.render_backend(&program) {
                    Ok(fb) => fb,
                    Err(error) => {
                        // Honest backend error; keep last-good preview.
                        self.diagnostics = Some(format!("{error:#}"));
                        self.status = format!(
                            "{} backend unavailable — last-good preview kept",
                            self.backend
                        );
                        return;
                    }
                };
                let mut rgba = Vec::with_capacity(fb.pixels.len() * 4);
                for pixel in &fb.pixels {
                    let [r, g, b] = pixel.to_srgb_u8(0.0);
                    rgba.extend_from_slice(&[r, g, b, 255]);
                }
                self.preview = Some(Preview {
                    width: fb.width,
                    height: fb.height,
                    rgba,
                });
                self.diagnostics = None;
                self.last_render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
                self.status = format!(
                    "{} backend · {}x{} preview · compile {:.1} ms · render {:.1} ms · {} param(s)",
                    self.backend,
                    PREVIEW_WIDTH,
                    PREVIEW_HEIGHT,
                    self.last_compile_ms,
                    self.last_render_ms,
                    self.params.len()
                );
            }
            Err(error) => {
                self.diagnostics = Some(format!("{error:#}"));
                self.last_compile_ms = started.elapsed().as_secs_f64() * 1000.0;
                self.status =
                    "compile error — last-good preview kept, see diagnostics".to_string();
            }
        }
    }

    fn render_backend(
        &self,
        program: &crate::script::Program,
    ) -> Result<crate::engine::Framebuffer> {
        match self.backend.as_str() {
            "cpu" => Ok(render_scaled(program, PREVIEW_WIDTH, PREVIEW_HEIGHT)),
            "gpu" => {
                #[cfg(feature = "gpu")]
                {
                    crate::gpu::render_script_gpu_frame(program, 0)
                }
                #[cfg(not(feature = "gpu"))]
                {
                    anyhow::bail!("GPU support not compiled in; rebuild with --features gpu")
                }
            }
            "jit" => {
                #[cfg(feature = "jit")]
                {
                    crate::jit::render_jit_frame(program, 0)
                }
                #[cfg(not(feature = "jit"))]
                {
                    anyhow::bail!("JIT support not compiled in; rebuild with --features jit")
                }
            }
            "auto" => {
                #[cfg(feature = "gpu")]
                {
                    match crate::gpu::render_script_gpu_frame(program, 0) {
                        Ok(fb) => Ok(fb),
                        Err(_) => Ok(render_scaled(program, PREVIEW_WIDTH, PREVIEW_HEIGHT)),
                    }
                }
                #[cfg(not(feature = "gpu"))]
                {
                    Ok(render_scaled(program, PREVIEW_WIDTH, PREVIEW_HEIGHT))
                }
            }
            other => anyhow::bail!("unknown backend '{other}' (cpu|gpu|jit|auto)"),
        }
    }

    /// Optimize-report (-O2) for the current source, shown in Studio.
    pub fn refresh_optimize_report(&mut self) {
        self.optimize_report = Some(match compile_with(&self.source, &self.overrides()) {
            Ok(mut program) => optimize_with_report(&mut program, 2).to_text(),
            Err(error) => format!("{error:#}"),
        });
    }

    /// Set a float parameter by name and re-render. Returns false when
    /// no such float parameter exists.
    pub fn set_param(&mut self, name: &str, value: f32) -> bool {
        let Some(param) = self
            .params
            .iter_mut()
            .find(|p| p.name == name && p.is_float())
        else {
            return false;
        };
        param.value = value.clamp(param.min, param.max);
        self.run();
        true
    }

    /// Compile and render at the program's full resolution, then write
    /// a PNG to `export_path` through the normal export API.
    pub fn export_png(&mut self) -> Result<u64> {
        let program = compile_with(&self.source, &self.overrides())?;
        let fb = render(&program);
        let bytes = save_image(
            &fb,
            Path::new(&self.export_path),
            ImageFormat::Png,
            90,
            true,
        )?;
        self.status = format!(
            "exported {} ({}x{}, {bytes} bytes)",
            self.export_path, fb.width, fb.height
        );
        Ok(bytes)
    }
}

/// Headless smoke check: build the state, load an example with a
/// parameter, render the preview and report. No window is opened.
pub fn smoke() -> Result<String> {
    let mut state = StudioState::default();
    if !state.load_example("warp") {
        anyhow::bail!("embedded example 'warp' missing");
    }
    if let Some(diagnostics) = &state.diagnostics {
        anyhow::bail!("smoke example failed to compile: {diagnostics}");
    }
    let preview = state
        .preview
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("smoke render produced no preview"))?;
    if preview.rgba.len() != (preview.width * preview.height * 4) as usize {
        anyhow::bail!("smoke preview has wrong pixel count");
    }
    Ok(format!(
        "smoke ok: {}x{}, {} params",
        preview.width,
        preview.height,
        state.params.len()
    ))
}

/// The eframe application wrapping [`StudioState`].
pub struct StudioApp {
    state: StudioState,
    texture: Option<egui::TextureHandle>,
    texture_dirty: bool,
}

impl Default for StudioApp {
    fn default() -> Self {
        let mut state = StudioState::default();
        state.run();
        Self {
            state,
            texture: None,
            texture_dirty: true,
        }
    }
}

impl StudioApp {
    fn refresh_texture(&mut self, ctx: &egui::Context) {
        if !self.texture_dirty {
            return;
        }
        if let Some(preview) = &self.state.preview {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [preview.width as usize, preview.height as usize],
                &preview.rgba,
            );
            match &mut self.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "prismforge-preview",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }
        self.texture_dirty = false;
    }
}

impl eframe::App for StudioApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.refresh_texture(&ctx);

        let mut load: Option<String> = None;
        let mut run = false;
        let mut export = false;
        let mut param_changed = false;

        ui.horizontal(|ui| {
            ui.heading("PrismForge Studio");
            if ui.button("Compile & Render").clicked() {
                run = true;
            }
            egui::ComboBox::from_label("backend")
                .selected_text(self.state.backend.clone())
                .show_ui(ui, |ui| {
                    for backend in ["cpu", "gpu", "jit", "auto"] {
                        if ui
                            .selectable_value(
                                &mut self.state.backend,
                                backend.to_string(),
                                backend,
                            )
                            .changed()
                        {
                            run = true;
                        }
                    }
                });
            if ui.button("Optimize report").clicked() {
                self.state.refresh_optimize_report();
            }
            ui.label("export PNG to");
            ui.text_edit_singleline(&mut self.state.export_path);
            if ui.button("Export PNG").clicked() {
                export = true;
            }
        });
        ui.label(&self.state.status);
        ui.separator();

        let texture_id = self.texture.as_ref().map(egui::TextureHandle::id);
        ui.columns(2, |columns| {
            let left = &mut columns[0];
            left.label("Examples");
            egui::ScrollArea::vertical()
                .id_salt("examples")
                .max_height(140.0)
                .show(left, |ui| {
                    for name in StudioState::example_names() {
                        let selected = name == self.state.example_name;
                        if ui.selectable_label(selected, &name).clicked() {
                            load = Some(name);
                        }
                    }
                });
            left.separator();
            let line_count = self.state.source.lines().count().max(1);
            let numbers: String = (1..=line_count)
                .map(|n| format!("{n}\n"))
                .collect::<String>()
                .trim_end()
                .to_string();
            egui::ScrollArea::vertical()
                .id_salt("editor")
                .max_height(360.0)
                .show(left, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.label(egui::RichText::new(numbers).monospace().weak());
                        ui.add(
                            egui::TextEdit::multiline(&mut self.state.source)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .desired_rows(line_count.max(16)),
                        );
                    });
                });
            if !self.state.params.is_empty() {
                left.separator();
                left.label("Parameters");
                for param in &mut self.state.params {
                    if param.is_float() {
                        let slider = egui::Slider::new(&mut param.value, param.min..=param.max)
                            .text(&param.name);
                        if left.add(slider).changed() {
                            param_changed = true;
                        }
                    } else {
                        left.label(format!("{}: {} (not editable)", param.name, param.ty));
                    }
                }
            }
            if let Some(report) = &self.state.optimize_report {
                left.separator();
                left.label(egui::RichText::new(report).monospace().small());
            }
            if let Some(diagnostics) = &self.state.diagnostics {
                left.separator();
                left.label(
                    egui::RichText::new(diagnostics)
                        .monospace()
                        .color(egui::Color32::from_rgb(255, 140, 140)),
                );
            }

            let right = &mut columns[1];
            right.label(format!("Preview {}x{}", PREVIEW_WIDTH, PREVIEW_HEIGHT));
            if let Some(id) = texture_id {
                let width = right.available_width();
                let height = width * PREVIEW_HEIGHT as f32 / PREVIEW_WIDTH as f32;
                right.image((id, egui::vec2(width, height)));
            } else {
                right.label("no preview yet — press Compile & Render");
            }
        });

        if let Some(name) = load {
            self.state.load_example(&name);
            self.texture_dirty = true;
        }
        if run || param_changed {
            self.state.run();
            self.texture_dirty = true;
        }
        if export && let Err(error) = self.state.export_png() {
            self.state.diagnostics = Some(format!("{error:#}"));
            self.state.status = "export failed — see diagnostics".to_string();
        }
    }
}

/// Open the desktop Studio window. Blocks until the window closes.
pub fn run_gui() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PrismForge Studio")
            .with_inner_size([1280.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "PrismForge Studio",
        options,
        Box::new(|_cc| Ok(Box::new(StudioApp::default()))),
    )
    .map_err(|error| anyhow::anyhow!("desktop studio failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_example_renders_preview() {
        let mut state = StudioState::default();
        assert!(state.load_example("first"));
        assert!(state.diagnostics.is_none(), "{:?}", state.diagnostics);
        let preview = state.preview.as_ref().expect("preview rendered");
        assert_eq!((preview.width, preview.height), (640, 360));
        assert_eq!(preview.rgba.len(), 640 * 360 * 4);
        assert!(!state.load_example("no-such-example"));
    }

    #[test]
    fn params_extracted_and_override_rerenders() {
        let mut state = StudioState::default();
        assert!(state.load_example("warp"));
        assert_eq!(state.params.len(), 1);
        assert_eq!(state.params[0].name, "strength");
        assert!(state.params[0].is_float());
        let before = state.preview.clone().expect("preview").rgba;
        assert!(state.set_param("strength", 3.5));
        let after = state.preview.clone().expect("preview").rgba;
        assert_ne!(before, after, "param override must change pixels");
        assert!(!state.set_param("missing", 1.0));
    }

    #[test]
    fn compile_error_captured_as_diagnostics() {
        let mut state = StudioState {
            source: "scene \"Broken\" { layer main { color = ; } }".to_string(),
            ..Default::default()
        };
        state.run();
        let diagnostics = state.diagnostics.expect("diagnostics captured");
        assert!(!diagnostics.is_empty());
        assert!(state.status.contains("compile error"));
    }

    #[test]
    fn backend_selector_honest_and_last_good_kept() {
        let mut state = StudioState::default();
        assert!(state.load_example("first"));
        let good = state.preview.clone().expect("preview").rgba;
        state.backend = "nope".to_string();
        state.run();
        assert!(state.diagnostics.is_some(), "unknown backend errors");
        assert_eq!(state.preview.expect("last-good kept").rgba, good);
        state.backend = "cpu".to_string();
        state.run();
        assert!(state.diagnostics.is_none());
        assert!(state.status.contains("compile"), "{}", state.status);
        state.refresh_optimize_report();
        let report = state.optimize_report.expect("report");
        assert!(report.contains("optimize-report"), "{report}");
    }

    #[test]
    fn smoke_reports_preview_and_params() {
        let report = smoke().expect("smoke passes");
        assert_eq!(report, "smoke ok: 640x360, 1 params");
    }

    #[test]
    fn example_browser_lists_embedded() {
        let names = StudioState::example_names();
        assert!(names.iter().any(|n| n == "first"));
        assert!(names.iter().any(|n| n == "warp"));
    }
}
