# .pfc Bytecode Specification (format v4, v3 reader retained)

All integers little-endian. `prismforge compile` writes v4 by
default; `--format v3` writes the legacy format.
`prismforge convert old.pfc --to v4` migrates; converting to v3
fails clearly when the program uses features v3 cannot
represent (animation, time/frame/fps, builtin ids >= 67).
Decoding either format verifies checksum, limits and IR before
any execution or JIT compilation. A checksum detects
corruption; it is not a trust mechanism — verification is.

## v4 header (32 bytes)

| Field | Type | Meaning |
|---|---|---|
| magic | `PFBC` | |
| format version | u16 = 4 | |
| header length | u16 = 32 | |
| feature flags | u32 | bit0 animation, bit1 textures, bit2 render graph, bit3 geometry builtins; unknown bits rejected |
| target requirements | u32 | bit0 CPU register VM semantics; unknown bits rejected |
| compiler version | u32 | major<<16 \| minor<<8 \| patch |
| language version | u32 | major<<16 \| minor<<8 \| patch (3.0) |
| payload length | u64 | must equal file size - 32 header - 32 checksum |

Then the payload: sections of (u32 id, u32 length, bytes).
An id with the top bit set is optional and skipped when
unknown; any other unknown id, duplicate section, or length
past the payload is rejected. A 32-byte BLAKE3 checksum of
header+payload trails the file.

## v4 sections

| Id | Contents |
|---|---|
| 1 meta | u32 width/height, u64 seed, 3xf32 background, u32 name string idx, u32 export string idx (empty = none) |
| 2 constants | u32 count; per entry u8 tag (1 float f32, 2 color 3xf32; 3 int/4 bool/5 string reserved) |
| 3 strings | u32 count; per string u32 byte length + UTF-8 bytes |
| 4 palettes | u32 count; per palette u32 name idx, u32 stops, stops x 3xf32 |
| 5 params | u32 count; name/type/default idx, f32 min, f32 max (NaN = none), u8 public |
| 6 effects | u32 count; name idx, f32 value |
| 7 metadata | u32 count; key/value idx |
| 8 resources | u32 palette/texture/render-target counts (cross-checked), particles flag+spec, simulation flag+spec |
| 9 scene3d | u8 flag; camera, materials (name idx, colors, metallic/roughness/ior/transmission, u8 public, texture program), objects, lights |
| 10 layers | u32 count; name/blend idx, f32 opacity, u16 registers, u32 instruction count, instructions |
| 11 functions | u32 count; (name idx, module idx) — descriptive; functions are inlined |
| 12 modules | u32 count; module identifier idx |
| 13 debug | u32 count; per entry u16 layer (0xFFFF = material texture), u32 instr, u32 line, u32 col |
| 14 limits | u32 count; (u32 key, u32 value) explicit limits, never above hard caps |
| 15 animation | u8 flag (+ f32 fps, u32 frames), u32 export_sequence idx |
| 16 textures | u32 count; name/path/procedural idx, u8 color-space/filter/wrap, u32 width/height/pixel-count, RGBA f32 pixels (embedded) |
| 17 render targets | u32 count; name idx per target (absent in older v4 without a graph) |
| 18 pass info | u32 count = layers; per layer target idx (empty = normal layer), u32 depends count + idx, mask idx |
| 19 fields | u32 field count (max 16); per field name idx, u32 width, u32 height (0 = scale with render), u16 registers, u32 instruction count, instructions; then extended simulation: u32 height (0 = square), f32 diffusion_a, f32 diffusion_b, u32 seed_blobs |

Limit keys: 1 string bytes (1 MiB), 2 modules (256),
3 functions (4096), 4 instructions per stream (100000),
5 registers (8192), 6 array length (64), 7 textures (64),
8 simulation grid resolution (1024), 9 render targets (32),
10 layers (64). Other hard caps: strings 65536, constants
262144, palettes 64 x 64 stops, params 256, effects 64,
metadata 256, particles 2000000, simulation iterations 20000,
resolution 16384 per dimension and 2^28 pixels, source-map
entries 262144. Every count is validated against its cap and
the remaining section bytes before allocation.

## Instructions (stable opcode IDs, never reused)

1 ConstFloat r,u32 const-idx (v3: r,f32) · 2 ConstColor
r,u32 const-idx (v3: r,3xf32) · 3 LoadUv r · 4 LoadCenteredUv
r · 5 Move a,b · 6 Neg a,b · 7 Add · 8 Sub · 9 Mul · 10 Div ·
11 Mod (a,b,c) · 12 Member a,b,u8 lane (0..=3) · 13 reserved
(never assigned) · 14 CallBuiltin out,u8 builtin,u8 argc,
4xu16 args · 15 StoreColor r · 16 LoadSeed r · 17 Not a,b ·
18 Cmp a,u8 code (0..=5),b,c · 19 And · 20 Or · 21
PaletteSample a,u8 palette,b · 22 SampleField a,b · 23 Jump
u32 · 24 JumpIfFalse r,u32 · 25 StoreAlpha r · 26 StoreOutput
u8 kind (0 height, 1 roughness, 2 metallic),r · 27
LoadSurfacePos r · 28 LoadSurfaceNormal r · 29 LoadTime r,u8
kind (0 time, 1 frame, 2 fps, 3 aspect; v4 only) · 30 SampleTexture
r,u8 texture,uv,u8 kind (0 color, 1 vec4; v4 only) · 31
SampleTarget r,u8 target,uv,u8 kind (v4 only) · 32 Splat
pos,radius,amount (density-field splat streams only) · 33
SampleNamedField r,u8 field,uv.

Builtin indices are append-only (BUILTIN_SIGS in
src/script.rs); ids >= 67 are animation helpers (v4 feature
bit0), ids >= 75 geometry helpers (feature bit3), ids >= 85
(hash2/voronoi/cross/field_sample) plus salted noise calls and
density fields are feature bit4. Programs using bit4 features
cannot be exported as v3; the v3 exporter refuses them instead
of dropping data.

## Verifier (both formats)

Checksum and version; header/payload/section lengths;
feature/target compatibility (contents must not need an
undeclared feature); count caps before allocation; register
bounds; definite initialization (every reachable read written
on all CFG paths); jump targets within the stream; builtin
ids and argument counts against the signature table; member
lane and comparison codes; palette/resource references;
camera aperture/focus/samples and material ior/transmission
ranges; texture flag/program agreement; every layer stores a
color, every texture stores an output; surface outputs only
in material textures; source-map entries in range.

## v3 layout (legacy, read-only support + `--format v3`)

Header magic + u16 version 3, width/height/seed/background,
u16-length strings, u8 counts for palettes/params/effects/
metadata/materials/objects/lights/layers, particles and
simulation flags, scene3d, layers with instructions (inline
f32/color constants, no opcode 29, builtin ids < 67), BLAKE3
trailer. See git history for the original v3 document.
