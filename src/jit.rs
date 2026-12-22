//! Native-code JIT backend for PrismScript (feature `jit`, off by
//! default).
//!
//! Each layer's verified register IR is compiled with Cranelift to a
//! native function with signature
//! `fn(u, v, aspect, regs: *mut f32, out: *mut f32, ctx)`, where
//! `regs` is a flat array of 4 floats per register (matching the VM
//! `Value [f32; 4]`) and `out` receives `[r, g, b, alpha]`.
//! Arithmetic, comparisons, logic and control flow are emitted
//! inline; builtins, palette sampling, field sampling and `mod`
//! (exact `rem_euclid` semantics) call host functions that reuse the
//! exact VM implementation, so results match the CPU backend.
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
use std::collections::{HashMap, HashSet};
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
    field_res: u32,
}

// The context is read-only during a render; sharing it across
// row threads is safe.
unsafe impl Sync for HostCtx {}

type LayerFn = unsafe extern "C" fn(f32, f32, f32, *mut f32, *mut f32, *const HostCtx);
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
        let value = if (*ctx).field.is_null() || (*ctx).field_res == 0 {
            0.0
        } else {
            let res = (*ctx).field_res as usize;
            let x = (uv[0].clamp(0.0, 0.999) * res as f32) as usize;
            let y = (uv[1].clamp(0.0, 0.999) * res as f32) as usize;
            *(*ctx).field.add(y * res + x)
        };
        write_reg(regs, out, [value; 4]);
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
    field: Option<Vec<f32>>,
    field_res: u32,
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

fn layer_signature(module: &JITModule) -> cranelift_codegen::ir::Signature {
    let pointer = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    for _ in 0..3 {
        sig.params.push(AbiParam::new(types::F32));
    }
    for _ in 0..3 {
        sig.params.push(AbiParam::new(pointer));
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
    let host_fns: [(&str, HostFn); 4] = [
        ("pf_builtin", pf_builtin),
        ("pf_palette", pf_palette),
        ("pf_sample_field", pf_sample_field),
        ("pf_mod", pf_mod),
    ];
    for (name, func) in host_fns {
        builder.symbol(name, func as *const u8);
    }
    let mut module = JITModule::new(builder);

    let host_sig = host_signature(&module);
    let mut host_ids = HashMap::new();
    for (name, _) in host_fns {
        let id = module.declare_function(name, Linkage::Import, &host_sig)?;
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
    let field_res = program.simulation.as_ref().map_or(0, |s| s.resolution);

    Ok(JitProgram {
        module,
        layers,
        palette_data,
        palette_meta,
        field,
        field_res,
        seed: program.seed,
        compile_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

impl JitProgram {
    /// Renders `program` (the same program passed to
    /// [`compile_jit`]) at the given size, row-parallel like the
    /// batched VM. Background, blending, particles and effects match
    /// `script::render_scaled`.
    pub fn render(&self, program: &Program, width: u32, height: u32) -> Result<Framebuffer> {
        if self.layers.len() != program.layers.len() || self.seed != program.seed {
            bail!("JIT program was compiled from a different PrismScript program");
        }
        let aspect = width as f32 / height as f32;
        let ctx = HostCtx {
            seed: self.seed,
            palette_data: self.palette_data.as_ptr(),
            palette_meta: self.palette_meta.as_ptr(),
            palette_count: (self.palette_meta.len() / 2) as u32,
            field: self.field.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
            field_res: self.field_res,
        };
        let max_registers = self.layers.iter().map(|l| l.registers).max().unwrap_or(0);
        let mut pixels = vec![LinearRgb::new(0.0, 0.0, 0.0); (width * height) as usize];
        use rayon::prelude::*;
        pixels
            .par_chunks_mut(width as usize)
            .enumerate()
            .for_each(|(y, row)| {
                let mut regs = vec![0.0f32; max_registers * 4];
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

/// Convenience: compile and render at the program's resolution.
pub fn render_jit(program: &Program) -> Result<Framebuffer> {
    let jit = compile_jit(program)?;
    jit.render(program, program.width, program.height)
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
        let func = self.host_refs[name];
        let mut values = vec![self.ctx, self.regs];
        for arg in args {
            values.push(self.fb.ins().iconst(types::I32, arg as i64));
        }
        self.fb.ins().call(func, &values);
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
