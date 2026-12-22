# .pfc Bytecode Specification (format v3)

All integers little-endian. Layout:

| Section | Contents |
|---|---|
| Header | magic `PFBC`, u16 format version (=3), u32 width, u32 height, u64 seed, 3xf32 background |
| Strings | u16 length + UTF-8 bytes (scene name, export path) |
| Palettes | u8 count; per palette: name, u8 stops, stops x 3xf32 |
| Params | u8 count; name, type, default text, f32 min, f32 max (NaN = none) |
| Effects | u8 count; name, f32 value |
| Metadata | u8 count; key, value |
| Particles | u8 flag; count, seed, steps, size/opacity/flow, color |
| Simulation | u8 flag; resolution, iterations, seed, feed, kill |
| Scene3D | u8 flag; camera pos/target, focal/env intensity/aperture/focus_distance f32, u32 samples, env color, materials (base/emissive, metallic/roughness/ior/transmission, u8 texture flag + u16 registers + u8 flags (bit0 height, bit1 albedo) + u32 count + instructions), objects, lights |
| Layers | u8 count; name, blend, f32 opacity, u16 registers, u32 instruction count, instructions |
| Trailer | 32-byte BLAKE3 checksum of all preceding bytes |

## Instructions (opcode: operands)
1 ConstFloat r,f32 · 2 ConstColor r,3xf32 · 3 LoadUv r ·
4 LoadCenteredUv r · 5 Move a,b · 6 Neg a,b · 7 Add · 8 Sub ·
9 Mul · 10 Div · 11 Mod (a,b,c) · 12 Member a,b,u8 index ·
14 CallBuiltin out,u8 builtin,u8 argc,4xu16 args · 15 StoreColor r ·
16 LoadSeed r · 17 Not a,b · 18 Cmp a,u8 code,b,c · 19 And · 20 Or ·
21 PaletteSample a,u8 palette,b · 22 SampleField a,b ·
23 Jump u32 · 24 JumpIfFalse r,u32 · 25 StoreAlpha r ·
26 StoreOutput u8 kind (0 height, 1 roughness, 2 metallic),r ·
27 LoadSurfacePos r · 28 LoadSurfaceNormal r

Builtin indices are append-only (see BUILTINS in src/script.rs).
The verifier checks checksum, version, resolution/register/
instruction limits, register and jump bounds, palette and builtin
indices, camera aperture/focus/samples and material
ior/transmission ranges, texture flag/program agreement, that
every layer stores a color, every texture stores an output, and
surface outputs appear only in material textures. A checksum detects
corruption; it is not a trust mechanism — verification is.
