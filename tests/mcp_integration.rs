//! MCP protocol integration tests: spawn the real `prismforge mcp`
//! binary and drive it over stdio JSON-RPC and loopback HTTP,
//! exactly like an MCP client would. Renders stay tiny; the point
//! is protocol + live document control, not image quality.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

struct McpProcess {
    child: Child,
    stdin: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
}

impl McpProcess {
    fn spawn_stdio(cwd: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prismforge"))
            .arg("mcp")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn prismforge mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").expect("write rpc");
        self.stdin.flush().expect("flush rpc");
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params,
        }));
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(120))
            .expect("mcp response within 120s");
        let response: Value = serde_json::from_str(&line).expect("json-rpc response");
        assert_eq!(response["id"], id, "response id: {response}");
        response
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert!(
            response.get("error").is_none(),
            "tools/call {name} protocol error: {response}"
        );
        response["result"].clone()
    }
}

impl Drop for McpProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn base64_decode(data: &str) -> Vec<u8> {
    let value = |byte: u8| -> u32 {
        match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    };
    let bytes: Vec<u8> = data.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut acc = 0u32;
        let mut padding = 0;
        for (index, byte) in chunk.iter().enumerate() {
            if *byte == b'=' {
                padding += 1;
            } else {
                acc |= value(*byte) << (18 - 6 * index);
            }
        }
        out.push((acc >> 16) as u8);
        if padding < 2 {
            out.push((acc >> 8) as u8);
        }
        if padding < 1 {
            out.push(acc as u8);
        }
    }
    out
}

const SCENE: &str = "param glow: float = 1.0 range(0.0, 3.0);\n\
scene \"MCP Test\" {\n\
    resolution 320 x 180;\n\
    seed 42;\n\
    background #0B1026;\n\
    animation { fps 12; frames 3; }\n\
    palette p { #0B1026, #00DDEE, #FFCE62 }\n\
    layer main {\n\
        let n = fbm(centered_uv * 2.0 + vec2(time, 0.0), octaves: 4);\n\
        color = gradient(p, clamp(n * glow, 0.0, 1.0));\n\
    }\n\
}\n";

#[test]
fn stdio_protocol_end_to_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut mcp = McpProcess::spawn_stdio(dir.path());

    let init = mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "integration-test", "version": "0" },
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "prismforge-mcp");
    mcp.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));

    let tools = mcp.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.len() >= 28, "tool count: {names:?}");
    for expected in [
        "ide_status",
        "open_example",
        "get_source",
        "set_source",
        "apply_patch",
        "render_preview",
        "get_diagnostics",
        "export_image",
        "export_sequence",
        "set_param",
        "list_params",
        "screenshot_ide",
    ] {
        assert!(names.contains(&expected), "missing {expected}");
    }
    assert_eq!(
        mcp.request("prompts/list", json!({}))["result"]["prompts"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );

    let opened = mcp.call("open_example", json!({ "name": "warp" }));
    assert_eq!(opened["isError"], false, "{opened}");
    let source = mcp.call("get_source", json!({}));
    assert!(
        source["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("Warped Marble")),
        "{source}"
    );

    // Replace with our scene, break it, read diagnostics, fix it.
    let set = mcp.call("set_source", json!({ "source": SCENE }));
    assert_eq!(set["isError"], false, "{set}");
    assert_eq!(
        set["structuredContent"]["diagnostics"]["errors"], 0,
        "{set}"
    );
    let broken = mcp.call(
        "apply_patch",
        json!({ "find": "gradient(p,", "replace": "gradient(missing_palette," }),
    );
    assert_eq!(broken["isError"], false, "{broken}");
    let diagnostics = mcp.call("get_diagnostics", json!({}));
    assert!(
        diagnostics["structuredContent"]["errors"]
            .as_u64()
            .unwrap_or(0)
            >= 1,
        "{diagnostics}"
    );
    let fixed = mcp.call(
        "apply_patch",
        json!({ "find": "gradient(missing_palette,", "replace": "gradient(p," }),
    );
    assert_eq!(
        fixed["structuredContent"]["diagnostics"]["errors"], 0,
        "{fixed}"
    );

    let params = mcp.call("list_params", json!({}));
    assert!(
        params["structuredContent"]["params"]
            .as_array()
            .is_some_and(|list| list.iter().any(|p| p["name"] == "glow")),
        "{params}"
    );
    let set_param = mcp.call("set_param", json!({ "name": "glow", "value": 1.8 }));
    assert_eq!(set_param["isError"], false, "{set_param}");

    // Preview: real PNG image content, exact size, non-uniform.
    let preview = mcp.call("render_preview", json!({ "width": 320, "height": 180 }));
    assert_eq!(preview["isError"], false, "{preview}");
    assert_eq!(preview["content"][0]["type"], "image");
    assert_eq!(preview["content"][0]["mimeType"], "image/png");
    let png = base64_decode(preview["content"][0]["data"].as_str().expect("png data"));
    let image = image::load_from_memory(&png).expect("decode preview png");
    assert_eq!((image.width(), image.height()), (320, 180));
    let luma = image.to_luma8();
    let mean = luma.pixels().map(|p| f64::from(p[0])).sum::<f64>()
        / f64::from(luma.width() * luma.height());
    let variance = luma
        .pixels()
        .map(|p| (f64::from(p[0]) - mean).powi(2))
        .sum::<f64>()
        / f64::from(luma.width() * luma.height());
    assert!(variance.sqrt() > 1.0, "preview must be non-uniform");
    assert_eq!(preview["structuredContent"]["non_uniform"], true);

    // Export at a custom size; dimensions must match exactly.
    let exported = mcp.call(
        "export_image",
        json!({ "path": "out/custom.png", "width": 200, "height": 100 }),
    );
    assert_eq!(exported["isError"], false, "{exported}");
    let dims = image::image_dimensions(dir.path().join("out/custom.png")).expect("exported image");
    assert_eq!(dims, (200, 100));

    // Sequence export writes every frame.
    let sequence = mcp.call(
        "export_sequence",
        json!({
            "pattern": "frames/f-{frame:04}.png",
            "frames": 3, "width": 160, "height": 90,
        }),
    );
    assert_eq!(sequence["isError"], false, "{sequence}");
    assert_eq!(sequence["structuredContent"]["frames_written"], 3);
    for frame in 0..3 {
        let path = dir.path().join(format!("frames/f-{frame:04}.png"));
        assert_eq!(
            image::image_dimensions(&path).expect("frame image"),
            (160, 90),
            "{path:?}"
        );
    }

    // Path confinement: traversal and absolute escapes rejected.
    for (tool, args) in [
        ("open_file", json!({ "path": "../outside.pf" })),
        ("open_file", json!({ "path": "/etc/passwd" })),
        ("export_image", json!({ "path": "../evil.png" })),
        ("save_file", json!({ "path": "../../evil.pf" })),
    ] {
        let result = mcp.call(tool, args);
        assert_eq!(
            result["isError"], true,
            "{tool} must reject escape: {result}"
        );
    }

    // Resources + honest screenshot limit.
    let status = mcp.request("resources/read", json!({ "uri": "prismforge://status" }));
    assert!(
        status["result"]["contents"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("prismforge-mcp")),
        "{status}"
    );
    let screenshot = mcp.call("screenshot_ide", json!({}));
    assert_eq!(screenshot["isError"], true);
    assert!(
        screenshot["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("--snap")),
        "{screenshot}"
    );
}

#[test]
fn http_loopback_requires_token() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_prismforge"))
        .args(["mcp", "--http-port", "0"])
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn prismforge mcp --http-port 0");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut port = None;
    let mut token = None;
    for _ in 0..10 {
        let line = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("startup banner");
        if let Some(url) = line.trim().strip_prefix("url:") {
            port = url
                .trim()
                .trim_start_matches("http://127.0.0.1:")
                .trim_end_matches("/mcp")
                .parse::<u16>()
                .ok();
        }
        if let Some(value) = line.trim().strip_prefix("token:") {
            token = Some(value.trim().to_string());
        }
        if port.is_some() && token.is_some() {
            break;
        }
    }
    let port = port.expect("port from banner");
    let token = token.expect("token from banner");
    assert!(port > 0);
    assert_eq!(token.len(), 32);

    let post = |auth: Option<&str>| -> String {
        let body = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "ide_status", "arguments": {} },
        })
        .to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .expect("timeout");
        let auth_line = auth
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth_line}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .expect("write request");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read response");
        response
    };

    let denied = post(None);
    assert!(denied.contains("401"), "no token must be 401: {denied}");
    let wrong = post(Some("deadbeefdeadbeefdeadbeefdeadbeef"));
    assert!(wrong.contains("401"), "wrong token must be 401: {wrong}");
    let allowed = post(Some(&token));
    assert!(allowed.contains("200"), "valid token must work: {allowed}");
    assert!(
        allowed.contains("prismforge-mcp"),
        "ide_status over HTTP: {allowed}"
    );

    let _ = child.kill();
    let _ = child.wait();
}
