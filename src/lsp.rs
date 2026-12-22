//! PrismScript language server over stdio (JSON-RPC, Content-Length
//! framing). Supports initialize, shutdown, exit, document tracking
//! (didOpen/didChange/didClose with diagnostics), hover, completion
//! (including import paths), go-to-definition, document symbols,
//! references, rename, formatting, signature help, code actions
//! (quick fixes), semantic tokens and document links for imports.
//!
//! V3 P1: all language features run on the shared compiler
//! frontend (`crate::compiler::frontend::analyze`) — the same
//! lexer, parser, symbol resolution and diagnostics as the CLI —
//! so editor and compiler semantics cannot drift. References and
//! rename operate on resolved symbol ids (shadowing-aware), and
//! diagnostics are the compiler's full multi-diagnostic list.
//!
//! Positions are character-based; for the ASCII sources PrismScript
//! programs are written in this matches the LSP UTF-16 convention.
//! Incremental sync (change = 2) is supported; full-document
//! changes are accepted too.

use crate::compiler::frontend::{Analysis, analyze};
use crate::compiler::symbols::SymbolKind;
use crate::compiler::types;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};

// ---------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------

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

fn send(writer: &mut impl Write, value: &Value) -> Result<()> {
    let json = value.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{}", json.len(), json)?;
    writer.flush()?;
    Ok(())
}

fn send_result(writer: &mut impl Write, id: &Value, result: Value) -> Result<()> {
    send(
        writer,
        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

fn send_error(writer: &mut impl Write, id: &Value, code: i64, message: &str) -> Result<()> {
    send(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        }),
    )
}

fn range_json(start: (u32, u32), end: (u32, u32)) -> Value {
    json!({
        "start": {"line": start.0, "character": start.1},
        "end": {"line": end.0, "character": end.1},
    })
}

fn span_range(analysis: &Analysis, span: crate::script::Span) -> Value {
    let (start, end) = analysis.source.range(span);
    range_json(start, end)
}

fn location_json(analysis: &Analysis, uri: &str, span: crate::script::Span) -> Value {
    json!({"uri": uri, "range": span_range(analysis, span)})
}

// ---------------------------------------------------------------------------
// Language features over the shared frontend analysis
// ---------------------------------------------------------------------------

#[cfg(test)]
fn completion_items(source: &str) -> Value {
    completion_items_at(&analyze("untitled.pf", source), "", 0, 0)
}

/// Import-path completion: cursor inside `import "..."` offers
/// `.pf` files relative to the document.
fn import_completions(analysis: &Analysis, uri: &str, line: u32, character: u32) -> Option<Value> {
    let text = analysis.source.text.lines().nth(line as usize)?;
    let prefix: String = text.chars().take(character as usize).collect();
    let trimmed = prefix.trim_start();
    if !trimmed.starts_with("import") {
        return None;
    }
    let after = trimmed["import".len()..].trim_start();
    if !after.starts_with('"') {
        // `import <cursor>` — offer a quoted path and namespaces.
        let items = vec![json!({
            "label": "\"path.pf\"",
            "kind": 17,
            "detail": "import a PrismScript module by path",
            "insertText": "\"$1.pf\"",
            "insertTextFormat": 2,
        })];
        return Some(Value::Array(items));
    }
    // Inside the string: list sibling .pf files.
    let mut items = Vec::new();
    if let Some(dir) = uri_to_path(uri).and_then(|path| path.parent().map(|p| p.to_path_buf())) {
        let mut found = Vec::new();
        collect_pf_files(&dir, &dir, 0, &mut found);
        found.sort();
        for relative in found {
            items.push(json!({
                "label": relative,
                "kind": 17,
                "detail": "PrismScript module",
            }));
        }
    }
    Some(Value::Array(items))
}

fn collect_pf_files(
    root: &std::path::Path,
    dir: &std::path::Path,
    depth: usize,
    found: &mut Vec<String>,
) {
    if depth > 3 || found.len() > 200 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_pf_files(root, &path, depth + 1, found);
        } else if path.extension().is_some_and(|ext| ext == "pf") {
            if let Ok(relative) = path.strip_prefix(root) {
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    Some(std::path::PathBuf::from(decoded))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn completion_items_at(analysis: &Analysis, uri: &str, line: u32, character: u32) -> Value {
    if let Some(items) = import_completions(analysis, uri, line, character) {
        return items;
    }
    // Context completion (V3 P3 slice 6): the expected-name
    // position decides the offered symbols — texture names in
    // sample_texture(, render targets in sample_target( /
    // depends / mask / pass ->, blend modes after `blend`.
    let offset = analysis.source.offset(line, character);
    let before = &analysis.source.text[..offset.min(analysis.source.text.len())];
    let tail_word: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let head = before[..before.len() - tail_word.len()].trim_end();
    let symbol_items = |kind: SymbolKind, detail: &str| -> Value {
        Value::Array(
            analysis
                .symbols
                .iter()
                .filter(|symbol| symbol.kind == kind)
                .map(|symbol| json!({"label": symbol.name, "kind": 9, "detail": detail}))
                .collect(),
        )
    };
    if head.ends_with("sample_texture(") || head.ends_with("sample_texture4(") {
        return symbol_items(SymbolKind::Texture, "texture");
    }
    if head.ends_with("sample_target(") || head.ends_with("sample_target4(") {
        return symbol_items(SymbolKind::RenderTarget, "render target");
    }
    if head.ends_with("depends") || head.ends_with("mask") || head.ends_with("->") {
        let mut items = match symbol_items(SymbolKind::RenderTarget, "render target") {
            Value::Array(items) => items,
            _ => Vec::new(),
        };
        if head.ends_with("->") {
            items.push(json!({"label": "screen", "kind": 9, "detail": "final output"}));
        }
        return Value::Array(items);
    }
    if head.ends_with("blend") {
        return Value::Array(
            [
                "normal",
                "additive",
                "screen",
                "multiply",
                "overlay",
                "soft_light",
                "difference",
                "lighten",
                "darken",
            ]
            .iter()
            .map(|mode| json!({"label": mode, "kind": 21, "detail": "blend mode"}))
            .collect(),
        );
    }
    // Member completion after `.`: swizzles.
    if let Some(dot) = before.rfind('.') {
        let qualifier: String = before[..dot]
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let tail = &before[dot + 1..];
        if tail.chars().all(|c| c.is_alphanumeric() || c == '_') && !qualifier.is_empty() {
            // Stdlib namespace member completion: `noise.` offers
            // fbm/noise/worley/... with signatures, grouped by
            // namespace in the item detail.
            if let Some(members) = types::stdlib_namespace_members(&qualifier) {
                let mut items: Vec<Value> = members
                    .iter()
                    .map(|member| {
                        json!({
                            "label": member,
                            "kind": 3,
                            "detail": format!(
                                "{qualifier}.{}",
                                types::builtin_signature(member)
                            ),
                            "labelDetails": {"description": qualifier},
                        })
                    })
                    .collect();
                // `math.` also reaches the nested noise namespace.
                if qualifier == "math" {
                    items.push(json!({
                        "label": "noise",
                        "kind": 9,
                        "detail": "stdlib namespace math.noise",
                        "labelDetails": {"description": "math"},
                    }));
                }
                return Value::Array(items);
            }
            // Offer vector/color swizzles after a qualifier.
            let swizzles = ["x", "y", "z", "r", "g", "b", "a"];
            return Value::Array(
                swizzles
                    .iter()
                    .map(|name| json!({"label": name, "kind": 5, "detail": "component"}))
                    .collect(),
            );
        }
    }
    // CompletionItemKind: 3 Function, 6 Variable, 7 Class,
    // 9 Module, 14 Keyword, 21 Constant.
    let mut items: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut push = |items: &mut Vec<Value>, label: &str, kind: u32, detail: &str| {
        if !seen.iter().any(|existing| existing == label) {
            seen.push(label.to_string());
            items.push(json!({"label": label, "kind": kind, "detail": detail}));
        }
    };
    for symbol in &analysis.symbols {
        let kind = match symbol.kind {
            SymbolKind::Function => 3,
            SymbolKind::Layer => 9,
            SymbolKind::Material | SymbolKind::Palette => 7,
            SymbolKind::Struct => 22,
            SymbolKind::Texture | SymbolKind::RenderTarget | SymbolKind::Pass => 9,
            SymbolKind::Const => 21,
            SymbolKind::Param | SymbolKind::Parameter | SymbolKind::Variable => 6,
            SymbolKind::Scene => continue,
        };
        push(&mut items, &symbol.name, kind, &symbol.detail);
    }
    for (name, detail) in types::BUILTIN_VARIABLES {
        push(&mut items, name, 6, detail);
    }
    for (name, _, _) in types::builtin_signatures() {
        let signature = types::builtin_signature(name);
        push(&mut items, name, 3, &signature);
    }
    for keyword in types::KEYWORDS {
        push(&mut items, keyword, 14, "keyword");
    }
    // Stdlib namespaces, grouped: the namespace itself plus every
    // qualified `namespace.member` form (flat names above keep
    // working; qualified access needs no import).
    for namespace in types::STDLIB_NAMESPACES {
        let members = types::stdlib_namespace_members(namespace).unwrap_or(&[]);
        // Namespace item is pushed unconditionally: `noise` and
        // `color` are also a builtin/variable, and both items are
        // valid completions (different kinds).
        items.push(json!({
            "label": namespace,
            "kind": 9,
            "detail": format!("stdlib namespace: {}", members.join(", ")),
        }));
        for member in members {
            let qualified = format!("{namespace}.{member}");
            if !seen.iter().any(|existing| existing == &qualified) {
                seen.push(qualified.clone());
                items.push(json!({
                    "label": qualified,
                    "kind": 3,
                    "detail": format!(
                        "{namespace}.{}",
                        types::builtin_signature(member)
                    ),
                    "labelDetails": {"description": namespace},
                }));
            }
        }
    }
    Value::Array(items)
}

fn document_symbols(analysis: &Analysis) -> Value {
    // SymbolKind: 2 Module, 3 Namespace, 5 Class, 10 Enum,
    // 12 Function, 13 Variable, 14 Constant.
    let symbols: Vec<Value> = analysis
        .symbols
        .iter()
        .filter_map(|symbol| {
            let kind = match symbol.kind {
                SymbolKind::Scene => 2,
                SymbolKind::Layer => 3,
                SymbolKind::Material => 5,
                SymbolKind::Palette => 10,
                SymbolKind::Function => 12,
                SymbolKind::Param => 13,
                SymbolKind::Const => 14,
                SymbolKind::Struct => 23,
                SymbolKind::Texture | SymbolKind::RenderTarget | SymbolKind::Pass => 3,
                _ => return None,
            };
            let range = span_range(analysis, symbol.decl_span);
            Some(json!({
                "name": symbol.name,
                "detail": symbol.detail,
                "kind": kind,
                "range": range,
                "selectionRange": range,
            }))
        })
        .collect();
    Value::Array(symbols)
}

fn definition(analysis: &Analysis, uri: &str, line: u32, character: u32) -> Value {
    match analysis.symbol_at(line, character) {
        Some(symbol) => location_json(analysis, uri, symbol.decl_span),
        None => Value::Null,
    }
}

fn references(
    analysis: &Analysis,
    uri: &str,
    line: u32,
    character: u32,
    include_decl: bool,
) -> Value {
    let Some(symbol) = analysis.symbol_at(line, character) else {
        return Value::Array(Vec::new());
    };
    let locations: Vec<Value> = analysis
        .occurrences_of(symbol.id)
        .into_iter()
        .filter(|occurrence| include_decl || !occurrence.is_decl)
        .map(|occurrence| location_json(analysis, uri, occurrence.span))
        .collect();
    Value::Array(locations)
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_alphabetic() || first == '_' => {}
        _ => return false,
    }
    name.chars().all(|c| c.is_alphanumeric() || c == '_') && !types::is_keyword(name)
}

fn rename_edits(
    analysis: &Analysis,
    uri: &str,
    line: u32,
    character: u32,
    new_name: &str,
) -> std::result::Result<Value, String> {
    if !is_valid_identifier(new_name) {
        return Err(format!(
            "'{new_name}' is not a valid PrismScript identifier"
        ));
    }
    let Some((word, _)) = analysis.word_at(line, character) else {
        return Err("no identifier at the rename position".to_string());
    };
    if types::is_keyword(&word) {
        return Err(format!("keyword '{word}' cannot be renamed"));
    }
    let Some(symbol) = analysis.symbol_at(line, character) else {
        return Err(format!(
            "'{word}' does not resolve to a declaration in this document"
        ));
    };
    let edits: Vec<Value> = analysis
        .occurrences_of(symbol.id)
        .into_iter()
        .map(|occurrence| {
            json!({"range": span_range(analysis, occurrence.span), "newText": new_name})
        })
        .collect();
    if edits.is_empty() {
        return Err(format!("no occurrences of '{word}' in this document"));
    }
    let mut changes = serde_json::Map::new();
    changes.insert(uri.to_string(), Value::Array(edits));
    Ok(json!({"changes": changes}))
}

fn formatting_edits(source: &str) -> Value {
    match crate::script::format_source(source) {
        Ok(formatted) if formatted != source => {
            let last_line = source.lines().count().saturating_sub(1) as u32;
            let last_col = source
                .lines()
                .last()
                .map(|text| text.chars().count() as u32)
                .unwrap_or(0);
            let (end_line, end_col) = if source.ends_with('\n') {
                (last_line + 1, 0)
            } else {
                (last_line, last_col)
            };
            json!([{
                "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": end_line, "character": end_col},
                },
                "newText": formatted,
            }])
        }
        _ => Value::Array(Vec::new()),
    }
}

/// Innermost call enclosing the position, from the shared tokens:
/// (callee name, commas so far at that nesting level).
fn enclosing_call(analysis: &Analysis, line: u32, character: u32) -> Option<(String, usize)> {
    let offset = analysis.source.offset(line, character);
    let tokens = &analysis.tokens;
    let mut stack: Vec<(Option<String>, usize)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.span.start >= offset {
            break;
        }
        match &token.kind {
            crate::script::TokenKind::Symbol('(') => {
                // Callee is the identifier (or qualifier.member)
                // immediately before the paren.
                let name = if index >= 1 {
                    match &tokens[index - 1].kind {
                        crate::script::TokenKind::Ident(member) => {
                            if index >= 3
                                && tokens[index - 2].kind == crate::script::TokenKind::Symbol('.')
                                && let crate::script::TokenKind::Ident(qualifier) =
                                    &tokens[index - 3].kind
                            {
                                Some(format!("{qualifier}.{member}"))
                            } else {
                                Some(member.clone())
                            }
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                stack.push((name, 0));
            }
            crate::script::TokenKind::Symbol(')') => {
                stack.pop();
            }
            crate::script::TokenKind::Symbol(',') => {
                if let Some(frame) = stack.last_mut() {
                    frame.1 += 1;
                }
            }
            _ => {}
        }
    }
    let (name, commas) = stack.pop()?;
    Some((name?, commas))
}

fn signature_help(analysis: &Analysis, line: u32, character: u32) -> Value {
    let Some((name, commas)) = enclosing_call(analysis, line, character) else {
        return Value::Null;
    };
    let flat = name.rsplit('.').next().unwrap_or(&name);
    let (label, params) = if let Some(symbol) = analysis
        .symbols
        .iter()
        .find(|s| s.kind == SymbolKind::Function && s.name == flat)
    {
        let label = symbol
            .signature
            .clone()
            .unwrap_or_else(|| symbol.detail.clone());
        (label, symbol.params.clone())
    } else if let Some((builtin, _, _)) = types::builtin_lookup(flat) {
        let params = types::builtin_param_labels(builtin);
        (format!("{name}({})", params.join(", ")), params)
    } else {
        return Value::Null;
    };
    let active = if params.is_empty() {
        0
    } else {
        commas.min(params.len() - 1)
    };
    json!({
        "signatures": [{
            "label": label,
            "parameters": params
                .iter()
                .map(|param| json!({"label": param}))
                .collect::<Vec<_>>(),
        }],
        "activeSignature": 0,
        "activeParameter": active,
    })
}

fn hover(analysis: &Analysis, line: u32, character: u32) -> Value {
    let markdown = |value: String| json!({"contents": {"kind": "markdown", "value": value}});
    if let Some((word, span)) = analysis.word_at(line, character) {
        let qualified_qualifier = analysis
            .source
            .text
            .get(span.end..span.end + 1)
            .is_some_and(|next| next == ".");
        if qualified_qualifier && let Some(members) = types::stdlib_namespace_members(&word) {
            return markdown(format!(
                "```prismscript\n{word}.member(...)\n```\n\n\
                 Stdlib namespace (no import needed; flat names also \
                 work). Members: {}.",
                members.join(", ")
            ));
        }
        if let Some(symbol) = analysis.symbol_at(line, character) {
            let heading = symbol
                .signature
                .clone()
                .unwrap_or_else(|| symbol.detail.clone());
            return markdown(format!(
                "```prismscript\n{heading}\n```\n\n{} declared in this document.",
                symbol.kind.name()
            ));
        }
        if let Some((name, min_args, max_args)) = types::builtin_lookup(&word) {
            let arity = if min_args == max_args {
                format!(
                    "{min_args} argument{}",
                    if min_args == 1 { "" } else { "s" }
                )
            } else {
                format!("{min_args}-{max_args} arguments")
            };
            let namespace = match types::builtin_namespace(name) {
                Some(namespace) => {
                    format!(" Also available qualified as `{namespace}.{name}(...)`.")
                }
                None => String::new(),
            };
            return markdown(format!(
                "```prismscript\n{}\n```\n\nBuiltin function ({arity}).{namespace}",
                types::builtin_signature(name)
            ));
        }
        if let Some((_, detail)) = types::BUILTIN_VARIABLES
            .iter()
            .find(|(name, _)| *name == word)
        {
            return markdown(format!("```prismscript\n{word}\n```\n\n{detail}"));
        }
        // Namespace hover last: `color`/`noise` keep their
        // variable/builtin hover above.
        if let Some(members) = types::stdlib_namespace_members(&word) {
            return markdown(format!(
                "```prismscript\n{word}.member(...)\n```\n\n\
                 Stdlib namespace (no import needed; flat names also \
                 work). Members: {}.",
                members.join(", ")
            ));
        }
        if types::is_keyword(&word) {
            return markdown(format!("`{word}` — PrismScript keyword."));
        }
    }
    markdown(format!(
        "PrismScript builtins: {}",
        crate::script::builtin_names().join(", ")
    ))
}

fn diagnostics(analysis: &Analysis) -> Value {
    Value::Array(
        analysis
            .diagnostics()
            .iter()
            .map(|diagnostic| {
                let mut value = json!({
                    "range": span_range(analysis, diagnostic.span),
                    "severity": diagnostic.severity,
                    "source": "prismforge",
                    "message": diagnostic.message,
                });
                if let Some(code) = &diagnostic.code {
                    value["code"] = json!(code);
                }
                value
            })
            .collect(),
    )
}

/// Quick-fix code actions from diagnostic suggestions.
fn code_actions(analysis: &Analysis, uri: &str, range: Option<&Value>) -> Value {
    let overlaps = |diagnostic: &crate::compiler::Diagnostic| -> bool {
        let Some(range) = range else { return true };
        let (start, end) = analysis.source.range(diagnostic.span);
        let req_start = (
            range["start"]["line"].as_u64().unwrap_or(0) as u32,
            range["start"]["character"].as_u64().unwrap_or(0) as u32,
        );
        let req_end = (
            range["end"]["line"].as_u64().unwrap_or(u32::MAX as u64) as u32,
            range["end"]["character"].as_u64().unwrap_or(0) as u32,
        );
        start <= req_end && req_start <= end
    };
    let actions: Vec<Value> = analysis
        .diagnostics()
        .iter()
        .filter(|diagnostic| overlaps(diagnostic))
        .filter_map(|diagnostic| {
            let fix = diagnostic.fix.as_ref()?;
            let mut changes = serde_json::Map::new();
            changes.insert(
                uri.to_string(),
                json!([{
                    "range": span_range(analysis, fix.span),
                    "newText": fix.replacement,
                }]),
            );
            Some(json!({
                "title": fix.title,
                "kind": "quickfix",
                "edit": {"changes": changes},
            }))
        })
        .collect();
    Value::Array(actions)
}

const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "keyword",
    "function",
    "variable",
    "parameter",
    "type",
    "number",
    "string",
    "property",
    "class",
    "namespace",
];

fn semantic_tokens(analysis: &Analysis) -> Value {
    // (line, col, length, type index)
    let mut entries: Vec<(u32, u32, u32, u32)> = Vec::new();
    let tokens = &analysis.tokens;
    for (index, token) in tokens.iter().enumerate() {
        let (line, col) = analysis.source.position(token.span.start);
        let length = analysis.source.span_text(token.span).chars().count().max(1) as u32;
        let type_index = match &token.kind {
            crate::script::TokenKind::Int(_) | crate::script::TokenKind::Float(_) => 5,
            crate::script::TokenKind::Str(_) => 6,
            crate::script::TokenKind::Color(_) => 5,
            crate::script::TokenKind::Ident(name) => {
                if types::is_keyword(name) && !types::is_type_name(name) {
                    0
                } else if types::is_type_name(name) {
                    4
                } else if index > 0
                    && tokens[index - 1].kind == crate::script::TokenKind::Symbol('.')
                {
                    // Member / qualified builtin.
                    if types::builtin_lookup(name).is_some() {
                        1
                    } else {
                        7
                    }
                } else if let Some(occurrence) = analysis
                    .occurrences
                    .iter()
                    .find(|o| o.span.start == token.span.start)
                    && let Some(symbol) = occurrence.symbol.and_then(|id| analysis.symbols.get(id))
                {
                    match symbol.kind {
                        SymbolKind::Function => 1,
                        SymbolKind::Param | SymbolKind::Parameter => 3,
                        SymbolKind::Material | SymbolKind::Palette => 8,
                        SymbolKind::Struct => 7,
                        SymbolKind::Scene
                        | SymbolKind::Layer
                        | SymbolKind::Texture
                        | SymbolKind::RenderTarget
                        | SymbolKind::Pass => 9,
                        SymbolKind::Const | SymbolKind::Variable => 2,
                    }
                } else if types::builtin_lookup(name).is_some() {
                    1
                } else {
                    2
                }
            }
            _ => continue,
        };
        entries.push((line, col, length, type_index));
    }
    entries.sort();
    let mut data: Vec<u32> = Vec::new();
    let (mut prev_line, mut prev_col) = (0u32, 0u32);
    for (line, col, length, type_index) in entries {
        let delta_line = line - prev_line;
        let delta_col = if delta_line == 0 { col - prev_col } else { col };
        data.extend([delta_line, delta_col, length, type_index, 0]);
        prev_line = line;
        prev_col = col;
    }
    json!({"data": data})
}

/// Document links for `import "path";` declarations.
fn document_links(analysis: &Analysis, uri: &str) -> Value {
    let mut links = Vec::new();
    let tokens = &analysis.tokens;
    for (index, token) in tokens.iter().enumerate() {
        let crate::script::TokenKind::Str(path) = &token.kind else {
            continue;
        };
        let is_import = index > 0
            && matches!(&tokens[index - 1].kind, crate::script::TokenKind::Ident(name) if name == "import");
        if !is_import {
            continue;
        }
        let target = match uri.rfind('/') {
            Some(slash) => format!("{}/{}", &uri[..slash], path),
            None => path.clone(),
        };
        let span = crate::script::Span {
            start: token.span.start + 1,
            end: token.span.end.saturating_sub(1),
        };
        links.push(json!({
            "range": span_range(analysis, span),
            "target": target,
            "tooltip": format!("Open imported module {path}"),
        }));
    }
    Value::Array(links)
}

fn capabilities() -> Value {
    json!({
        "textDocumentSync": {"openClose": true, "change": 2},
        "hoverProvider": true,
        "completionProvider": {"resolveProvider": false, "triggerCharacters": [".", "\""]},
        "definitionProvider": true,
        "documentSymbolProvider": true,
        "referencesProvider": true,
        "renameProvider": true,
        "documentFormattingProvider": true,
        "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
        "codeActionProvider": {"codeActionKinds": ["quickfix"]},
        "semanticTokensProvider": {
            "legend": {"tokenTypes": SEMANTIC_TOKEN_TYPES, "tokenModifiers": []},
            "full": true,
        },
        "documentLinkProvider": {"resolveProvider": false},
    })
}

// ---------------------------------------------------------------------------
// Server loop
// ---------------------------------------------------------------------------

fn publish_diagnostics(writer: &mut impl Write, uri: &str, analysis: &Analysis) -> Result<()> {
    send(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "diagnostics": diagnostics(analysis)},
        }),
    )
}

fn document_uri(params: &Value) -> Option<String> {
    params
        .get("textDocument")?
        .get("uri")?
        .as_str()
        .map(str::to_string)
}

fn document_position(params: &Value) -> Option<(String, u32, u32)> {
    let uri = document_uri(params)?;
    let position = params.get("position")?;
    let line = position.get("line")?.as_u64()? as u32;
    let character = position.get("character")?.as_u64()? as u32;
    Some((uri, line, character))
}

/// Apply one didChange content change: incremental range edit or
/// full-document replacement.
fn apply_change(document: &str, change: &Value) -> String {
    let Some(text) = change.get("text").and_then(Value::as_str) else {
        return document.to_string();
    };
    let Some(range) = change.get("range") else {
        return text.to_string();
    };
    let source = crate::compiler::SourceFile::new("document.pf", document);
    let start = source.offset(
        range["start"]["line"].as_u64().unwrap_or(0) as u32,
        range["start"]["character"].as_u64().unwrap_or(0) as u32,
    );
    let end = source.offset(
        range["end"]["line"].as_u64().unwrap_or(0) as u32,
        range["end"]["character"].as_u64().unwrap_or(0) as u32,
    );
    let (start, end) = (start.min(end), end.max(start));
    let mut next = String::with_capacity(document.len() + text.len());
    next.push_str(&document[..start]);
    next.push_str(text);
    next.push_str(&document[end..]);
    next
}

pub fn serve_lsp() -> Result<()> {
    let stdin = std::io::stdin();
    let reader = std::io::BufReader::new(stdin.lock());
    let writer = std::io::stdout().lock();
    serve_lsp_io(reader, writer)
}

/// LSP server over arbitrary streams (stdio in production, in-memory
/// buffers in integration tests).
pub fn serve_lsp_io(reader: impl BufRead, mut writer: impl Write) -> Result<()> {
    let mut reader = reader;
    let mut documents: HashMap<String, String> = HashMap::new();
    while let Some(message) = read_message(&mut reader)? {
        let Ok(request) = serde_json::from_str::<Value>(&message) else {
            continue;
        };
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let id = request.get("id").cloned();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        match method.as_str() {
            "initialize" => {
                if let Some(id) = &id {
                    send_result(
                        &mut writer,
                        id,
                        json!({
                            "capabilities": capabilities(),
                            "serverInfo": {
                                "name": "prismforge-lsp",
                                "version": env!("CARGO_PKG_VERSION"),
                            },
                        }),
                    )?;
                }
            }
            "initialized" | "textDocument/didSave" | "$/cancelRequest" => {}
            "shutdown" => {
                if let Some(id) = &id {
                    send_result(&mut writer, id, Value::Null)?;
                }
            }
            "exit" => break,
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    document_uri(&params),
                    params
                        .get("textDocument")
                        .and_then(|doc| doc.get("text"))
                        .and_then(Value::as_str),
                ) {
                    documents.insert(uri.clone(), text.to_string());
                    publish_diagnostics(&mut writer, &uri, &analyze(&uri, text))?;
                }
            }
            "textDocument/didChange" => {
                if let Some(uri) = document_uri(&params) {
                    let mut text = documents.get(&uri).cloned().unwrap_or_default();
                    if let Some(changes) = params.get("contentChanges").and_then(Value::as_array) {
                        for change in changes {
                            text = apply_change(&text, change);
                        }
                    }
                    documents.insert(uri.clone(), text.clone());
                    publish_diagnostics(&mut writer, &uri, &analyze(&uri, &text))?;
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = document_uri(&params) {
                    documents.remove(&uri);
                    send(
                        &mut writer,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": {"uri": uri, "diagnostics": []},
                        }),
                    )?;
                }
            }
            "textDocument/hover"
            | "textDocument/completion"
            | "textDocument/definition"
            | "textDocument/documentSymbol"
            | "textDocument/references"
            | "textDocument/rename"
            | "textDocument/formatting"
            | "textDocument/signatureHelp"
            | "textDocument/codeAction"
            | "textDocument/semanticTokens/full"
            | "textDocument/documentLink" => {
                let Some(id) = &id else { continue };
                let uri = document_uri(&params).unwrap_or_default();
                let Some(source) = documents.get(&uri) else {
                    let empty = match method.as_str() {
                        "textDocument/completion"
                        | "textDocument/documentSymbol"
                        | "textDocument/references"
                        | "textDocument/formatting"
                        | "textDocument/codeAction"
                        | "textDocument/documentLink" => Value::Array(Vec::new()),
                        "textDocument/semanticTokens/full" => json!({"data": []}),
                        _ => Value::Null,
                    };
                    send_result(&mut writer, id, empty)?;
                    continue;
                };
                let analysis = analyze(&uri, source);
                let (_, line, character) =
                    document_position(&params).unwrap_or((uri.clone(), 0, 0));
                match method.as_str() {
                    "textDocument/hover" => {
                        send_result(&mut writer, id, hover(&analysis, line, character))?
                    }
                    "textDocument/completion" => send_result(
                        &mut writer,
                        id,
                        completion_items_at(&analysis, &uri, line, character),
                    )?,
                    "textDocument/definition" => send_result(
                        &mut writer,
                        id,
                        definition(&analysis, &uri, line, character),
                    )?,
                    "textDocument/documentSymbol" => {
                        send_result(&mut writer, id, document_symbols(&analysis))?
                    }
                    "textDocument/references" => {
                        let include_decl = params
                            .get("context")
                            .and_then(|context| context.get("includeDeclaration"))
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        send_result(
                            &mut writer,
                            id,
                            references(&analysis, &uri, line, character, include_decl),
                        )?
                    }
                    "textDocument/rename" => {
                        let new_name = params
                            .get("newName")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        match rename_edits(&analysis, &uri, line, character, new_name) {
                            Ok(edit) => send_result(&mut writer, id, edit)?,
                            Err(message) => send_error(&mut writer, id, -32602, &message)?,
                        }
                    }
                    "textDocument/formatting" => {
                        send_result(&mut writer, id, formatting_edits(source))?
                    }
                    "textDocument/codeAction" => send_result(
                        &mut writer,
                        id,
                        code_actions(&analysis, &uri, params.get("range")),
                    )?,
                    "textDocument/semanticTokens/full" => {
                        send_result(&mut writer, id, semantic_tokens(&analysis))?
                    }
                    "textDocument/documentLink" => {
                        send_result(&mut writer, id, document_links(&analysis, &uri))?
                    }
                    _ => send_result(&mut writer, id, signature_help(&analysis, line, character))?,
                }
            }
            _ => {
                if let Some(id) = &id {
                    send_error(
                        &mut writer,
                        id,
                        -32601,
                        &format!("method not found: {method}"),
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

    const SAMPLE: &str = "\
param scale: float = 2.0 range(0.0, 4.0);
const gain = 1.5;
fn wave(p: vec2, amp: float) -> float {
    return sin(p.x * scale) * amp * gain;
}
material plaster { base_color #E8DCC8; roughness 0.8; }
scene \"Demo\" {
    resolution 640 x 360;
    layer main {
        let t = wave(uv, 0.5);
        color = mix(#000000, #FFFFFF, t + fbm(uv));
    }
    export \"demo.png\";
}
";

    fn analysis() -> Analysis {
        analyze("file:///demo.pf", SAMPLE)
    }

    fn position_of(needle: &str) -> (u32, u32) {
        for (line, text) in SAMPLE.lines().enumerate() {
            if let Some(col) = text.find(needle) {
                return (line as u32, col as u32);
            }
        }
        panic!("{needle} not in sample");
    }

    #[test]
    fn word_at_extracts_identifier() {
        let analysis = analysis();
        let (line, col) = position_of("wave(uv");
        let (word, span) = analysis.word_at(line, col + 2).unwrap();
        assert_eq!(word, "wave");
        assert_eq!(analysis.source.position(span.start), (line, col));
        assert_eq!(analysis.word_at(line, col + 4).unwrap().0, "wave");
        assert!(analysis.word_at(0, 0).is_some()); // "param"
        assert!(analyze("x.pf", "  \n").word_at(0, 1).is_none());
    }

    #[test]
    fn symbols_cover_all_kinds() {
        let analysis = analysis();
        let find = |name: &str| {
            analysis
                .symbols
                .iter()
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("no symbol {name}"))
        };
        assert_eq!(find("scale").kind, SymbolKind::Param);
        assert_eq!(find("gain").kind, SymbolKind::Const);
        assert_eq!(find("wave").kind, SymbolKind::Function);
        assert_eq!(
            find("wave").signature.as_deref(),
            Some("fn wave(p: vec2, amp: float) -> float")
        );
        assert_eq!(find("p").kind, SymbolKind::Parameter);
        assert_eq!(find("amp").kind, SymbolKind::Parameter);
        assert_eq!(find("plaster").kind, SymbolKind::Material);
        assert_eq!(find("Demo").kind, SymbolKind::Scene);
        assert_eq!(find("main").kind, SymbolKind::Layer);
        assert_eq!(find("t").kind, SymbolKind::Variable);
    }

    #[test]
    fn material_use_is_not_a_declaration() {
        let source = "scene \"S\" {\n    box b { material plaster; }\n}\n";
        let analysis = analyze("x.pf", source);
        assert!(
            analysis
                .symbols
                .iter()
                .all(|s| s.kind != SymbolKind::Material),
            "material use must not be scanned as a declaration"
        );
    }

    #[test]
    fn completion_has_keywords_builtins_and_user_symbols() {
        let items = completion_items(SAMPLE);
        let items = items.as_array().unwrap();
        let find = |label: &str| {
            items
                .iter()
                .find(|item| item["label"] == label)
                .unwrap_or_else(|| panic!("no completion item {label}"))
        };
        assert_eq!(find("fbm")["detail"], "fbm(p, [octaves], [salt])");
        assert_eq!(find("scene")["kind"], 14);
        assert_eq!(
            find("wave")["detail"],
            "fn wave(p: vec2, amp: float) -> float"
        );
        assert_eq!(find("scale")["detail"], "param scale: float");
        assert_eq!(find("main")["detail"], "layer main");
        assert_eq!(find("uv")["kind"], 6);
    }

    #[test]
    fn completion_context_texture_target_blend() {
        let source = "scene \"G\" {\n    texture checker { procedural checker; }\n    render_target base;\n    pass draw -> base { color = sample_texture(checker, uv); }\n    pass out -> screen { blend screen; color = sample_target(base, uv); }\n}\n";
        let analysis = analyze("file:///g.pf", source);
        let kinds: Vec<(&str, SymbolKind)> = analysis
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind))
            .collect();
        assert!(
            kinds.contains(&("checker", SymbolKind::Texture)),
            "{kinds:?}"
        );
        assert!(
            kinds.contains(&("base", SymbolKind::RenderTarget)),
            "{kinds:?}"
        );
        assert!(kinds.contains(&("draw", SymbolKind::Pass)), "{kinds:?}");
        let labels_at = |needle: &str| -> Vec<String> {
            for (line, text) in source.lines().enumerate() {
                if let Some(col) = text.find(needle) {
                    let items = completion_items_at(
                        &analysis,
                        "file:///g.pf",
                        line as u32,
                        (col + needle.len()) as u32,
                    );
                    return items
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|item| item["label"].as_str().unwrap().to_string())
                        .collect();
                }
            }
            panic!("{needle} not found");
        };
        assert_eq!(labels_at("sample_texture("), vec!["checker"]);
        assert_eq!(labels_at("sample_target("), vec!["base"]);
        let after_arrow = labels_at("pass draw -> ");
        assert!(after_arrow.contains(&"base".to_string()), "{after_arrow:?}");
        assert!(
            after_arrow.contains(&"screen".to_string()),
            "{after_arrow:?}"
        );
        let blends = labels_at("blend ");
        assert!(blends.contains(&"additive".to_string()), "{blends:?}");
        assert!(!blends.contains(&"checker".to_string()), "{blends:?}");
    }

    #[test]
    fn completion_groups_stdlib_namespaces() {
        let items = completion_items(SAMPLE);
        let items = items.as_array().unwrap();
        let find = |label: &str| {
            items
                .iter()
                .find(|item| item["label"] == label)
                .unwrap_or_else(|| panic!("no completion item {label}"))
        };
        // Namespace item (Module kind) + qualified members grouped
        // by namespace, flat names still present.
        let namespace_item = items
            .iter()
            .find(|item| item["label"] == "noise" && item["kind"] == 9)
            .expect("noise namespace completion item");
        assert!(namespace_item["detail"].as_str().unwrap().contains("fbm"));
        // Flat `noise` builtin item coexists with the namespace.
        assert_eq!(find("noise")["kind"], 3);
        assert_eq!(
            find("noise.fbm")["detail"],
            "noise.fbm(p, [octaves], [salt])"
        );
        assert_eq!(find("noise.fbm")["labelDetails"]["description"], "noise");
        assert_eq!(find("math.sin")["labelDetails"]["description"], "math");
        assert_eq!(find("sdf.sd_circle")["kind"], 3);
        assert_eq!(find("fbm")["detail"], "fbm(p, [octaves], [salt])");
        // Member completion after `noise.` offers namespace
        // members, not swizzles.
        let source = "scene \"S\" { layer main { color = mix(#000000, #FFFFFF, noise.); } }";
        let analysis = analyze("untitled.pf", source);
        let character = source.find("noise.").unwrap() as u32 + 6;
        let items = completion_items_at(&analysis, "", 0, character);
        let labels: Vec<&str> = items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect();
        assert!(labels.contains(&"fbm"), "{labels:?}");
        assert!(labels.contains(&"worley"), "{labels:?}");
        assert!(!labels.contains(&"x"), "swizzle leaked: {labels:?}");
        // Hover: namespace word lists members; builtin hover names
        // its qualified form.
        let source = "scene \"S\" { layer main { let t = noise.fbm(uv); \
                      color = mix(#000000, #FFFFFF, t); } }";
        let analysis = analyze("untitled.pf", source);
        let noise_at = source.find("noise").unwrap() as u32 + 1;
        let text = hover(&analysis, 0, noise_at)["contents"]["value"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(text.contains("Stdlib namespace"), "{text}");
        assert!(text.contains("fbm"), "{text}");
        let fbm_at = source.find("fbm").unwrap() as u32 + 1;
        let text = hover(&analysis, 0, fbm_at)["contents"]["value"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(text.contains("qualified as `noise.fbm(...)`"), "{text}");
        // Signature help keeps the qualified label as written.
        let inside = source.find("fbm(uv").unwrap() as u32 + 4;
        let help = signature_help(&analysis, 0, inside);
        assert_eq!(
            help["signatures"][0]["label"],
            "noise.fbm(p, [octaves], [salt])"
        );
    }

    #[test]
    fn import_completion_lists_sibling_modules() {
        let dir = std::env::temp_dir().join(format!("pf-lsp-import-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(
            dir.join("lib/helpers.pf"),
            "fn h() -> float { return 1.0; }\n",
        )
        .unwrap();
        std::fs::write(dir.join("main.pf"), "import \"\";\n").unwrap();
        let uri = format!("file://{}/main.pf", dir.display());
        let analysis = analyze(&uri, "import \"\";\n");
        let items = completion_items_at(&analysis, &uri, 0, 8);
        let labels: Vec<&str> = items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect();
        assert!(labels.contains(&"lib/helpers.pf"), "{labels:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn definition_points_at_declaration() {
        let analysis = analysis();
        let (line, col) = position_of("wave(uv");
        let result = definition(&analysis, "file:///demo.pf", line, col + 1);
        assert_eq!(result["uri"], "file:///demo.pf");
        assert_eq!(result["range"]["start"]["line"], 2);
        assert_eq!(result["range"]["start"]["character"], 3);
        let (line, col) = position_of("scale)");
        let result = definition(&analysis, "file:///demo.pf", line, col + 1);
        assert_eq!(result["range"]["start"]["line"], 0);
        let (line, col) = position_of("fbm(uv");
        assert_eq!(
            definition(&analysis, "file:///demo.pf", line, col + 1),
            Value::Null
        );
    }

    #[test]
    fn document_symbols_list_structure() {
        let symbols = document_symbols(&analysis());
        let names: Vec<&str> = symbols
            .as_array()
            .unwrap()
            .iter()
            .map(|symbol| symbol["name"].as_str().unwrap())
            .collect();
        for expected in ["scale", "gain", "wave", "plaster", "Demo", "main"] {
            assert!(
                names.contains(&expected),
                "missing symbol {expected}: {names:?}"
            );
        }
        assert!(!names.contains(&"amp"));
        assert!(!names.contains(&"t"));
    }

    #[test]
    fn references_and_rename_cover_resolved_occurrences() {
        let analysis = analysis();
        let (line, col) = position_of("wave(uv");
        let refs = references(&analysis, "file:///demo.pf", line, col + 1, true);
        assert_eq!(refs.as_array().unwrap().len(), 2);
        let refs = references(&analysis, "file:///demo.pf", line, col + 1, false);
        assert_eq!(refs.as_array().unwrap().len(), 1);

        let edit = rename_edits(&analysis, "file:///demo.pf", line, col + 1, "ripple").unwrap();
        let edits = edit["changes"]["file:///demo.pf"].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit["newText"] == "ripple"));
        assert!(rename_edits(&analysis, "file:///demo.pf", line, col + 1, "2bad").is_err());
        assert!(rename_edits(&analysis, "file:///demo.pf", line, col + 1, "scene").is_err());
        let (scene_line, scene_col) = position_of("scene \"Demo\"");
        assert!(
            rename_edits(
                &analysis,
                "file:///demo.pf",
                scene_line,
                scene_col + 1,
                "stage"
            )
            .is_err()
        );
    }

    #[test]
    fn rename_respects_shadowing() {
        let source = "\
param scale: float = 2.0;
fn wave(amp: float) -> float {
    let scale = amp;
    return scale;
}
scene \"Demo\" {
    layer main {
        color = mix(#000000, #FFFFFF, wave(scale));
    }
}
";
        let analysis = analyze("file:///demo.pf", source);
        // Rename the param from its layer use: local must not change.
        let edit = rename_edits(&analysis, "file:///demo.pf", 7, 44, "zoom").unwrap();
        let edits = edit["changes"]["file:///demo.pf"].as_array().unwrap();
        assert_eq!(edits.len(), 2, "{edits:?}");
    }

    #[test]
    fn signature_help_tracks_active_parameter() {
        let analysis = analysis();
        let (line, col) = position_of("wave(uv,");
        let help = signature_help(&analysis, line, col + "wave(uv, ".len() as u32);
        assert_eq!(
            help["signatures"][0]["label"],
            "fn wave(p: vec2, amp: float) -> float"
        );
        assert_eq!(help["activeParameter"], 1);
        assert_eq!(
            help["signatures"][0]["parameters"][1]["label"],
            "amp: float"
        );

        let (line, col) = position_of("fbm(uv");
        let help = signature_help(&analysis, line, col + "fbm(".len() as u32);
        assert_eq!(help["signatures"][0]["label"], "fbm(p, [octaves], [salt])");
        assert_eq!(help["activeParameter"], 0);

        let source = "scene \"S\" { layer m { color = mix(#000000, fbm(uv, 4), 0.5); } }";
        let analysis = analyze("x.pf", source);
        let col = source.find("fbm(uv, ").unwrap() as u32 + "fbm(uv, ".len() as u32;
        let help = signature_help(&analysis, 0, col);
        assert_eq!(help["signatures"][0]["label"], "fbm(p, [octaves], [salt])");
        assert_eq!(help["activeParameter"], 1);
        assert_eq!(signature_help(&analysis, 0, 0), Value::Null);
    }

    #[test]
    fn hover_shows_signatures() {
        let analysis = analysis();
        let (line, col) = position_of("fbm(uv");
        let result = hover(&analysis, line, col + 1);
        let value = result["contents"]["value"].as_str().unwrap();
        assert!(value.contains("fbm(p, [octaves], [salt])"), "{value}");
        let (line, col) = position_of("wave(uv");
        let result = hover(&analysis, line, col + 1);
        let value = result["contents"]["value"].as_str().unwrap();
        assert!(
            value.contains("fn wave(p: vec2, amp: float) -> float"),
            "{value}"
        );
    }

    #[test]
    fn formatting_returns_full_document_edit() {
        let messy = "scene \"S\" {\nlayer main {\ncolor = #FF0000;\n}\n}\n";
        let edits = formatting_edits(messy);
        let edits = edits.as_array().unwrap();
        assert_eq!(edits.len(), 1);
        let formatted = edits[0]["newText"].as_str().unwrap();
        assert!(formatted.contains("    layer main {"), "{formatted}");
        assert!(formatting_edits(formatted).as_array().unwrap().is_empty());
        assert!(formatting_edits("scene {").as_array().unwrap().is_empty());
    }

    #[test]
    fn diagnostics_multiple_positioned_with_code_and_quick_fix() {
        assert!(diagnostics(&analysis()).as_array().unwrap().is_empty());
        let broken = "scene \"S\" {\n    layer main {\n        color = nosuchfn(uv);\n    }\n}\n";
        let analysis = analyze("x.pf", broken);
        let diags = diagnostics(&analysis);
        let diags = diags.as_array().unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0]["severity"], 1);
        assert_eq!(diags[0]["code"], "E0301");
        assert_eq!(diags[0]["range"]["start"]["line"], 2);

        let typo = "scene \"S\" {\n    layer main {\n        color = mix(#000000, #FFFFFF, fbmm(uv));\n    }\n}\n";
        let analysis = analyze("x.pf", typo);
        let actions = code_actions(&analysis, "file:///demo.pf", None);
        let actions = actions.as_array().unwrap();
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0]["kind"], "quickfix");
        assert!(actions[0]["title"].as_str().unwrap().contains("fbm"));
    }

    #[test]
    fn semantic_tokens_and_document_links() {
        let source =
            "import \"lib/helpers.pf\";\nscene \"S\" { layer main { color = #FF0000; } }\n";
        let analysis = analyze("file:///proj/main.pf", source);
        let tokens = semantic_tokens(&analysis);
        let data = tokens["data"].as_array().unwrap();
        assert!(!data.is_empty());
        assert_eq!(data.len() % 5, 0);
        let links = document_links(&analysis, "file:///proj/main.pf");
        let links = links.as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["target"], "file:///proj/lib/helpers.pf");
    }

    #[test]
    fn incremental_change_applies_range_edit() {
        let document = "scene \"S\" {\n    layer main {\n        color = #FF0000;\n    }\n}\n";
        let change = json!({
            "range": {
                "start": {"line": 2, "character": 16},
                "end": {"line": 2, "character": 23},
            },
            "text": "#00FF00",
        });
        let next = apply_change(document, &change);
        assert!(next.contains("#00FF00"), "{next}");
        assert!(!next.contains("#FF0000"));
        // Full-document change still works.
        assert_eq!(apply_change(document, &json!({"text": "x"})), "x");
    }

    #[test]
    fn capabilities_advertise_all_providers() {
        let caps = capabilities();
        for key in [
            "textDocumentSync",
            "hoverProvider",
            "completionProvider",
            "definitionProvider",
            "documentSymbolProvider",
            "referencesProvider",
            "renameProvider",
            "documentFormattingProvider",
            "signatureHelpProvider",
            "codeActionProvider",
            "semanticTokensProvider",
            "documentLinkProvider",
        ] {
            assert!(!caps[key].is_null(), "missing capability {key}");
        }
        assert_eq!(caps["textDocumentSync"]["change"], 2);
    }
}
