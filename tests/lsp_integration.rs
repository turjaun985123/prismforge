//! LSP JSON-RPC integration tests (V3 P1): full protocol sessions
//! over in-memory streams against `serve_lsp_io` — initialize,
//! diagnostics, completion (incl. import paths), definition,
//! references, rename, semantic tokens, code actions, document
//! links and incremental edits.

use serde_json::{Value, json};
use std::io::{BufReader, Cursor};

fn run_session(messages: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let mut payload = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(message).unwrap();
        payload.extend(format!("Content-Length: {}\r\n\r\n", body.len()).bytes());
        payload.extend(body);
    }
    let reader = BufReader::new(Cursor::new(payload));
    let mut output: Vec<u8> = Vec::new();
    prismforge::lsp::serve_lsp_io(reader, &mut output).expect("lsp session");
    let mut responses = Vec::new();
    let mut notifications = Vec::new();
    let mut rest = &output[..];
    while !rest.is_empty() {
        let header_end = rest
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("header");
        let header = String::from_utf8_lossy(&rest[..header_end]).into_owned();
        let length: usize = header
            .split(':')
            .nth(1)
            .expect("content-length")
            .trim()
            .parse()
            .expect("length");
        let body = &rest[header_end + 4..header_end + 4 + length];
        let message: Value = serde_json::from_slice(body).expect("json");
        if message.get("id").is_some() {
            responses.push(message);
        } else {
            notifications.push(message);
        }
        rest = &rest[header_end + 4 + length..];
    }
    (responses, notifications)
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn result<'a>(responses: &'a [Value], id: u64) -> &'a Value {
    &responses
        .iter()
        .find(|response| response["id"] == id)
        .unwrap_or_else(|| panic!("no response {id}"))["result"]
}

const SAMPLE: &str = "\
import \"lib/helpers.pf\";
param scale: float = 2.0 range(0.0, 4.0);
fn wave(p: vec2, amp: float) -> float {
    return sin(p.x * scale) * amp;
}
scene \"Demo\" {
    resolution 640 x 360;
    layer main {
        let t = wave(uv, 0.5);
        color = mix(#000000, #FFFFFF, t + fbmm(uv));
    }
    export \"demo.png\";
}
";

#[test]
fn full_lsp_session() {
    let uri = "file:///proj/demo.pf";
    let doc = json!({"textDocument": {"uri": uri}});
    let mut messages = vec![
        request(1, "initialize", json!({})),
        notification("initialized", json!({})),
        notification(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": uri, "languageId": "prismscript",
                "version": 1, "text": SAMPLE,
            }}),
        ),
    ];
    // wave(uv call site: line 8, "wave" starts at character 16.
    let wave_pos = json!({"line": 8, "character": 17});
    messages.push(request(
        2,
        "textDocument/completion",
        json!({"textDocument": {"uri": uri}, "position": wave_pos}),
    ));
    messages.push(request(
        3,
        "textDocument/definition",
        json!({"textDocument": {"uri": uri}, "position": wave_pos}),
    ));
    messages.push(request(4, "textDocument/documentSymbol", doc.clone()));
    messages.push(request(
        5,
        "textDocument/references",
        json!({"textDocument": {"uri": uri}, "position": wave_pos,
               "context": {"includeDeclaration": true}}),
    ));
    messages.push(request(
        6,
        "textDocument/rename",
        json!({"textDocument": {"uri": uri}, "position": wave_pos,
               "newName": "ripple"}),
    ));
    messages.push(request(
        7,
        "textDocument/hover",
        json!({"textDocument": {"uri": uri},
               "position": {"line": 9, "character": 45}}),
    ));
    messages.push(request(8, "textDocument/semanticTokens/full", doc.clone()));
    messages.push(request(
        9,
        "textDocument/codeAction",
        json!({"textDocument": {"uri": uri},
               "range": {"start": {"line": 9, "character": 0},
                         "end": {"line": 9, "character": 60}},
               "context": {"diagnostics": []}}),
    ));
    messages.push(request(10, "textDocument/documentLink", doc.clone()));
    // Incremental edit: fix fbmm -> fbm (line 9, chars 42..46).
    messages.push(notification(
        "textDocument/didChange",
        json!({"textDocument": {"uri": uri, "version": 2},
               "contentChanges": [{
                   "range": {"start": {"line": 9, "character": 42},
                             "end": {"line": 9, "character": 46}},
                   "text": "fbm",
               }]}),
    ));
    messages.push(request(11, "shutdown", json!({})));
    messages.push(notification("exit", json!({})));

    let (responses, notifications) = run_session(&messages);

    let caps = &result(&responses, 1)["capabilities"];
    for key in [
        "hoverProvider",
        "completionProvider",
        "definitionProvider",
        "referencesProvider",
        "renameProvider",
        "codeActionProvider",
        "semanticTokensProvider",
        "documentLinkProvider",
    ] {
        assert!(!caps[key].is_null(), "missing capability {key}");
    }
    assert_eq!(caps["textDocumentSync"]["change"], 2);

    // Diagnostics: fbmm is an error with a code; after the
    // incremental fix the document is clean.
    let diags: Vec<&Value> = notifications
        .iter()
        .filter(|n| n["method"] == "textDocument/publishDiagnostics")
        .collect();
    assert_eq!(diags.len(), 2);
    let first = diags[0]["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["code"], "E0301");
    assert_eq!(
        diags[1]["params"]["diagnostics"].as_array().unwrap().len(),
        0
    );

    let labels: Vec<&str> = result(&responses, 2)
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect();
    for label in ["fbm", "wave", "scale", "scene"] {
        assert!(labels.contains(&label), "missing completion {label}");
    }
    assert_eq!(
        result(&responses, 3)["range"]["start"],
        json!({"line": 2, "character": 3})
    );
    let names: Vec<&str> = result(&responses, 4)
        .as_array()
        .unwrap()
        .iter()
        .map(|symbol| symbol["name"].as_str().unwrap())
        .collect();
    for name in ["scale", "wave", "Demo", "main"] {
        assert!(names.contains(&name), "missing symbol {name}: {names:?}");
    }
    assert_eq!(result(&responses, 5).as_array().unwrap().len(), 2);
    let edits = result(&responses, 6)["changes"][uri].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert!(edits.iter().all(|edit| edit["newText"] == "ripple"));
    let data = result(&responses, 8)["data"].as_array().unwrap();
    assert!(!data.is_empty() && data.len() % 5 == 0);
    let actions = result(&responses, 9).as_array().unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["kind"], "quickfix");
    assert!(actions[0]["title"].as_str().unwrap().contains("fbm"));
    let links = result(&responses, 10).as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["target"], "file:///proj/lib/helpers.pf");
    assert_eq!(*result(&responses, 11), Value::Null);
}

#[test]
fn unknown_method_and_document_are_graceful() {
    let (responses, _) = run_session(&[
        request(1, "initialize", json!({})),
        request(
            2,
            "textDocument/hover",
            json!({"textDocument": {"uri": "file:///nope.pf"},
                   "position": {"line": 0, "character": 0}}),
        ),
        request(3, "workspace/symbol", json!({"query": "wave"})),
        request(4, "shutdown", json!({})),
        notification("exit", json!({})),
    ]);
    assert_eq!(*result(&responses, 2), Value::Null);
    let error = &responses
        .iter()
        .find(|response| response["id"] == 3)
        .unwrap()["error"];
    assert_eq!(error["code"], -32601);
}
