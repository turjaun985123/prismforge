//! Optional GPU compute backend (feature `gpu`, wgpu).
//!
//! Six analytic designs are ported to a WGSL compute shader with the
//! same palette-gradient contract as the CPU engine, and compiled
//! PrismScript programs render through generated WGSL. Other
//! designs/constructs report a clear error instead of silently
//! falling back, so a GPU render is never faked by the CPU path.
//!
//! V3 P1: rendering goes through a long-lived [`GpuContext`]
//! (instance/adapter/device/queue created once) with a bounded,
//! clearable pipeline cache keyed by IR hash + adapter
//! capabilities + compiler/wgpu version, hit/miss/eviction stats,
//! an async API (the CLI blocks at its boundary), and a last-good
//! preview that device-loss/pipeline errors never corrupt. The
//! process-wide shared context backs the CLI/bench entry points.

use crate::color::{LinearRgb, resolve_palette};
use crate::engine::{Framebuffer, RenderSettings, find_generator};
use anyhow::{Result, bail};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const GPU_DESIGNS: &[&str] = &[
    "obsidian-gold",
    "emerald-aurora",
    "julia-sapphire",
    "mandelbrot-gold",
    "golden-guilloche",
    "liquid-chrome",
];

fn design_index(id: &str) -> Option<u32> {
    GPU_DESIGNS.iter().position(|d| *d == id).map(|i| i as u32)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    width: u32,
    height: u32,
    seed: u32,
    design: u32,
    stop_count: u32,
    _pad: [u32; 3],
    stops: [[f32; 4]; 8],
}

const SHADER: &str = r#"
struct Uniforms {
    width: u32,
    height: u32,
    seed: u32,
    design: u32,
    stop_count: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
    stops: array<vec4<f32>, 8>,
}
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read_write> pixels: array<vec4<f32>>;

fn hash2(x: i32, y: i32) -> f32 {
    var h = u32(x * 374761393 + y * 668265263) ^ u.seed * 2246822519u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32(h ^ (h >> 16u)) / 4294967295.0;
}
fn vnoise(px: f32, py: f32) -> f32 {
    let ix = i32(floor(px)); let iy = i32(floor(py));
    let fx = px - floor(px); let fy = py - floor(py);
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy); let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1); let d = hash2(ix + 1, iy + 1);
    return mix(mix(a, b, sx), mix(c, d, sx), sy);
}
fn fbm(px: f32, py: f32, octaves: i32) -> f32 {
    var sum = 0.0; var amp = 0.5; var x = px; var y = py;
    for (var i = 0; i < octaves; i++) {
        sum += amp * vnoise(x, y);
        x = x * 2.03 + 11.7; y = y * 2.03 + 5.3; amp *= 0.5;
    }
    return sum;
}
fn gradient(t: f32) -> vec3<f32> {
    let n = f32(u.stop_count - 1u);
    let scaled = clamp(t, 0.0, 1.0) * n;
    let i = min(u32(floor(scaled)), u.stop_count - 2u);
    let f = scaled - floor(scaled);
    return mix(u.stops[i].rgb, u.stops[i + 1u].rgb, f);
}
fn shade(uv: vec2<f32>, aspect: f32) -> vec3<f32> {
    let px = uv.x * aspect;
    if (u.design == 0u) {
        // Obsidian gold: dark stone, glowing veins.
        let warp = fbm(px * 3.0, uv.y * 3.0, 5);
        let vein = pow(1.0 - abs(sin((px * 2.2 + warp * 6.0) * 3.14159)), 24.0);
        var color = gradient(0.05 + fbm(px * 5.0, uv.y * 5.0, 4) * 0.18);
        color += gradient(0.92) * vein * 1.4;
        return color;
    }
    if (u.design == 1u) {
        // Emerald aurora curtains.
        var color = gradient(0.03 + uv.y * 0.08);
        let curtain = fbm(px * 2.4, 0.7, 4);
        let band = exp(-pow((uv.y - 0.25 - curtain * 0.35) * 4.5, 2.0));
        let rays = 0.6 + 0.4 * sin(px * 60.0 + curtain * 20.0);
        color += gradient(0.75) * band * rays * 0.9;
        let star = step(0.9985, hash2(i32(uv.x * 900.0), i32(uv.y * 900.0)));
        color += vec3<f32>(star);
        return color;
    }
    if (u.design == 2u || u.design == 3u) {
        // Julia / Mandelbrot escape time.
        var zx = (uv.x - 0.5) * aspect * 3.0;
        var zy = (uv.y - 0.5) * 3.0;
        var cx = -0.72; var cy = 0.27;
        if (u.design == 3u) {
            cx = zx - 0.55; cy = zy; zx = 0.0; zy = 0.0;
        }
        var iter = 0.0;
        for (var i = 0; i < 160; i++) {
            let xt = zx * zx - zy * zy + cx;
            zy = 2.0 * zx * zy + cy;
            zx = xt;
            if (zx * zx + zy * zy > 16.0) { break; }
            iter += 1.0;
        }
        let t = iter / 160.0;
        return gradient(0.05 + pow(t, 0.55) * 0.9);
    }
    if (u.design == 4u) {
        // Golden guilloche.
        let dx = (uv.x - 0.5) * aspect; let dy = uv.y - 0.5;
        let r = length(vec2<f32>(dx, dy));
        let a = atan2(dy, dx);
        let pattern = sin(r * 90.0 + sin(a * 12.0) * 3.0) * 0.5 + 0.5;
        return gradient(0.08 + pattern * 0.75) * (1.1 - r * 0.7);
    }
    // Liquid chrome.
    let h = fbm(px * 2.4, uv.y * 2.4, 5);
    let slope = fbm(px * 2.4 + 0.08, uv.y * 2.4, 5) - h;
    let env = clamp(0.5 + slope * 9.0 + (uv.y - 0.5) * 0.4, 0.0, 1.0);
    return gradient(env);
}
@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.width || gid.y >= u.height) { return; }
    let uv = vec2<f32>(
        (f32(gid.x) + 0.5) / f32(u.width),
        (f32(gid.y) + 0.5) / f32(u.height),
    );
    let aspect = f32(u.width) / f32(u.height);
    let color = shade(uv, aspect);
    pixels[gid.y * u.width + gid.x] = vec4<f32>(color, 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ScriptUniforms {
    width: u32,
    height: u32,
    seed_lo: u32,
    seed_hi: u32,
    field_res: u32,
    field_height: u32,
    time: f32,
    frame: f32,
    fps: f32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
    background: [f32; 4],
    /// Per named field: (offset, width, height, unused) into the
    /// packed field buffer (simulation field first at offset 0).
    field_meta: [[u32; 4]; 16],
}

/// wgpu version the pipeline-cache key is bound to; bump with
/// Cargo.toml.
const WGPU_VERSION: &str = "31.0.1";
/// Default pipeline-cache capacity (compiled pipelines).
pub const GPU_PIPELINE_CACHE_CAPACITY: usize = 8;

static CONTEXTS_CREATED: AtomicU64 = AtomicU64::new(0);
static ADAPTER_REQUESTS: AtomicU64 = AtomicU64::new(0);
static DEVICE_REQUESTS: AtomicU64 = AtomicU64::new(0);

/// GPU counters: process-wide context creation plus the shared
/// context's pipeline-cache / render counters. Warm renders must
/// not increase `adapter_requests`/`device_requests` and must hit
/// the pipeline cache — CI asserts exactly that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuStats {
    pub contexts_created: u64,
    pub adapter_requests: u64,
    pub device_requests: u64,
    pub pipeline_hits: u64,
    pub pipeline_misses: u64,
    pub pipeline_evictions: u64,
    pub cache_entries: usize,
    pub cache_capacity: usize,
    pub renders: u64,
    pub errors: u64,
}

/// Pipeline-cache key: IR hash (script program hash, or the design
/// shader hash) + adapter capabilities + compiler/wgpu version, so
/// a pipeline is never reused across devices or codegen versions.
#[derive(Clone, PartialEq, Eq, Hash)]
struct GpuCacheKey {
    ir_hash: String,
    caps: String,
    version: String,
}

/// Bounded LRU cache (generic so the eviction logic is unit-tested
/// without a GPU; production values are compute pipelines).
struct PipelineCache<V> {
    capacity: usize,
    entries: HashMap<GpuCacheKey, Arc<V>>,
    order: VecDeque<GpuCacheKey>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl<V> PipelineCache<V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    fn get(&mut self, key: &GpuCacheKey) -> Option<Arc<V>> {
        match self.entries.get(key) {
            Some(value) => {
                self.hits += 1;
                let value = Arc::clone(value);
                self.order.retain(|existing| existing != key);
                self.order.push_back(key.clone());
                Some(value)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    fn insert(&mut self, key: GpuCacheKey, value: Arc<V>) {
        self.order.retain(|existing| existing != &key);
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
        while self.entries.len() > self.capacity {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.entries.remove(&oldest);
                    self.evictions += 1;
                }
                None => break,
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

/// Long-lived GPU context: instance/adapter/device/queue are
/// created once and reused across renders (the pre-V3 runtime
/// recreated all of them per call). Holds the bounded pipeline
/// cache and the last successfully rendered framebuffer, so a
/// device-loss or pipeline error never corrupts the last-good
/// preview a caller is showing.
pub struct GpuContext {
    // Kept alive for the adapter/device lifetime.
    _instance: wgpu::Instance,
    _adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_label: String,
    caps: String,
    cache: Mutex<PipelineCache<wgpu::ComputePipeline>>,
    renders: AtomicU64,
    errors: AtomicU64,
    last_good: Mutex<Option<Framebuffer>>,
    lost: Mutex<Option<String>>,
}

impl GpuContext {
    /// Create a context (adapter + device request). Async; the CLI
    /// blocks at its boundary via [`GpuContext::new_blocking`] or
    /// the shared-context wrappers below.
    pub async fn new() -> Result<Self> {
        let instance = wgpu::Instance::default();
        ADAPTER_REQUESTS.fetch_add(1, Ordering::Relaxed);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
            .map_err(|e| anyhow::anyhow!("no GPU adapter available on this machine: {e}"))?;
        let info = adapter.get_info();
        let adapter_label = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let limits = adapter.limits();
        let caps = format!(
            "{}|{:?}|{:?}|max_storage={}|max_workgroup_x={}",
            info.name,
            info.backend,
            info.device_type,
            limits.max_storage_buffer_binding_size,
            limits.max_compute_workgroup_size_x
        );
        DEVICE_REQUESTS.fetch_add(1, Ordering::Relaxed);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("prismforge"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
                ..Default::default()
            })
            .await?;
        CONTEXTS_CREATED.fetch_add(1, Ordering::Relaxed);
        eprintln!("GPU adapter: {adapter_label}");
        Ok(Self {
            _instance: instance,
            _adapter: adapter,
            device,
            queue,
            adapter_label,
            caps,
            cache: Mutex::new(PipelineCache::new(GPU_PIPELINE_CACHE_CAPACITY)),
            renders: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            last_good: Mutex::new(None),
            lost: Mutex::new(None),
        })
    }

    pub fn new_blocking() -> Result<Self> {
        pollster::block_on(Self::new())
    }

    pub fn adapter_label(&self) -> &str {
        &self.adapter_label
    }

    /// True after a render failed with a device-loss error; the
    /// shared context is dropped then so the next render recreates
    /// instance/adapter/device instead of reusing a dead device.
    pub fn is_lost(&self) -> bool {
        self.lost
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Last successfully rendered framebuffer, if any. Failed
    /// renders never replace it.
    pub fn last_good_preview(&self) -> Option<Framebuffer> {
        self.last_good
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn clear_pipeline_cache(&self) {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn stats(&self) -> GpuStats {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        GpuStats {
            contexts_created: CONTEXTS_CREATED.load(Ordering::Relaxed),
            adapter_requests: ADAPTER_REQUESTS.load(Ordering::Relaxed),
            device_requests: DEVICE_REQUESTS.load(Ordering::Relaxed),
            pipeline_hits: cache.hits,
            pipeline_misses: cache.misses,
            pipeline_evictions: cache.evictions,
            cache_entries: cache.entries.len(),
            cache_capacity: cache.capacity,
            renders: self.renders.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        }
    }

    fn cache_key(&self, ir_hash: String) -> GpuCacheKey {
        GpuCacheKey {
            ir_hash,
            caps: self.caps.clone(),
            version: format!(
                "prismforge-{}+wgpu-{WGPU_VERSION}",
                env!("CARGO_PKG_VERSION")
            ),
        }
    }

    /// Render one of the six ported designs on this context.
    pub async fn render_design_async(
        &self,
        id: &str,
        settings: &RenderSettings,
    ) -> Result<Framebuffer> {
        let design = match design_index(id) {
            Some(d) => d,
            None => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                bail!(
                    "design '{id}' has no GPU port yet (GPU designs: {})",
                    GPU_DESIGNS.join(", ")
                );
            }
        };
        let info = find_generator(id)?.info();
        let palette_spec = if settings.palette.is_empty() {
            info.default_palette
        } else {
            settings.palette.as_str()
        };
        let (_, stops) = resolve_palette(palette_spec)?;
        let mut uniform_stops = [[0.0f32; 4]; 8];
        for (i, stop) in stops.iter().take(8).enumerate() {
            uniform_stops[i] = [stop.r, stop.g, stop.b, 1.0];
        }
        let uniforms = Uniforms {
            width: settings.width,
            height: settings.height,
            seed: settings.seed as u32,
            design,
            stop_count: stops.len().min(8) as u32,
            _pad: [0; 3],
            stops: uniform_stops,
        };
        // One shader for all six designs (design is a uniform), so
        // one cached pipeline serves every design render.
        let ir_hash = format!("design-shader:{}", blake3::hash(SHADER.as_bytes()).to_hex());
        self.dispatch(
            SHADER,
            ir_hash,
            bytemuck::bytes_of(&uniforms),
            settings.width,
            settings.height,
            true,
            None,
        )
        .await
    }

    /// Render a compiled PrismScript program (generated WGSL) on
    /// this context. Unsupported constructs error clearly; there
    /// is no silent CPU fallback in explicit GPU mode.
    pub async fn render_script_async(
        &self,
        program: &crate::script::Program,
    ) -> Result<Framebuffer> {
        self.render_script_frame_async(program, 0).await
    }

    /// Render one deterministic animation frame (time/frame/fps
    /// uniforms: time = frame / fps exactly).
    pub async fn render_script_frame_async(
        &self,
        program: &crate::script::Program,
        frame: u32,
    ) -> Result<Framebuffer> {
        let wgsl = match crate::script::emit_wgsl(program) {
            Ok(wgsl) => wgsl,
            Err(error) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                return Err(error);
            }
        };
        let sim_field = program
            .simulation
            .as_ref()
            .map(crate::script::simulate_field);
        let fields =
            crate::script::compute_fields(program, program.width, program.height);
        // Packed field buffer: simulation field at offset 0, then
        // each named density field; field_meta indexes into it.
        let mut packed: Vec<f32> = Vec::new();
        if let Some(field) = &sim_field {
            packed.extend_from_slice(&field.data);
        }
        let mut field_meta = [[0u32; 4]; 16];
        for (index, field) in fields.iter().enumerate().take(16) {
            field_meta[index] = [
                packed.len() as u32,
                field.width as u32,
                field.height as u32,
                0,
            ];
            packed.extend_from_slice(&field.data);
        }
        if packed.is_empty() {
            packed.push(0.0);
        }
        let uniforms = ScriptUniforms {
            width: program.width,
            height: program.height,
            seed_lo: program.seed as u32,
            seed_hi: (program.seed >> 32) as u32,
            field_res: sim_field.as_ref().map_or(0, |f| f.width as u32),
            field_height: sim_field.as_ref().map_or(0, |f| f.height as u32),
            time: crate::script::frame_time(program, frame),
            frame: frame as f32,
            fps: crate::script::program_fps(program),
            pad0: 0,
            pad1: 0,
            pad2: 0,
            background: [
                program.background[0],
                program.background[1],
                program.background[2],
                1.0,
            ],
            field_meta,
        };
        let ir_hash = crate::script::program_ir_hash(program);
        let mut framebuffer = self
            .dispatch(
                &wgsl,
                ir_hash,
                bytemuck::bytes_of(&uniforms),
                program.width,
                program.height,
                false,
                Some(&packed),
            )
            .await?;
        // Effects/particles: same host post-processing as CPU.
        crate::script::apply_post(program, &mut framebuffer);
        *self.last_good.lock().unwrap_or_else(|e| e.into_inner()) = Some(framebuffer.clone());
        Ok(framebuffer)
    }

    pub fn render_design_blocking(
        &self,
        id: &str,
        settings: &RenderSettings,
    ) -> Result<Framebuffer> {
        pollster::block_on(self.render_design_async(id, settings))
    }

    pub fn render_script_blocking(&self, program: &crate::script::Program) -> Result<Framebuffer> {
        pollster::block_on(self.render_script_async(program))
    }

    pub fn render_script_frame_blocking(
        &self,
        program: &crate::script::Program,
        frame: u32,
    ) -> Result<Framebuffer> {
        pollster::block_on(self.render_script_frame_async(program, frame))
    }

    /// Shared dispatch: cached pipeline + per-render buffers.
    /// `uniform_first` selects the bind-group layout (design
    /// shader: uniform=0/storage=1; script WGSL: storage=0/
    /// uniform=1). On success the framebuffer becomes the
    /// last-good preview; on any error it is left untouched.
    #[allow(clippy::too_many_arguments)]
    async fn dispatch(
        &self,
        wgsl: &str,
        ir_hash: String,
        uniforms: &[u8],
        width: u32,
        height: u32,
        uniform_first: bool,
        field: Option<&[f32]>,
    ) -> Result<Framebuffer> {
        match self
            .dispatch_inner(wgsl, ir_hash, uniforms, width, height, uniform_first, field)
            .await
        {
            Ok(framebuffer) => {
                self.renders.fetch_add(1, Ordering::Relaxed);
                *self.last_good.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(framebuffer.clone());
                Ok(framebuffer)
            }
            Err(error) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                let message = format!("{error:#}");
                if message.to_lowercase().contains("device") && message.contains("lost") {
                    *self.lost.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
                }
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn dispatch_inner(
        &self,
        wgsl: &str,
        ir_hash: String,
        uniforms: &[u8],
        width: u32,
        height: u32,
        uniform_first: bool,
        field: Option<&[f32]>,
    ) -> Result<Framebuffer> {
        let device = &self.device;
        let queue = &self.queue;
        // Validation error scope: shader/pipeline creation errors
        // surface here instead of silently producing a bad
        // pipeline that would be cached.
        let mut scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let key = self.cache_key(ir_hash);
        let cached = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key);
        let pipeline = match cached {
            Some(pipeline) => pipeline,
            None => {
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("prismforge compute"),
                    source: wgpu::ShaderSource::Wgsl(wgsl.into()),
                });
                let pipeline = Arc::new(device.create_compute_pipeline(
                    &wgpu::ComputePipelineDescriptor {
                        label: Some("prismforge"),
                        layout: None,
                        module: &shader,
                        entry_point: Some("main"),
                        compilation_options: Default::default(),
                        cache: None,
                    },
                ));
                if let Some(error) = scope.pop().await {
                    return Err(anyhow::anyhow!("GPU pipeline creation failed: {error}"));
                }
                scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                self.cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, Arc::clone(&pipeline));
                pipeline
            }
        };
        let pixel_count = (width * height) as usize;
        let buffer_size = (pixel_count * 16) as u64;
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: uniforms.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform_buffer, 0, uniforms);
        let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pixels"),
            size: buffer_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("staging"),
            size: buffer_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let field_buffer = field.map(|data| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("field"),
                size: (data.len().max(1) * 4) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytemuck::cast_slice(data));
            buffer
        });
        let layout = pipeline.get_bind_group_layout(0);
        let (uniform_binding, storage_binding) = if uniform_first { (0, 1) } else { (1, 0) };
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: uniform_binding,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: storage_binding,
                resource: output_buffer.as_entire_binding(),
            },
        ];
        if let Some(buffer) = &field_buffer {
            entries.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: buffer.as_entire_binding(),
            });
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("prismforge"),
            layout: &layout,
            entries: &entries,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        }
        encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, buffer_size);
        queue.submit(Some(encoder.finish()));
        if let Some(error) = scope.pop().await {
            return Err(anyhow::anyhow!("GPU dispatch failed: {error}"));
        }
        let slice = staging_buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        receiver
            .recv()
            .map_err(|_| anyhow::anyhow!("GPU readback channel closed (device lost?)"))??;
        let data = slice.get_mapped_range()?;
        let floats: &[f32] = bytemuck::cast_slice(&data);
        let pixels: Vec<LinearRgb> = floats
            .chunks_exact(4)
            .map(|c| LinearRgb::new(c[0], c[1], c[2]))
            .collect();
        drop(data);
        staging_buffer.unmap();
        Ok(Framebuffer {
            width,
            height,
            pixels,
        })
    }
}

static SHARED_CONTEXT: Mutex<Option<Arc<GpuContext>>> = Mutex::new(None);

/// Process-wide shared context, created on first use and reused
/// for every render after that (CLI, bench, Studio-style
/// re-renders). A context that reported device loss is replaced.
pub async fn shared_context() -> Result<Arc<GpuContext>> {
    {
        let guard = SHARED_CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(context) = guard.as_ref()
            && !context.is_lost()
        {
            return Ok(Arc::clone(context));
        }
    }
    let context = Arc::new(GpuContext::new().await?);
    let mut guard = SHARED_CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.as_ref()
        && !existing.is_lost()
    {
        return Ok(Arc::clone(existing));
    }
    *guard = Some(Arc::clone(&context));
    Ok(context)
}

pub fn shared_context_blocking() -> Result<Arc<GpuContext>> {
    pollster::block_on(shared_context())
}

/// Drop the shared context (next render recreates it). Used after
/// device loss and by cold/warm measurement.
pub fn reset_shared_context() {
    *SHARED_CONTEXT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Clear the shared context's pipeline cache (context/device stay).
pub fn clear_gpu_pipeline_cache() {
    if let Some(context) = SHARED_CONTEXT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        context.clear_pipeline_cache();
    }
}

/// Process-wide counters plus the shared context's cache/render
/// counters (zero cache counters before the first render).
pub fn gpu_stats() -> GpuStats {
    let guard = SHARED_CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(context) => context.stats(),
        None => GpuStats {
            contexts_created: CONTEXTS_CREATED.load(Ordering::Relaxed),
            adapter_requests: ADAPTER_REQUESTS.load(Ordering::Relaxed),
            device_requests: DEVICE_REQUESTS.load(Ordering::Relaxed),
            cache_capacity: GPU_PIPELINE_CACHE_CAPACITY,
            ..GpuStats::default()
        },
    }
}

/// Last-good preview of the shared context, if it has rendered.
pub fn last_good_preview() -> Option<Framebuffer> {
    SHARED_CONTEXT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|context| context.last_good_preview())
}

/// Async design render on the shared context.
pub async fn render_gpu_async(id: &str, settings: &RenderSettings) -> Result<Framebuffer> {
    let context = shared_context().await?;
    let result = context.render_design_async(id, settings).await;
    if context.is_lost() {
        reset_shared_context();
    }
    result
}

/// Async PrismScript render on the shared context.
pub async fn render_script_gpu_async(program: &crate::script::Program) -> Result<Framebuffer> {
    let context = shared_context().await?;
    let result = context.render_script_async(program).await;
    if context.is_lost() {
        reset_shared_context();
    }
    result
}

/// Blocking design render (CLI boundary) on the shared context.
pub fn render_gpu(id: &str, settings: &RenderSettings) -> Result<Framebuffer> {
    pollster::block_on(render_gpu_async(id, settings))
}

/// Blocking PrismScript render (CLI boundary) on the shared
/// context. Unsupported constructs error clearly; no silent CPU
/// fallback in explicit GPU mode.
pub fn render_script_gpu(program: &crate::script::Program) -> Result<Framebuffer> {
    pollster::block_on(render_script_gpu_async(program))
}

/// Blocking animation-frame render on the shared context.
pub fn render_script_gpu_frame(
    program: &crate::script::Program,
    frame: u32,
) -> Result<Framebuffer> {
    pollster::block_on(async {
        let context = shared_context().await?;
        let result = context.render_script_frame_async(program, frame).await;
        if context.is_lost() {
            reset_shared_context();
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(ir: &str) -> GpuCacheKey {
        GpuCacheKey {
            ir_hash: ir.to_string(),
            caps: "llvmpipe|Vulkan".to_string(),
            version: "prismforge-test+wgpu-31.0.1".to_string(),
        }
    }

    #[test]
    fn pipeline_cache_lru_hits_misses_eviction_clear() {
        let mut cache: PipelineCache<u32> = PipelineCache::new(2);
        assert!(cache.get(&key("a")).is_none());
        cache.insert(key("a"), Arc::new(1));
        cache.insert(key("b"), Arc::new(2));
        assert_eq!(*cache.get(&key("a")).unwrap(), 1);
        // Inserting c evicts b (least recently used after a hit).
        cache.insert(key("c"), Arc::new(3));
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.evictions, 1);
        assert!(cache.get(&key("b")).is_none());
        assert_eq!(cache.hits, 1);
        assert_eq!(cache.misses, 2);
        cache.clear();
        assert!(cache.entries.is_empty());
        // Same IR hash under different caps/version is a miss:
        // pipelines are never reused across devices/codegen.
        cache.insert(key("a"), Arc::new(1));
        let mut other_caps = key("a");
        other_caps.caps = "other-gpu|Metal".to_string();
        assert!(cache.get(&other_caps).is_none());
        let mut other_version = key("a");
        other_version.version = "prismforge-next+wgpu-31.0.1".to_string();
        assert!(cache.get(&other_version).is_none());
    }

    /// Real-device (llvmpipe in CI) warm-reuse + last-good test.
    /// Skips only when no adapter exists at all; CI installs
    /// llvmpipe, so there it must actually run.
    #[test]
    fn warm_renders_reuse_context_and_pipeline_last_good_survives_error() {
        let Ok(context) = GpuContext::new_blocking() else {
            eprintln!("skipping GPU test: no adapter available");
            return;
        };
        let source = "scene \"T\" { resolution 64 x 36; layer main { \
                      color = mix(#000000, #FFFFFF, fbm(uv * 3.0)); } \
                      export \"t.png\"; }";
        let program = crate::script::compile(source).expect("test program compiles");
        let before = context.stats();
        let first = context
            .render_script_blocking(&program)
            .expect("first GPU render");
        let second = context
            .render_script_blocking(&program)
            .expect("warm GPU render");
        assert_eq!(first.pixels.len(), second.pixels.len());
        for (a, b) in first.pixels.iter().zip(second.pixels.iter()) {
            assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b), "warm pixels identical");
        }
        let after = context.stats();
        assert_eq!(
            after.adapter_requests, before.adapter_requests,
            "warm render must not re-request the adapter"
        );
        assert_eq!(
            after.device_requests, before.device_requests,
            "warm render must not re-request the device"
        );
        assert_eq!(after.pipeline_misses, before.pipeline_misses + 1);
        assert_eq!(after.pipeline_hits, before.pipeline_hits + 1);
        // A failed render leaves the last-good preview untouched.
        let good = context.last_good_preview().expect("last-good set");
        let settings = RenderSettings {
            width: 64,
            height: 36,
            ..RenderSettings::default()
        };
        assert!(
            context
                .render_design_blocking("no-such-design", &settings)
                .is_err()
        );
        let still_good = context.last_good_preview().expect("last-good kept");
        assert_eq!(good.pixels.len(), still_good.pixels.len());
        for (a, b) in good.pixels.iter().zip(still_good.pixels.iter()) {
            assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b));
        }
        assert_eq!(context.stats().errors, after.errors + 1);
    }

    /// CPU/GPU diff over the 2D corpus on llvmpipe (V3 P2 slice
    /// 4): multi-layer blend, palettes, control flow, structs,
    /// matrices, simulation field, effects. The WGSL noise port
    /// is bit-exact in the hash, so diffs are float-rounding
    /// level; tolerance 0.02 max channel diff is documented and
    /// the measured max is printed.
    #[test]
    fn cpu_gpu_diff_corpus() {
        let Ok(context) = GpuContext::new_blocking() else {
            eprintln!("skipping GPU diff test: no adapter available");
            return;
        };
        // (name, source, animation frame)
        let sources: Vec<(&str, String, u32)> = vec![
            (
                "vec4-matrices",
                include_str!("../examples/vec4-matrices.pf").to_string(),
                0,
            ),
            (
                "structs-arrays",
                include_str!("../examples/structs-arrays.pf").to_string(),
                0,
            ),
            (
                "control-flow",
                include_str!("../examples/control-flow.pf").to_string(),
                0,
            ),
            (
                "nebula-multilayer-palette-effects",
                include_str!("../examples/nebula.pf").to_string(),
                0,
            ),
            (
                "noise-family",
                "scene \"t\" { resolution 128 x 72; seed 99; layer m { \
                 let p = centered_uv * 2.0; \
                 let n = ridged(p, 4) + worley(p * 1.5) * 0.3; \
                 let c = curl(p); \
                 color = hsv(fract(n * 0.5 + c.x * 0.1), 0.7, clamp(n, 0.0, 1.0)); } }"
                    .to_string(),
                0,
            ),
            (
                "simulation-field",
                "scene \"t\" { resolution 128 x 72; seed 7; \
                 simulation organic { resolution 64; iterations 200; feed 0.0545; kill 0.062; } \
                 layer m { let f = sample_field(uv); \
                 color = mix(#0A1030, #FFC857, clamp(f * 2.0, 0.0, 1.0)); } }"
                    .to_string(),
                0,
            ),
            (
                "blend-modes",
                "scene \"t\" { resolution 128 x 72; background #202838; \
                 layer a { color = hsv(uv.x, 0.8, 0.9); alpha = 0.7; } \
                 layer b { blend overlay; opacity 0.6; color = hsv(uv.y, 0.6, 0.8); } \
                 layer c { blend difference; color = rgb(uv.x * 0.4, 0.2, uv.y * 0.4); } }"
                    .to_string(),
                0,
            ),
            (
                "animation-frame-7",
                include_str!("../examples/animation.pf").to_string(),
                7,
            ),
        ];
        for (name, source, frame) in sources {
            let mut program = crate::script::compile(&source)
                .unwrap_or_else(|error| panic!("{name} compiles: {error}"));
            program.width = 128;
            program.height = 72;
            let cpu = crate::script::render_scaled_frame(&program, 128, 72, frame);
            let gpu = context
                .render_script_frame_blocking(&program, frame)
                .unwrap_or_else(|error| panic!("{name} GPU render: {error}"));
            assert_eq!(cpu.pixels.len(), gpu.pixels.len(), "{name}");
            let mut max_diff = 0.0f32;
            for (a, b) in cpu.pixels.iter().zip(gpu.pixels.iter()) {
                max_diff = max_diff
                    .max((a.r - b.r).abs())
                    .max((a.g - b.g).abs())
                    .max((a.b - b.b).abs());
            }
            eprintln!("cpu/gpu {name}: max channel diff {max_diff:.6}");
            assert!(max_diff <= 0.02, "{name} max diff {max_diff} > 0.02");
        }
        // 3D is an explicit GPU error, never a silent fallback.
        let program = crate::script::compile(
            "material m { base_color #FF0000; } \
             scene \"t\" { resolution 32 x 32; \
             sphere orb { position vec3(0.0, 0.0, 0.0); radius 1.0; material m; } }",
        );
        if let Ok(program) = program {
            let error = context
                .render_script_blocking(&program)
                .expect_err("3D must error on GPU");
            assert!(error.to_string().contains("3D"), "{error}");
        }
    }
}
