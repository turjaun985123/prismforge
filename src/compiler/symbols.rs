//! Resolved symbol table (V3 P1): declarations and occurrences
//! built from the shared compiler token stream, enriched with AST
//! signatures when the document parses. Occurrences resolve to a
//! symbol id by scope (innermost enclosing block wins, so shadowing
//! locals/parameters resolve correctly), which is what LSP
//! definition/references/rename operate on — not textual matches.

use super::lexer::{Token, TokenKind, ident_name, is_symbol};
use super::types::{is_keyword, is_type_name};
use crate::script::{ProgramAst, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Scene,
    Layer,
    Function,
    Param,
    Parameter,
    Const,
    Material,
    Palette,
    Struct,
    Variable,
    Texture,
    RenderTarget,
    Pass,
}

impl SymbolKind {
    pub fn name(self) -> &'static str {
        match self {
            SymbolKind::Scene => "scene",
            SymbolKind::Layer => "layer",
            SymbolKind::Function => "function",
            SymbolKind::Param => "param",
            SymbolKind::Parameter => "parameter",
            SymbolKind::Const => "const",
            SymbolKind::Material => "material",
            SymbolKind::Palette => "palette",
            SymbolKind::Struct => "struct",
            SymbolKind::Variable => "variable",
            SymbolKind::Texture => "texture",
            SymbolKind::RenderTarget => "render_target",
            SymbolKind::Pass => "pass",
        }
    }

    /// Top-level declarations are visible throughout the file.
    fn is_top_level(self) -> bool {
        !matches!(self, SymbolKind::Parameter | SymbolKind::Variable)
    }
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub id: usize,
    pub name: String,
    pub kind: SymbolKind,
    pub decl_span: Span,
    pub detail: String,
    pub signature: Option<String>,
    pub params: Vec<String>,
    /// Byte range where the symbol is visible.
    pub scope: Span,
}

#[derive(Clone, Debug)]
pub struct Occurrence {
    pub span: Span,
    pub name: String,
    pub symbol: Option<usize>,
    pub is_decl: bool,
}

/// Matching-brace spans: for each `{` token index, the span of the
/// whole block; also the enclosing block span per token index.
fn block_spans(tokens: &[Token], source_len: usize) -> Vec<Span> {
    let whole = Span {
        start: 0,
        end: source_len,
    };
    let mut enclosing = vec![whole; tokens.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if is_symbol(token, '{') {
            stack.push(index);
        } else if is_symbol(token, '}') {
            if let Some(open) = stack.pop() {
                let span = Span {
                    start: tokens[open].span.start,
                    end: token.span.end,
                };
                for slot in enclosing.iter_mut().take(index + 1).skip(open) {
                    // Innermost wins: later (deeper) blocks overwrite
                    // only slots not already claimed by a deeper one.
                    if slot.end - slot.start >= span.end - span.start {
                        *slot = span;
                    }
                }
            }
        }
    }
    enclosing
}

fn ident_at(tokens: &[Token], index: usize) -> Option<&Token> {
    tokens
        .get(index)
        .filter(|token| matches!(token.kind, TokenKind::Ident(_)))
}

fn sym_at(tokens: &[Token], index: usize, symbol: char) -> bool {
    tokens
        .get(index)
        .is_some_and(|token| is_symbol(token, symbol))
}

/// Build symbols + resolved occurrences. `ast` (when the document
/// parses) enriches function/param details from the real parser;
/// the token scan keeps declarations available mid-edit.
pub(crate) fn build(
    source_len: usize,
    tokens: &[Token],
    ast: Option<&ProgramAst>,
) -> (Vec<Symbol>, Vec<Occurrence>) {
    let enclosing = block_spans(tokens, source_len);
    let whole = Span {
        start: 0,
        end: source_len,
    };
    let mut symbols: Vec<Symbol> = Vec::new();
    let mut decl_token: Vec<Option<usize>> = vec![None; tokens.len()];
    let mut push = |symbols: &mut Vec<Symbol>,
                    token_index: usize,
                    name: String,
                    kind: SymbolKind,
                    decl_span: Span,
                    detail: String,
                    scope: Span|
     -> usize {
        let id = symbols.len();
        symbols.push(Symbol {
            id,
            name,
            kind,
            decl_span,
            detail,
            signature: None,
            params: Vec::new(),
            scope,
        });
        decl_token[token_index] = Some(id);
        id
    };

    let mut i = 0usize;
    while i < tokens.len() {
        let Some(word) = ident_name(&tokens[i]) else {
            i += 1;
            continue;
        };
        // `pub fn/const/param/material` — visibility prefix.
        let kw_index = if word == "pub" && ident_at(tokens, i + 1).is_some() {
            i + 1
        } else {
            i
        };
        let keyword = ident_name(&tokens[kw_index]).unwrap_or("");
        match keyword {
            "scene" => {
                if let Some(name) = tokens
                    .get(kw_index + 1)
                    .filter(|t| matches!(t.kind, TokenKind::Str(_)))
                {
                    if let TokenKind::Str(text) = &name.kind {
                        let span = Span {
                            start: name.span.start + 1,
                            end: name.span.end.saturating_sub(1),
                        };
                        push(
                            &mut symbols,
                            kw_index + 1,
                            text.clone(),
                            SymbolKind::Scene,
                            span,
                            "scene".to_string(),
                            whole,
                        );
                    }
                }
            }
            "fn" => {
                if let Some(name) = ident_at(tokens, kw_index + 1) {
                    let name = name.clone();
                    let mut params: Vec<(usize, Token, String)> = Vec::new();
                    let mut j = kw_index + 2;
                    if sym_at(tokens, j, '(') {
                        j += 1;
                        while j < tokens.len() && !sym_at(tokens, j, ')') {
                            if let Some(param) = ident_at(tokens, j) {
                                let param = param.clone();
                                let param_index = j;
                                let ty = if sym_at(tokens, j + 1, ':') {
                                    let ty = ident_at(tokens, j + 2)
                                        .and_then(ident_name)
                                        .unwrap_or("float")
                                        .to_string();
                                    j += 2; // skip `: type`
                                    ty
                                } else {
                                    "float".to_string()
                                };
                                params.push((param_index, param, ty));
                            }
                            j += 1;
                        }
                        j += 1;
                    }
                    // Return type after `->`.
                    let return_type =
                        if matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::Arrow)) {
                            ident_at(tokens, j + 1)
                                .and_then(ident_name)
                                .unwrap_or("float")
                                .to_string()
                        } else {
                            "float".to_string()
                        };
                    // Body block span scopes the parameters.
                    let body_scope = (j..tokens.len())
                        .find(|index| sym_at(tokens, *index, '{'))
                        .map(|index| enclosing[index])
                        .unwrap_or(whole);
                    let labels: Vec<String> = params
                        .iter()
                        .map(|(_, param, ty)| format!("{}: {ty}", ident_name(param).unwrap_or("")))
                        .collect();
                    let signature = format!(
                        "fn {}({}) -> {return_type}",
                        ident_name(&name).unwrap_or(""),
                        labels.join(", ")
                    );
                    let id = push(
                        &mut symbols,
                        kw_index + 1,
                        ident_name(&name).unwrap_or("").to_string(),
                        SymbolKind::Function,
                        name.span,
                        signature.clone(),
                        whole,
                    );
                    symbols[id].signature = Some(signature);
                    symbols[id].params = labels;
                    for (index, param, ty) in &params {
                        push(
                            &mut symbols,
                            *index,
                            ident_name(param).unwrap_or("").to_string(),
                            SymbolKind::Parameter,
                            param.span,
                            format!("{}: {ty}", ident_name(param).unwrap_or("")),
                            body_scope,
                        );
                    }
                }
            }
            "param" | "const" => {
                if let Some(name) = ident_at(tokens, kw_index + 1) {
                    let kind = if keyword == "param" {
                        SymbolKind::Param
                    } else {
                        SymbolKind::Const
                    };
                    let detail = if sym_at(tokens, kw_index + 2, ':') {
                        match ident_at(tokens, kw_index + 3).and_then(ident_name) {
                            Some(ty) => {
                                format!("{keyword} {}: {ty}", ident_name(name).unwrap_or(""))
                            }
                            None => format!("{keyword} {}", ident_name(name).unwrap_or("")),
                        }
                    } else {
                        format!("{keyword} {}", ident_name(name).unwrap_or(""))
                    };
                    let name = name.clone();
                    push(
                        &mut symbols,
                        kw_index + 1,
                        ident_name(&name).unwrap_or("").to_string(),
                        kind,
                        name.span,
                        detail,
                        whole,
                    );
                }
            }
            "pass" | "pass_template" => {
                if let Some(name) = ident_at(tokens, kw_index + 1) {
                    let name = name.clone();
                    push(
                        &mut symbols,
                        kw_index + 1,
                        ident_name(&name).unwrap_or("").to_string(),
                        SymbolKind::Pass,
                        name.span,
                        format!("{keyword} {}", ident_name(&name).unwrap_or("")),
                        whole,
                    );
                }
            }
            "render_target" => {
                if let Some(name) = ident_at(tokens, kw_index + 1) {
                    let name = name.clone();
                    push(
                        &mut symbols,
                        kw_index + 1,
                        ident_name(&name).unwrap_or("").to_string(),
                        SymbolKind::RenderTarget,
                        name.span,
                        format!("render_target {}", ident_name(&name).unwrap_or("")),
                        whole,
                    );
                }
            }
            "layer" | "material" | "palette" | "struct" | "texture" => {
                // Declaration is `keyword name {`; `material x;`
                // inside an object is a use.
                if sym_at(tokens, kw_index + 2, '{') {
                    if let Some(name) = ident_at(tokens, kw_index + 1) {
                        let kind = match keyword {
                            "layer" => SymbolKind::Layer,
                            "material" => SymbolKind::Material,
                            "struct" => SymbolKind::Struct,
                            "texture" => SymbolKind::Texture,
                            _ => SymbolKind::Palette,
                        };
                        let name = name.clone();
                        push(
                            &mut symbols,
                            kw_index + 1,
                            ident_name(&name).unwrap_or("").to_string(),
                            kind,
                            name.span,
                            format!("{keyword} {}", ident_name(&name).unwrap_or("")),
                            whole,
                        );
                    }
                }
            }
            "let" | "var" => {
                if let Some(name) = ident_at(tokens, kw_index + 1) {
                    let name = name.clone();
                    push(
                        &mut symbols,
                        kw_index + 1,
                        ident_name(&name).unwrap_or("").to_string(),
                        SymbolKind::Variable,
                        name.span,
                        format!("{keyword} {}", ident_name(&name).unwrap_or("")),
                        enclosing[kw_index],
                    );
                }
            }
            "for" => {
                if let Some(name) = ident_at(tokens, kw_index + 1) {
                    let name = name.clone();
                    // Loop variable scopes to the loop body block.
                    let scope = (kw_index..tokens.len())
                        .find(|index| sym_at(tokens, *index, '{'))
                        .map(|index| enclosing[index])
                        .unwrap_or(enclosing[kw_index]);
                    push(
                        &mut symbols,
                        kw_index + 1,
                        ident_name(&name).unwrap_or("").to_string(),
                        SymbolKind::Variable,
                        name.span,
                        format!("for {}", ident_name(&name).unwrap_or("")),
                        scope,
                    );
                }
            }
            _ => {}
        }
        i = kw_index + 1;
    }

    // AST enrichment: exact signatures/details from the parser.
    if let Some(ast) = ast {
        for function in &ast.functions {
            if let Some(symbol) = symbols
                .iter_mut()
                .find(|s| s.kind == SymbolKind::Function && s.name == function.name)
            {
                let labels: Vec<String> = function
                    .params
                    .iter()
                    .map(|(name, ty)| format!("{name}: {ty}"))
                    .collect();
                let signature = format!(
                    "fn {}({}) -> {}",
                    function.name,
                    labels.join(", "),
                    function.return_type
                );
                symbol.detail = signature.clone();
                symbol.signature = Some(signature);
                symbol.params = labels;
            }
        }
        for (info, _) in &ast.params {
            if let Some(symbol) = symbols
                .iter_mut()
                .find(|s| s.kind == SymbolKind::Param && s.name == info.name)
            {
                symbol.detail = format!("param {}: {}", info.name, info.ty);
            }
        }
    }

    // Resolve occurrences.
    let mut occurrences = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if let Some(id) = decl_token[index] {
            occurrences.push(Occurrence {
                span: symbols[id].decl_span,
                name: symbols[id].name.clone(),
                symbol: Some(id),
                is_decl: true,
            });
            continue;
        }
        let Some(name) = ident_name(token) else {
            continue;
        };
        if is_keyword(name) || is_type_name(name) {
            continue;
        }
        // Member access `p.x` / qualified `noise.fbm`: the member
        // is not a free identifier (the qualifier is).
        if index > 0 && sym_at(tokens, index - 1, '.') {
            continue;
        }
        // Named-argument label `fbm(p: uv)` or declaration type.
        if sym_at(tokens, index + 1, ':')
            && (index == 0 || sym_at(tokens, index - 1, '(') || sym_at(tokens, index - 1, ','))
        {
            continue;
        }
        let resolved = symbols
            .iter()
            .filter(|symbol| symbol.name == name)
            .filter(|symbol| {
                symbol.scope.start <= token.span.start && token.span.start < symbol.scope.end
            })
            .filter(|symbol| {
                symbol.kind.is_top_level() || symbol.decl_span.start <= token.span.start
            })
            .min_by_key(|symbol| {
                (
                    symbol.scope.end - symbol.scope.start,
                    // Latest declaration wins among equal scopes.
                    usize::MAX - symbol.decl_span.start,
                )
            })
            .map(|symbol| symbol.id);
        occurrences.push(Occurrence {
            span: token.span,
            name: name.to_string(),
            symbol: resolved,
            is_decl: false,
        });
    }
    (symbols, occurrences)
}

#[cfg(test)]
mod tests {
    use super::super::lexer::lex_recovering;
    use super::*;

    const SAMPLE: &str = "\
param scale: float = 2.0;
fn wave(p: vec2, amp: float) -> float {
    let scale = amp;
    return sin(p.x * scale);
}
scene \"Demo\" {
    layer main {
        let t = wave(uv, scale);
        color = mix(#000000, #FFFFFF, t);
    }
}
";

    #[test]
    fn shadowing_resolves_to_innermost_symbol() {
        let (tokens, errors) = lex_recovering(SAMPLE);
        assert!(errors.is_empty());
        let ast = crate::script::parse(SAMPLE).ok();
        let (symbols, occurrences) = build(SAMPLE.len(), &tokens, ast.as_ref());
        let scale_symbols: Vec<&Symbol> = symbols.iter().filter(|s| s.name == "scale").collect();
        assert_eq!(scale_symbols.len(), 2, "param + shadowing local");
        let uses: Vec<&Occurrence> = occurrences
            .iter()
            .filter(|o| o.name == "scale" && !o.is_decl)
            .collect();
        assert_eq!(uses.len(), 2);
        // Inside wave(): the local. Inside layer: the param.
        assert_ne!(uses[0].symbol, uses[1].symbol);
        let param = symbols
            .iter()
            .find(|s| s.kind == SymbolKind::Param)
            .unwrap();
        assert_eq!(uses[1].symbol, Some(param.id));
        let wave = symbols
            .iter()
            .find(|s| s.kind == SymbolKind::Function)
            .unwrap();
        assert_eq!(
            wave.signature.as_deref(),
            Some("fn wave(p: vec2, amp: float) -> float")
        );
    }
}
