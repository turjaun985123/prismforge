//! Typed HIR over register IR (V3 P1 slice 3).
//!
//! The compiler lowers AST -> typed register IR (`Instr`); this
//! module is the backend-neutral typed view of that IR: every
//! register gets an inferred [`HirType`], instructions are grouped
//! into CFG basic blocks ([`super::cfg`]), and a verifier checks
//! structural invariants (jump targets, register bounds, builtin
//! ids/arity, palette indices, output stores) plus definite
//! assignment. Backends (CPU VM, WGSL emitter, Cranelift JIT) all
//! consume the same `Instr` stream this HIR describes — that
//! stream is the documented lowering boundary; the HIR/verifier
//! is the contract they share, run in `optimize-report` and
//! debug/CI builds so a malformed program cannot reach a backend
//! silently.

use super::cfg::{Cfg, build_cfg};
use crate::script::{Instr, Program};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HirType {
    Float,
    Int,
    Vec2,
    Vec3,
    Vec4,
    Color,
    Mat,
    Bool,
    Unknown,
}

impl HirType {
    pub fn name(self) -> &'static str {
        match self {
            HirType::Float => "float",
            HirType::Int => "int",
            HirType::Vec2 => "vec2",
            HirType::Vec3 => "vec3",
            HirType::Vec4 => "vec4",
            HirType::Color => "color",
            HirType::Mat => "mat",
            HirType::Bool => "bool",
            HirType::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct HirValue {
    pub register: u16,
    pub ty: HirType,
    /// Instruction index that defines this register (last def).
    pub def: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct HirStream {
    pub name: String,
    pub cfg: Cfg,
    pub values: Vec<HirValue>,
    pub registers: u16,
    pub instructions: usize,
}

#[derive(Clone, Debug, Default)]
pub struct HirProgram {
    pub layers: Vec<HirStream>,
    pub textures: Vec<HirStream>,
}

impl HirProgram {
    pub fn block_count(&self) -> usize {
        self.layers
            .iter()
            .chain(self.textures.iter())
            .map(|stream| stream.cfg.blocks.len())
            .sum()
    }

    pub fn typed_value_count(&self) -> usize {
        self.layers
            .iter()
            .chain(self.textures.iter())
            .flat_map(|stream| stream.values.iter())
            .filter(|value| value.ty != HirType::Unknown)
            .count()
    }

    pub fn summary(&self) -> String {
        let mut counts: Vec<(HirType, usize)> = Vec::new();
        for stream in self.layers.iter().chain(self.textures.iter()) {
            for value in &stream.values {
                match counts.iter_mut().find(|(ty, _)| *ty == value.ty) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((value.ty, 1)),
                }
            }
        }
        let types = counts
            .iter()
            .map(|(ty, count)| format!("{} {count}", ty.name()))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "hir: {} layer stream(s), {} texture stream(s), {} cfg block(s), typed values [{types}]",
            self.layers.len(),
            self.textures.len(),
            self.block_count()
        )
    }
}

fn dest(instr: Instr) -> Option<u16> {
    use Instr::*;
    match instr {
        ConstFloat(r, _)
        | ConstColor(r, _)
        | LoadUv(r)
        | LoadCenteredUv(r)
        | LoadSeed(r)
        | LoadSurfacePos(r)
        | LoadSurfaceNormal(r)
        | LoadTime(r, _)
        | Move(r, _)
        | Neg(r, _)
        | Not(r, _)
        | Add(r, _, _)
        | Sub(r, _, _)
        | Mul(r, _, _)
        | Div(r, _, _)
        | Mod(r, _, _)
        | Cmp(r, _, _, _)
        | And(r, _, _)
        | Or(r, _, _)
        | Member(r, _, _)
        | CallBuiltin(r, _, _, _)
        | PaletteSample(r, _, _)
        | SampleField(r, _)
        | SampleTexture(r, ..)
        | SampleNamedField(r, ..)
        | SampleTarget(r, ..) => Some(r),
        Jump(_)
        | JumpIfFalse(..)
        | StoreColor(_)
        | StoreAlpha(_)
        | Splat(..)
        | StoreOutput(..) => None,
    }
}

fn sources(instr: Instr) -> Vec<u16> {
    use Instr::*;
    match instr {
        Move(_, a)
        | Neg(_, a)
        | Not(_, a)
        | Member(_, a, _)
        | PaletteSample(_, _, a)
        | SampleField(_, a)
        | SampleTexture(_, _, a, _)
        | SampleNamedField(_, _, a)
        | SampleTarget(_, _, a, _)
        | JumpIfFalse(a, _)
        | StoreColor(a)
        | StoreAlpha(a)
        | StoreOutput(_, a) => vec![a],
        Splat(a, b, c) => vec![a, b, c],
        Add(_, a, b)
        | Sub(_, a, b)
        | Mul(_, a, b)
        | Div(_, a, b)
        | Mod(_, a, b)
        | Cmp(_, _, a, b)
        | And(_, a, b)
        | Or(_, a, b) => vec![a, b],
        CallBuiltin(_, _, args, argc) => args[..(argc as usize).min(4)].to_vec(),
        _ => Vec::new(),
    }
}

fn infer_type(instr: Instr, types: &[HirType]) -> Option<HirType> {
    use Instr::*;
    let get = |register: u16| {
        types
            .get(register as usize)
            .copied()
            .unwrap_or(HirType::Unknown)
    };
    Some(match instr {
        ConstFloat(..) | LoadSeed(_) | Member(..) | SampleField(..) | SampleNamedField(..) => {
            HirType::Float
        }
        LoadTime(_, 1) => HirType::Int,
        LoadTime(..) => HirType::Float,
        ConstColor(..) | PaletteSample(..) | SampleTexture(.., 0) | SampleTarget(.., 0) => {
            HirType::Color
        }
        SampleTexture(..) | SampleTarget(..) => HirType::Vec4,
        LoadUv(_) | LoadCenteredUv(_) => HirType::Vec2,
        LoadSurfacePos(_) | LoadSurfaceNormal(_) => HirType::Vec3,
        Move(_, a) | Neg(_, a) => get(a),
        Not(..) | Cmp(..) | And(..) | Or(..) => HirType::Bool,
        Add(_, a, b) | Sub(_, a, b) | Mul(_, a, b) | Div(_, a, b) | Mod(_, a, b) => {
            match (get(a), get(b)) {
                (HirType::Color, _) | (_, HirType::Color) => HirType::Color,
                (HirType::Vec4, _) | (_, HirType::Vec4) => HirType::Vec4,
                (HirType::Vec3, _) | (_, HirType::Vec3) => HirType::Vec3,
                (HirType::Vec2, _) | (_, HirType::Vec2) => HirType::Vec2,
                (HirType::Unknown, other) | (other, HirType::Unknown) => other,
                _ => HirType::Float,
            }
        }
        CallBuiltin(_, id, args, _) => {
            let table = crate::script::builtin_signature_table();
            match table.get(id as usize) {
                Some(sig) => match sig.return_type {
                    "float" => HirType::Float,
                    "int" => HirType::Int,
                    "vec2" => HirType::Vec2,
                    "vec3" => HirType::Vec3,
                    "vec4" => HirType::Vec4,
                    "color" => HirType::Color,
                    "mat3" | "mat4" => HirType::Mat,
                    _ => get(args[0]),
                },
                None => HirType::Unknown,
            }
        }
        Jump(_) | JumpIfFalse(..) | StoreColor(_) | StoreAlpha(_) | Splat(..) | StoreOutput(..) => {
            return None;
        }
    })
}

fn lower_stream(name: &str, instrs: &[Instr], registers: u16) -> HirStream {
    let mut types = vec![HirType::Unknown; registers as usize];
    let mut defs: Vec<Option<usize>> = vec![None; registers as usize];
    // Fixpoint: loops can carry types around back edges.
    for _ in 0..instrs.len().max(1) {
        let mut changed = false;
        for (index, instr) in instrs.iter().enumerate() {
            if let Some(register) = dest(*instr)
                && (register as usize) < types.len()
            {
                defs[register as usize] = Some(index);
                if let Some(ty) = infer_type(*instr, &types)
                    && ty != HirType::Unknown
                    && types[register as usize] != ty
                {
                    types[register as usize] = ty;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    HirStream {
        name: name.to_string(),
        cfg: build_cfg(instrs),
        values: types
            .into_iter()
            .enumerate()
            .map(|(register, ty)| HirValue {
                register: register as u16,
                ty,
                def: defs[register],
            })
            .collect(),
        registers,
        instructions: instrs.len(),
    }
}

/// Lower a compiled program to typed HIR (layers + textures).
pub fn lower(program: &Program) -> HirProgram {
    let mut hir = HirProgram::default();
    for layer in &program.layers {
        hir.layers
            .push(lower_stream(&layer.name, &layer.instrs, layer.registers));
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                hir.textures.push(lower_stream(
                    &material.name,
                    &texture.instrs,
                    texture.registers,
                ));
            }
        }
    }
    hir
}

#[derive(Clone, Debug, Default)]
pub struct VerifyReport {
    pub errors: Vec<String>,
    /// Registers read on some path before any definition (the VM
    /// zero-initializes registers, so this is a warning class,
    /// not a hard error).
    pub possibly_undefined: usize,
    pub unreachable_blocks: usize,
}

impl VerifyReport {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn summary(&self) -> String {
        if self.errors.is_empty() {
            format!(
                "hir-verify: ok ({} possibly-undefined read(s), {} unreachable block(s))",
                self.possibly_undefined, self.unreachable_blocks
            )
        } else {
            format!("hir-verify: {} error(s)", self.errors.len())
        }
    }
}

fn verify_stream(
    name: &str,
    instrs: &[Instr],
    registers: u16,
    palette_count: usize,
    require_color_store: bool,
    report: &mut VerifyReport,
) {
    let builtin_count = crate::script::builtin_signature_table().len();
    let cfg = build_cfg(instrs);
    report.unreachable_blocks += cfg.unreachable_blocks().len();
    let mut has_store = false;
    for (index, instr) in instrs.iter().enumerate() {
        if let Some(register) = dest(*instr)
            && register >= registers
        {
            report.errors.push(format!(
                "{name}[{index}]: destination register {register} out of bounds ({registers} registers)"
            ));
        }
        for source in sources(*instr) {
            if source >= registers {
                report.errors.push(format!(
                    "{name}[{index}]: source register {source} out of bounds ({registers} registers)"
                ));
            }
        }
        match instr {
            Instr::Jump(target) | Instr::JumpIfFalse(_, target) => {
                if *target as usize > instrs.len() {
                    report.errors.push(format!(
                        "{name}[{index}]: jump target {target} out of bounds ({} instructions)",
                        instrs.len()
                    ));
                }
            }
            Instr::CallBuiltin(_, id, _, argc) => {
                if *id as usize >= builtin_count {
                    report
                        .errors
                        .push(format!("{name}[{index}]: unknown builtin id {id}"));
                }
                if *argc > 4 {
                    report
                        .errors
                        .push(format!("{name}[{index}]: builtin argc {argc} exceeds 4"));
                }
            }
            Instr::PaletteSample(_, palette, _) => {
                if *palette as usize >= palette_count {
                    report.errors.push(format!(
                        "{name}[{index}]: palette index {palette} out of bounds ({palette_count} palettes)"
                    ));
                }
            }
            Instr::StoreColor(_) | Instr::StoreOutput(..) => has_store = true,
            _ => {}
        }
    }
    if require_color_store && !has_store {
        report.errors.push(format!("{name}: no color/output store"));
    }
    // Definite assignment over the CFG (must-analysis).
    if !cfg.blocks.is_empty() {
        let all: std::collections::HashSet<u16> = (0..registers).collect();
        let mut in_sets: Vec<std::collections::HashSet<u16>> =
            cfg.blocks.iter().map(|_| all.clone()).collect();
        in_sets[0].clear();
        let mut changed = true;
        while changed {
            changed = false;
            for block in &cfg.blocks {
                let mut defined = in_sets[block.id].clone();
                for instr in &instrs[block.start..block.end] {
                    if let Some(register) = dest(*instr) {
                        defined.insert(register);
                    }
                }
                for successor in &block.successors {
                    let before = in_sets[*successor].len();
                    in_sets[*successor] = in_sets[*successor]
                        .intersection(&defined)
                        .copied()
                        .collect();
                    if in_sets[*successor].len() != before {
                        changed = true;
                    }
                }
            }
        }
        let reachable = cfg.reachable();
        for block in &cfg.blocks {
            if !reachable[block.id] {
                continue;
            }
            let mut defined = in_sets[block.id].clone();
            for instr in &instrs[block.start..block.end] {
                for source in sources(*instr) {
                    if !defined.contains(&source) {
                        report.possibly_undefined += 1;
                    }
                }
                if let Some(register) = dest(*instr) {
                    defined.insert(register);
                }
            }
        }
    }
}

/// Verify every stream of a program against HIR/CFG invariants.
pub fn verify(program: &Program) -> VerifyReport {
    let mut report = VerifyReport::default();
    for layer in &program.layers {
        verify_stream(
            &layer.name,
            &layer.instrs,
            layer.registers,
            program.palettes.len(),
            true,
            &mut report,
        );
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                verify_stream(
                    &material.name,
                    &texture.instrs,
                    texture.registers,
                    program.palettes.len(),
                    true,
                    &mut report,
                );
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
scene "Hir" {
    resolution 64 x 36;
    palette ocean { #041122, #00DDEE }
    layer main {
        var t = fbm(uv);
        if t > 0.5 {
            t = t * 0.5;
        } else {
            t = t + 0.25;
        }
        for i in 0..3 {
            t += sin(float(i));
        }
        let c = gradient(ocean, t);
        color = mix(c, hsv(t, 0.5, 1.0), 0.5);
    }
}
"#;

    #[test]
    fn typed_hir_infers_register_types() {
        let program = crate::script::compile(SOURCE).unwrap();
        let hir = lower(&program);
        assert_eq!(hir.layers.len(), 1);
        assert!(hir.block_count() >= 3, "if/for create blocks");
        let types: Vec<HirType> = hir.layers[0].values.iter().map(|v| v.ty).collect();
        assert!(types.contains(&HirType::Vec2), "{types:?}");
        assert!(types.contains(&HirType::Color), "{types:?}");
        assert!(types.contains(&HirType::Bool), "{types:?}");
        assert!(types.contains(&HirType::Float), "{types:?}");
        assert!(hir.summary().contains("cfg block"));
    }

    #[test]
    fn verifier_accepts_compiled_and_rejects_corrupt() {
        let mut program = crate::script::compile(SOURCE).unwrap();
        let report = verify(&program);
        assert!(report.is_ok(), "{:?}", report.errors);
        // Corrupt: jump out of bounds + bad builtin id.
        program.layers[0].instrs.push(Instr::Jump(9999));
        program.layers[0]
            .instrs
            .push(Instr::CallBuiltin(0, 250, [0; 4], 1));
        let report = verify(&program);
        assert!(!report.is_ok());
        assert_eq!(report.errors.len(), 2, "{:?}", report.errors);
    }

    #[test]
    fn optimizer_output_still_verifies_at_all_levels() {
        for level in 0..=3 {
            let mut program = crate::script::compile(SOURCE).unwrap();
            crate::script::optimize(&mut program, level);
            let report = verify(&program);
            assert!(report.is_ok(), "O{level}: {:?}", report.errors);
        }
    }
}
