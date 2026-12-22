//! Deterministic mutational fuzzing (V3 P3 slice 2).
//!
//! Hand-rolled, seed-deterministic fuzzer over the lexer,
//! parser/compiler, `.pfc` decoder, IR verifier and import
//! resolver. Corpus seeds are the shipped examples (embedded)
//! plus v3/v4 encodings of compiled seeds. Every iteration
//! must end in `Ok` or a diagnostic error — a panic or a hang
//! past the time budget is a fuzz failure. No new dependencies.
//!
//! Run it with `prismforge fuzz --iterations N --seconds S
//! --seed X`; CI runs a bounded job (ci-fuzz) on relevant
//! pushes and weekly. The report counts executed iterations
//! per target so CI logs show real coverage, not a claim.

use crate::script::{self, Instr, Program};
use anyhow::Result;
use std::time::{Duration, Instant};

/// SplitMix64: tiny deterministic RNG (same family as the
/// renderer's hash, independent stream).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next() % bound as u64) as usize
    }
}

const SOURCE_SEEDS: &[&str] = &[
    include_str!("../examples/first.pf"),
    include_str!("../examples/warp.pf"),
    include_str!("../examples/aurora.pf"),
    include_str!("../examples/animation.pf"),
    include_str!("../examples/control-flow.pf"),
    include_str!("../examples/structs-arrays.pf"),
    include_str!("../examples/vec4-matrices.pf"),
    include_str!("../examples/namespaces.pf"),
    include_str!("../examples/gpu-parity.pf"),
    include_str!("../examples/textured-marble.pf"),
    include_str!("../examples/glass-sphere.pf"),
    include_str!("../examples/reaction.pf"),
    include_str!("../examples/render-graph.pf"),
    include_str!("../examples/textures.pf"),
    include_str!("../examples/geometry.pf"),
];

const IMPORT_SEEDS: &[(&str, &str)] = &[
    (
        "import \"lib/helpers.pf\" as helpers;\nscene \"f\" { resolution 8 x 8; \
         layer m { color = mix(#000000, #FFFFFF, helpers.wave(uv)); } }",
        "pub fn wave(p: vec2) -> float { return sin(p.x * 3.0) * 0.5 + 0.5; }",
    ),
    (
        "import \"lib/helpers.pf\";\nscene \"f\" { resolution 8 x 8; \
         layer m { color = rgb(wave(uv), 0.0, 0.0); } }",
        "pub fn wave(p: vec2) -> float { return fbm(p); }\nfn secret() -> float { return 1.0; }",
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FuzzReport {
    pub lexer: usize,
    pub parser: usize,
    pub decoder: usize,
    pub verifier: usize,
    pub imports: usize,
    /// Iterations whose mutated input was still accepted.
    pub accepted: usize,
}

impl FuzzReport {
    pub fn total(&self) -> usize {
        self.lexer + self.parser + self.decoder + self.verifier + self.imports
    }
    pub fn to_json(&self, seed: u64, elapsed_ms: f64) -> String {
        format!(
            "{{\"seed\": {seed}, \"iterations\": {}, \"lexer\": {}, \"parser\": {}, \
             \"decoder\": {}, \"verifier\": {}, \"imports\": {}, \"accepted\": {}, \
             \"elapsed_ms\": {elapsed_ms:.1}}}",
            self.total(),
            self.lexer,
            self.parser,
            self.decoder,
            self.verifier,
            self.imports,
            self.accepted
        )
    }
}

/// Mutate a byte string: flips, truncation, insertion,
/// deletion, chunk splice from another seed, count-field
/// inflation (0xFF runs) and checksum-region damage.
fn mutate(rng: &mut Rng, seed: &[u8], other: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    let rounds = 1 + rng.below(6);
    for _ in 0..rounds {
        if data.is_empty() {
            data.push(rng.below(256) as u8);
            continue;
        }
        match rng.below(7) {
            0 => {
                let at = rng.below(data.len());
                data[at] ^= 1 << rng.below(8);
            }
            1 => {
                let keep = rng.below(data.len() + 1);
                data.truncate(keep);
            }
            2 => {
                let at = rng.below(data.len() + 1);
                data.insert(at, rng.below(256) as u8);
            }
            3 => {
                let at = rng.below(data.len());
                data.remove(at);
            }
            4 => {
                // Splice a chunk from another seed.
                if !other.is_empty() {
                    let start = rng.below(other.len());
                    let len = (1 + rng.below(64)).min(other.len() - start);
                    let at = rng.below(data.len() + 1);
                    for (offset, byte) in other[start..start + len].iter().enumerate() {
                        data.insert(at + offset, *byte);
                    }
                }
            }
            5 => {
                // Inflate a count/length field.
                let at = rng.below(data.len());
                let len = (1 + rng.below(8)).min(data.len() - at);
                for byte in &mut data[at..at + len] {
                    *byte = 0xff;
                }
            }
            _ => {
                let at = rng.below(data.len());
                data[at] = rng.below(256) as u8;
            }
        }
        if data.len() > 1 << 20 {
            data.truncate(1 << 20);
        }
    }
    data
}

fn resign(bytes: &mut [u8]) {
    if bytes.len() > 32 {
        let len = bytes.len();
        let hash = blake3::hash(&bytes[..len - 32]);
        bytes[len - 32..].copy_from_slice(hash.as_bytes());
    }
}

/// One verifier-target iteration: mutate a compiled program's
/// instruction stream directly, then run the verifier through
/// `encode_checked`. Ok or diagnostic — never a panic.
fn fuzz_verifier(rng: &mut Rng, program: &Program) -> bool {
    let mut program = program.clone();
    if program.layers.is_empty() {
        return false;
    }
    let layer = rng.below(program.layers.len());
    let instrs = &mut program.layers[layer].instrs;
    if instrs.is_empty() {
        return false;
    }
    let at = rng.below(instrs.len());
    let reg = |rng: &mut Rng| rng.below(9000) as u16;
    instrs[at] = match rng.below(10) {
        0 => Instr::Move(reg(rng), reg(rng)),
        1 => Instr::Add(reg(rng), reg(rng), reg(rng)),
        2 => Instr::Jump(rng.below(200_000) as u32),
        3 => Instr::JumpIfFalse(reg(rng), rng.below(200_000) as u32),
        4 => Instr::CallBuiltin(
            reg(rng),
            rng.below(256) as u8,
            [reg(rng), reg(rng), reg(rng), reg(rng)],
            rng.below(8) as u8,
        ),
        5 => Instr::PaletteSample(reg(rng), rng.below(256) as u8, reg(rng)),
        6 => Instr::Member(reg(rng), reg(rng), rng.below(256) as u8),
        7 => Instr::Cmp(reg(rng), rng.below(256) as u8, reg(rng), reg(rng)),
        8 => Instr::StoreOutput(rng.below(256) as u8, reg(rng)),
        _ => Instr::LoadTime(reg(rng), rng.below(256) as u8),
    };
    if rng.below(4) == 0 {
        program.layers[layer].registers = rng.below(9000) as u16;
    }
    script::encode_checked(&program).is_ok()
}

/// Run the fuzzer for at most `iterations` total iterations
/// and at most `budget` wall time, whichever ends first.
/// Deterministic for a given seed when the budget does not cut
/// the run short.
pub fn run_fuzz(iterations: usize, budget: Duration, seed: u64) -> Result<FuzzReport> {
    let started = Instant::now();
    let mut rng = Rng(seed ^ 0x7072_6973_6d66_6f72);
    // Bytecode seeds: v4 + v3 encodings of compiled examples.
    let mut bytecode_seeds: Vec<Vec<u8>> = Vec::new();
    let mut programs: Vec<Program> = Vec::new();
    for source in SOURCE_SEEDS {
        if let Ok(program) = script::compile(source) {
            if let Ok(bytes) = script::encode_checked(&program) {
                bytecode_seeds.push(bytes);
            }
            if let Ok(bytes) = script::encode_v3_checked(&program) {
                bytecode_seeds.push(bytes);
            }
            programs.push(program);
        }
    }
    // Import sandbox (mutated entry + helper on disk).
    let sandbox = std::env::temp_dir().join(format!("prismforge-fuzz-{}", std::process::id()));
    let lib_dir = sandbox.join("lib");
    std::fs::create_dir_all(&lib_dir)?;
    let entry_path = sandbox.join("main.pf");
    let helper_path = lib_dir.join("helpers.pf");

    let mut report = FuzzReport::default();
    for iteration in 0..iterations {
        if iteration % 64 == 0 && started.elapsed() > budget {
            break;
        }
        if iteration % 250 == 0 {
            eprintln!("fuzz progress: {iteration}/{iterations}");
        }
        match iteration % 5 {
            0 => {
                report.lexer += 1;
                let seed = SOURCE_SEEDS[rng.below(SOURCE_SEEDS.len())];
                let other = SOURCE_SEEDS[rng.below(SOURCE_SEEDS.len())];
                let mutated = mutate(&mut rng, seed.as_bytes(), other.as_bytes());
                let text = String::from_utf8_lossy(&mutated);
                if script::token_dump(&text).is_ok() {
                    report.accepted += 1;
                }
            }
            1 => {
                report.parser += 1;
                let seed = SOURCE_SEEDS[rng.below(SOURCE_SEEDS.len())];
                let other = SOURCE_SEEDS[rng.below(SOURCE_SEEDS.len())];
                let mutated = mutate(&mut rng, seed.as_bytes(), other.as_bytes());
                let text = String::from_utf8_lossy(&mutated);
                if let Ok(mut program) = script::compile(&text) {
                    report.accepted += 1;
                    // Accepted programs must survive optimize +
                    // encode + decode; render tiny only when the
                    // program cannot be expensive (no sim/3D).
                    script::optimize(&mut program, 2);
                    if let Ok(bytes) = script::encode_checked(&program) {
                        let decoded =
                            script::decode(&bytes).expect("freshly encoded program must decode");
                        if decoded.simulation.is_none()
                            && decoded.particles.is_none()
                            && decoded.scene3d.is_none()
                        {
                            let _ = script::render_scaled(&decoded, 16, 9);
                        }
                    }
                }
            }
            2 => {
                report.decoder += 1;
                if bytecode_seeds.is_empty() {
                    continue;
                }
                let seed = &bytecode_seeds[rng.below(bytecode_seeds.len())];
                let other = &bytecode_seeds[rng.below(bytecode_seeds.len())];
                let mut mutated = mutate(&mut rng, seed, other);
                // Half the time, repair the checksum so mutations
                // reach the section/verifier logic instead of
                // dying at the checksum gate.
                if rng.below(2) == 0 {
                    resign(&mut mutated);
                }
                if let Ok(program) = script::decode(&mutated) {
                    report.accepted += 1;
                    // Anything accepted must re-encode and
                    // re-decode cleanly.
                    let bytes =
                        script::encode_checked(&program).expect("decoded program must re-encode");
                    script::decode(&bytes).expect("re-encoded program must decode");
                }
            }
            3 => {
                report.verifier += 1;
                if programs.is_empty() {
                    continue;
                }
                let program = &programs[rng.below(programs.len())];
                if fuzz_verifier(&mut rng, program) {
                    report.accepted += 1;
                }
            }
            _ => {
                report.imports += 1;
                let (entry, helper) = IMPORT_SEEDS[rng.below(IMPORT_SEEDS.len())];
                let mutated_entry = mutate(&mut rng, entry.as_bytes(), helper.as_bytes());
                let mutated_helper = mutate(&mut rng, helper.as_bytes(), entry.as_bytes());
                std::fs::write(
                    &entry_path,
                    String::from_utf8_lossy(&mutated_entry).as_bytes(),
                )?;
                std::fs::write(
                    &helper_path,
                    String::from_utf8_lossy(&mutated_helper).as_bytes(),
                )?;
                let overrides = std::collections::HashMap::new();
                if crate::compiler::modules::compile_file(&entry_path, &overrides, None).is_ok() {
                    report.accepted += 1;
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&sandbox);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzz_bounded_deterministic_no_panic() {
        let budget = Duration::from_secs(120);
        let first = run_fuzz(500, budget, 42).expect("fuzz run");
        assert_eq!(first.total(), 500, "every target executed: {first:?}");
        assert!(first.lexer > 0 && first.parser > 0 && first.decoder > 0);
        assert!(first.verifier > 0 && first.imports > 0);
        let second = run_fuzz(500, budget, 42).expect("fuzz rerun");
        assert_eq!(first, second, "same seed, same report");
    }
}
