//! Native-code JIT backend for PrismScript (feature `jit`, off by
//! default).
//!
//! Each layer's verified register IR is compiled with Cranelift to a
//! native function with signature
//! `fn(u, v, aspect, regs: *mut f32, out: *mut f32, ctx)`, where
//! `regs` is a flat array of 4 floats per register (matching the VM
//! `Value [f32; 4]`) and `out` receives `[r, g, b, alpha]`.
//! Arithmetic, comparisons, logic and control flow are emitted
//! inline. Common math builtins are also emitted inline in
//! Cranelift IR (abs/sqrt/floor/ceil/fract/sign/clamp/saturate/
//! min/max/step/smoothstep/mix/lerp and the vec2/vec3/rgb
//! constructors) or as direct scalar host calls with the exact
//! Rust `f32` semantics (sin/cos/tan/exp/log/pow/atan2: no
//! register-array round-trip, no argument `Vec`). V3 P2 slice 5
//! inlined the rest of the common set: length/distance/dot/
//! normalize/rotate, hsv, luminance, round, glow and the SDF
//! shapes + smooth union. Only the noise family
//! (noise/fbm/ridged/worley/curl/domain_warp/random — exact
//! hash semantics), palette sampling, field sampling and `mod`
//! (exact `rem_euclid`
//! semantics) call host functions that reuse the exact VM
//! implementation, so results match the CPU backend within the
//! documented differential tolerance (1e-4 max channel difference;
//! in practice the inline forms reproduce the VM formulas
//! operation-for-operation, so differences are at most a few ulp
//! from FMA contraction in native code).
//!
//! Compiled programs are cached process-wide by
//! [`compile_jit_cached`]: the key is the optimized-IR hash
//! (`script::program_ir_hash`) plus target features plus compiler
//! version, the cache is bounded (LRU eviction) and clearable, and
//! a hit renders bit-identical pixels to a miss because the key
//! covers every render-relevant field. `render_jit` and
//! `watch --backend jit` reuse it across repeated runs.
//!
//! Safety model (plan section 24): JIT execution is for trusted
//! local programs only and is reachable solely through the explicit
//! `--backend jit` flag. Only programs that pass the bytecode
//! verifier are compiled, register/palette/jump indices are checked
//! by that verifier before code generation, and generated code can
//! only touch the caller-provided register/output arrays plus the
//! read-only host context. A per-pixel instruction budget (same
//! 1,000,000 bound as the VM, charged per basic block) keeps
//! pathological loops from hanging the process.

use crate::color::LinearRgb;
use crate::engine::Framebuffer;
use crate::script::{Instr, Program};
use anyhow::{Result, bail};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::Ieee32;
use cranelift_codegen::ir::{AbiParam, Block, InstBuilder, MemFlagsData, Value, types};
use cranelift_codegen::settings::Configurable;
use cranelift_codegen::{Context, settings};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Linkage, Module};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Read-only context handed to generated code and host callbacks.
/// Pointers borrow storage owned by [`JitProgram`]; they stay valid
/// for the whole render because the program is not mutated while
/// rendering.
#[repr(C)]
struct HostCtx {
    seed: u64,
    palette_data: *const f32,
    palette_meta: *const u32,
    palette_count: u32,
    field: *const f32,
    field_width: u32,
    field_height: u32,
    fields: *const crate::script::FieldData,
    field_count: u32,
    textures: *const crate::script::TextureResource,
    texture_count: u32,
}

// The context is read-only during a render; sharing it across
// row threads is safe.
unsafe impl Sync for HostCtx {}

type LayerFn =
    unsafe extern "C" fn(f32, f32, f32, *mut f32, *mut f32, *const HostCtx, f32, f32, f32);
type HostFn = unsafe extern "C" fn(*const HostCtx, *mut f32, i32, i32, i32, i32, i32, i32, i32);

/// Reads register `reg` (4 lanes) from the flat register array.
///
/// # Safety
/// `regs` must point to at least `(reg + 1) * 4` floats. Indices
/// come from verified bytecode, so this holds for every call the
/// generated code makes.
unsafe fn read_reg(regs: *const f32, reg: i32) -> [f32; 4] {
    let base = (reg as usize) * 4;
    unsafe {
        [
            *regs.add(base),
            *regs.add(base + 1),
            *regs.add(base + 2),
            *regs.add(base + 3),
        ]
    }
}

/// Writes register `reg` (4 lanes) in the flat register array.
///
/// # Safety
/// Same contract as [`read_reg`].
unsafe fn write_reg(regs: *mut f32, reg: i32, value: [f32; 4]) {
    let base = (reg as usize) * 4;
    unsafe {
        for (lane, component) in value.iter().enumerate() {
            *regs.add(base + lane) = *component;
        }
    }
}

/// Host callback: `pf_builtin(ctx, regs, out, id, a0, a1, a2, a3, argc)`.
/// Delegates to the shared VM builtin implementation.
///
/// # Safety
/// Called only from generated code with verified register indices
/// and a live [`HostCtx`].
unsafe extern "C" fn pf_builtin(
    ctx: *const HostCtx,
    regs: *mut f32,
    out: i32,
    id: i32,
    a0: i32,
    a1: i32,
    a2: i32,
    a3: i32,
    argc: i32,
) {
    unsafe {
        let arg_regs = [a0, a1, a2, a3];
        let argc = argc.clamp(0, 4) as usize;
        let mut args = [[0.0f32; 4]; 4];
        for (slot, reg) in args.iter_mut().zip(&arg_regs[..argc]) {
            *slot = read_reg(regs, *reg);
        }
        let value = crate::script::builtin_value(id as usize, (*ctx).seed, &args, argc);
        write_reg(regs, out, value);
    }
}

/// Host callback: `pf_palette(ctx, regs, out, palette, t_reg, ..)`,
/// mirroring the VM `PaletteSample` instruction.
///
/// # Safety
/// Same contract as [`pf_builtin`]; the palette index is verified
/// against the program's palette count before code generation.
unsafe extern "C" fn pf_palette(
    ctx: *const HostCtx,
    regs: *mut f32,
    out: i32,
    palette: i32,
    t_reg: i32,
    _unused0: i32,
    _unused1: i32,
    _unused2: i32,
    _unused3: i32,
) {
    unsafe {
        let t = read_reg(regs, t_reg)[0].clamp(0.0, 1.0);
        let color = if palette >= 0 && (palette as u32) < (*ctx).palette_count {
            let meta = (*ctx).palette_meta.add((palette as usize) * 2);
            let offset = *meta as usize;
            let len = *meta.add(1) as usize;
            let stops = std::slice::from_raw_parts(
                (*ctx).palette_data.add(offset * 3) as *const [f32; 3],
                len,
            );
            crate::script::sample_stops(stops, t)
        } else {
            [0.0; 3]
        };
        write_reg(regs, out, [color[0], color[1], color[2], 1.0]);
    }
}

/// Host callback: `pf_sample_field(ctx, regs, out, uv_reg, ..)`,
/// mirroring the VM `SampleField` instruction (0 without a field).
///
/// # Safety
/// Same contract as [`pf_builtin`].
unsafe extern "C" fn pf_sample_field(
    ctx: *const HostCtx,
    regs: *mut f32,
    out: i32,
    uv_reg: i32,
    _unused0: i32,
    _unused1: i32,
    _unused2: i32,
    _unused3: i32,
    _unused4: i32,
) {
    unsafe {
        let uv = read_reg(regs, uv_reg);
        let value = if (*ctx).field.is_null() || (*ctx).field_width == 0 {
            0.0
        } else {
            let width = (*ctx).field_width as usize;
            let height = (*ctx).field_height as usize;
            let data = std::slice::from_raw_parts((*ctx).field, width * height);
            crate::script::sample_field_data(data, width, height, uv[0], uv[1])
        };
        write_reg(regs, out, [value; 4]);
    }
}

/// Host callback: `pf_sample_named_field(ctx, regs, out, field,
/// uv_reg, ..)`, mirroring the VM `SampleNamedField` instruction.
///
/// # Safety
/// Same contract as [`pf_builtin`]; the field index is verified
/// against the program's field count before code generation.
unsafe extern "C" fn pf_sample_named_field(
    ctx: *const HostCtx,
    regs: *mut f32,
    out: i32,
    field: i32,
    uv_reg: i32,
    _unused0: i32,
    _unused1: i32,
    _unused2: i32,
    _unused3: i32,
) {
    unsafe {
        let uv = read_reg(regs, uv_reg);
        let value = if field >= 0 && (field as u32) < (*ctx).field_count {
            (*(*ctx).fields.add(field as usize)).sample(uv[0], uv[1])
        } else {
            0.0
        };
        write_reg(regs, out, [value; 4]);
    }
}

/// Host callback: `pf_sample_texture(ctx, regs, out, texture,
/// uv_reg, ..)`, mirroring the VM `SampleTexture` instruction
/// (exact same sampler).
///
/// # Safety
/// Same contract as [`pf_palette`]; the texture index is
/// verified against the program's texture count.
unsafe extern "C" fn pf_sample_texture(
    ctx: *const HostCtx,
    regs: *mut f32,
    out: i32,
    texture: i32,
    uv_reg: i32,
    _unused0: i32,
    _unused1: i32,
    _unused2: i32,
    _unused3: i32,
) {
    unsafe {
        let uv = read_reg(regs, uv_reg);
        let sampled = if texture >= 0 && (texture as u32) < (*ctx).texture_count {
            (*(*ctx).textures.add(texture as usize)).sample(uv[0], uv[1])
        } else {
            [1.0, 0.0, 1.0, 1.0]
        };
        write_reg(regs, out, sampled);
    }
}

/// Host callback: `pf_mod(ctx, regs, out, b, c, ..)`, exact
/// per-lane `f32::rem_euclid` as in the VM `Mod` instruction.
///
/// # Safety
/// Same contract as [`pf_builtin`].
unsafe extern "C" fn pf_mod(
    _ctx: *const HostCtx,
    regs: *mut f32,
    out: i32,
    b: i32,
    c: i32,
    _unused0: i32,
    _unused1: i32,
    _unused2: i32,
    _unused3: i32,
) {
    unsafe {
        let x = read_reg(regs, b);
        let y = read_reg(regs, c);
        write_reg(
            regs,
            out,
            [
                x[0].rem_euclid(y[0]),
                x[1].rem_euclid(y[1]),
                x[2].rem_euclid(y[2]),
                x[3].rem_euclid(y[3]),
            ],
        );
    }
}

/// Direct scalar host calls for transcendental builtins: exact
/// Rust `f32` semantics, arguments in registers, no `Vec` and no
/// register-array indexing in the callback path.
unsafe extern "C" fn pf_sin(x: f32) -> f32 {
    x.sin()
}
unsafe extern "C" fn pf_cos(x: f32) -> f32 {
    x.cos()
}
unsafe extern "C" fn pf_tan(x: f32) -> f32 {
    x.tan()
}
unsafe extern "C" fn pf_exp(x: f32) -> f32 {
    x.exp()
}
unsafe extern "C" fn pf_log(x: f32) -> f32 {
    x.max(1e-9).ln()
}
unsafe extern "C" fn pf_pow(x: f32, y: f32) -> f32 {
    x.powf(y)
}
unsafe extern "C" fn pf_atan2(y: f32, x: f32) -> f32 {
    y.atan2(x)
}

struct JitLayer {
    func: LayerFn,
    registers: usize,
}

/// A program whose layers have been compiled to native code. Owns
/// the JIT module (the executable memory) plus the palette/field
/// storage the host context points into.
pub struct JitProgram {
    module: JITModule,
    layers: Vec<JitLayer>,
    palette_data: Vec<f32>,
    palette_meta: Vec<u32>,
    field: Option<crate::script::FieldData>,
    fields: Vec<crate::script::FieldData>,
    textures: Vec<crate::script::TextureResource>,
    seed: u64,
    /// Wall-clock time spent in Cranelift code generation.
    pub compile_ms: f64,
}

// The finalized native code is immutable and the host callbacks only
// touch per-call register arrays plus the read-only context, so a
// compiled program can render rows in parallel.
unsafe impl Send for JitProgram {}
unsafe impl Sync for JitProgram {}

fn host_signature(module: &JITModule) -> cranelift_codegen::ir::Signature {
    let pointer = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    sig.params.push(AbiParam::new(pointer));
    sig.params.push(AbiParam::new(pointer));
    for _ in 0..7 {
        sig.params.push(AbiParam::new(types::I32));
    }
    sig
}

fn scalar_signature(module: &JITModule, params: usize) -> cranelift_codegen::ir::Signature {
    let mut sig = module.make_signature();
    for _ in 0..params {
        sig.params.push(AbiParam::new(types::F32));
    }
    sig.returns.push(AbiParam::new(types::F32));
    sig
}

fn layer_signature(module: &JITModule) -> cranelift_codegen::ir::Signature {
    let pointer = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    for _ in 0..3 {
        sig.params.push(AbiParam::new(types::F32));
    }
    for _ in 0..3 {
        sig.params.push(AbiParam::new(pointer));
    }
    // Animation inputs: time, frame, fps.
    for _ in 0..3 {
        sig.params.push(AbiParam::new(types::F32));
    }
    sig
}

/// Compiles every layer of a verified program to native code.
///
/// Rejects 3D scenes with objects (the ray-marched SDF renderer has
/// no JIT form yet); layers, palettes, simulations (via the field
/// host callback), particles and effects behave as on the CPU
/// backend. Trusted local programs only: see the module docs.
pub fn compile_jit(program: &Program) -> Result<JitProgram> {
    crate::script::verify(program)?;
    if !program.render_targets.is_empty() || program.layers.iter().any(|l| l.target.is_some()) {
        bail!("JIT backend does not support render graph/passes yet; use --backend cpu");
    }
    if let Some(scene) = &program.scene3d
        && !scene.objects.is_empty()
    {
        bail!(
            "JIT backend does not support 3D scenes yet ({} objects); use --backend cpu",
            scene.objects.len()
        );
    }
    let started = Instant::now();

    let mut flag_builder = settings::builder();
    flag_builder
        .set("use_colocated_libcalls", "false")
        .map_err(|e| anyhow::anyhow!("cranelift flag: {e}"))?;
    flag_builder
        .set("is_pic", "false")
        .map_err(|e| anyhow::anyhow!("cranelift flag: {e}"))?;
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| anyhow::anyhow!("cranelift flag: {e}"))?;
    let isa_builder = cranelift_native::builder()
        .map_err(|e| anyhow::anyhow!("cranelift native ISA unavailable: {e}"))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| anyhow::anyhow!("cranelift ISA: {e}"))?;
    let mut builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
    let host_fns: [(&str, HostFn); 6] = [
        ("pf_builtin", pf_builtin),
        ("pf_palette", pf_palette),
        ("pf_sample_field", pf_sample_field),
        ("pf_sample_named_field", pf_sample_named_field),
        ("pf_sample_texture", pf_sample_texture),
        ("pf_mod", pf_mod),
    ];
    for (name, func) in host_fns {
        builder.symbol(name, func as *const u8);
    }
    // Direct scalar libcalls for transcendental builtins.
    builder.symbol("pf_sin", pf_sin as *const u8);
    builder.symbol("pf_cos", pf_cos as *const u8);
    builder.symbol("pf_tan", pf_tan as *const u8);
    builder.symbol("pf_exp", pf_exp as *const u8);
    builder.symbol("pf_log", pf_log as *const u8);
    builder.symbol("pf_pow", pf_pow as *const u8);
    builder.symbol("pf_atan2", pf_atan2 as *const u8);
    let mut module = JITModule::new(builder);

    let host_sig = host_signature(&module);
    let mut host_ids = HashMap::new();
    for (name, _) in host_fns {
        let id = module.declare_function(name, Linkage::Import, &host_sig)?;
        host_ids.insert(name, id);
    }
    let unary_sig = scalar_signature(&module, 1);
    for name in ["pf_sin", "pf_cos", "pf_tan", "pf_exp", "pf_log"] {
        let id = module.declare_function(name, Linkage::Import, &unary_sig)?;
        host_ids.insert(name, id);
    }
    let binary_sig = scalar_signature(&module, 2);
    for name in ["pf_pow", "pf_atan2"] {
        let id = module.declare_function(name, Linkage::Import, &binary_sig)?;
        host_ids.insert(name, id);
    }

    let sig = layer_signature(&module);
    let mut layer_ids = Vec::new();
    for (index, layer) in program.layers.iter().enumerate() {
        let id = module.declare_function(&format!("pf_layer_{index}"), Linkage::Local, &sig)?;
        let mut ctx = Context::new();
        ctx.func.signature = sig.clone();
        let mut fb_ctx = FunctionBuilderContext::new();
        {
            let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
            let host_refs: HashMap<&str, cranelift_codegen::ir::FuncRef> = host_ids
                .iter()
                .map(|(name, host_id)| (*name, module.declare_func_in_func(*host_id, fb.func)))
                .collect();
            emit_layer(&mut fb, program, layer, &host_refs)?;
            fb.finalize(module.target_config());
        }
        module.define_function(id, &mut ctx)?;
        module.clear_context(&mut ctx);
        layer_ids.push(id);
    }
    module.finalize_definitions()?;

    let mut layers = Vec::new();
    for (id, layer) in layer_ids.iter().zip(&program.layers) {
        let ptr = module.get_finalized_function(*id);
        // SAFETY: the finalized function was emitted with exactly
        // the LayerFn signature above and the module (kept alive in
        // JitProgram) owns its executable memory.
        let func: LayerFn = unsafe { std::mem::transmute(ptr) };
        layers.push(JitLayer {
            func,
            registers: layer.registers as usize,
        });
    }

    let mut palette_data = Vec::new();
    let mut palette_meta = Vec::new();
    for (_, stops) in &program.palettes {
        palette_meta.push((palette_data.len() / 3) as u32);
        palette_meta.push(stops.len() as u32);
        for stop in stops {
            palette_data.extend_from_slice(stop);
        }
    }
    let field = program
        .simulation
        .as_ref()
        .map(crate::script::simulate_field);
    // Density fields are computed once at the program resolution;
    // sampling is uv-based, so other render sizes share the grid.
    let fields = crate::script::compute_fields(program, program.width, program.height);

    Ok(JitProgram {
        module,
        layers,
        palette_data,
        palette_meta,
        field,
        fields,
        textures: program.textures.clone(),
        seed: program.seed,
        compile_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

// ---------------------------------------------------------------------------
// Compile cache (V3 PR3): bounded LRU keyed by optimized-IR hash +
// target features + compiler version. A hit must render
// bit-identical pixels to a miss; the IR hash covers the canonical
// .pfc encoding (layers, palettes, seed, effects, background,
// texture programs), so that holds by construction and is asserted
// in tests. Repeated runs (CLI `run --backend jit`, `watch
// --backend jit`, Studio-style re-renders) reuse compiled native
// code instead of paying Cranelift code generation per render.
// ---------------------------------------------------------------------------

/// Cranelift version the cache key is bound to; bump with Cargo.toml.
const CRANELIFT_VERSION: &str = "0.139.0";
/// Default process-wide cache capacity (compiled programs).
pub const JIT_CACHE_CAPACITY: usize = 8;

#[derive(Clone, PartialEq, Eq, Hash)]
struct JitCacheKey {
    ir_hash: String,
    target: String,
    version: String,
}

fn target_features() -> String {
    // `mut` is used only when a cfg target_feature below is on.
    #[allow(unused_mut)]
    let mut target = std::env::consts::ARCH.to_string();
    #[cfg(target_feature = "avx2")]
    target.push_str("+avx2");
    #[cfg(target_feature = "avx512f")]
    target.push_str("+avx512f");
    #[cfg(target_feature = "fma")]
    target.push_str("+fma");
    #[cfg(target_feature = "neon")]
    target.push_str("+neon");
    target
}

fn cache_key(program: &Program) -> JitCacheKey {
    JitCacheKey {
        ir_hash: crate::script::program_ir_hash(program),
        target: target_features(),
        version: format!(
            "prismforge-{}+cranelift-{CRANELIFT_VERSION}",
            env!("CARGO_PKG_VERSION")
        ),
    }
}

/// Cache counters, for `profile`/bench reporting and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub entries: usize,
    pub capacity: usize,
}

/// Bounded LRU cache of compiled JIT programs. Eviction drops the
/// least-recently-used entry (and its executable memory with it).
pub struct JitCache {
    capacity: usize,
    entries: HashMap<JitCacheKey, Arc<JitProgram>>,
    order: VecDeque<JitCacheKey>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl JitCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    /// Returns the compiled program for `program`, compiling and
    /// caching it on a miss. Hit and miss render identical pixels.
    pub fn get_or_compile(&mut self, program: &Program) -> Result<Arc<JitProgram>> {
        let key = cache_key(program);
        if let Some(compiled) = self.entries.get(&key) {
            self.hits += 1;
            let compiled = Arc::clone(compiled);
            self.order.retain(|k| k != &key);
            self.order.push_back(key);
            return Ok(compiled);
        }
        self.misses += 1;
        let compiled = Arc::new(compile_jit(program)?);
        self.entries.insert(key.clone(), Arc::clone(&compiled));
        self.order.push_back(key);
        while self.entries.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
                self.evictions += 1;
            } else {
                break;
            }
        }
        Ok(compiled)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn stats(&self) -> JitCacheStats {
        JitCacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            entries: self.entries.len(),
            capacity: self.capacity,
        }
    }
}

static JIT_CACHE: Mutex<Option<JitCache>> = Mutex::new(None);

fn with_global_cache<T>(run: impl FnOnce(&mut JitCache) -> T) -> T {
    let mut guard = JIT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    run(guard.get_or_insert_with(|| JitCache::new(JIT_CACHE_CAPACITY)))
}

/// [`compile_jit`] through the bounded process-wide cache.
/// Compilation happens under the cache lock, so concurrent first
/// renders of the same program compile exactly once.
pub fn compile_jit_cached(program: &Program) -> Result<Arc<JitProgram>> {
    with_global_cache(|cache| cache.get_or_compile(program))
}

/// Drops every cached compiled program (executable memory freed).
pub fn clear_jit_cache() {
    with_global_cache(|cache| cache.clear());
}

/// Process-wide cache counters.
pub fn jit_cache_stats() -> JitCacheStats {
    with_global_cache(|cache| cache.stats())
}

impl JitProgram {
    /// Renders `program` (the same program passed to
    /// [`compile_jit`]) at the given size, row-parallel like the
    /// batched VM. Background, blending, particles and effects match
    /// `script::render_scaled`.
    pub fn render(&self, program: &Program, width: u32, height: u32) -> Result<Framebuffer> {
        self.render_frame(program, width, height, 0)
    }

    /// Render one deterministic animation frame.
    pub fn render_frame(
        &self,
        program: &Program,
        width: u32,
        height: u32,
        frame: u32,
    ) -> Result<Framebuffer> {
        if self.layers.len() != program.layers.len() || self.seed != program.seed {
            bail!("JIT program was compiled from a different PrismScript program");
        }
        let aspect = width as f32 / height as f32;
        let ctx = HostCtx {
            seed: self.seed,
            palette_data: self.palette_data.as_ptr(),
            palette_meta: self.palette_meta.as_ptr(),
            palette_count: (self.palette_meta.len() / 2) as u32,
            field: self
                .field
                .as_ref()
                .map_or(std::ptr::null(), |f| f.data.as_ptr()),
            field_width: self.field.as_ref().map_or(0, |f| f.width as u32),
            field_height: self.field.as_ref().map_or(0, |f| f.height as u32),
            fields: self.fields.as_ptr(),
            field_count: self.fields.len() as u32,
            textures: self.textures.as_ptr(),
            texture_count: self.textures.len() as u32,
        };
        let max_registers = self.layers.iter().map(|l| l.registers).max().unwrap_or(0);
        let mut pixels = vec![LinearRgb::new(0.0, 0.0, 0.0); (width * height) as usize];
        use rayon::prelude::*;
        pixels
            .par_chunks_mut(width as usize)
            .enumerate()
            .for_each(|(y, row)| {
                // Register file: fixed stack buffer for common
                // sizes, one heap buffer per row task otherwise.
                // Never a fresh allocation per pixel.
                let mut stack_regs = [0.0f32; 64 * 4];
                let mut heap_regs: Vec<f32> = if max_registers > 64 {
                    vec![0.0f32; max_registers * 4]
                } else {
                    Vec::new()
                };
                let regs: &mut [f32] = if max_registers > 64 {
                    &mut heap_regs
                } else {
                    &mut stack_regs[..max_registers * 4]
                };
                for (x, pixel) in row.iter_mut().enumerate() {
                    let u = (x as f32 + 0.5) / width as f32;
                    let v = (y as f32 + 0.5) / height as f32;
                    let mut color = LinearRgb::new(
                        program.background[0],
                        program.background[1],
                        program.background[2],
                    );
                    for (jit_layer, layer) in self.layers.iter().zip(&program.layers) {
                        regs[..jit_layer.registers * 4].fill(0.0);
                        let mut out = [0.0f32, 0.0, 0.0, 1.0];
                        // SAFETY: regs/out/ctx satisfy the generated
                        // function's contract; indices were verified
                        // before code generation.
                        unsafe {
                            (jit_layer.func)(
                                u,
                                v,
                                aspect,
                                regs.as_mut_ptr(),
                                out.as_mut_ptr(),
                                &ctx,
                                crate::script::frame_time(program, frame),
                                frame as f32,
                                crate::script::program_fps(program),
                            );
                        }
                        color = crate::script::blend_pixel(
                            color,
                            LinearRgb::new(out[0], out[1], out[2]),
                            &layer.blend,
                            layer.opacity * out[3],
                        );
                    }
                    *pixel = color;
                }
            });
        let mut fb = Framebuffer {
            width,
            height,
            pixels,
        };
        if let Some(spec) = &program.particles {
            crate::script::splat_particles(&mut fb, spec);
        }
        crate::script::apply_effects(&mut fb, &program.effects);
        // Keep the module referenced for the whole render.
        let _ = &self.module;
        Ok(fb)
    }
}

/// Convenience: compile (through the process-wide cache) and
/// render at the program's resolution. Repeated renders of the
/// same optimized IR skip Cranelift code generation entirely.
pub fn render_jit(program: &Program) -> Result<Framebuffer> {
    let jit = compile_jit_cached(program)?;
    jit.render(program, program.width, program.height)
}

/// Compile (cached) and render one animation frame.
pub fn render_jit_frame(program: &Program, frame: u32) -> Result<Framebuffer> {
    let jit = compile_jit_cached(program)?;
    jit.render_frame(program, program.width, program.height, frame)
}

struct Emitter<'f, 'h> {
    fb: &'f mut FunctionBuilder<'h>,
    regs: Value,
    out: Value,
    ctx: Value,
    u: Value,
    v: Value,
    aspect: Value,
    seed: f32,
    time: Value,
    frame: Value,
    fps: Value,
    host_refs: &'f HashMap<&'f str, cranelift_codegen::ir::FuncRef>,
}

impl Emitter<'_, '_> {
    fn fconst(&mut self, value: f32) -> Value {
        self.fb.ins().f32const(Ieee32::with_float(value))
    }

    fn load_lane(&mut self, reg: u16, lane: u16) -> Value {
        let offset = (reg as i32) * 16 + (lane as i32) * 4;
        self.fb
            .ins()
            .load(types::F32, MemFlagsData::trusted(), self.regs, offset)
    }

    fn load_reg(&mut self, reg: u16) -> [Value; 4] {
        [
            self.load_lane(reg, 0),
            self.load_lane(reg, 1),
            self.load_lane(reg, 2),
            self.load_lane(reg, 3),
        ]
    }

    fn store_lane(&mut self, reg: u16, lane: u16, value: Value) {
        let offset = (reg as i32) * 16 + (lane as i32) * 4;
        self.fb
            .ins()
            .store(MemFlagsData::trusted(), value, self.regs, offset);
    }

    fn store_reg(&mut self, reg: u16, value: [Value; 4]) {
        for (lane, component) in value.into_iter().enumerate() {
            self.store_lane(reg, lane as u16, component);
        }
    }

    fn store_splat(&mut self, reg: u16, value: Value) {
        self.store_reg(reg, [value; 4]);
    }

    fn call_host(&mut self, name: &str, args: [i32; 7]) {
        // Fixed-size stack argument array: no Vec anywhere in the
        // JIT callback path (emission or execution).
        let func = self.host_refs[name];
        let mut values = [self.ctx; 9];
        values[1] = self.regs;
        for (slot, arg) in values[2..].iter_mut().zip(args) {
            *slot = self.fb.ins().iconst(types::I32, arg as i64);
        }
        self.fb.ins().call(func, &values);
    }

    fn call_scalar(&mut self, name: &str, args: &[Value]) -> Value {
        let func = self.host_refs[name];
        let inst = self.fb.ins().call(func, args);
        self.fb.inst_results(inst)[0]
    }

    /// `clamp(x, lo, hi)` with Rust `f32::clamp` value semantics
    /// (NaN input stays NaN). Bounds are assumed ordered and
    /// finite, as `f32::clamp` itself requires (it panics
    /// otherwise in the VM).
    fn clamp_value(&mut self, x: Value, lo: Value, hi: Value) -> Value {
        let below = self.fb.ins().fcmp(FloatCC::LessThan, x, lo);
        let raised = self.fb.ins().select(below, lo, x);
        let above = self.fb.ins().fcmp(FloatCC::GreaterThan, raised, hi);
        self.fb.ins().select(above, hi, raised)
    }

    /// Rust `f32::min`: NaN on either side yields the other side.
    fn min_value(&mut self, a: Value, b: Value) -> Value {
        let a_less = self.fb.ins().fcmp(FloatCC::LessThan, a, b);
        let b_less = self.fb.ins().fcmp(FloatCC::LessThan, b, a);
        let a_is_number = self.fb.ins().fcmp(FloatCC::Equal, a, a);
        let fallback = self.fb.ins().select(a_is_number, a, b);
        let not_a = self.fb.ins().select(b_less, b, fallback);
        self.fb.ins().select(a_less, a, not_a)
    }

    /// Rust `f32::max`: NaN on either side yields the other side.
    fn max_value(&mut self, a: Value, b: Value) -> Value {
        let a_more = self.fb.ins().fcmp(FloatCC::GreaterThan, a, b);
        let b_more = self.fb.ins().fcmp(FloatCC::GreaterThan, b, a);
        let a_is_number = self.fb.ins().fcmp(FloatCC::Equal, a, a);
        let fallback = self.fb.ins().select(a_is_number, a, b);
        let not_a = self.fb.ins().select(b_more, b, fallback);
        self.fb.ins().select(a_more, a, not_a)
    }

    /// sqrt(x*x + y*y): VM `hypot` within a few ulp.
    fn hypot_value(&mut self, x: Value, y: Value) -> Value {
        let xx = self.fb.ins().fmul(x, x);
        let yy = self.fb.ins().fmul(y, y);
        let sum = self.fb.ins().fadd(xx, yy);
        self.fb.ins().sqrt(sum)
    }

    fn emit(&mut self, instr: Instr) -> Result<()> {
        match instr {
            Instr::ConstFloat(reg, value) => {
                let value = self.fconst(value);
                self.store_splat(reg, value);
            }
            Instr::ConstColor(reg, color) => {
                let lanes = [
                    self.fconst(color[0]),
                    self.fconst(color[1]),
                    self.fconst(color[2]),
                    self.fconst(1.0),
                ];
                self.store_reg(reg, lanes);
            }
            Instr::LoadUv(reg) => {
                let zero = self.fconst(0.0);
                self.store_reg(reg, [self.u, self.v, zero, zero]);
            }
            Instr::LoadCenteredUv(reg) => {
                let two = self.fconst(2.0);
                let one = self.fconst(1.0);
                let half = self.fconst(0.5);
                let zero = self.fconst(0.0);
                let scaled_u = self.fb.ins().fmul(self.u, two);
                let shifted_u = self.fb.ins().fsub(scaled_u, one);
                let cx = self.fb.ins().fmul(shifted_u, self.aspect);
                let shifted_v = self.fb.ins().fsub(half, self.v);
                let cy = self.fb.ins().fmul(shifted_v, two);
                self.store_reg(reg, [cx, cy, zero, zero]);
            }
            Instr::LoadSeed(reg) => {
                let seed = self.fconst(self.seed);
                self.store_splat(reg, seed);
            }
            Instr::LoadTime(reg, kind) => {
                let value = match kind {
                    1 => self.frame,
                    2 => self.fps,
                    3 => self.aspect,
                    _ => self.time,
                };
                self.store_splat(reg, value);
            }
            Instr::Move(out, src) => {
                let value = self.load_reg(src);
                self.store_reg(out, value);
            }
            Instr::Neg(out, src) => {
                let value = self.load_reg(src);
                let mut negated = [value[0]; 4];
                for lane in 0..4 {
                    negated[lane] = self.fb.ins().fneg(value[lane]);
                }
                self.store_reg(out, negated);
            }
            Instr::Not(out, src) => {
                let x = self.load_lane(src, 0);
                let zero = self.fconst(0.0);
                let cond = self.fb.ins().fcmp(FloatCC::Equal, x, zero);
                let one = self.fconst(1.0);
                let result = self.fb.ins().select(cond, one, zero);
                self.store_splat(out, result);
            }
            Instr::Add(out, b, c) => self.binop(out, b, c, |fb, x, y| fb.ins().fadd(x, y)),
            Instr::Sub(out, b, c) => self.binop(out, b, c, |fb, x, y| fb.ins().fsub(x, y)),
            Instr::Mul(out, b, c) => self.binop(out, b, c, |fb, x, y| fb.ins().fmul(x, y)),
            Instr::Div(out, b, c) => self.binop(out, b, c, |fb, x, y| fb.ins().fdiv(x, y)),
            Instr::Mod(out, b, c) => {
                self.call_host("pf_mod", [out as i32, b as i32, c as i32, 0, 0, 0, 0]);
            }
            Instr::Cmp(out, code, b, c) => {
                let x = self.load_lane(b, 0);
                let y = self.load_lane(c, 0);
                let cc = match code {
                    0 => FloatCC::LessThan,
                    1 => FloatCC::GreaterThan,
                    2 => FloatCC::LessThanOrEqual,
                    3 => FloatCC::GreaterThanOrEqual,
                    4 => FloatCC::Equal,
                    _ => FloatCC::NotEqual,
                };
                let cond = self.fb.ins().fcmp(cc, x, y);
                let one = self.fconst(1.0);
                let zero = self.fconst(0.0);
                let result = self.fb.ins().select(cond, one, zero);
                self.store_splat(out, result);
            }
            Instr::And(out, b, c) => self.logic(out, b, c, true),
            Instr::Or(out, b, c) => self.logic(out, b, c, false),
            Instr::Member(out, src, index) => {
                let value = self.load_lane(src, index.min(3) as u16);
                self.store_splat(out, value);
            }
            Instr::CallBuiltin(out, builtin, args, argc) => {
                self.emit_builtin(out, builtin, args, argc);
            }
            Instr::PaletteSample(out, palette, t_reg) => {
                self.call_host(
                    "pf_palette",
                    [out as i32, palette as i32, t_reg as i32, 0, 0, 0, 0],
                );
            }
            Instr::SampleField(out, uv_reg) => {
                self.call_host(
                    "pf_sample_field",
                    [out as i32, uv_reg as i32, 0, 0, 0, 0, 0],
                );
            }
            Instr::SampleNamedField(out, field, uv_reg) => {
                self.call_host(
                    "pf_sample_named_field",
                    [out as i32, field as i32, uv_reg as i32, 0, 0, 0, 0],
                );
            }
            Instr::Splat(..) => {
                bail!("JIT backend: emit/splat only runs in host field computation")
            }
            Instr::SampleTexture(out, texture, uv_reg, _kind) => {
                self.call_host(
                    "pf_sample_texture",
                    [out as i32, texture as i32, uv_reg as i32, 0, 0, 0, 0],
                );
            }
            Instr::SampleTarget(..) => {
                // Unreachable: compile_jit rejects render graphs.
                self.call_host("pf_sample_field", [0, 0, 0, 0, 0, 0, 0]);
            }
            Instr::StoreColor(reg) => {
                for lane in 0..3u16 {
                    let value = self.load_lane(reg, lane);
                    self.fb.ins().store(
                        MemFlagsData::trusted(),
                        value,
                        self.out,
                        (lane as i32) * 4,
                    );
                }
            }
            Instr::StoreAlpha(reg) => {
                // clamp(x, 0, 1) with Rust NaN semantics: NaN stays
                // NaN because both comparisons are false.
                let x = self.load_lane(reg, 0);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let below = self.fb.ins().fcmp(FloatCC::LessThan, x, zero);
                let raised = self.fb.ins().select(below, zero, x);
                let above = self.fb.ins().fcmp(FloatCC::GreaterThan, raised, one);
                let clamped = self.fb.ins().select(above, one, raised);
                self.fb
                    .ins()
                    .store(MemFlagsData::trusted(), clamped, self.out, 12);
            }
            Instr::StoreOutput(..) => {
                bail!("JIT backend: material texture outputs are not layer instructions")
            }
            Instr::LoadSurfacePos(reg) => {
                // Layer semantics, as in the VM: pos = (u, v, 0).
                let zero = self.fconst(0.0);
                self.store_reg(reg, [self.u, self.v, zero, zero]);
            }
            Instr::LoadSurfaceNormal(reg) => {
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                self.store_reg(reg, [zero, zero, one, zero]);
            }
            Instr::Jump(_) | Instr::JumpIfFalse(..) => {
                bail!("JIT backend: control flow handled by emit_layer")
            }
        }
        Ok(())
    }

    /// Builtin emission (V3 PR3): common math inline in Cranelift
    /// IR or as a direct scalar host call; everything else falls
    /// back to the shared VM implementation via `pf_builtin`.
    /// Builtin ids are the bytecode table order (append-only).
    /// Inline forms reproduce the VM formulas exactly, including
    /// NaN handling for min/max/clamp/sqrt/fract/sign.
    fn emit_builtin(&mut self, out: u16, builtin: u8, args: [u16; 4], argc: u8) {
        let lane0 = |emitter: &mut Self, index: usize| emitter.load_lane(args[index], 0);
        match builtin {
            // sin / cos / tan / exp / log: direct scalar host call.
            0 | 1 | 17 | 3 | 29 => {
                let name = match builtin {
                    0 => "pf_sin",
                    1 => "pf_cos",
                    17 => "pf_tan",
                    3 => "pf_exp",
                    _ => "pf_log",
                };
                let x = lane0(self, 0);
                let result = self.call_scalar(name, &[x]);
                self.store_splat(out, result);
            }
            // pow / atan2: direct binary scalar host call. pow is
            // not approximated in IR; exact `powf` semantics win.
            10 | 18 => {
                let name = if builtin == 10 { "pf_pow" } else { "pf_atan2" };
                let x = lane0(self, 0);
                let y = lane0(self, 1);
                let result = self.call_scalar(name, &[x, y]);
                self.store_splat(out, result);
            }
            2 => {
                // abs
                let x = lane0(self, 0);
                let result = self.fb.ins().fabs(x);
                self.store_splat(out, result);
            }
            4 => {
                // sqrt: VM is max(x, 0).sqrt(); NaN -> 0.
                let x = lane0(self, 0);
                let zero = self.fconst(0.0);
                let positive = self.fb.ins().fcmp(FloatCC::GreaterThan, x, zero);
                let clamped = self.fb.ins().select(positive, x, zero);
                let result = self.fb.ins().sqrt(clamped);
                self.store_splat(out, result);
            }
            14 | 26 => {
                // floor / ceil
                let x = lane0(self, 0);
                let result = if builtin == 14 {
                    self.fb.ins().floor(x)
                } else {
                    self.fb.ins().ceil(x)
                };
                self.store_splat(out, result);
            }
            13 => {
                // fract: Rust fract is x - trunc(x), not x - floor(x).
                let x = lane0(self, 0);
                let whole = self.fb.ins().trunc(x);
                let result = self.fb.ins().fsub(x, whole);
                self.store_splat(out, result);
            }
            28 => {
                // sign: Rust signum (NaN stays NaN, -0 -> -1).
                let x = lane0(self, 0);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let negative_one = self.fconst(-1.0);
                let nan = self.fconst(f32::NAN);
                let is_zero = self.fb.ins().fcmp(FloatCC::Equal, x, zero);
                let signed_one = self.fb.ins().fcopysign(one, x);
                let zero_or_nan = self.fb.ins().select(is_zero, signed_one, nan);
                let is_negative = self.fb.ins().fcmp(FloatCC::LessThan, x, zero);
                let not_positive = self.fb.ins().select(is_negative, negative_one, zero_or_nan);
                let is_positive = self.fb.ins().fcmp(FloatCC::GreaterThan, x, zero);
                let result = self.fb.ins().select(is_positive, one, not_positive);
                self.store_splat(out, result);
            }
            30 => {
                // saturate
                let x = lane0(self, 0);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let result = self.clamp_value(x, zero, one);
                self.store_splat(out, result);
            }
            48 => {
                // float: identity on lane 0, splatted.
                let x = lane0(self, 0);
                self.store_splat(out, x);
            }
            11 | 44 => {
                // min / sdf_union
                let a = lane0(self, 0);
                let b = lane0(self, 1);
                let result = self.min_value(a, b);
                self.store_splat(out, result);
            }
            12 | 46 => {
                // max / sdf_intersection
                let a = lane0(self, 0);
                let b = lane0(self, 1);
                let result = self.max_value(a, b);
                self.store_splat(out, result);
            }
            47 => {
                // sdf_difference: max(a, -b)
                let a = lane0(self, 0);
                let b = lane0(self, 1);
                let negated = self.fb.ins().fneg(b);
                let result = self.max_value(a, negated);
                self.store_splat(out, result);
            }
            7 => {
                // clamp
                let x = lane0(self, 0);
                let lo = lane0(self, 1);
                let hi = lane0(self, 2);
                let result = self.clamp_value(x, lo, hi);
                self.store_splat(out, result);
            }
            19 => {
                // step(edge, x): VM is x >= edge ? 1 : 0.
                let edge = lane0(self, 0);
                let x = lane0(self, 1);
                let cond = self.fb.ins().fcmp(FloatCC::GreaterThanOrEqual, x, edge);
                let one = self.fconst(1.0);
                let zero = self.fconst(0.0);
                let result = self.fb.ins().select(cond, one, zero);
                self.store_splat(out, result);
            }
            8 => {
                // smoothstep(edge0, edge1, x), VM formula exactly.
                let edge0 = lane0(self, 0);
                let edge1 = lane0(self, 1);
                let x = lane0(self, 2);
                let span = self.fb.ins().fsub(edge1, edge0);
                let epsilon = self.fconst(1e-9);
                // Reversed edges invert the ramp; only a near-zero
                // span is guarded (VM formula exactly).
                let span_abs = self.fb.ins().fabs(span);
                let tiny = self.fb.ins().fcmp(FloatCC::LessThan, span_abs, epsilon);
                let span = self.fb.ins().select(tiny, epsilon, span);
                let offset = self.fb.ins().fsub(x, edge0);
                let ratio = self.fb.ins().fdiv(offset, span);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let t = self.clamp_value(ratio, zero, one);
                let two = self.fconst(2.0);
                let three = self.fconst(3.0);
                let two_t = self.fb.ins().fmul(two, t);
                let curve = self.fb.ins().fsub(three, two_t);
                let t_squared = self.fb.ins().fmul(t, t);
                let result = self.fb.ins().fmul(t_squared, curve);
                self.store_splat(out, result);
            }
            6 | 20 => {
                // mix / lerp, per lane: a + (b - a) * t.
                let a = self.load_reg(args[0]);
                let b = self.load_reg(args[1]);
                let t = lane0(self, 2);
                let mut result = [a[0]; 4];
                for lane in 0..4 {
                    let delta = self.fb.ins().fsub(b[lane], a[lane]);
                    let scaled = self.fb.ins().fmul(delta, t);
                    result[lane] = self.fb.ins().fadd(a[lane], scaled);
                }
                self.store_reg(out, result);
            }
            9 => {
                // vec2(x) splat or vec2(x, y).
                let x = lane0(self, 0);
                let y = if argc <= 1 { x } else { lane0(self, 1) };
                let zero = self.fconst(0.0);
                self.store_reg(out, [x, y, zero, zero]);
            }
            25 => {
                // vec3(x) splat or vec3(x, y, z).
                let x = lane0(self, 0);
                let (y, z) = if argc <= 1 {
                    (x, x)
                } else {
                    (lane0(self, 1), lane0(self, 2))
                };
                let zero = self.fconst(0.0);
                self.store_reg(out, [x, y, z, zero]);
            }
            23 => {
                // rgb(r, g, b)
                let r = lane0(self, 0);
                let g = lane0(self, 1);
                let b = lane0(self, 2);
                let one = self.fconst(1.0);
                self.store_reg(out, [r, g, b, one]);
            }
            53 => {
                // vec4(x[, y, z, w]) — compiler lowers vec4 to
                // existing instructions; this covers .pfc ids.
                let x = lane0(self, 0);
                let zero = self.fconst(0.0);
                let lanes = match argc {
                    0 | 1 => [x, x, x, x],
                    2 => [x, lane0(self, 1), zero, zero],
                    3 => [x, lane0(self, 1), lane0(self, 2), zero],
                    _ => [x, lane0(self, 1), lane0(self, 2), lane0(self, 3)],
                };
                self.store_reg(out, lanes);
            }
            54 | 55 => {
                // int(x) / trunc(x): exact trunc toward zero.
                let x = lane0(self, 0);
                let result = self.fb.ins().trunc(x);
                self.store_splat(out, result);
            }

            27 => {
                // round: half away from zero (Rust f32::round).
                let x = lane0(self, 0);
                let abs = self.fb.ins().fabs(x);
                let half = self.fconst(0.5);
                let shifted = self.fb.ins().fadd(abs, half);
                let whole = self.fb.ins().floor(shifted);
                let one = self.fconst(1.0);
                let sign = self.fb.ins().fcopysign(one, x);
                let result = self.fb.ins().fmul(sign, whole);
                self.store_splat(out, result);
            }
            5 => {
                // length: xy hypot (legacy VM semantics).
                let a = self.load_reg(args[0]);
                let result = self.hypot_value(a[0], a[1]);
                self.store_splat(out, result);
            }
            33 => {
                // distance
                let a = self.load_reg(args[0]);
                let b = self.load_reg(args[1]);
                let dx = self.fb.ins().fsub(a[0], b[0]);
                let dy = self.fb.ins().fsub(a[1], b[1]);
                let result = self.hypot_value(dx, dy);
                self.store_splat(out, result);
            }
            31 => {
                // dot: all four lanes (w is 0 for vec2/vec3).
                let a = self.load_reg(args[0]);
                let b = self.load_reg(args[1]);
                let mut sum = self.fb.ins().fmul(a[0], b[0]);
                for lane in 1..4 {
                    let term = self.fb.ins().fmul(a[lane], b[lane]);
                    sum = self.fb.ins().fadd(sum, term);
                }
                self.store_splat(out, sum);
            }
            32 => {
                // normalize: xyz / max(len, 1e-9), w = 0.
                let a = self.load_reg(args[0]);
                let mut sum = self.fb.ins().fmul(a[0], a[0]);
                for &component in &a[1..3] {
                    let term = self.fb.ins().fmul(component, component);
                    sum = self.fb.ins().fadd(sum, term);
                }
                let len = self.fb.ins().sqrt(sum);
                let epsilon = self.fconst(1e-9);
                let len = self.max_value(len, epsilon);
                let zero = self.fconst(0.0);
                let x = self.fb.ins().fdiv(a[0], len);
                let y = self.fb.ins().fdiv(a[1], len);
                let z = self.fb.ins().fdiv(a[2], len);
                self.store_reg(out, [x, y, z, zero]);
            }
            34 => {
                // rotate(p, angle): scalar host sin/cos, inline mix.
                let a = self.load_reg(args[0]);
                let angle = lane0(self, 1);
                let sin = self.call_scalar("pf_sin", &[angle]);
                let cos = self.call_scalar("pf_cos", &[angle]);
                let x_cos = self.fb.ins().fmul(a[0], cos);
                let y_sin = self.fb.ins().fmul(a[1], sin);
                let x = self.fb.ins().fsub(x_cos, y_sin);
                let x_sin = self.fb.ins().fmul(a[0], sin);
                let y_cos = self.fb.ins().fmul(a[1], cos);
                let y = self.fb.ins().fadd(x_sin, y_cos);
                let zero = self.fconst(0.0);
                self.store_reg(out, [x, y, zero, zero]);
            }
            22 => {
                // luminance
                let a = self.load_reg(args[0]);
                let wr = self.fconst(0.2126);
                let wg = self.fconst(0.7152);
                let wb = self.fconst(0.0722);
                let r = self.fb.ins().fmul(wr, a[0]);
                let g = self.fb.ins().fmul(wg, a[1]);
                let b = self.fb.ins().fmul(wb, a[2]);
                let partial = self.fb.ins().fadd(r, g);
                let result = self.fb.ins().fadd(partial, b);
                self.store_splat(out, result);
            }
            24 => {
                // hsv(h, s, v): VM formula, sector via selects.
                let h_in = lane0(self, 0);
                let s_in = lane0(self, 1);
                let v = lane0(self, 2);
                let h_floor = self.fb.ins().floor(h_in);
                let h_frac = self.fb.ins().fsub(h_in, h_floor);
                let six = self.fconst(6.0);
                let h = self.fb.ins().fmul(h_frac, six);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let s = self.clamp_value(s_in, zero, one);
                let i = self.fb.ins().floor(h);
                let f = self.fb.ins().fsub(h, i);
                let one_minus_s = self.fb.ins().fsub(one, s);
                let p = self.fb.ins().fmul(v, one_minus_s);
                let s_f = self.fb.ins().fmul(s, f);
                let q_factor = self.fb.ins().fsub(one, s_f);
                let q = self.fb.ins().fmul(v, q_factor);
                let one_minus_f = self.fb.ins().fsub(one, f);
                let s_t = self.fb.ins().fmul(s, one_minus_f);
                let t_factor = self.fb.ins().fsub(one, s_t);
                let t = self.fb.ins().fmul(v, t_factor);
                // Sectors 0..5: (v,t,p) (q,v,p) (p,v,t) (p,q,v)
                // (t,p,v) (v,p,q). NaN h falls through to sector 5
                // shape with NaN components, as in the VM.
                let sectors = [
                    [v, t, p],
                    [q, v, p],
                    [p, v, t],
                    [p, q, v],
                    [t, p, v],
                    [v, p, q],
                ];
                let mut rgb = sectors[5];
                for sector in (0..5).rev() {
                    let bound = self.fconst(sector as f32 + 1.0);
                    let cond = self.fb.ins().fcmp(FloatCC::LessThan, i, bound);
                    for lane in 0..3 {
                        rgb[lane] = self.fb.ins().select(cond, sectors[sector][lane], rgb[lane]);
                    }
                }
                self.store_reg(out, [rgb[0], rgb[1], rgb[2], one]);
            }
            39 => {
                // glow(d, radius): exp(-|d| / max(radius, 1e-6)).
                let d = lane0(self, 0);
                let radius = lane0(self, 1);
                let epsilon = self.fconst(1e-6);
                let radius = self.max_value(radius, epsilon);
                let abs = self.fb.ins().fabs(d);
                let ratio = self.fb.ins().fdiv(abs, radius);
                let negated = self.fb.ins().fneg(ratio);
                let result = self.call_scalar("pf_exp", &[negated]);
                self.store_splat(out, result);
            }
            40 => {
                // sd_circle(p, r)
                let a = self.load_reg(args[0]);
                let r = lane0(self, 1);
                let len = self.hypot_value(a[0], a[1]);
                let result = self.fb.ins().fsub(len, r);
                self.store_splat(out, result);
            }
            41 => {
                // sd_box(p, half)
                let a = self.load_reg(args[0]);
                let b = self.load_reg(args[1]);
                let abs_x = self.fb.ins().fabs(a[0]);
                let dx = self.fb.ins().fsub(abs_x, b[0]);
                let abs_y = self.fb.ins().fabs(a[1]);
                let dy = self.fb.ins().fsub(abs_y, b[1]);
                let zero = self.fconst(0.0);
                let ox = self.max_value(dx, zero);
                let oy = self.max_value(dy, zero);
                let outside = self.hypot_value(ox, oy);
                let inner = self.max_value(dx, dy);
                let inner = self.min_value(inner, zero);
                let result = self.fb.ins().fadd(outside, inner);
                self.store_splat(out, result);
            }
            42 => {
                // sd_ring(p, radius, width)
                let a = self.load_reg(args[0]);
                let radius = lane0(self, 1);
                let width = lane0(self, 2);
                let len = self.hypot_value(a[0], a[1]);
                let ring = self.fb.ins().fsub(len, radius);
                let abs = self.fb.ins().fabs(ring);
                let result = self.fb.ins().fsub(abs, width);
                self.store_splat(out, result);
            }
            43 => {
                // sd_segment(p, a, b, width)
                let p = self.load_reg(args[0]);
                let a = self.load_reg(args[1]);
                let b = self.load_reg(args[2]);
                let width = lane0(self, 3);
                let pa_x = self.fb.ins().fsub(p[0], a[0]);
                let pa_y = self.fb.ins().fsub(p[1], a[1]);
                let ba_x = self.fb.ins().fsub(b[0], a[0]);
                let ba_y = self.fb.ins().fsub(b[1], a[1]);
                let dot_pa = self.fb.ins().fmul(pa_x, ba_x);
                let dot_pa_y = self.fb.ins().fmul(pa_y, ba_y);
                let numerator = self.fb.ins().fadd(dot_pa, dot_pa_y);
                let ba_xx = self.fb.ins().fmul(ba_x, ba_x);
                let ba_yy = self.fb.ins().fmul(ba_y, ba_y);
                let denom = self.fb.ins().fadd(ba_xx, ba_yy);
                let epsilon = self.fconst(1e-9);
                let denom = self.max_value(denom, epsilon);
                let ratio = self.fb.ins().fdiv(numerator, denom);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let h = self.clamp_value(ratio, zero, one);
                let proj_x = self.fb.ins().fmul(ba_x, h);
                let dx = self.fb.ins().fsub(pa_x, proj_x);
                let proj_y = self.fb.ins().fmul(ba_y, h);
                let dy = self.fb.ins().fsub(pa_y, proj_y);
                let len = self.hypot_value(dx, dy);
                let result = self.fb.ins().fsub(len, width);
                self.store_splat(out, result);
            }
            45 => {
                // sdf_smooth_union(a, b, k)
                let a = lane0(self, 0);
                let b = lane0(self, 1);
                let k_in = lane0(self, 2);
                let epsilon = self.fconst(1e-6);
                let k = self.max_value(k_in, epsilon);
                let delta = self.fb.ins().fsub(b, a);
                let half = self.fconst(0.5);
                let scaled = self.fb.ins().fmul(half, delta);
                let ratio = self.fb.ins().fdiv(scaled, k);
                let h_raw = self.fb.ins().fadd(half, ratio);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let h = self.clamp_value(h_raw, zero, one);
                let one_minus_h = self.fb.ins().fsub(one, h);
                let b_part = self.fb.ins().fmul(b, one_minus_h);
                let a_part = self.fb.ins().fmul(a, h);
                let blend = self.fb.ins().fadd(b_part, a_part);
                let h_curve = self.fb.ins().fmul(h, one_minus_h);
                let correction = self.fb.ins().fmul(k, h_curve);
                let result = self.fb.ins().fsub(blend, correction);
                self.store_splat(out, result);
            }

            67..=70 => {
                // ease_in/out/in_out/out_back on clamped t.
                let x = lane0(self, 0);
                let zero = self.fconst(0.0);
                let one = self.fconst(1.0);
                let t = self.clamp_value(x, zero, one);
                let result = match builtin {
                    67 => self.fb.ins().fmul(t, t),
                    68 => {
                        let u = self.fb.ins().fsub(one, t);
                        let uu = self.fb.ins().fmul(u, u);
                        self.fb.ins().fsub(one, uu)
                    }
                    69 => {
                        let two = self.fconst(2.0);
                        let three = self.fconst(3.0);
                        let two_t = self.fb.ins().fmul(two, t);
                        let curve = self.fb.ins().fsub(three, two_t);
                        let tt = self.fb.ins().fmul(t, t);
                        self.fb.ins().fmul(tt, curve)
                    }
                    _ => {
                        let u = self.fb.ins().fsub(t, one);
                        let uu = self.fb.ins().fmul(u, u);
                        let uuu = self.fb.ins().fmul(uu, u);
                        let c1 = self.fconst(1.70158);
                        let c3 = self.fconst(2.70158);
                        let a = self.fb.ins().fmul(c3, uuu);
                        let b = self.fb.ins().fmul(c1, uu);
                        let sum = self.fb.ins().fadd(a, b);
                        self.fb.ins().fadd(one, sum)
                    }
                };
                self.store_splat(out, result);
            }
            72 => {
                // pulse(t) = 0.5 + 0.5*sin(t * 2pi)
                let x = lane0(self, 0);
                let tau = self.fconst(std::f32::consts::TAU);
                let angle = self.fb.ins().fmul(x, tau);
                let wave = self.call_scalar("pf_sin", &[angle]);
                let half = self.fconst(0.5);
                let scaled = self.fb.ins().fmul(half, wave);
                let result = self.fb.ins().fadd(half, scaled);
                self.store_splat(out, result);
            }
            73 | 74 => {
                // loop_time / pingpong
                let x = lane0(self, 0);
                let period_in = lane0(self, 1);
                let epsilon = self.fconst(1e-9);
                let period = self.max_value(period_in, epsilon);
                let span = if builtin == 73 {
                    period
                } else {
                    let two = self.fconst(2.0);
                    self.fb.ins().fmul(two, period)
                };
                let ratio = self.fb.ins().fdiv(x, span);
                let whole = self.fb.ins().floor(ratio);
                let offset = self.fb.ins().fmul(whole, span);
                let wrapped = self.fb.ins().fsub(x, offset);
                let result = if builtin == 73 {
                    wrapped
                } else {
                    let one = self.fconst(1.0);
                    let x_norm = self.fb.ins().fdiv(wrapped, period);
                    let delta = self.fb.ins().fsub(one, x_norm);
                    let abs = self.fb.ins().fabs(delta);
                    self.fb.ins().fsub(one, abs)
                };
                self.store_splat(out, result);
            }
            _ => {
                self.call_host(
                    "pf_builtin",
                    [
                        out as i32,
                        builtin as i32,
                        args[0] as i32,
                        args[1] as i32,
                        args[2] as i32,
                        args[3] as i32,
                        argc.min(4) as i32,
                    ],
                );
            }
        }
    }

    fn binop(
        &mut self,
        out: u16,
        b: u16,
        c: u16,
        op: impl Fn(&mut FunctionBuilder, Value, Value) -> Value,
    ) {
        let x = self.load_reg(b);
        let y = self.load_reg(c);
        let mut result = [x[0]; 4];
        for lane in 0..4 {
            result[lane] = op(self.fb, x[lane], y[lane]);
        }
        self.store_reg(out, result);
    }

    fn logic(&mut self, out: u16, b: u16, c: u16, is_and: bool) {
        let x = self.load_lane(b, 0);
        let y = self.load_lane(c, 0);
        let zero = self.fconst(0.0);
        let x_true = self.fb.ins().fcmp(FloatCC::NotEqual, x, zero);
        let y_true = self.fb.ins().fcmp(FloatCC::NotEqual, y, zero);
        let cond = if is_and {
            self.fb.ins().band(x_true, y_true)
        } else {
            self.fb.ins().bor(x_true, y_true)
        };
        let one = self.fconst(1.0);
        let result = self.fb.ins().select(cond, one, zero);
        self.store_splat(out, result);
    }
}

fn emit_layer(
    fb: &mut FunctionBuilder,
    program: &Program,
    layer: &crate::script::Layer,
    host_refs: &HashMap<&str, cranelift_codegen::ir::FuncRef>,
) -> Result<()> {
    let instrs = &layer.instrs;
    // Basic-block leaders: entry, jump targets, and the instruction
    // after any jump.
    let mut leaders: HashSet<usize> = HashSet::from([0]);
    for (pc, instr) in instrs.iter().enumerate() {
        match instr {
            Instr::Jump(target) => {
                leaders.insert(*target as usize);
            }
            Instr::JumpIfFalse(_, target) => {
                leaders.insert(*target as usize);
                leaders.insert(pc + 1);
            }
            _ => {}
        }
    }
    let exit = fb.create_block();
    let mut blocks: HashMap<usize, Block> = HashMap::new();
    for leader in &leaders {
        if *leader < instrs.len() {
            blocks.insert(*leader, fb.create_block());
        }
    }
    let block_for = |pc: usize| -> Block {
        if pc >= instrs.len() {
            exit
        } else {
            blocks[&pc]
        }
    };

    // Separate entry block (function params) jumping to the pc-0
    // leader block, so a jump back to 0 re-enters a plain block and
    // still charges the instruction budget.
    let entry = fb.create_block();
    fb.switch_to_block(entry);
    fb.append_block_params_for_function_params(entry);
    let params: Vec<Value> = fb.block_params(entry).to_vec();
    let budget: Variable = fb.declare_var(types::I64);
    let initial = fb.ins().iconst(types::I64, 1_000_000);
    fb.def_var(budget, initial);
    let first = block_for(0);
    fb.ins().jump(first, &[]);

    let mut emitter = Emitter {
        fb,
        u: params[0],
        v: params[1],
        aspect: params[2],
        regs: params[3],
        out: params[4],
        ctx: params[5],
        seed: program.seed as f32,
        time: params[6],
        frame: params[7],
        fps: params[8],
        host_refs,
    };

    // Entry block already jumps to the first leader.
    let mut terminated = true;
    for (pc, instr) in instrs.iter().enumerate() {
        if leaders.contains(&pc) {
            if !terminated {
                let target = block_for(pc);
                emitter.fb.ins().jump(target, &[]);
            }
            emitter.fb.switch_to_block(block_for(pc));
            terminated = false;
            // Charge this block against the instruction budget.
            let remaining = emitter.fb.use_var(budget);
            let block_len = (pc..instrs.len())
                .take_while(|next| *next == pc || !leaders.contains(next))
                .count();
            let cost = emitter.fb.ins().iconst(types::I64, block_len as i64);
            let remaining = emitter.fb.ins().isub(remaining, cost);
            emitter.fb.def_var(budget, remaining);
            let zero = emitter.fb.ins().iconst(types::I64, 0);
            let exhausted = emitter
                .fb
                .ins()
                .icmp(IntCC::SignedLessThanOrEqual, remaining, zero);
            let cont = emitter.fb.create_block();
            emitter.fb.ins().brif(exhausted, exit, &[], cont, &[]);
            emitter.fb.switch_to_block(cont);
        }
        match *instr {
            Instr::Jump(target) => {
                let target = block_for(target as usize);
                emitter.fb.ins().jump(target, &[]);
                terminated = true;
            }
            Instr::JumpIfFalse(reg, target) => {
                let x = emitter.load_lane(reg, 0);
                let zero = emitter.fconst(0.0);
                let is_false = emitter.fb.ins().fcmp(FloatCC::Equal, x, zero);
                let target_block = block_for(target as usize);
                let fallthrough = block_for(pc + 1);
                emitter
                    .fb
                    .ins()
                    .brif(is_false, target_block, &[], fallthrough, &[]);
                terminated = true;
            }
            other => emitter.emit(other)?,
        }
    }
    if !terminated {
        emitter.fb.ins().jump(exit, &[]);
    }
    emitter.fb.switch_to_block(exit);
    emitter.fb.ins().return_(&[]);
    emitter.fb.seal_all_blocks();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn max_diff(a: &Framebuffer, b: &Framebuffer) -> f32 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        a.pixels
            .iter()
            .zip(&b.pixels)
            .map(|(x, y)| {
                (x.r - y.r)
                    .abs()
                    .max((x.g - y.g).abs())
                    .max((x.b - y.b).abs())
            })
            .fold(0.0f32, f32::max)
    }

    fn assert_jit_matches_vm(source: &str, name: &str) {
        let program = crate::script::compile(source).unwrap();
        let vm = crate::script::render_scaled(&program, 128, 72);
        let jit = compile_jit(&program).unwrap();
        let native = jit.render(&program, 128, 72).unwrap();
        let diff = max_diff(&vm, &native);
        assert!(
            diff <= 1e-4,
            "{name}: JIT vs VM max channel diff {diff} exceeds 1e-4"
        );
    }

    #[test]
    fn jit_matches_vm_on_examples() {
        assert_jit_matches_vm(include_str!("../examples/first.pf"), "first");
        assert_jit_matches_vm(include_str!("../examples/energy.pf"), "energy");
        assert_jit_matches_vm(include_str!("../examples/marble.pf"), "marble");
        // Palette sampling + user function + effects.
        assert_jit_matches_vm(include_str!("../examples/warp.pf"), "warp");
        // Multi-layer blend/opacity, for loop, random builtin.
        assert_jit_matches_vm(include_str!("../examples/aurora.pf"), "aurora");
    }

    /// V3 P2 slice 5: JIT 2D parity over the P2 feature set —
    /// vec4/matrices/int, structs/arrays, match/while/break/
    /// continue, multi-layer blend + palette + simulation field
    /// + effects, and particles (host post on both backends).
    #[test]
    fn jit_matches_vm_on_p2_examples() {
        assert_jit_matches_vm(
            include_str!("../examples/vec4-matrices.pf"),
            "vec4-matrices",
        );
        assert_jit_matches_vm(
            include_str!("../examples/structs-arrays.pf"),
            "structs-arrays",
        );
        assert_jit_matches_vm(
            include_str!("../examples/control-flow.pf"),
            "control-flow-p2",
        );
        assert_jit_matches_vm(include_str!("../examples/gpu-parity.pf"), "gpu-parity");
        assert_jit_matches_vm(
            include_str!("../examples/galaxy-particles.pf"),
            "galaxy-particles",
        );
        assert_jit_matches_vm(include_str!("../examples/nebula.pf"), "nebula");
        // Animation frame inputs (slice 6): frame 7 vs VM.
        let program = crate::script::compile(include_str!("../examples/animation.pf")).unwrap();
        let vm = crate::script::render_scaled_frame(&program, 128, 72, 7);
        let native = compile_jit(&program)
            .unwrap()
            .render_frame(&program, 128, 72, 7)
            .unwrap();
        assert!(
            max_diff(&vm, &native) <= 1e-4,
            "animation frame JIT vs VM diff"
        );
        let repeat = compile_jit(&program)
            .unwrap()
            .render_frame(&program, 128, 72, 7)
            .unwrap();
        assert_eq!(
            crate::script::framebuffer_hash(&native),
            crate::script::framebuffer_hash(&repeat),
            "JIT animation frame must repeat bit-identically"
        );
    }

    #[test]
    fn jit_matches_vm_on_control_flow_and_alpha() {
        let source = r#"
scene "Control" {
    resolution 128 x 72;
    seed 42;
    background #101018;
    palette ramp { #000000, #FF8040, #FFFFFF }
    layer main {
        var total = 0.0;
        for i in 0..8 {
            let t = float(i) * 0.125;
            if t > uv.x {
                total += sin(t * 20.0 + uv.y * 6.0);
            } else {
                total -= cos(t * 14.0);
            }
        }
        let m = total % 1.7;
        color = gradient(ramp, clamp(m * 0.5 + 0.5, 0.0, 1.0));
        alpha = clamp(uv.x * 1.4, 0.0, 1.0);
    }
    layer top {
        blend screen;
        opacity 0.6;
        color = mix(#001122, #22FFCC, fbm(centered_uv * 3.0, octaves: 4));
    }
    export "control.png";
}
"#;
        assert_jit_matches_vm(source, "control-flow");
    }

    #[test]
    fn jit_rejects_3d_scenes() {
        let program = crate::script::compile(include_str!("../examples/glass-sphere.pf")).unwrap();
        match compile_jit(&program) {
            Ok(_) => panic!("3D scene must be rejected by the JIT backend"),
            Err(error) => assert!(
                error.to_string().contains("does not support 3D"),
                "unexpected error: {error}"
            ),
        }
    }

    fn assert_jit_matches_vm_at(source: &str, name: &str, width: u32, height: u32) {
        let program = crate::script::compile(source).unwrap();
        let vm = crate::script::render_scaled(&program, width, height);
        let jit = compile_jit(&program).unwrap();
        let native = jit.render(&program, width, height).unwrap();
        let diff = max_diff(&vm, &native);
        assert!(
            diff <= 1e-4,
            "{name} {width}x{height}: JIT vs VM max channel diff {diff} exceeds 1e-4"
        );
    }

    /// Every builtin in the bytecode table, exercised through a
    /// full program so inline, scalar-host and `pf_builtin`
    /// fallback paths are all differentially checked against the
    /// VM. Tolerance 1e-4 max channel difference (documented in
    /// the module docs); most paths are bit-identical.
    #[test]
    fn jit_matches_vm_on_every_builtin() {
        // (builtin name, color expression using p=centered_uv,
        // q=uv, x=p.x*1.7+p.y)
        let cases: &[(&str, &str)] = &[
            ("sin", "rgb(sin(x * 3.0) * 0.5 + 0.5, uv.y, 0.25)"),
            ("cos", "rgb(cos(x * 2.0) * 0.5 + 0.5, uv.x, 0.25)"),
            ("abs", "rgb(abs(x - 0.3), uv.y, 0.25)"),
            ("exp", "rgb(exp(x * 0.5) * 0.4, uv.y, 0.25)"),
            ("sqrt", "rgb(sqrt(abs(x)), uv.y, 0.25)"),
            ("length", "rgb(length(p) * 0.6, uv.y, 0.25)"),
            (
                "mix",
                "mix(#102040, #FF8040, clamp(x * 0.5 + 0.5, 0.0, 1.0))",
            ),
            ("clamp", "rgb(clamp(x, -0.5, 0.8), uv.y, 0.25)"),
            (
                "smoothstep",
                "rgb(smoothstep(-1.0, 1.0, x), smoothstep(1.0, -1.0, x), 0.25)",
            ),
            ("vec2", "rgb(vec2(x, uv.y).x, vec2(uv.x).y, 0.25)"),
            ("pow", "rgb(pow(abs(x) + 0.2, 1.5), uv.y, 0.25)"),
            ("min", "rgb(min(x, uv.y), uv.x, 0.25)"),
            ("max", "rgb(max(x, uv.y - 0.5), uv.x, 0.25)"),
            ("fract", "rgb(fract(x * 2.3), uv.y, 0.25)"),
            ("floor", "rgb(floor(x * 3.0) * 0.2 + 0.4, uv.y, 0.25)"),
            ("noise", "rgb(noise(p * 3.0), uv.y, 0.25)"),
            ("fbm", "rgb(fbm(p * 2.0, octaves: 4), uv.y, 0.25)"),
            ("tan", "rgb(tan(x * 0.7) * 0.4 + 0.5, uv.y, 0.25)"),
            ("atan2", "rgb(atan2(p.y, p.x) * 0.16 + 0.5, uv.y, 0.25)"),
            ("step", "rgb(step(0.2, x), uv.y, 0.25)"),
            (
                "lerp",
                "lerp(#000000, #FFFFFF, clamp(uv.x + x * 0.1, 0.0, 1.0))",
            ),
            ("remap", "rgb(remap(x, -1.0, 1.0, 0.0, 1.0), uv.y, 0.25)"),
            (
                "luminance",
                "rgb(luminance(mix(#336699, #FFCC88, uv.x)), uv.y, 0.25)",
            ),
            ("rgb", "rgb(uv.x, uv.y, clamp(x, 0.0, 1.0))"),
            ("hsv", "hsv(fract(x * 0.5 + 0.5), 0.7, 0.9)"),
            (
                "vec3",
                "rgb(vec3(x, uv.y, 0.3).x, vec3(0.4).y, vec3(uv.x, uv.y, x).z)",
            ),
            ("ceil", "rgb(ceil(x * 3.0) * 0.2 + 0.4, uv.y, 0.25)"),
            ("round", "rgb(round(x * 3.0) * 0.2 + 0.4, uv.y, 0.25)"),
            ("sign", "rgb(sign(x) * 0.5 + 0.5, uv.y, 0.25)"),
            ("log", "rgb(log(abs(x) + 0.1) * 0.4 + 0.5, uv.y, 0.25)"),
            ("saturate", "rgb(saturate(x), uv.y, 0.25)"),
            ("dot", "rgb(dot(p, vec2(0.6, 0.8)) * 0.5 + 0.5, uv.y, 0.25)"),
            (
                "normalize",
                "rgb(normalize(p + vec2(0.1, 0.2)).x * 0.5 + 0.5, normalize(p + vec2(0.1)).y * 0.5 + 0.5, 0.25)",
            ),
            (
                "distance",
                "rgb(distance(p, vec2(0.2, -0.1)) * 0.6, uv.y, 0.25)",
            ),
            (
                "rotate",
                "rgb(rotate(p, x).x * 0.5 + 0.5, rotate(p, 0.7).y * 0.5 + 0.5, 0.25)",
            ),
            (
                "random",
                "rgb(random(vec2(floor(p.x * 4.0), floor(p.y * 4.0)), seed), uv.y, 0.25)",
            ),
            ("worley", "rgb(worley(p * 3.0), uv.y, 0.25)"),
            ("ridged", "rgb(ridged(p * 2.0, octaves: 4), uv.y, 0.25)"),
            (
                "curl",
                "rgb(curl(p * 2.0).x * 0.5 + 0.5, curl(p * 2.0).y * 0.5 + 0.5, 0.25)",
            ),
            ("glow", "rgb(glow(abs(x), 0.4), uv.y, 0.25)"),
            ("sd_circle", "rgb(sd_circle(p, 0.5) + 0.5, uv.y, 0.25)"),
            ("sd_box", "rgb(sd_box(p, vec2(0.4, 0.3)) + 0.5, uv.y, 0.25)"),
            ("sd_ring", "rgb(sd_ring(p, 0.5, 0.1) + 0.5, uv.y, 0.25)"),
            (
                "sd_segment",
                "rgb(sd_segment(p, vec2(-0.5, 0.0), vec2(0.5, 0.2), 0.05) + 0.5, uv.y, 0.25)",
            ),
            (
                "sdf_union",
                "rgb(sdf_union(x, uv.y - 0.5) + 0.5, uv.x, 0.25)",
            ),
            (
                "sdf_smooth_union",
                "rgb(sdf_smooth_union(x, uv.y - 0.5, 0.3) + 0.5, uv.x, 0.25)",
            ),
            (
                "sdf_intersection",
                "rgb(sdf_intersection(x, uv.y) + 0.5, uv.x, 0.25)",
            ),
            (
                "sdf_difference",
                "rgb(sdf_difference(x, uv.y) + 0.5, uv.x, 0.25)",
            ),
            ("float", "rgb(float(3) * 0.2 + x * 0.1, uv.y, 0.25)"),
            ("gradient", "gradient(ramp, clamp(x * 0.4 + 0.5, 0.0, 1.0))"),
            ("palette", "palette(ramp, uv.x)"),
            (
                "domain_warp",
                "rgb(domain_warp(p, 1.5).x * 0.4 + 0.5, domain_warp(p, 1.5).y * 0.4 + 0.5, 0.25)",
            ),
            (
                "vec4",
                "rgb(vec4(p, x, 0.5).z * 0.3 + 0.5, vec4(0.25).w, vec4(vec3(0.1, 0.2, 0.3), 0.4).y)",
            ),
            ("int", "rgb(float(int(x * 3.0)) * 0.2 + 0.5, uv.y, 0.25)"),
            ("trunc", "rgb(trunc(x * 3.0) * 0.2 + 0.5, uv.y, 0.25)"),
            (
                "mat3",
                "rgb((mat3() * vec3(p, 1.0)).x * 0.4 + 0.5, (mat3(2.0) * p).y * 0.2 + 0.5, 0.25)",
            ),
            (
                "mat4",
                "rgb((mat4() * vec4(p, 0.0, 1.0)).x * 0.4 + 0.5, (mat4(2.0) * vec3(p, 0.0)).y * 0.2 + 0.5, 0.25)",
            ),
            (
                "mat3_translate",
                "rgb((mat3_translate(vec2(0.2, -0.1)) * p).x * 0.4 + 0.5, uv.y, 0.25)",
            ),
            (
                "mat3_rotate",
                "rgb((mat3_rotate(x) * p).x * 0.4 + 0.5, (mat3_rotate(0.7) * p).y * 0.4 + 0.5, 0.25)",
            ),
            (
                "mat3_scale",
                "rgb((mat3_scale(vec2(1.5, 0.5)) * p).x * 0.3 + 0.5, uv.y, 0.25)",
            ),
            (
                "mat4_translate",
                "rgb((mat4_translate(vec3(0.2, 0.0, 0.0)) * vec3(p, 0.0)).x * 0.4 + 0.5, uv.y, 0.25)",
            ),
            (
                "mat4_rotate_x",
                "rgb((mat4_rotate_x(x) * vec3(p, 0.0)).y * 0.4 + 0.5, uv.y, 0.25)",
            ),
            (
                "mat4_rotate_y",
                "rgb((mat4_rotate_y(x) * vec3(p, 0.0)).x * 0.4 + 0.5, uv.y, 0.25)",
            ),
            (
                "mat4_rotate_z",
                "rgb((mat4_rotate_z(x) * vec3(p, 0.0)).x * 0.4 + 0.5, uv.y, 0.25)",
            ),
            (
                "mat4_scale",
                "rgb((mat4_scale(vec3(1.5, 0.5, 1.0)) * vec3(p, 0.0)).x * 0.3 + 0.5, uv.y, 0.25)",
            ),
            (
                "transpose",
                "rgb((transpose(mat3_rotate(x)) * p).x * 0.4 + 0.5, uv.y, 0.25)",
            ),
            ("ease_in", "rgb(ease_in(uv.x), uv.y, 0.25)"),
            ("ease_out", "rgb(ease_out(uv.x), uv.y, 0.25)"),
            ("ease_in_out", "rgb(ease_in_out(uv.x), uv.y, 0.25)"),
            (
                "ease_out_back",
                "rgb(clamp(ease_out_back(uv.x), 0.0, 1.0), uv.y, 0.25)",
            ),
            ("keyframe", "keyframe(uv.x, 0.2, 0.8, #102040, #FF8040)"),
            ("pulse", "rgb(pulse(x), uv.y, 0.25)"),
            ("loop_time", "rgb(loop_time(x + 1.0, 1.3), uv.y, 0.25)"),
            ("pingpong", "rgb(pingpong(x + 1.0, 1.3), uv.y, 0.25)"),
            (
                "sd_bezier",
                "rgb(stroke(sd_bezier(p, vec2(-0.8, 0.4), vec2(0.0, -0.6), vec2(0.8, 0.4)), 0.05), uv.y, 0.25)",
            ),
            (
                "bezier_point",
                "rgb(length(p - bezier_point(vec2(-0.8, 0.4), vec2(0.0, -0.6), vec2(0.8, 0.4), uv.x)), uv.y, 0.25)",
            ),
            ("stroke", "rgb(stroke(sd_circle(p, 0.4), 0.05), uv.y, 0.25)"),
            ("fill", "rgb(fill(sd_circle(p, 0.4), 0.02), uv.y, 0.25)"),
            (
                "linear_gradient",
                "rgb(linear_gradient(p, vec2(-0.8, -0.4), vec2(0.8, 0.4)), uv.y, 0.25)",
            ),
            (
                "radial_gradient",
                "rgb(radial_gradient(p, vec2(0.1, -0.1), 0.7), uv.y, 0.25)",
            ),
            (
                "repeat_uv",
                "rgb(stroke(sd_circle(repeat_uv(p, 3.0), 0.1), 0.02), uv.y, 0.25)",
            ),
            (
                "repeat_id",
                "rgb(fract(repeat_id(p, 3.0).x * 0.37 + repeat_id(p, 3.0).y * 0.61), uv.y, 0.25)",
            ),
            (
                "sd_triangle",
                "rgb(fill(sd_triangle(p, vec2(-0.7, -0.4), vec2(0.0, 0.6), vec2(0.7, -0.4)), 0.02), uv.y, 0.25)",
            ),
            (
                "sd_rounded_box",
                "rgb(fill(sd_rounded_box(p, vec2(0.5, 0.3), 0.12), 0.02), uv.y, 0.25)",
            ),
            (
                "hash2",
                "rgb(hash2(vec2(floor(p.x * 8.0), floor(p.y * 8.0)), 4660.0), hash2(vec2(floor(p.x * 8.0), floor(p.y * 8.0))), uv.y)",
            ),
            (
                "voronoi",
                "rgb(voronoi(p * 3.0, 48879.0).z, voronoi(p * 3.0).x, voronoi(p * 3.0).y)",
            ),
            (
                "cross",
                "rgb(cross(vec3(p.x, p.y, 1.0), vec3(0.0, 1.0, 0.0)).z, uv.y, 0.25)",
            ),
        ];
        // The table must cover the whole builtin table except
        // sample_field/field_sample, which need host fields
        // (checked below).
        let covered: std::collections::HashSet<&str> =
            cases.iter().map(|(name, _)| *name).collect();
        for name in crate::script::builtin_names() {
            assert!(
                covered.contains(name) || name == "sample_field" || name == "field_sample",
                "builtin {name} missing from JIT differential table"
            );
        }
        for (name, expr) in cases {
            let source = format!(
                "scene \"B\" {{ resolution 96 x 54; seed 777; \
                 palette ramp {{ #000000, #FF8040, #FFFFFF }} \
                 layer main {{ let p = centered_uv; let x = p.x * 1.7 + p.y; \
                 color = {expr}; alpha = 0.85; }} }}"
            );
            assert_jit_matches_vm_at(&source, name, 96, 54);
        }
        // sample_field through a Gray-Scott simulation field.
        let sim = "scene \"Sim\" { resolution 96 x 54; \
            simulation rd { resolution 64; iterations 60; feed 0.037; kill 0.060; } \
            layer main { color = mix(#041723, #36F4D1, sample_field(uv) * 2.0); } }";
        assert_jit_matches_vm_at(sim, "sample_field", 96, 54);
        // field_sample through a named density field, plus salted
        // noise and the aspect builtin.
        let density = "scene \"Density\" { resolution 96 x 54; seed 4242; \
            field glow { splat { for i in 0..200 { \
            let h = hash2(vec2(float(i), 7.0)); \
            emit(vec2(h, hash2(vec2(float(i), 13.0))), 6.0, 0.7); } } } \
            layer main { let d = field_sample(glow, uv); \
            color = rgb(d, fbm(centered_uv * 3.0, 5.0, 48879.0), aspect / 2.0); } }";
        assert_jit_matches_vm_at(density, "field_sample", 96, 54);
        // Odd and square resolutions on a representative subset.
        for (name, expr) in &cases[..6] {
            let source = format!(
                "scene \"B\" {{ resolution 96 x 54; seed 777; \
                 palette ramp {{ #000000, #FF8040, #FFFFFF }} \
                 layer main {{ let p = centered_uv; let x = p.x * 1.7 + p.y; \
                 color = {expr}; }} }}"
            );
            assert_jit_matches_vm_at(&source, name, 127, 71);
            assert_jit_matches_vm_at(&source, name, 33, 33);
        }
    }

    #[test]
    fn jit_matches_vm_on_blends_effects_params_and_nested_flow() {
        for blend in [
            "normal",
            "additive",
            "screen",
            "multiply",
            "overlay",
            "soft_light",
            "difference",
            "lighten",
            "darken",
        ] {
            let source = format!(
                "scene \"Blend\" {{ resolution 96 x 54; background #202030; \
                 layer base {{ color = mix(#102040, #804020, uv.x); }} \
                 layer top {{ blend {blend}; opacity 0.65; \
                 color = mix(#20FFCC, #FF2080, fbm(centered_uv * 3.0, octaves: 3)); \
                 alpha = clamp(uv.y * 1.3, 0.0, 1.0); }} \
                 effects {{ vignette(0.25); saturation(1.15); }} }}"
            );
            assert_jit_matches_vm_at(&source, blend, 96, 54);
        }
        // Parameter override + nested branches/loops + palette.
        let source = r#"
param strength: float = 1.6 range(0.0, 4.0);
scene "Nested" {
    resolution 96 x 54;
    seed 99;
    palette ramp { #000000, #2080FF, #FFFFFF }
    layer main {
        var total = 0.0;
        for i in 0..5 {
            for j in 0..3 {
                let t = float(i * 3 + j) * 0.07;
                if sin(uv.x * 9.0 + t * strength) > cos(uv.y * 7.0 - t) {
                    total += smoothstep(-0.5, 0.5, centered_uv.x + t - 0.5);
                } else if total > 1.0 {
                    total -= pow(abs(centered_uv.y), 1.5) * 0.2;
                } else {
                    total += min(abs(centered_uv.x), max(uv.y, 0.2)) * 0.1;
                }
            }
        }
        color = gradient(ramp, clamp(total * 0.18, 0.0, 1.0));
    }
    effects { bloom(0.15); }
}
"#;
        let mut overrides = std::collections::HashMap::new();
        overrides.insert("strength".to_string(), "3.25".to_string());
        let program = crate::script::compile_with(source, &overrides).unwrap();
        let vm = crate::script::render_scaled(&program, 96, 54);
        let native = compile_jit(&program)
            .unwrap()
            .render(&program, 96, 54)
            .unwrap();
        assert!(max_diff(&vm, &native) <= 1e-4, "nested/params/effects diff");
    }

    #[test]
    fn jit_cache_hit_miss_and_eviction_pixels_identical() {
        let source = include_str!("../examples/marble.pf");
        let program = crate::script::compile(source).unwrap();
        let uncached = compile_jit(&program)
            .unwrap()
            .render(&program, 96, 54)
            .unwrap();
        let mut cache = JitCache::new(2);
        let first = cache.get_or_compile(&program).unwrap();
        let second = cache.get_or_compile(&program).unwrap();
        assert!(Arc::ptr_eq(&first, &second), "second compile must be a hit");
        let stats = cache.stats();
        assert_eq!((stats.misses, stats.hits, stats.entries), (1, 1, 1));
        for compiled in [&first, &second] {
            let fb = compiled.render(&program, 96, 54).unwrap();
            assert_eq!(
                crate::script::framebuffer_hash(&fb),
                crate::script::framebuffer_hash(&uncached),
                "cache hit/miss changed pixels"
            );
        }
        // A different seed is a different key (miss), and the
        // bounded cache evicts least-recently-used entries.
        let other = crate::script::compile(&source.replace("seed 777", "seed 778")).unwrap();
        let _ = cache.get_or_compile(&other).unwrap();
        let third = crate::script::compile(include_str!("../examples/first.pf")).unwrap();
        let _ = cache.get_or_compile(&third).unwrap();
        let fourth = crate::script::compile(include_str!("../examples/energy.pf")).unwrap();
        let _ = cache.get_or_compile(&fourth).unwrap();
        let stats = cache.stats();
        assert_eq!(stats.entries, 2, "cache must stay bounded");
        assert!(stats.evictions >= 1, "eviction must be counted: {stats:?}");
        cache.clear();
        assert_eq!(cache.stats().entries, 0);
        // Process-wide cache: repeated render_jit is pixel-stable.
        clear_jit_cache();
        let a = render_jit(&program).unwrap();
        let b = render_jit(&program).unwrap();
        assert_eq!(
            crate::script::framebuffer_hash(&a),
            crate::script::framebuffer_hash(&b)
        );
        assert!(jit_cache_stats().entries >= 1);
    }

    /// Measured-only benchmark report (run with --nocapture in CI):
    /// scalar VM vs batched VM vs JIT on the same program/size,
    /// with JIT compile time reported separately. No speedup is
    /// asserted; numbers are whatever the machine measures.
    #[test]
    fn jit_benchmark_report() {
        let program = crate::script::compile(include_str!("../examples/marble.pf")).unwrap();
        let started = Instant::now();
        let _scalar = crate::script::render_scalar(&program, 640, 360);
        let scalar_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let _batched = crate::script::render_scaled(&program, 640, 360);
        let batched_ms = started.elapsed().as_secs_f64() * 1000.0;
        let jit = compile_jit(&program).unwrap();
        let started = Instant::now();
        let _native = jit.render(&program, 640, 360).unwrap();
        let jit_ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "benchmark marble 640x360: scalar VM {scalar_ms:.1} ms, \
             batched VM {batched_ms:.1} ms, JIT {jit_ms:.1} ms \
             (JIT compile {:.1} ms, measured only)",
            jit.compile_ms
        );
    }
}
