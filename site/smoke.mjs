// CI smoke test: instantiate the playground WASM in Node, render a
// known program, assert non-uniform pixels, and check diagnostics.
import { readFileSync } from "node:fs";

const bytes = readFileSync(process.argv[2]);
const module = new WebAssembly.Module(bytes);
console.log("wasm imports:", WebAssembly.Module.imports(module).map(i => i.module + "." + i.name).join(", ") || "none");
const imports = {};
for (const entry of WebAssembly.Module.imports(module)) {
  imports[entry.module] = imports[entry.module] || {};
  if (entry.kind === "function") imports[entry.module][entry.name] = () => 0;
  else if (entry.kind === "global") imports[entry.module][entry.name] = new WebAssembly.Global({ value: "i32" }, 0);
  else if (entry.kind === "memory") imports[entry.module][entry.name] = new WebAssembly.Memory({ initial: 1 });
  else if (entry.kind === "table") imports[entry.module][entry.name] = new WebAssembly.Table({ initial: 1, element: "anyfunc" });
}
const { instance } = await WebAssembly.instantiate(bytes, imports);
const wasm = instance.exports;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function writeString(text) {
  const data = encoder.encode(text);
  const ptr = wasm.pf_alloc(data.length || 1);
  new Uint8Array(wasm.memory.buffer, ptr, data.length).set(data);
  return [ptr, data.length];
}
function readString(ptrFn, lenFn) {
  const len = lenFn();
  return len ? decoder.decode(new Uint8Array(wasm.memory.buffer, ptrFn(), len)) : "";
}
function render(source, params, width, height) {
  const [srcPtr, srcLen] = writeString(source);
  const [parPtr, parLen] = writeString(params);
  const status = wasm.pf_render(srcPtr, srcLen, parPtr, parLen, width, height);
  wasm.pf_dealloc(srcPtr, srcLen || 1);
  wasm.pf_dealloc(parPtr, parLen || 1);
  return status;
}

const program = `param density: float = 0.75 range(0.0, 1.0);
scene "Nebula" {
    resolution 1280 x 720;
    seed 4242;
    background #03040F;
    palette cosmic { #03040F, #2A1A5E, #7A3FA0, #FF9E7A, #FFF3E0 }
    layer clouds {
        let q = domain_warp(centered_uv * 1.8, 2.2);
        let n = fbm(q * 2.4, octaves: 7);
        color = gradient(cosmic, clamp(n * density + 0.18, 0.0, 1.0));
    }
    export "nebula.png";
}`;

let status = render(program, "density=0.9", 320, 180);
if (status !== 0) {
  console.error("render failed:", readString(wasm.pf_message_ptr, wasm.pf_message_len));
  process.exit(1);
}
const len = wasm.pf_pixels_len();
if (len !== 320 * 180 * 4) {
  console.error(`unexpected pixel buffer length ${len}`);
  process.exit(1);
}
const pixels = new Uint8Array(wasm.memory.buffer, wasm.pf_pixels_ptr(), len);
const distinct = new Set();
for (let i = 0; i < len; i += 4 * 97) distinct.add(pixels[i] * 65536 + pixels[i + 1] * 256 + pixels[i + 2]);
if (distinct.size < 20) {
  console.error(`image looks uniform: ${distinct.size} distinct sampled colors`);
  process.exit(1);
}
const params = JSON.parse(readString(wasm.pf_params_ptr, wasm.pf_params_len));
if (!params.parameters?.some((p) => p.name === "density")) {
  console.error("param reflection missing density:", JSON.stringify(params));
  process.exit(1);
}

status = render('scene "Broken" { layer main { color = nope; } }', "", 64, 64);
if (status === 0) {
  console.error("broken program unexpectedly succeeded");
  process.exit(1);
}
const diagnostic = readString(wasm.pf_message_ptr, wasm.pf_message_len);
if (!diagnostic.includes("nope")) {
  console.error("diagnostic does not mention the bad identifier:", diagnostic);
  process.exit(1);
}
console.log(`wasm smoke ok: ${distinct.size} distinct sampled colors, params reflected, diagnostics work`);
