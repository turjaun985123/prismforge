//! Minimal PrismScript language server over stdio (JSON-RPC).
//! Supports initialize, initialized, shutdown, exit,
//! textDocument/didOpen, didChange (diagnostics), and hover
//! for builtin functions.

use anyhow::Result;
use std::io::{BufRead, Read, Write};

fn read_message(reader: &mut impl BufRead) -> Result<Option<String>> {
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("Content-Length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    if content_length == 0 {
        return Ok(None);
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

fn send(writer: &mut impl Write, json: &str) -> Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", json.len(), json)?;
    writer.flush()?;
    Ok(())
}

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn extract_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let rest = &json[start..];
    let colon = rest.find(':')?;
    let rest = rest[colon + 1..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => break,
            },
            other => out.push(other),
        }
    }
    Some(out)
}

fn extract_id(json: &str) -> Option<String> {
    let start = json.find("\"id\"")? + 4;
    let rest = json[start..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest
        .find(|c: char| c == ',' || c == '}')
        .unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

fn publish_diagnostics(writer: &mut impl Write, uri: &str, source: &str) -> Result<()> {
    let diagnostics = match crate::script::compile(source) {
        Ok(_) => String::new(),
        Err(error) => {
            let message = json_escape(&error.to_string());
            format!(
                "{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":0,\"character\":1}}}},\"severity\":1,\"source\":\"prismforge\",\"message\":\"{message}\"}}"
            )
        }
    };
    send(
        writer,
        &format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":\"{}\",\"diagnostics\":[{diagnostics}]}}}}",
            json_escape(uri)
        ),
    )
}

pub fn serve_lsp() -> Result<()> {
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut writer = std::io::stdout().lock();
    while let Some(message) = read_message(&mut reader)? {
        let method = extract_string(&message, "method").unwrap_or_default();
        let id = extract_id(&message);
        match method.as_str() {
            "initialize" => {
                if let Some(id) = id {
                    send(
                        &mut writer,
                        &format!(
                            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"capabilities\":{{\"textDocumentSync\":1,\"hoverProvider\":true}},\"serverInfo\":{{\"name\":\"prismforge-lsp\",\"version\":\"1\"}}}}}}"
                        ),
                    )?;
                }
            }
            "shutdown" => {
                if let Some(id) = id {
                    send(
                        &mut writer,
                        &format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}"),
                    )?;
                }
            }
            "exit" => break,
            "textDocument/didOpen" | "textDocument/didChange" => {
                let uri = extract_string(&message, "uri").unwrap_or_default();
                if let Some(text) = extract_string(&message, "text") {
                    publish_diagnostics(&mut writer, &uri, &text)?;
                }
            }
            "textDocument/hover" => {
                if let Some(id) = id {
                    let builtins = crate::script::builtin_names().join(", ");
                    send(
                        &mut writer,
                        &format!(
                            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"PrismScript builtins: {}\"}}}}}}",
                            json_escape(&builtins)
                        ),
                    )?;
                }
            }
            _ => {
                if let Some(id) = id {
                    send(
                        &mut writer,
                        &format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":null}}"),
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_fields() {
        let json = r#"{"jsonrpc":"2.0","id":7,"method":"initialize","params":{"uri":"file:///a.pf","text":"scene \"x\" {}"}}"#;
        assert_eq!(extract_id(json).as_deref(), Some("7"));
        assert_eq!(
            extract_string(json, "method").as_deref(),
            Some("initialize")
        );
        assert_eq!(extract_string(json, "uri").as_deref(), Some("file:///a.pf"));
    }
}
