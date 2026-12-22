// PrismForge live playground: the real PrismScript compiler + VM,
// compiled to WebAssembly (hand-written glue, no wasm-bindgen).
let wasm = null;
let memory = null;
const encoder = new TextEncoder();
const decoder = new TextDecoder();


// Some transitive deps declare wasm-bindgen imports on wasm32 even
// though the playground never calls them; stub every declared import.
function stubImports(bytes) {
  const module = new WebAssembly.Module(bytes);
  const imports = {};
  for (const entry of WebAssembly.Module.imports(module)) {
    imports[entry.module] = imports[entry.module] || {};
    if (entry.kind === "function") imports[entry.module][entry.name] = () => 0;
    else if (entry.kind === "global") imports[entry.module][entry.name] = new WebAssembly.Global({ value: "i32" }, 0);
    else if (entry.kind === "memory") imports[entry.module][entry.name] = new WebAssembly.Memory({ initial: 1 });
    else if (entry.kind === "table") imports[entry.module][entry.name] = new WebAssembly.Table({ initial: 1, element: "anyfunc" });
  }
  return imports;
}

async function loadWasm() {
  const response = await fetch("prismforge.wasm");
  if (!response.ok) throw new Error("failed to load prismforge.wasm: " + response.status);
  const bytes = await response.arrayBuffer();
  const { instance } = await WebAssembly.instantiate(bytes, stubImports(bytes));
  wasm = instance.exports;
  memory = wasm.memory;
}

function writeString(text) {
  const bytes = encoder.encode(text);
  const ptr = wasm.pf_alloc(bytes.length || 1);
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}

function readString(ptrFn, lenFn) {
  const len = lenFn();
  if (len === 0) return "";
  return decoder.decode(new Uint8Array(memory.buffer, ptrFn(), len));
}

// Render PrismScript source; returns {pixels, params} or {error}.
function renderSource(source, paramsText, width, height, frame = 0) {
  const [srcPtr, srcLen] = writeString(source);
  const [parPtr, parLen] = writeString(paramsText);
  const status = wasm.pf_render_frame
    ? wasm.pf_render_frame(srcPtr, srcLen, parPtr, parLen, width, height, frame)
    : wasm.pf_render(srcPtr, srcLen, parPtr, parLen, width, height);
  wasm.pf_dealloc(srcPtr, srcLen || 1);
  wasm.pf_dealloc(parPtr, parLen || 1);
  if (status !== 0) {
    return { error: readString(wasm.pf_message_ptr, wasm.pf_message_len) };
  }
  const len = wasm.pf_pixels_len();
  const pixels = new Uint8ClampedArray(
    new Uint8Array(memory.buffer, wasm.pf_pixels_ptr(), len)
  );
  let params = [];
  try {
    params = JSON.parse(readString(wasm.pf_params_ptr, wasm.pf_params_len)).parameters || [];
  } catch (e) { /* params are optional */ }
  return { pixels, params };
}

const PRESETS = {
  nebula: `param density: float = 0.75 range(0.0, 1.0);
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
    layer stars {
        blend screen;
        let cell = vec2(floor(uv.x * 420.0), floor(uv.y * 240.0));
        let star = step(0.998, random(cell, seed));
        color = rgb(star, star, star * 0.9);
    }
    effects { bloom(0.35); vignette(0.2); }
    export "nebula.png";
}`,
  marble: `param strength: float = 1.6 range(0.0, 4.0);
fn marble(p: vec2) -> float {
    let q = domain_warp(p, strength);
    let n = fbm(q * 2.0, octaves: 6);
    return exp(-abs(sin(p.x * 3.0 + n * 14.0)) * 5.0);
}
scene "Warped Marble" {
    resolution 1280 x 720;
    seed 777;
    background #0A0603;
    palette gold { #160D03, #8A5A1E, #FFCE62, #FFF3D6 }
    layer veins {
        color = gradient(gold, marble(centered_uv * 2.0));
    }
    effects { vignette(0.25); }
    export "warp.png";
}`,
  energy: `scene "Energy Waves" {
    resolution 1280 x 720;
    seed 5041;
    layer energy {
        let p = centered_uv;
        let wave = sin(p.x * 8.0 + p.y * 4.0) + cos(p.y * 10.0);
        let intensity = exp(-abs(wave) * 4.0);
        color = mix(#010617, #00DAFF, intensity);
    }
    export "energy.png";
}`,
  rings: `scene "Glow Rings" {
    resolution 1280 x 720;
    layer rings {
        let d = length(centered_uv);
        let ring = exp(-abs(d - 0.45) * 18.0) + exp(-abs(d - 0.25) * 22.0);
        let t = clamp(ring, 0.0, 1.0);
        color = mix(#050510, #FF77CC, t);
    }
    export "rings.png";
}`,
  sunset: `scene "Sunset" {
    resolution 1280 x 720;
    seed 12345;
    layer sky {
        let sun = exp(-length(centered_uv - vec2(0.35, -0.1)) * 3.0);
        color = mix(#32185A, #FFAE65, uv.y) + #FFD98A * sun;
    }
    export "sunset.jpg";
}`,
  first: `scene "First Image" {
    resolution 1280 x 720;
    layer main {
        let p = uv * 12.0;
        let wave = sin(p.x) + cos(p.y);
        let t = wave * 0.25 + 0.5;
        color = mix(#041122, #00DDEE, t);
    }
    export "first.png";
}`,
};

async function initPlayground() {
  const editor = document.getElementById("editor");
  const canvas = document.getElementById("preview");
  const diagnostics = document.getElementById("diagnostics");
  const status = document.getElementById("status");
  const presetSelect = document.getElementById("preset");
  const resolutionSelect = document.getElementById("resolution");
  const paramsBox = document.getElementById("params");
  const frameSlider = document.getElementById("frame");
  const frameValue = document.getElementById("frame-value");
  const paramValues = {};
  let currentParams = [];

  // Prefill from the guide: playground.html#code=<base64url source>
  // or #preset=<name>. Code travels in the hash; nothing uploads.
  function sourceFromHash() {
    const hash = new URLSearchParams(location.hash.slice(1));
    const code = hash.get("code");
    if (code) {
      try {
        const bin = atob(code.replaceAll("-", "+").replaceAll("_", "/"));
        const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
        return new TextDecoder().decode(bytes);
      } catch (e) { /* fall through to preset */ }
    }
    const preset = hash.get("preset");
    if (preset && PRESETS[preset]) return PRESETS[preset];
    return null;
  }
  editor.value = sourceFromHash() || PRESETS.nebula;
  status.textContent = "Loading WebAssembly compiler...";
  try {
    await loadWasm();
  } catch (e) {
    status.textContent = "Failed to load compiler: " + e.message;
    return;
  }

  function paramsText() {
    return Object.entries(paramValues).map(([k, v]) => `${k}=${v}`).join("\n");
  }

  function buildSliders(params) {
    const signature = params.map((p) => p.name).join(",");
    if (signature === buildSliders.signature) return;
    buildSliders.signature = signature;
    paramsBox.innerHTML = "";
    for (const p of params) {
      if (p.type !== "float" && p.type !== "int") continue;
      const min = p.min ?? 0;
      const max = p.max ?? 1;
      const value = parseFloat(p.default) || 0;
      if (!(p.name in paramValues)) paramValues[p.name] = value;
      const row = document.createElement("div");
      row.className = "param";
      const label = document.createElement("label");
      label.textContent = p.name;
      const slider = document.createElement("input");
      slider.type = "range";
      slider.min = min;
      slider.max = max;
      slider.step = (max - min) / 200 || 0.01;
      slider.value = paramValues[p.name];
      const readout = document.createElement("span");
      readout.textContent = Number(paramValues[p.name]).toFixed(2);
      slider.addEventListener("input", () => {
        paramValues[p.name] = parseFloat(slider.value);
        readout.textContent = Number(slider.value).toFixed(2);
        run();
      });
      row.append(label, slider, readout);
      paramsBox.appendChild(row);
    }
  }

  function run() {
    const [width, height] = resolutionSelect.value.split("x").map(Number);
    const started = performance.now();
    const frame = frameSlider ? Number(frameSlider.value) : 0;
    if (frameValue) frameValue.textContent = String(frame);
    const result = renderSource(editor.value, paramsText(), width, height, frame);
    if (result.error) {
      diagnostics.textContent = result.error;
      status.textContent = "Compile error";
      return;
    }
    diagnostics.textContent = "";
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    ctx.putImageData(new ImageData(result.pixels, width, height), 0, 0);
    currentParams = result.params;
    buildSliders(result.params);
    status.textContent =
      `Rendered ${width}x${height} in ${(performance.now() - started).toFixed(0)} ms ` +
      "with the real PrismScript compiler (WASM)";
  }

  let timer = null;
  editor.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(run, 350);
  });
  // Generator examples ship as presets.json (generated in CI from
  // examples/generators/); loading is best-effort so the built-in
  // lesson presets always work.
  fetch("presets.json")
    .then((r) => (r.ok ? r.json() : []))
    .then((presets) => {
      for (const preset of presets) {
        PRESETS[`gen:${preset.id}`] = preset.source;
        const option = document.createElement("option");
        option.value = `gen:${preset.id}`;
        option.textContent = `${preset.name} (${preset.category})`;
        presetSelect.appendChild(option);
      }
    })
    .catch(() => {});
  presetSelect.addEventListener("change", () => {
    editor.value = PRESETS[presetSelect.value];
    for (const key of Object.keys(paramValues)) delete paramValues[key];
    buildSliders.signature = null;
    run();
  });
  resolutionSelect.addEventListener("change", run);
  if (frameSlider) frameSlider.addEventListener("input", run);
  document.getElementById("run").addEventListener("click", run);
  document.getElementById("download").addEventListener("click", () => {
    const link = document.createElement("a");
    link.download = "prismforge-playground.png";
    link.href = canvas.toDataURL("image/png");
    link.click();
  });
  run();
}

// Hero art on the landing page: rendered live by the same compiler.
async function initHero() {
  const canvas = document.getElementById("hero-art");
  if (!canvas) return;
  try {
    await loadWasm();
    const result = renderSource(PRESETS.nebula, "", 960, 540);
    if (!result.error) {
      canvas.width = 960;
      canvas.height = 540;
      canvas.getContext("2d").putImageData(
        new ImageData(result.pixels, 960, 540), 0, 0);
    }
  } catch (e) { /* hero is decorative; CSS gradient remains */ }
}

if (document.getElementById("editor")) initPlayground();
else initHero();
