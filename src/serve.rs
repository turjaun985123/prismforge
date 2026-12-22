//! Local web GUI: an offline gallery server on 127.0.0.1.
//! No external assets; previews render on demand in Rust.

use crate::catalog::{generator_infos, render_design};
use crate::engine::{Quality, RenderSettings};
use crate::export::{ImageFormat, encode_bytes};
use anyhow::Result;
use std::io::{Read, Write};
use std::net::TcpListener;

const PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8">
<title>PrismForge</title><style>
body{background:#101014;color:#eee;font-family:system-ui;margin:24px}
h1{font-weight:600} input,select{background:#1c1c22;color:#eee;border:1px solid #333;
border-radius:8px;padding:8px}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(280px,1fr));gap:16px;margin-top:16px}
.card{background:#17171d;border-radius:12px;overflow:hidden}
.card img{width:100%;display:block;aspect-ratio:16/9;object-fit:cover;background:#222}
.card div{padding:10px 12px}.card small{color:#999}
</style></head><body>
<h1>PrismForge — 100 procedural designs</h1>
<input id="q" placeholder="Search designs..." size="32">
<select id="cat"><option value="">all categories</option></select>
<label>seed <input id="seed" type="number" value="82931" style="width:90px"></label>
<button id="go">Re-render</button>
<div class="grid" id="grid"></div>
<script>
let designs=[];
async function load(){
  designs=await (await fetch('/api/designs')).json();
  const cats=[...new Set(designs.map(d=>d.category))];
  for(const c of cats){const o=document.createElement('option');o.value=c;o.textContent=c;cat.appendChild(o);}
  draw();
}
function draw(){
  const q=document.getElementById('q').value.toLowerCase();
  const c=document.getElementById('cat').value;
  const seed=document.getElementById('seed').value;
  grid.innerHTML='';
  for(const d of designs){
    if(c&&d.category!==c)continue;
    if(q&&!(d.id+d.name+d.category).toLowerCase().includes(q))continue;
    const el=document.createElement('div');el.className='card';
    el.innerHTML=`<img loading="lazy" src="/preview/${d.id}?w=480&seed=${seed}">
      <div>${d.name}<br><small>${d.id} · ${d.category} · ${d.palette}</small></div>`;
    grid.appendChild(el);
  }
}
q.oninput=draw;cat.onchange=draw;go.onclick=draw;
load();
</script></body></html>"#;

const STUDIO_PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8">
<title>PrismForge Studio</title><style>
body{background:#101014;color:#eee;font-family:system-ui;margin:20px}
h1{font-weight:600} textarea{width:100%;height:340px;background:#17171d;color:#d6f5d6;
border:1px solid #333;border-radius:10px;padding:12px;font-family:ui-monospace,monospace}
button,select{background:#23232c;color:#eee;border:1px solid #444;border-radius:8px;padding:8px 14px}
.layout{display:grid;grid-template-columns:1fr 1fr;gap:18px}
img{width:100%;border-radius:10px;background:#222}
#diag{white-space:pre-wrap;color:#ff9c9c;font-family:ui-monospace,monospace}
label{display:block;margin:6px 0}
</style></head><body>
<h1>PrismForge Studio — PrismScript</h1>
<p><select id="examples"></select> <button id="run">Compile &amp; Render</button>
<select id="backend"><option value="cpu">CPU</option><option value="gpu">GPU</option><option value="jit">JIT</option><option value="auto">Auto</option></select>
<button id="opt">Optimize report</button> <span id="timings"></span></p><p>
<label>frame <input id="frame" type="range" min="0" max="119" step="1" value="0">
<span id="frame-value">0</span></label></p>
<div class="layout">
<div><textarea id="code" spellcheck="false"></textarea>
<div id="params"></div><div id="diag"></div></div>
<div><img id="preview" alt="preview"><pre id="optout"></pre></div>
</div>
<script>
const code=document.getElementById('code'), diag=document.getElementById('diag'),
preview=document.getElementById('preview'), paramsEl=document.getElementById('params');
let paramValues={};
async function loadExamples(){
  const list=await (await fetch('/api/examples')).json();
  const sel=document.getElementById('examples');
  for(const name of list){const o=document.createElement('option');o.value=name;o.textContent=name;sel.appendChild(o);}
  sel.onchange=async()=>{code.value=await (await fetch('/api/example/'+sel.value)).text();refreshParams();render();};
  code.value=await (await fetch('/api/example/first')).text();
  refreshParams();render();
}
async function refreshParams(){
  const res=await fetch('/api/params',{method:'POST',body:code.value});
  const data=await res.json();
  paramsEl.innerHTML='';paramValues={};
  for(const p of (data.parameters||[])){
    if(p.type!=='float')continue;
    const label=document.createElement('label');
    const min=p.min??0,max=p.max??10,val=parseFloat(p.default)||0;
    label.textContent=p.name+' ';
    const slider=document.createElement('input');
    slider.type='range';slider.min=min;slider.max=max;slider.step=(max-min)/100;slider.value=val;
    paramValues[p.name]=val;
    slider.oninput=()=>{paramValues[p.name]=slider.value;render();};
    label.appendChild(slider);paramsEl.appendChild(label);
  }
}
async function render(){
  const frame=document.getElementById('frame').value;
  document.getElementById('frame-value').textContent=frame;
  const backend=document.getElementById('backend').value;
  const query=Object.entries(paramValues).map(([k,v])=>k+'='+encodeURIComponent(v))
    .concat(['frame='+frame,'backend='+backend]).join('&');
  const res=await fetch('/api/run'+(query?'?'+query:''),{method:'POST',body:code.value});
  if(res.ok){diag.textContent='';preview.src=URL.createObjectURL(await res.blob());
    document.getElementById('timings').textContent=
      backend+' compile '+res.headers.get('x-prismforge-compile-ms')+' ms, render '+
      res.headers.get('x-prismforge-render-ms')+' ms';}
  else{const data=await res.json();diag.textContent=(data.error||'compile error')+' (last-good preview kept)';}
}
document.getElementById('run').onclick=()=>{refreshParams();render();};
document.getElementById('backend').onchange=()=>render();
document.getElementById('opt').onclick=async()=>{
  const res=await fetch('/api/optimize-report',{method:'POST',body:code.value});
  document.getElementById('optout').textContent=await res.text();
};
document.getElementById('frame').oninput=()=>render();
loadExamples();
</script></body></html>"#;

const STUDIO_EXAMPLES: &[(&str, &str)] = &[
    ("first", include_str!("../examples/first.pf")),
    ("warp", include_str!("../examples/warp.pf")),
    ("nebula", include_str!("../examples/nebula.pf")),
    ("aurora", include_str!("../examples/aurora.pf")),
    ("liquid", include_str!("../examples/liquid.pf")),
    ("studio-gold", include_str!("../examples/studio-gold.pf")),
    ("animation", include_str!("../examples/animation.pf")),
];

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn designs_json() -> String {
    let items: Vec<String> = generator_infos()
        .iter()
        .map(|i| {
            format!(
                "{{\"id\":\"{}\",\"name\":\"{}\",\"category\":\"{}\",\"palette\":\"{}\"}}",
                i.id, i.name, i.category, i.default_palette
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key { Some(v.to_string()) } else { None }
    })
}

fn respond(stream: &mut std::net::TcpStream, status: &str, content_type: &str, body: &[u8]) {
    respond_headers(stream, status, content_type, body, "")
}

fn respond_headers(
    stream: &mut std::net::TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &str,
) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn render_studio_backend(
    program: &crate::script::Program,
    backend: &str,
    frame: u32,
) -> Result<crate::engine::Framebuffer> {
    match backend {
        "cpu" => Ok(crate::script::render_scaled_frame(program, 960, 540, frame)),
        "gpu" => {
            #[cfg(feature = "gpu")]
            {
                crate::gpu::render_script_gpu_frame(program, frame)
            }
            #[cfg(not(feature = "gpu"))]
            {
                anyhow::bail!("GPU support not compiled in; rebuild with --features gpu")
            }
        }
        "jit" => {
            #[cfg(feature = "jit")]
            {
                crate::jit::render_jit_frame(program, frame)
            }
            #[cfg(not(feature = "jit"))]
            {
                anyhow::bail!("JIT support not compiled in; rebuild with --features jit")
            }
        }
        "auto" => {
            #[cfg(feature = "gpu")]
            {
                match crate::gpu::render_script_gpu_frame(program, frame) {
                    Ok(fb) => Ok(fb),
                    Err(_) => Ok(crate::script::render_scaled_frame(program, 960, 540, frame)),
                }
            }
            #[cfg(not(feature = "gpu"))]
            {
                Ok(crate::script::render_scaled_frame(program, 960, 540, frame))
            }
        }
        other => anyhow::bail!("unknown backend '{other}' (cpu|gpu|jit|auto)"),
    }
}

fn handle(mut stream: std::net::TcpStream) {
    let mut buf = vec![0u8; 65536];
    let mut n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    // Read the full body when Content-Length exceeds the first chunk.
    let header_text = String::from_utf8_lossy(&buf[..n]).into_owned();
    if let Some(length) = header_text.lines().find_map(|line| {
        line.to_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    }) {
        let header_end = header_text.find("\r\n\r\n").map_or(n, |pos| pos + 4);
        while n - header_end.min(n) < length && n < buf.len() {
            match stream.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(read) => n += read,
                Err(_) => break,
            }
        }
    }
    let request = String::from_utf8_lossy(&buf[..n]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string();
    let (route, query) = match path.split_once('?') {
        Some((r, q)) => (r.to_string(), q.to_string()),
        None => (path.clone(), String::new()),
    };
    let method = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or("GET")
        .to_string();
    let body = request
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    if route == "/studio" {
        respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            STUDIO_PAGE.as_bytes(),
        );
    } else if route == "/api/examples" {
        let names: Vec<String> = STUDIO_EXAMPLES
            .iter()
            .map(|(name, _)| format!("\"{name}\""))
            .collect();
        respond(
            &mut stream,
            "200 OK",
            "application/json",
            format!("[{}]", names.join(",")).as_bytes(),
        );
    } else if let Some(name) = route.strip_prefix("/api/example/") {
        match STUDIO_EXAMPLES.iter().find(|(n, _)| n == &name) {
            Some((_, source)) => respond(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                source.as_bytes(),
            ),
            None => respond(
                &mut stream,
                "404 Not Found",
                "text/plain",
                b"unknown example",
            ),
        }
    } else if route == "/api/params" && method == "POST" {
        match crate::script::compile(&body) {
            Ok(program) => respond(
                &mut stream,
                "200 OK",
                "application/json",
                crate::script::params_json(&program).as_bytes(),
            ),
            Err(error) => respond(
                &mut stream,
                "200 OK",
                "application/json",
                format!(
                    "{{\"parameters\": [], \"error\": \"{}\"}}",
                    json_escape(&error.to_string())
                )
                .as_bytes(),
            ),
        }
    } else if route == "/api/optimize-report" && method == "POST" {
        match crate::script::compile(&body) {
            Ok(mut program) => {
                let report = crate::script::optimize_with_report(&mut program, 2);
                respond(
                    &mut stream,
                    "200 OK",
                    "text/plain; charset=utf-8",
                    report.to_text().as_bytes(),
                );
            }
            Err(error) => respond(
                &mut stream,
                "422 Unprocessable Entity",
                "application/json",
                format!("{{\"error\": \"{}\"}}", json_escape(&error.to_string())).as_bytes(),
            ),
        }
    } else if route == "/api/run" && method == "POST" {
        let mut overrides = std::collections::HashMap::new();
        let mut frame = 0u32;
        let mut backend = "cpu".to_string();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            if let Some((key, value)) = pair.split_once('=') {
                if key == "frame" {
                    frame = value.parse().unwrap_or(0);
                } else if key == "backend" {
                    backend = value.to_string();
                } else {
                    overrides.insert(key.to_string(), value.to_string());
                }
            }
        }
        let compile_started = std::time::Instant::now();
        match crate::script::compile_with(&body, &overrides) {
            Ok(program) => {
                let compile_ms = compile_started.elapsed().as_secs_f64() * 1000.0;
                let render_started = std::time::Instant::now();
                // Backend selector with honest availability:
                // gpu/jit error explicitly when not compiled in
                // or when the program exceeds the backend subset
                // (textures/render graph); the page keeps the
                // last-good preview on any error.
                let rendered = render_studio_backend(&program, &backend, frame);
                let render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
                match rendered.and_then(|fb| encode_bytes(&fb, ImageFormat::Png, 95)) {
                    Ok(bytes) => respond_headers(
                        &mut stream,
                        "200 OK",
                        "image/png",
                        &bytes,
                        &format!(
                            "X-PrismForge-Compile-Ms: {compile_ms:.1}\r\nX-PrismForge-Render-Ms: {render_ms:.1}\r\n"
                        ),
                    ),
                    Err(error) => respond(
                        &mut stream,
                        "422 Unprocessable Entity",
                        "application/json",
                        format!("{{\"error\": \"{}\"}}", json_escape(&error.to_string()))
                            .as_bytes(),
                    ),
                }
            }
            Err(error) => respond(
                &mut stream,
                "422 Unprocessable Entity",
                "application/json",
                format!("{{\"error\": \"{}\"}}", json_escape(&error.to_string())).as_bytes(),
            ),
        }
    } else if route == "/" {
        respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            PAGE.as_bytes(),
        );
    } else if route == "/api/designs" {
        respond(
            &mut stream,
            "200 OK",
            "application/json",
            designs_json().as_bytes(),
        );
    } else if let Some(id) = route.strip_prefix("/preview/") {
        let width: u32 = query_param(&query, "w")
            .and_then(|v| v.parse().ok())
            .unwrap_or(640)
            .clamp(160, 1920);
        let seed: u64 = query_param(&query, "seed")
            .and_then(|v| v.parse().ok())
            .unwrap_or(82_931);
        let palette = query_param(&query, "palette").unwrap_or_default();
        let settings = RenderSettings {
            width,
            height: width * 9 / 16,
            seed,
            quality: Quality::Standard,
            samples: Quality::Standard.samples(),
            palette,
            ..RenderSettings::default()
        };
        match render_design(id, settings)
            .and_then(|(fb, _)| encode_bytes(&fb, ImageFormat::Jpeg, 88))
        {
            Ok(bytes) => respond(&mut stream, "200 OK", "image/jpeg", &bytes),
            Err(e) => respond(
                &mut stream,
                "404 Not Found",
                "text/plain",
                format!("{e}").as_bytes(),
            ),
        }
    } else {
        respond(&mut stream, "404 Not Found", "text/plain", b"not found");
    }
}

pub fn serve(port: u16) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!("PrismForge GUI at http://127.0.0.1:{port}  (Ctrl+C to stop)");
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                std::thread::spawn(move || handle(stream));
            }
            Err(e) => eprintln!("connection error: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designs_json_lists_all() {
        let json = designs_json();
        assert!(json.starts_with('['));
        assert!(json.contains("obsidian-gold"));
        assert_eq!(json.matches("\"id\"").count(), 100);
    }

    #[test]
    fn query_params_parse() {
        assert_eq!(query_param("w=480&seed=7", "seed").as_deref(), Some("7"));
        assert_eq!(query_param("w=480", "seed"), None);
    }
}
