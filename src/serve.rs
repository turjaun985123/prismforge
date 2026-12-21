//! Local web GUI: an offline gallery server on 127.0.0.1.
//! No external assets; previews render on demand in Rust.

use crate::engine::{Quality, RenderSettings, generator_infos, render_design};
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
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn handle(mut stream: std::net::TcpStream) {
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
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
    if route == "/" {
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
