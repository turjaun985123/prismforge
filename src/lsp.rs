//! PrismScript language server over stdio (JSON-RPC, Content-Length
//! framing). Supports initialize, shutdown, exit, document tracking
//! (didOpen/didChange/didClose with diagnostics), hover, completion,
//! go-to-definition, document symbols, references, rename,
//! formatting, and signature help.
//!
//! Positions are character-based; for the ASCII sources PrismScript
//! programs are written in this matches the LSP UTF-16 convention.
//! Symbol resolution is a source scan (declarations are found
//! syntactically), so it keeps working while a document is mid-edit
//! and does not type-check.

use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};

const KEYWORDS: &[&str] = &[
    "scene",
    "layer",
    "fn",
    "param",
    "const",
    "material",
    "palette",
    "let",
    "var",
    "if",
    "else",
    "for",
    "in",
    "return",
    "import",
    "resolution",
    "seed",
    "background",
    "effects",
    "export",
    "blend",
    "opacity",
    "particles",
    "simulation",
    "camera",
    "environment",
    "circle",
    "rectangle",
    "ring",
    "line",
    "range",
    "true",
    "false",
    "float",
    "int",
    "bool",
    "vec2",
    "vec3",
    "color",
];

/// Builtin variables available inside layers and functions.
const BUILTIN_VARIABLES: &[(&str, &str)] = &[
    ("uv", "vec2 — 0..1, origin top-left"),
    ("centered_uv", "vec2 — aspect-correct, origin center, +y up"),
    ("color", "color — assign the layer output color"),
    ("alpha", "float — assign the layer output alpha"),
];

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

// ---------------------------------------------------------------------------
// Source scanning: tokens, declarations, occurrences
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TokKind {
    Ident,
    Str,
    Sym(char),
}

#[derive(Clone, Debug)]
struct Tok {
    text: String,
    kind: TokKind,
    line: u32,
    col: u32,
    end_col: u32,
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Lightweight token scan for tooling: identifiers, strings, and
/// single-char symbols with positions. Comments, numbers, and color
/// literals are skipped; malformed input never fails the scan.
fn lex_tokens(source: &str) -> Vec<Tok> {
    let chars: Vec<char> = source.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0usize;
    let mut line = 0u32;
    let mut col = 0u32;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\n' {
            line += 1;
            col = 0;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            col += 1;
            i += 1;
            continue;
        }
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
                col += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            i += 2;
            col += 2;
            while i < chars.len() {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    i += 2;
                    col += 2;
                    break;
                }
                if chars[i] == '\n' {
                    line += 1;
                    col = 0;
                    i += 1;
                } else {
                    col += 1;
                    i += 1;
                }
            }
            continue;
        }
        if c == '"' {
            let start_col = col;
            i += 1;
            col += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != '"' && chars[i] != '\n' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    text.push(chars[i + 1]);
                    i += 2;
                    col += 2;
                } else {
                    text.push(chars[i]);
                    i += 1;
                    col += 1;
                }
            }
            if i < chars.len() && chars[i] == '"' {
                i += 1;
                col += 1;
            }
            toks.push(Tok {
                text,
                kind: TokKind::Str,
                line,
                col: start_col,
                end_col: col,
            });
            continue;
        }
        if c == '#' {
            // Color literal: skip the hex digits.
            i += 1;
            col += 1;
            while i < chars.len() && chars[i].is_ascii_hexdigit() {
                i += 1;
                col += 1;
            }
            continue;
        }
        if c.is_ascii_digit() {
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
                col += 1;
            }
            if i < chars.len()
                && chars[i] == '.'
                && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())
            {
                i += 1;
                col += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                    col += 1;
                }
            }
            continue;
        }
        if is_ident_start(c) {
            let start_col = col;
            let mut text = String::new();
            while i < chars.len() && is_ident_char(chars[i]) {
                text.push(chars[i]);
                i += 1;
                col += 1;
            }
            toks.push(Tok {
                text,
                kind: TokKind::Ident,
                line,
                col: start_col,
                end_col: col,
            });
            continue;
        }
        toks.push(Tok {
            text: c.to_string(),
            kind: TokKind::Sym(c),
            line,
            col,
            end_col: col + 1,
        });
        i += 1;
        col += 1;
    }
    toks
}

#[derive(Clone, Debug)]
struct Decl {
    name: String,
    /// scene | layer | function | param | parameter | const |
    /// material | palette | variable
    kind: &'static str,
    line: u32,
    col: u32,
    end_col: u32,
    detail: String,
    /// Full signature for functions, e.g. `fn wave(p: vec2) -> float`.
    signature: Option<String>,
    /// Parameter labels (`p: vec2`) for functions.
    params: Vec<String>,
}

impl Decl {
    fn new(name_tok: &Tok, kind: &'static str, detail: String) -> Self {
        Decl {
            name: name_tok.text.clone(),
            kind,
            line: name_tok.line,
            col: name_tok.col,
            end_col: name_tok.end_col,
            detail,
            signature: None,
            params: Vec::new(),
        }
    }
}

fn ident_at(toks: &[Tok], index: usize) -> Option<&Tok> {
    toks.get(index).filter(|t| t.kind == TokKind::Ident)
}

fn is_sym(toks: &[Tok], index: usize, symbol: char) -> bool {
    toks.get(index)
        .is_some_and(|t| t.kind == TokKind::Sym(symbol))
}

/// Scan a document for declarations: scene, layers, functions (with
/// their parameters), top-level params, consts, materials, palettes,
/// and let/var variables.
fn declarations(source: &str) -> Vec<Decl> {
    let toks = lex_tokens(source);
    let mut decls = Vec::new();
    let mut i = 0usize;
    while i < toks.len() {
        let tok = &toks[i];
        if tok.kind != TokKind::Ident {
            i += 1;
            continue;
        }
        match tok.text.as_str() {
            "scene" => {
                if let Some(name) = toks.get(i + 1).filter(|t| t.kind == TokKind::Str) {
                    let mut decl = Decl::new(name, "scene", "scene".to_string());
                    // Point at the name inside the quotes.
                    decl.col += 1;
                    decl.end_col = decl.end_col.saturating_sub(1);
                    decls.push(decl);
                }
            }
            "fn" => {
                if let Some(name) = ident_at(&toks, i + 1) {
                    let name = name.clone();
                    let mut params: Vec<(Tok, String)> = Vec::new();
                    let mut j = i + 2;
                    if is_sym(&toks, j, '(') {
                        j += 1;
                        while j < toks.len() && !is_sym(&toks, j, ')') {
                            if let Some(param) = ident_at(&toks, j) {
                                let param = param.clone();
                                let type_tok =
                                    ident_at(&toks, j + 2).filter(|_| is_sym(&toks, j + 1, ':'));
                                let ty = match type_tok {
                                    Some(type_tok) => {
                                        j += 2;
                                        type_tok.text.clone()
                                    }
                                    None => "float".to_string(),
                                };
                                params.push((param, ty));
                            }
                            j += 1;
                        }
                        j += 1; // past ')'
                    }
                    let return_tok = ident_at(&toks, j + 2)
                        .filter(|_| is_sym(&toks, j, '-') && is_sym(&toks, j + 1, '>'));
                    let return_type = return_tok
                        .map(|type_tok| type_tok.text.clone())
                        .unwrap_or_else(|| "float".to_string());
                    let labels: Vec<String> = params
                        .iter()
                        .map(|(param, ty)| format!("{}: {ty}", param.text))
                        .collect();
                    let signature =
                        format!("fn {}({}) -> {return_type}", name.text, labels.join(", "));
                    let mut decl = Decl::new(&name, "function", signature.clone());
                    decl.signature = Some(signature);
                    decl.params = labels;
                    decls.push(decl);
                    for (param, ty) in &params {
                        decls.push(Decl::new(
                            param,
                            "parameter",
                            format!("{}: {ty}", param.text),
                        ));
                    }
                }
            }
            "param" | "const" => {
                if let Some(name) = ident_at(&toks, i + 1) {
                    let kind = if tok.text == "param" {
                        "param"
                    } else {
                        "const"
                    };
                    let type_tok = ident_at(&toks, i + 3).filter(|_| is_sym(&toks, i + 2, ':'));
                    let detail = match type_tok {
                        Some(type_tok) => {
                            format!("{kind} {}: {}", name.text, type_tok.text)
                        }
                        None => format!("{kind} {}", name.text),
                    };
                    decls.push(Decl::new(name, kind, detail));
                }
            }
            "layer" | "material" | "palette" => {
                // A declaration is `keyword name {`; `material plaster;`
                // inside a 3D object is a use, not a declaration.
                let name = ident_at(&toks, i + 1).filter(|_| is_sym(&toks, i + 2, '{'));
                if let Some(name) = name {
                    let kind = match tok.text.as_str() {
                        "layer" => "layer",
                        "material" => "material",
                        _ => "palette",
                    };
                    decls.push(Decl::new(name, kind, format!("{kind} {}", name.text)));
                }
            }
            "let" | "var" => {
                if let Some(name) = ident_at(&toks, i + 1) {
                    decls.push(Decl::new(
                        name,
                        "variable",
                        format!("{} {}", tok.text, name.text),
                    ));
                }
            }
            _ => {}
        }
        i += 1;
    }
    decls
}

/// Identifier at a position: (word, line, start_col, end_col).
fn word_at(source: &str, line: u32, character: u32) -> Option<(String, u32, u32, u32)> {
    let text = source.lines().nth(line as usize)?;
    let chars: Vec<char> = text.chars().collect();
    let mut index = (character as usize).min(chars.len());
    if index == chars.len() || !is_ident_char(chars[index]) {
        if index == 0 || !is_ident_char(chars[index - 1]) {
            return None;
        }
        index -= 1;
    }
    if !is_ident_start(chars[index]) && !chars[index].is_ascii_digit() {
        return None;
    }
    let mut start = index;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = index + 1;
    while end < chars.len() && is_ident_char(chars[end]) {
        end += 1;
    }
    if !is_ident_start(chars[start]) {
        return None;
    }
    Some((
        chars[start..end].iter().collect(),
        line,
        start as u32,
        end as u32,
    ))
}

/// All identifier occurrences of `name` as (line, start_col, end_col).
/// Strings and comments do not count.
fn occurrences(source: &str, name: &str) -> Vec<(u32, u32, u32)> {
    lex_tokens(source)
        .into_iter()
        .filter(|t| t.kind == TokKind::Ident && t.text == name)
        .map(|t| (t.line, t.col, t.end_col))
        .collect()
}

fn range_json(line: u32, start_col: u32, end_col: u32) -> Value {
    json!({
        "start": {"line": line, "character": start_col},
        "end": {"line": line, "character": end_col},
    })
}

fn location_json(uri: &str, line: u32, start_col: u32, end_col: u32) -> Value {
    json!({"uri": uri, "range": range_json(line, start_col, end_col)})
}

// ---------------------------------------------------------------------------
// Builtin signatures
// ---------------------------------------------------------------------------

/// Curated parameter names for builtins; anything unlisted falls back
/// to `arg1`, `arg2`, ... Optional parameters (past `min_args`) are
/// shown in brackets.
fn builtin_param_labels(name: &str, min_args: usize, max_args: usize) -> Vec<String> {
    let named: &[&str] = match name {
        "mix" | "lerp" => &["a", "b", "t"],
        "clamp" => &["x", "min", "max"],
        "smoothstep" => &["edge0", "edge1", "x"],
        "vec2" => &["x", "y"],
        "vec3" => &["x", "y", "z"],
        "pow" => &["x", "y"],
        "min" | "max" | "dot" | "distance" | "sdf_union" | "sdf_intersection"
        | "sdf_difference" => &["a", "b"],
        "atan2" => &["y", "x"],
        "step" => &["edge", "x"],
        "remap" => &["x", "in_min", "in_max", "out_min", "out_max"],
        "rgb" | "hsv" => &["r", "g", "b"],
        "rotate" => &["p", "angle"],
        "random" => &["seed", "salt"],
        "fbm" | "ridged" => &["p", "octaves"],
        "noise" | "worley" | "curl" | "sample_field" => &["p"],
        "length" | "normalize" => &["v"],
        "luminance" => &["color"],
        "glow" => &["d", "intensity"],
        "sd_circle" => &["p", "radius"],
        "sd_box" => &["p", "size"],
        "sd_ring" => &["p", "radius", "width"],
        "sd_segment" => &["p", "a", "b", "width"],
        "sdf_smooth_union" => &["a", "b", "k"],
        "gradient" | "palette" => &["palette", "t"],
        "domain_warp" => &["p", "strength"],
        _ => &[],
    };
    (0..max_args)
        .map(|index| {
            let label = if named.len() == max_args {
                named[index].to_string()
            } else {
                format!("arg{}", index + 1)
            };
            if index >= min_args {
                format!("[{label}]")
            } else {
                label
            }
        })
        .collect()
}

fn builtin_signature(name: &str, min_args: usize, max_args: usize) -> String {
    format!(
        "{name}({})",
        builtin_param_labels(name, min_args, max_args).join(", ")
    )
}

fn builtin_lookup(name: &str) -> Option<(&'static str, usize, usize)> {
    crate::script::builtin_signatures()
        .into_iter()
        .find(|(builtin, _, _)| *builtin == name)
}

// ---------------------------------------------------------------------------
// Language features (pure helpers over document text)
// ---------------------------------------------------------------------------

fn completion_items(source: &str) -> Value {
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
    // User declarations first so they shadow builtins/keywords.
    for decl in declarations(source) {
        let kind = match decl.kind {
            "function" => 3,
            "layer" => 9,
            "material" | "palette" => 7,
            "const" => 21,
            "param" | "parameter" | "variable" => 6,
            _ => continue,
        };
        push(&mut items, &decl.name, kind, &decl.detail);
    }
    for (name, detail) in BUILTIN_VARIABLES {
        push(&mut items, name, 6, detail);
    }
    for (name, min_args, max_args) in crate::script::builtin_signatures() {
        let signature = builtin_signature(name, min_args, max_args);
        push(&mut items, name, 3, &signature);
    }
    for keyword in KEYWORDS {
        push(&mut items, keyword, 14, "keyword");
    }
    Value::Array(items)
}

fn document_symbols(source: &str) -> Value {
    // SymbolKind: 2 Module, 3 Namespace, 5 Class, 10 Enum,
    // 12 Function, 13 Variable, 14 Constant.
    let symbols: Vec<Value> = declarations(source)
        .into_iter()
        .filter_map(|decl| {
            let kind = match decl.kind {
                "scene" => 2,
                "layer" => 3,
                "material" => 5,
                "palette" => 10,
                "function" => 12,
                "param" => 13,
                "const" => 14,
                _ => return None,
            };
            let range = range_json(decl.line, decl.col, decl.end_col);
            Some(json!({
                "name": decl.name,
                "detail": decl.detail,
                "kind": kind,
                "range": range,
                "selectionRange": range,
            }))
        })
        .collect();
    Value::Array(symbols)
}

fn definition(source: &str, uri: &str, line: u32, character: u32) -> Value {
    let Some((word, _, _, _)) = word_at(source, line, character) else {
        return Value::Null;
    };
    match declarations(source).into_iter().find(|d| d.name == word) {
        Some(decl) => location_json(uri, decl.line, decl.col, decl.end_col),
        None => Value::Null,
    }
}

fn references(source: &str, uri: &str, line: u32, character: u32, include_decl: bool) -> Value {
    let Some((word, _, _, _)) = word_at(source, line, character) else {
        return Value::Array(Vec::new());
    };
    let decl_pos = declarations(source)
        .into_iter()
        .find(|d| d.name == word)
        .map(|d| (d.line, d.col, d.end_col));
    let locations: Vec<Value> = occurrences(source, &word)
        .into_iter()
        .filter(|pos| include_decl || Some(*pos) != decl_pos)
        .map(|(l, start, end)| location_json(uri, l, start, end))
        .collect();
    Value::Array(locations)
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if is_ident_start(first) => {}
        _ => return false,
    }
    name.chars().all(is_ident_char) && !KEYWORDS.contains(&name)
}

fn rename_edits(
    source: &str,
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
    let Some((word, _, _, _)) = word_at(source, line, character) else {
        return Err("no identifier at the rename position".to_string());
    };
    if KEYWORDS.contains(&word.as_str()) {
        return Err(format!("keyword '{word}' cannot be renamed"));
    }
    let edits: Vec<Value> = occurrences(source, &word)
        .into_iter()
        .map(|(l, start, end)| json!({"range": range_json(l, start, end), "newText": new_name}))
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
            // A trailing newline puts the document end on a fresh line.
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

/// Innermost call enclosing the position: (function name, commas so
/// far at that call's nesting level).
fn enclosing_call(source: &str, line: u32, character: u32) -> Option<(String, usize)> {
    let mut prefix = String::new();
    for (index, text) in source.lines().enumerate() {
        if (index as u32) < line {
            prefix.push_str(text);
            prefix.push('\n');
        } else if (index as u32) == line {
            prefix.extend(text.chars().take(character as usize));
            break;
        }
    }
    let chars: Vec<char> = prefix.chars().collect();
    // Stack of (callee name if known, commas at this level).
    let mut stack: Vec<(Option<String>, usize)> = Vec::new();
    let mut pending_ident: Option<String> = None;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' && chars[i] != '\n' {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            pending_ident = None;
            continue;
        }
        if is_ident_start(c) {
            let mut ident = String::new();
            while i < chars.len() && is_ident_char(chars[i]) {
                ident.push(chars[i]);
                i += 1;
            }
            pending_ident = Some(ident);
            continue;
        }
        match c {
            '(' => {
                stack.push((pending_ident.take(), 0));
            }
            ')' => {
                stack.pop();
                pending_ident = None;
            }
            ',' => {
                if let Some(frame) = stack.last_mut() {
                    frame.1 += 1;
                }
                pending_ident = None;
            }
            c if c.is_whitespace() => {}
            _ => {
                pending_ident = None;
            }
        }
        i += 1;
    }
    let (name, commas) = stack.pop()?;
    Some((name?, commas))
}

fn signature_help(source: &str, line: u32, character: u32) -> Value {
    let Some((name, commas)) = enclosing_call(source, line, character) else {
        return Value::Null;
    };
    let (label, params) = if let Some(decl) = declarations(source)
        .into_iter()
        .find(|d| d.kind == "function" && d.name == name)
    {
        let label = decl.signature.unwrap_or(decl.detail);
        (label, decl.params)
    } else if let Some((builtin, min_args, max_args)) = builtin_lookup(&name) {
        (
            builtin_signature(builtin, min_args, max_args),
            builtin_param_labels(builtin, min_args, max_args),
        )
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

fn hover(source: &str, line: u32, character: u32) -> Value {
    let markdown = |value: String| json!({"contents": {"kind": "markdown", "value": value}});
    if let Some((word, _, _, _)) = word_at(source, line, character) {
        if let Some(decl) = declarations(source).into_iter().find(|d| d.name == word) {
            let kind = decl.kind;
            let heading = decl.signature.unwrap_or(decl.detail);
            return markdown(format!(
                "```prismscript\n{heading}\n```\n\n{} declared in this document.",
                kind
            ));
        }
        if let Some((name, min_args, max_args)) = builtin_lookup(&word) {
            let arity = if min_args == max_args {
                format!(
                    "{min_args} argument{}",
                    if min_args == 1 { "" } else { "s" }
                )
            } else {
                format!("{min_args}-{max_args} arguments")
            };
            return markdown(format!(
                "```prismscript\n{}\n```\n\nBuiltin function ({arity}).",
                builtin_signature(name, min_args, max_args)
            ));
        }
        if let Some((_, detail)) = BUILTIN_VARIABLES.iter().find(|(name, _)| *name == word) {
            return markdown(format!("```prismscript\n{word}\n```\n\n{detail}"));
        }
        if KEYWORDS.contains(&word.as_str()) {
            return markdown(format!("`{word}` — PrismScript keyword."));
        }
    }
    // Fallback (previous behaviour): list every builtin.
    markdown(format!(
        "PrismScript builtins: {}",
        crate::script::builtin_names().join(", ")
    ))
}

fn diagnostics(source: &str) -> Value {
    match crate::script::compile(source) {
        Ok(_) => Value::Array(Vec::new()),
        Err(error) => {
            let message = error.to_string();
            // Compiler diagnostics carry "--> line:col" (1-based).
            let (line, col) = message
                .lines()
                .find_map(|text| text.trim().strip_prefix("-->"))
                .and_then(|rest| {
                    let (line, col) = rest.trim().split_once(':')?;
                    Some((
                        line.trim().parse::<u32>().ok()?.saturating_sub(1),
                        col.trim().parse::<u32>().ok()?.saturating_sub(1),
                    ))
                })
                .unwrap_or((0, 0));
            json!([{
                "range": range_json(line, col, col + 1),
                "severity": 1,
                "source": "prismforge",
                "message": message,
            }])
        }
    }
}

fn capabilities() -> Value {
    json!({
        "textDocumentSync": {"openClose": true, "change": 1},
        "hoverProvider": true,
        "completionProvider": {"resolveProvider": false},
        "definitionProvider": true,
        "documentSymbolProvider": true,
        "referencesProvider": true,
        "renameProvider": true,
        "documentFormattingProvider": true,
        "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
    })
}

// ---------------------------------------------------------------------------
// Server loop
// ---------------------------------------------------------------------------

fn publish_diagnostics(writer: &mut impl Write, uri: &str, source: &str) -> Result<()> {
    send(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "diagnostics": diagnostics(source)},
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

pub fn serve_lsp() -> Result<()> {
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut writer = std::io::stdout().lock();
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
                    publish_diagnostics(&mut writer, &uri, text)?;
                }
            }
            "textDocument/didChange" => {
                // Full-document sync: the last change carries the
                // whole new text.
                let text = params
                    .get("contentChanges")
                    .and_then(Value::as_array)
                    .and_then(|changes| changes.last())
                    .and_then(|change| change.get("text"))
                    .and_then(Value::as_str);
                if let (Some(uri), Some(text)) = (document_uri(&params), text) {
                    documents.insert(uri.clone(), text.to_string());
                    publish_diagnostics(&mut writer, &uri, text)?;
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
            | "textDocument/signatureHelp" => {
                let Some(id) = &id else { continue };
                let uri = document_uri(&params).unwrap_or_default();
                let Some(source) = documents.get(&uri) else {
                    // Unknown document: empty result, not an error.
                    let empty = match method.as_str() {
                        "textDocument/completion"
                        | "textDocument/documentSymbol"
                        | "textDocument/references"
                        | "textDocument/formatting" => Value::Array(Vec::new()),
                        _ => Value::Null,
                    };
                    send_result(&mut writer, id, empty)?;
                    continue;
                };
                let (_, line, character) =
                    document_position(&params).unwrap_or((uri.clone(), 0, 0));
                match method.as_str() {
                    "textDocument/hover" => {
                        send_result(&mut writer, id, hover(source, line, character))?
                    }
                    "textDocument/completion" => {
                        send_result(&mut writer, id, completion_items(source))?
                    }
                    "textDocument/definition" => {
                        send_result(&mut writer, id, definition(source, &uri, line, character))?
                    }
                    "textDocument/documentSymbol" => {
                        send_result(&mut writer, id, document_symbols(source))?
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
                            references(source, &uri, line, character, include_decl),
                        )?
                    }
                    "textDocument/rename" => {
                        let new_name = params
                            .get("newName")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        match rename_edits(source, &uri, line, character, new_name) {
                            Ok(edit) => send_result(&mut writer, id, edit)?,
                            Err(message) => send_error(&mut writer, id, -32602, &message)?,
                        }
                    }
                    "textDocument/formatting" => {
                        send_result(&mut writer, id, formatting_edits(source))?
                    }
                    _ => send_result(&mut writer, id, signature_help(source, line, character))?,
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
        let (line, col) = position_of("wave(uv");
        let (word, word_line, start, end) = word_at(SAMPLE, line, col + 2).unwrap();
        assert_eq!(word, "wave");
        assert_eq!(word_line, line);
        assert_eq!((start, end), (col, col + 4));
        // Cursor just past the word still resolves it.
        assert_eq!(word_at(SAMPLE, line, col + 4).unwrap().0, "wave");
        assert!(word_at(SAMPLE, 0, 0).is_some()); // "param"
        assert!(word_at("  \n", 0, 1).is_none());
    }

    #[test]
    fn declarations_cover_all_kinds() {
        let decls = declarations(SAMPLE);
        let find = |name: &str| decls.iter().find(|d| d.name == name).unwrap();
        assert_eq!(find("scale").kind, "param");
        assert_eq!(find("gain").kind, "const");
        assert_eq!(find("wave").kind, "function");
        assert_eq!(
            find("wave").signature.as_deref(),
            Some("fn wave(p: vec2, amp: float) -> float")
        );
        assert_eq!(find("p").kind, "parameter");
        assert_eq!(find("amp").kind, "parameter");
        assert_eq!(find("plaster").kind, "material");
        assert_eq!(find("Demo").kind, "scene");
        assert_eq!(find("main").kind, "layer");
        assert_eq!(find("t").kind, "variable");
    }

    #[test]
    fn material_use_is_not_a_declaration() {
        let source = "scene \"S\" {\n    box b { material plaster; }\n}\n";
        assert!(
            declarations(source).iter().all(|d| d.kind != "material"),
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
        assert_eq!(find("fbm")["detail"], "fbm(p, [octaves])");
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
    fn definition_points_at_declaration() {
        let (line, col) = position_of("wave(uv");
        let result = definition(SAMPLE, "file:///demo.pf", line, col + 1);
        assert_eq!(result["uri"], "file:///demo.pf");
        assert_eq!(result["range"]["start"]["line"], 2);
        assert_eq!(result["range"]["start"]["character"], 3);
        let (line, col) = position_of("scale)");
        let result = definition(SAMPLE, "file:///demo.pf", line, col + 1);
        assert_eq!(result["range"]["start"]["line"], 0);
        // Builtins have no in-document definition.
        let (line, col) = position_of("fbm(uv");
        assert_eq!(
            definition(SAMPLE, "file:///demo.pf", line, col + 1),
            Value::Null
        );
    }

    #[test]
    fn document_symbols_list_structure() {
        let symbols = document_symbols(SAMPLE);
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
        // Function parameters and locals stay out of the outline.
        assert!(!names.contains(&"amp"));
        assert!(!names.contains(&"t"));
    }

    #[test]
    fn references_and_rename_cover_all_occurrences() {
        let (line, col) = position_of("wave(uv");
        let refs = references(SAMPLE, "file:///demo.pf", line, col + 1, true);
        assert_eq!(refs.as_array().unwrap().len(), 2);
        let refs = references(SAMPLE, "file:///demo.pf", line, col + 1, false);
        assert_eq!(refs.as_array().unwrap().len(), 1);

        let edit = rename_edits(SAMPLE, "file:///demo.pf", line, col + 1, "ripple").unwrap();
        let edits = edit["changes"]["file:///demo.pf"].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit["newText"] == "ripple"));
        assert!(rename_edits(SAMPLE, "file:///demo.pf", line, col + 1, "2bad").is_err());
        assert!(rename_edits(SAMPLE, "file:///demo.pf", line, col + 1, "scene").is_err());
        let (scene_line, scene_col) = position_of("scene \"Demo\"");
        assert!(
            rename_edits(
                SAMPLE,
                "file:///demo.pf",
                scene_line,
                scene_col + 1,
                "stage"
            )
            .is_err()
        );
    }

    #[test]
    fn signature_help_tracks_active_parameter() {
        let (line, col) = position_of("wave(uv,");
        let help = signature_help(SAMPLE, line, col + "wave(uv, ".len() as u32);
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
        let help = signature_help(SAMPLE, line, col + "fbm(".len() as u32);
        assert_eq!(help["signatures"][0]["label"], "fbm(p, [octaves])");
        assert_eq!(help["activeParameter"], 0);

        // Nested call: innermost wins, commas are per-level.
        let source = "scene \"S\" { layer m { color = mix(#000000, fbm(uv, 4), 0.5); } }";
        let col = source.find("fbm(uv, ").unwrap() as u32 + "fbm(uv, ".len() as u32;
        let help = signature_help(source, 0, col);
        assert_eq!(help["signatures"][0]["label"], "fbm(p, [octaves])");
        assert_eq!(help["activeParameter"], 1);
        assert_eq!(signature_help(SAMPLE, 0, 0), Value::Null);
    }

    #[test]
    fn hover_shows_signatures() {
        let (line, col) = position_of("fbm(uv");
        let result = hover(SAMPLE, line, col + 1);
        let value = result["contents"]["value"].as_str().unwrap();
        assert!(value.contains("fbm(p, [octaves])"), "{value}");
        let (line, col) = position_of("wave(uv");
        let result = hover(SAMPLE, line, col + 1);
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
        // Already formatted: no edits. Broken code: no edits.
        assert!(formatting_edits(formatted).as_array().unwrap().is_empty());
        assert!(formatting_edits("scene {").as_array().unwrap().is_empty());
    }

    #[test]
    fn diagnostics_empty_for_valid_and_positioned_for_broken() {
        assert!(diagnostics(SAMPLE).as_array().unwrap().is_empty());
        let broken = "scene \"S\" {\n    layer main {\n        color = nosuchfn(uv);\n    }\n}\n";
        let diags = diagnostics(broken);
        let diags = diags.as_array().unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0]["severity"], 1);
        assert_eq!(diags[0]["range"]["start"]["line"], 2);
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
        ] {
            assert!(!caps[key].is_null(), "missing capability {key}");
        }
    }
}
