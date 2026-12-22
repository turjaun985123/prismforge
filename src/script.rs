//! PrismScript (`.pf`) compiler and runtime.
//!
//! Pipeline: lexer -> parser -> AST -> static type checking -> typed
//! register IR -> portable `.pfc` bytecode -> verifier -> register VM
//! -> layered framebuffer. Changing a formula in a `.pf` file changes
//! the image without recompiling this application.

use crate::color::LinearRgb;
use crate::engine::Framebuffer;
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// Spans and diagnostics (error codes: see `prismforge explain <code>`)
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

/// Precomputed line-start index for a source text (V3 PR5):
/// diagnostics resolve line/column by binary search instead of
/// rescanning the source for every error. One map is built per
/// compile and shared by lexer, parser and typechecker.
#[derive(Clone, Debug)]
pub struct SourceMap {
    line_starts: Vec<usize>,
}

impl SourceMap {
    pub fn new(source: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        Self { line_starts }
    }

    /// 1-based (line, column in chars) for a byte offset.
    pub fn line_col(&self, source: &str, offset: usize) -> (usize, usize) {
        let offset = offset.min(source.len());
        let line_index = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line_index];
        let col = source[line_start..offset].chars().count() + 1;
        (line_index + 1, col)
    }

    pub fn line_text<'a>(&self, source: &'a str, line: usize) -> &'a str {
        let Some(start) = self.line_starts.get(line.saturating_sub(1)) else {
            return "";
        };
        let end = self.line_starts.get(line).copied().unwrap_or(source.len());
        source[*start..end].trim_end_matches(['\n', '\r'])
    }
}

pub fn diagnostic_with_map(
    map: &SourceMap,
    source: &str,
    span: Span,
    code: &str,
    message: &str,
) -> anyhow::Error {
    let (line, col) = map.line_col(source, span.start);
    let text = map.line_text(source, line);
    anyhow::anyhow!(
        "error[{code}]: {message}\n  --> {line}:{col}\n   |\n{line:>3} | {text}\n   | {}^",
        " ".repeat(col - 1)
    )
}

pub fn diagnostic(source: &str, span: Span, code: &str, message: &str) -> anyhow::Error {
    diagnostic_with_map(&SourceMap::new(source), source, span, code, message)
}

/// Join collected diagnostics (lexer/parser recovery) into one
/// error, capping the list so a broken file cannot flood output.
fn join_diagnostics(errors: Vec<String>) -> anyhow::Error {
    const MAX_SHOWN: usize = 10;
    let total = errors.len();
    let mut shown: Vec<String> = errors.into_iter().take(MAX_SHOWN).collect();
    if total > MAX_SHOWN {
        shown.push(format!("... and {} more errors", total - MAX_SHOWN));
    }
    anyhow::anyhow!(shown.join("\n"))
}

pub fn explain(code: &str) -> Option<&'static str> {
    Some(match code {
        "E0101" => {
            "Lexer error: invalid token, unterminated string/comment, or bad color literal. Colors are #RGB, #RRGGBB or #RRGGBBAA."
        }
        "E0201" => {
            "Parser error: the source does not match the PrismScript grammar. See docs/grammar.ebnf."
        }
        "E0301" => {
            "Unknown name: variable, function, palette or layer is not defined in this scope."
        }
        "E0302" => {
            "Unknown stdlib namespace or member: qualified builtin access is namespace.member (math, vector, color, noise, sdf, geometry, sampling, animation), e.g. noise.fbm(uv) or math.sin(x). Flat builtin names keep working and need no import."
        }
        "E0402" => {
            "Type mismatch: operands or assignment have incompatible types (float, vec2, vec3, color, bool)."
        }
        "E0504" => "Immutable assignment: `let` bindings cannot be reassigned; use `var`.",
        "E0601" => {
            "Arity/named-argument error: wrong number of arguments, unknown or duplicate argument name, or a missing required argument. Named arguments are validated against the callee signature and reordered."
        }
        "E0701" => "Recursion is not allowed in PrismScript functions.",
        "E0801" => {
            "Resource limit exceeded: loops, particles, simulation steps, resolution or instructions are bounded."
        }
        "E1001" => {
            "Module error: missing/cyclic import, duplicate or ambiguous export, private declaration accessed from another module, or unknown module alias. Imports are resolved relative to the importing file; `pub` declarations are exported (a module with no `pub` exports everything, for compatibility)."
        }
        "E0901" => {
            "Scene structure error: duplicate layer, missing color assignment, or invalid declaration."
        }
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Lexer
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TokenKind {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    Color([f32; 3]),
    Symbol(char),
    Op(&'static str),
    Arrow,
    Eof,
}

#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) span: Span,
}

pub(crate) fn lex(source: &str) -> Result<Vec<Token>> {
    let (tokens, errors) = lex_recovering(source);
    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(join_diagnostics(errors))
    }
}

/// Lexer with recovery for tooling (V3 P1 shared frontend): always
/// returns the token stream plus every lexical diagnostic, so the
/// LSP keeps working mid-edit. The compiler path (`lex`) rejects
/// the same source with the same diagnostics joined.
pub(crate) fn lex_recovering(source: &str) -> (Vec<Token>, Vec<String>) {
    if source.len() > 1_000_000 {
        return (
            Vec::new(),
            vec!["error[E0801]: source file exceeds 1 MB limit".to_string()],
        );
    }
    let bytes = source.as_bytes();
    let map = SourceMap::new(source);
    // Lexer recovery (V3 PR5): collect every lexical error with
    // its span instead of stopping at the first.
    let mut errors: Vec<String> = Vec::new();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        // Decode the real char: `bytes[i] as char` misreads a
        // UTF-8 lead byte (e.g. 0xEF of U+FFFD) as an alphabetic
        // Latin-1 letter, entering the identifier branch where
        // the real char is not alphanumeric and never advancing
        // (fuzz-found infinite token loop / OOM).
        let c = source[i..].chars().next().unwrap_or('\0');
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        if source[i..].starts_with("//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if source[i..].starts_with("/*") {
            match source[i + 2..].find("*/") {
                Some(end) => {
                    i += end + 4;
                    continue;
                }
                None => {
                    errors.push(
                        diagnostic_with_map(
                            &map,
                            source,
                            Span {
                                start,
                                end: start + 2,
                            },
                            "E0101",
                            "unterminated block comment",
                        )
                        .to_string(),
                    );
                    i = bytes.len();
                    continue;
                }
            }
        }
        let mut matched_op = None;
        for op in [
            "->", "..", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "&&", "||", "=>",
        ] {
            if source[i..].starts_with(op) {
                matched_op = Some(op);
                break;
            }
        }
        if let Some(op) = matched_op {
            tokens.push(Token {
                kind: if op == "->" {
                    TokenKind::Arrow
                } else {
                    TokenKind::Op(op)
                },
                span: Span {
                    start,
                    end: start + 2,
                },
            });
            i += 2;
            continue;
        }
        if c == '"' {
            i += 1;
            let mut text = String::new();
            loop {
                if i >= bytes.len() {
                    errors.push(
                        diagnostic_with_map(
                            &map,
                            source,
                            Span {
                                start,
                                end: start + 1,
                            },
                            "E0101",
                            "unterminated string",
                        )
                        .to_string(),
                    );
                    break;
                }
                let ch = source[i..].chars().next().unwrap_or('\0');
                match ch {
                    '"' => {
                        i += 1;
                        break;
                    }
                    '\\' if i + 1 < bytes.len() => {
                        let escaped = source[i + 1..].chars().next().unwrap_or('\0');
                        text.push(match escaped {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                        i += 1 + escaped.len_utf8();
                    }
                    ch => {
                        text.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
            tokens.push(Token {
                kind: TokenKind::Str(text),
                span: Span { start, end: i },
            });
            continue;
        }
        if c == '#' {
            i += 1;
            let hex_start = i;
            while i < bytes.len() && (bytes[i] as char).is_ascii_hexdigit() {
                i += 1;
            }
            let hex = &source[hex_start..i];
            let pair = |s: &str| u8::from_str_radix(s, 16).unwrap_or(0) as f32 / 255.0;
            let lin = crate::color::srgb_to_linear;
            let color = match hex.len() {
                3 => {
                    let ch: Vec<char> = hex.chars().collect();
                    [
                        lin(pair(&format!("{}{}", ch[0], ch[0]))),
                        lin(pair(&format!("{}{}", ch[1], ch[1]))),
                        lin(pair(&format!("{}{}", ch[2], ch[2]))),
                    ]
                }
                6 | 8 => [
                    lin(pair(&hex[0..2])),
                    lin(pair(&hex[2..4])),
                    lin(pair(&hex[4..6])),
                ],
                _ => {
                    errors.push(
                        diagnostic_with_map(
                            &map,
                            source,
                            Span { start, end: i },
                            "E0101",
                            "invalid hex color (expected #RGB, #RRGGBB or #RRGGBBAA)",
                        )
                        .to_string(),
                    );
                    [0.0; 3]
                }
            };
            tokens.push(Token {
                kind: TokenKind::Color(color),
                span: Span { start, end: i },
            });
            continue;
        }
        if c.is_ascii_digit() {
            let mut seen_dot = false;
            let mut seen_exp = false;
            while i < bytes.len() {
                let ch = bytes[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot && !seen_exp {
                    if source[i..].starts_with("..") {
                        break;
                    }
                    seen_dot = true;
                    i += 1;
                } else if (ch == 'e' || ch == 'E') && !seen_exp {
                    seen_exp = true;
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            let text = &source[start..i];
            if seen_dot || seen_exp {
                let value: f64 = match text.parse() {
                    Ok(value) => value,
                    Err(_) => {
                        errors.push(
                            diagnostic_with_map(
                                &map,
                                source,
                                Span { start, end: i },
                                "E0101",
                                "invalid float literal",
                            )
                            .to_string(),
                        );
                        0.0
                    }
                };
                tokens.push(Token {
                    kind: TokenKind::Float(value),
                    span: Span { start, end: i },
                });
            } else {
                let value: i64 = match text.parse() {
                    Ok(value) => value,
                    Err(_) => {
                        errors.push(
                            diagnostic_with_map(
                                &map,
                                source,
                                Span { start, end: i },
                                "E0101",
                                "invalid integer literal",
                            )
                            .to_string(),
                        );
                        0
                    }
                };
                tokens.push(Token {
                    kind: TokenKind::Int(value),
                    span: Span { start, end: i },
                });
            }
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            while i < bytes.len() {
                let ch = source[i..].chars().next().unwrap_or(' ');
                if ch.is_alphanumeric() || ch == '_' {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::Ident(source[start..i].to_string()),
                span: Span { start, end: i },
            });
            continue;
        }
        if "{}()[],;:=+-*/%.<>!|".contains(c) {
            tokens.push(Token {
                kind: TokenKind::Symbol(c),
                span: Span {
                    start,
                    end: start + 1,
                },
            });
            i += 1;
            continue;
        }
        errors.push(
            diagnostic_with_map(
                &map,
                source,
                Span {
                    start,
                    end: start + c.len_utf8(),
                },
                "E0101",
                &format!("unexpected character '{c}'"),
            )
            .to_string(),
        );
        i += c.len_utf8().max(1);
    }
    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span {
            start: source.len(),
            end: source.len(),
        },
    });
    (tokens, errors)
}

pub fn token_dump(source: &str) -> Result<String> {
    let mut out = String::new();
    for token in lex(source)? {
        out.push_str(&format!(
            "{:>5}..{:<5} {:?}\n",
            token.span.start, token.span.end, token.kind
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------
#[derive(Clone, Debug)]
pub(crate) enum ExprKind {
    Float(f64),
    Int(i64),
    Bool(bool),
    Color([f32; 3]),
    Ident(String),
    Unary(&'static str, Box<Expr>),
    Binary(Box<Expr>, &'static str, Box<Expr>),
    Call(String, Vec<(Option<String>, Expr)>),
    Member(Box<Expr>, String),
    /// Fixed array literal `[a, b, c]` (V3 P2).
    ArrayLit(Vec<Expr>),
    /// Struct literal `Transform2D { position: p, rotation: r }`.
    StructLit(String, Vec<(String, Expr)>),
    /// Indexing `colors[i]`, `points[0]`, `v[1]`.
    Index(Box<Expr>, Box<Expr>),
}

/// One segment of an assignment path `t.position.x`, `colors[i]`.
#[derive(Clone, Debug)]
pub(crate) enum PathSeg {
    Field(String),
    Index(Expr),
}

#[derive(Clone, Debug)]
pub(crate) struct Expr {
    pub(crate) kind: ExprKind,
    pub(crate) span: Span,
}

#[derive(Clone, Debug)]
pub(crate) enum Stmt {
    /// name, mutable, optional type annotation, init
    Let(String, bool, Option<String>, Expr, Span),
    Assign(String, &'static str, Expr, Span),
    /// Path assignment: root variable, segments, operator, value.
    AssignPath(String, Vec<PathSeg>, &'static str, Expr, Span),
    AssignColor(Expr),
    AssignAlpha(Expr),
    /// Material texture output: "albedo" | "height" | "roughness" |
    /// "metallic". Only valid inside a material `texture {}` block.
    AssignOutput(&'static str, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    For(String, Expr, Expr, Vec<Stmt>, Span),
    /// Bounded while: condition, iteration budget, body.
    While(Expr, u32, Vec<Stmt>, Span),
    /// Match: scrutinee, (literal patterns, body) arms, default.
    Match(Expr, Vec<(Vec<f64>, Vec<Stmt>)>, Vec<Stmt>, Span),
    Break(Span),
    Continue(Span),
    Return(Expr),
    /// `emit(pos, radius, amount);` — splat into the enclosing
    /// `field` declaration. Only valid inside a field block.
    Emit(Vec<Expr>, Span),
}

#[derive(Clone, Debug)]
pub(crate) struct Function {
    pub(crate) name: String,
    /// `pub fn` — exported from its module (V3 P1 modules).
    pub(crate) public: bool,
    pub(crate) params: Vec<(String, String)>,
    pub(crate) return_type: String,
    pub(crate) body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct ParamInfo {
    pub name: String,
    /// `pub param` — exported from its module (V3 P1 modules).
    pub public: bool,
    pub ty: String,
    pub default: String,
    pub min: Option<f32>,
    pub max: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LayerAst {
    pub(crate) name: String,
    pub(crate) blend: String,
    pub(crate) opacity: f32,
    pub(crate) statements: Vec<Stmt>,
    /// Render-graph pass target (`None` = normal layer,
    /// `Some("screen")` = final pass, else a declared
    /// `render_target` name). V3 P3 slice 4.
    pub(crate) target: Option<String>,
    pub(crate) depends: Vec<String>,
    pub(crate) mask: Option<String>,
}

/// Reusable post-pass template: `pass_template blur(input) {..}`
/// instantiated as `pass h -> b = blur(a);` (input target name
/// substituted into `sample_target(input, ..)` calls).
#[derive(Clone, Debug)]
pub(crate) struct PassTemplate {
    pub(crate) name: String,
    pub(crate) input: String,
    pub(crate) statements: Vec<Stmt>,
}

#[derive(Clone, Debug, Default)]
pub struct ParticleSpec {
    pub count: u32,
    pub seed: u64,
    pub size: f32,
    pub color: [f32; 3],
    pub opacity: f32,
    pub steps: u32,
    pub flow: f32,
}

/// `animation { fps 30; frames 90; }` declaration (V3 P2).
/// Deterministic: frame N renders at time = N / fps exactly,
/// on every backend; same source + seed + frame is bit-identical.
#[derive(Clone, Copy, Debug)]
pub struct AnimationSpec {
    pub fps: f32,
    pub frames: u32,
}

impl Default for AnimationSpec {
    fn default() -> Self {
        Self {
            fps: 30.0,
            frames: 60,
        }
    }
}

/// Texture color space: `srgb` assets are decoded to linear on
/// load; `linear` assets are used as-is. Sampling always
/// returns linear RGBA.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureColorSpace {
    #[default]
    Srgb,
    Linear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureFilter {
    Nearest,
    #[default]
    Linear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureWrap {
    #[default]
    Clamp,
    Repeat,
    Mirror,
}

/// A declared texture resource (V3 P3). Either loaded from a
/// host-mediated image path (relative to the entry source,
/// bounded, no traversal outside the project tree) or generated
/// procedurally at compile time. Pixels are linear RGBA and
/// travel inside `.pfc` v4, so bytecode renders without assets.
#[derive(Clone, Debug, Default)]
pub struct TextureResource {
    pub name: String,
    /// Declared asset path (None for procedural textures).
    pub path: Option<String>,
    /// Procedural kind: "checker" | "gradient" | "noise".
    pub procedural: Option<String>,
    pub color_space: TextureColorSpace,
    pub filter: TextureFilter,
    pub wrap: TextureWrap,
    pub width: u32,
    pub height: u32,
    /// Linear RGBA pixels, row-major, top-left origin.
    pub pixels: Vec<[f32; 4]>,
}

impl TextureResource {
    fn wrap_coord(&self, value: f32) -> f32 {
        match self.wrap {
            TextureWrap::Clamp => value.clamp(0.0, 1.0),
            TextureWrap::Repeat => value - value.floor(),
            TextureWrap::Mirror => {
                let folded = value - 2.0 * (value / 2.0).floor();
                if folded > 1.0 { 2.0 - folded } else { folded }
            }
        }
    }

    /// Sample at uv (0..1 nominal; wrap mode handles outside).
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 || self.pixels.is_empty() {
            return [1.0, 0.0, 1.0, 1.0]; // magenta: unloaded asset
        }
        let u = self.wrap_coord(u);
        let v = self.wrap_coord(v);
        let (w, h) = (self.width as f32, self.height as f32);
        match self.filter {
            TextureFilter::Nearest => {
                let x = ((u * w) as u32).min(self.width - 1);
                let y = ((v * h) as u32).min(self.height - 1);
                self.pixels[(y * self.width + x) as usize]
            }
            TextureFilter::Linear => {
                let x = u * w - 0.5;
                let y = v * h - 0.5;
                let x0 = x.floor();
                let y0 = y.floor();
                let fx = x - x0;
                let fy = y - y0;
                let wrap_index = |index: i64, size: u32| -> u32 {
                    match self.wrap {
                        TextureWrap::Clamp => index.clamp(0, size as i64 - 1) as u32,
                        TextureWrap::Repeat => index.rem_euclid(size as i64) as u32,
                        TextureWrap::Mirror => {
                            let period = 2 * size as i64;
                            let folded = index.rem_euclid(period);
                            if folded >= size as i64 {
                                (period - 1 - folded) as u32
                            } else {
                                folded as u32
                            }
                        }
                    }
                };
                let texel = |dx: i64, dy: i64| {
                    let px = wrap_index(x0 as i64 + dx, self.width);
                    let py = wrap_index(y0 as i64 + dy, self.height);
                    self.pixels[(py * self.width + px) as usize]
                };
                let mut out = [0.0f32; 4];
                for (lane, slot) in out.iter_mut().enumerate() {
                    let top = texel(0, 0)[lane] + (texel(1, 0)[lane] - texel(0, 0)[lane]) * fx;
                    let bottom = texel(0, 1)[lane] + (texel(1, 1)[lane] - texel(0, 1)[lane]) * fx;
                    *slot = top + (bottom - top) * fy;
                }
                out
            }
        }
    }
}

/// Parsed `texture name { ... }` declaration.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextureDecl {
    pub(crate) name: String,
    pub(crate) path: Option<String>,
    pub(crate) procedural: Option<String>,
    pub(crate) color_space: TextureColorSpace,
    pub(crate) filter: TextureFilter,
    pub(crate) wrap: TextureWrap,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) cells: u32,
    pub(crate) seed: u64,
    pub(crate) color_a: [f32; 3],
    pub(crate) color_b: [f32; 3],
}

fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// Generate a procedural texture's pixels deterministically.
/// Colors are linear (declared hex colors are treated as
/// linear values, like scene background/palette stops).
fn generate_procedural_texture(decl: &TextureDecl) -> Result<TextureResource> {
    let width = decl.width.clamp(1, 4096);
    let height = decl.height.clamp(1, 4096);
    if u64::from(width) * u64::from(height) > 16_777_216 {
        bail!(
            "error[E0801]: procedural texture '{}' exceeds pixel limit",
            decl.name
        );
    }
    let kind = decl.procedural.as_deref().unwrap_or("checker");
    let cells = decl.cells.clamp(1, 256);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (
                (x as f32 + 0.5) / width as f32,
                (y as f32 + 0.5) / height as f32,
            );
            let rgb = match kind {
                "checker" => {
                    let cx = (u * cells as f32) as u32;
                    let cy = (v * cells as f32) as u32;
                    if (cx + cy) % 2 == 0 {
                        decl.color_a
                    } else {
                        decl.color_b
                    }
                }
                "gradient" => {
                    let t = (u + v) * 0.5;
                    [
                        decl.color_a[0] + (decl.color_b[0] - decl.color_a[0]) * t,
                        decl.color_a[1] + (decl.color_b[1] - decl.color_a[1]) * t,
                        decl.color_a[2] + (decl.color_b[2] - decl.color_a[2]) * t,
                    ]
                }
                "noise" => {
                    let n = crate::noise::fbm(u * cells as f32, v * cells as f32, decl.seed, 4);
                    [
                        decl.color_a[0] + (decl.color_b[0] - decl.color_a[0]) * n,
                        decl.color_a[1] + (decl.color_b[1] - decl.color_a[1]) * n,
                        decl.color_a[2] + (decl.color_b[2] - decl.color_a[2]) * n,
                    ]
                }
                other => bail!(
                    "error[E0901]: unknown procedural texture kind '{other}' \
                     (checker|gradient|noise)"
                ),
            };
            pixels.push([rgb[0], rgb[1], rgb[2], 1.0]);
        }
    }
    Ok(TextureResource {
        name: decl.name.clone(),
        path: None,
        procedural: Some(kind.to_string()),
        color_space: decl.color_space,
        filter: decl.filter,
        wrap: decl.wrap,
        width,
        height,
        pixels,
    })
}

/// Host-mediated texture loading: read image assets for path
/// textures relative to `base_dir` (the entry source's
/// directory). Absolute paths and traversal outside `base_dir`
/// are rejected; file size and dimensions are bounded. Called
/// by the module compiler; plain `compile(source)` rejects
/// path textures with a clear error instead.
pub fn load_texture_assets(program: &mut Program, base_dir: &std::path::Path) -> Result<()> {
    let base = base_dir
        .canonicalize()
        .unwrap_or_else(|_| base_dir.to_path_buf());
    for texture in &mut program.textures {
        let Some(path) = &texture.path else {
            continue;
        };
        if !texture.pixels.is_empty() {
            continue;
        }
        let relative = std::path::Path::new(path);
        if relative.is_absolute() {
            bail!(
                "error[E1002]: texture '{}' path {path:?} must be relative \
                 to the project directory",
                texture.name
            );
        }
        if relative
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            bail!(
                "error[E1002]: texture '{}' path {path:?} escapes the \
                 project directory",
                texture.name
            );
        }
        let full = base.join(relative);
        let canonical = full.canonicalize().map_err(|error| {
            anyhow::anyhow!(
                "error[E1002]: cannot read texture '{}' at {}: {error}",
                texture.name,
                full.display()
            )
        })?;
        if !canonical.starts_with(&base) {
            bail!(
                "error[E1002]: texture '{}' path {path:?} escapes the \
                 project directory",
                texture.name
            );
        }
        let bytes = std::fs::read(&canonical)?;
        if bytes.len() > 16 * 1024 * 1024 {
            bail!(
                "error[E0801]: texture '{}' file exceeds 16 MiB limit",
                texture.name
            );
        }
        let image = image::load_from_memory(&bytes).map_err(|error| {
            anyhow::anyhow!(
                "error[E1002]: cannot decode texture '{}' ({}): {error}",
                texture.name,
                canonical.display()
            )
        })?;
        let (width, height) = (image.width(), image.height());
        if width > 4096 || height > 4096 || u64::from(width) * u64::from(height) > 16_777_216 {
            bail!(
                "error[E0801]: texture '{}' dimensions {width}x{height} exceed limits",
                texture.name
            );
        }
        let rgba = image.to_rgba8();
        texture.width = width;
        texture.height = height;
        texture.pixels = rgba
            .pixels()
            .map(|pixel| {
                let [r, g, b, a] = pixel.0;
                let convert = |value: u8| {
                    let normalized = f32::from(value) / 255.0;
                    match texture.color_space {
                        TextureColorSpace::Srgb => srgb_to_linear(normalized),
                        TextureColorSpace::Linear => normalized,
                    }
                };
                [convert(r), convert(g), convert(b), f32::from(a) / 255.0]
            })
            .collect();
    }
    Ok(())
}

fn ensure_textures_loaded(program: &Program) -> Result<()> {
    for texture in &program.textures {
        if texture.path.is_some() && texture.pixels.is_empty() {
            bail!(
                "error[E1002]: texture '{}' loads from {:?}; compile from a \
                 file (prismforge run/compile) so the asset can be read \
                 relative to the source, or use a procedural texture",
                texture.name,
                texture.path.as_deref().unwrap_or("")
            );
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct SimSpec {
    pub resolution: u32,
    /// Grid height; 0 = square (`resolution` x `resolution`).
    pub height: u32,
    pub iterations: u32,
    pub feed: f32,
    pub kill: f32,
    pub seed: u64,
    /// Gray-Scott diffusion rates (defaults 0.16 / 0.08).
    pub diffusion_a: f32,
    pub diffusion_b: f32,
    /// Seed with N random square blobs instead of the default
    /// block-hash seeding (0 = block seeding).
    pub seed_blobs: u32,
}

impl Default for SimSpec {
    fn default() -> Self {
        Self {
            resolution: 256,
            height: 0,
            iterations: 800,
            feed: 0.037,
            kill: 0.060,
            seed: 82_931,
            diffusion_a: 0.16,
            diffusion_b: 0.08,
            seed_blobs: 0,
        }
    }
}

impl SimSpec {
    pub fn grid_width(&self) -> u32 {
        self.resolution.max(1)
    }
    pub fn grid_height(&self) -> u32 {
        if self.height == 0 {
            self.resolution.max(1)
        } else {
            self.height
        }
    }
    /// True when the spec uses post-V3 simulation extensions
    /// (rectangular grid, custom diffusion, blob seeding).
    pub fn is_extended(&self) -> bool {
        self.height != 0
            || self.seed_blobs != 0
            || self.diffusion_a != 0.16
            || self.diffusion_b != 0.08
    }
}

/// A declared scalar density field: user code in the `splat`
/// block emits gaussian splats (`emit(pos, radius, amount)`)
/// into a grid once per render; layers sample it bilinearly
/// with `field_sample(name, uv)`. This is how particle-density
/// designs (galaxies, smoke, embers) are written as editable
/// PrismScript instead of hardcoded engine generators.
#[derive(Clone, Debug)]
pub struct FieldSpec {
    pub name: String,
    /// Fixed grid size; (0, 0) = proportional to the render
    /// (half resolution, clamped 320..=960 x 180..=960).
    pub width: u32,
    pub height: u32,
    pub(crate) instrs: Vec<Instr>,
    pub(crate) registers: u16,
}

/// AST form of a `field` declaration (statements, pre-compile).
#[derive(Clone, Debug, Default)]
pub(crate) struct FieldAst {
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) statements: Vec<Stmt>,
}

/// A computed density grid, sampled bilinearly.
#[derive(Clone, Debug)]
pub struct FieldData {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl FieldData {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            data: vec![0.0; width.max(1) * height.max(1)],
        }
    }
    /// Gaussian splat, radius in grid cells.
    pub fn splat(&mut self, u: f32, v: f32, radius: f32, amount: f32) {
        if !u.is_finite() || !v.is_finite() || !amount.is_finite() {
            return;
        }
        let cx = u * self.width as f32;
        let cy = v * self.height as f32;
        let r = radius.max(0.6);
        let x0 = (cx - r * 2.0).floor().max(0.0) as usize;
        let x1 = ((cx + r * 2.0).ceil() as usize).min(self.width - 1);
        let y0 = (cy - r * 2.0).floor().max(0.0) as usize;
        let y1 = ((cy + r * 2.0).ceil() as usize).min(self.height - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d2 = (x as f32 - cx).powi(2) + (y as f32 - cy).powi(2);
                self.data[y * self.width + x] += amount * (-d2 / (r * r)).exp();
            }
        }
    }
    /// Bilinear sample at uv in [0, 1].
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        sample_field_data(&self.data, self.width, self.height, u, v)
    }
}

/// Bilinear sample of a row-major density grid at uv in [0, 1].
/// Shared by the VM, JIT host callbacks and field packing so all
/// backends agree exactly.
pub(crate) fn sample_field_data(data: &[f32], width: usize, height: usize, u: f32, v: f32) -> f32 {
    if width == 0 || height == 0 || data.len() < width * height {
        return 0.0;
    }
    let x = (u.clamp(0.0, 1.0) * (width - 1) as f32).max(0.0);
    let y = (v.clamp(0.0, 1.0) * (height - 1) as f32).max(0.0);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let top = data[y0 * width + x0] * (1.0 - fx) + data[y0 * width + x1] * fx;
    let bottom = data[y1 * width + x0] * (1.0 - fx) + data[y1 * width + x1] * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Compiled material texture program: same register IR as a layer,
/// evaluated per surface point. Outputs via Instr::StoreOutput
/// (albedo reuses StoreColor).
#[derive(Clone, Debug, Default)]
pub struct TextureProgram {
    pub(crate) instrs: Vec<Instr>,
    pub(crate) registers: u16,
    has_height: bool,
    has_albedo: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MaterialSpec {
    pub name: String,
    /// `pub material` — exported from its module (V3 P1 modules).
    pub public: bool,
    pub base_color: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    /// Index of refraction for transmission (1.0 = vacuum, glass ~1.5).
    pub ior: f32,
    /// 0 = opaque, 1 = fully transmissive (refractive).
    pub transmission: f32,
    /// Parsed `texture {}` statements, compiled in compile_ast.
    pub(crate) texture_stmts: Vec<Stmt>,
    pub texture: Option<TextureProgram>,
}

#[derive(Clone, Debug, Default)]
pub struct Object3d {
    pub kind: String,
    pub position: [f32; 3],
    pub size: [f32; 3],
    pub radius: f32,
    pub height: f32,
    pub material: String,
}

#[derive(Clone, Debug, Default)]
pub struct Light3d {
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Scene3d {
    pub camera_pos: [f32; 3],
    pub camera_target: [f32; 3],
    pub focal: f32,
    /// Lens radius in world units; 0 = pinhole (no depth of field).
    pub aperture: f32,
    /// Distance to the focal plane; 0 = distance to camera target.
    pub focus_distance: f32,
    /// Samples per pixel for depth of field; 0 = default (16 when
    /// aperture > 0, else 1).
    pub samples: u32,
    pub env_color: [f32; 3],
    pub env_intensity: f32,
    pub objects: Vec<Object3d>,
    pub lights: Vec<Light3d>,
    pub materials: Vec<MaterialSpec>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SceneAst {
    pub(crate) has_scene: bool,
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) seed: u64,
    pub(crate) export: Option<String>,
    pub(crate) background: [f32; 3],
    pub(crate) layers: Vec<LayerAst>,
    pub(crate) palettes: Vec<(String, Vec<[f32; 3]>)>,
    pub(crate) effects: Vec<(String, f32)>,
    pub(crate) metadata: Vec<(String, String)>,
    pub(crate) particles: Option<ParticleSpec>,
    pub(crate) simulation: Option<SimSpec>,
    pub(crate) fields: Vec<FieldAst>,
    pub(crate) animation: Option<AnimationSpec>,
    pub(crate) textures: Vec<TextureDecl>,
    pub(crate) render_targets: Vec<String>,
    pub(crate) pass_templates: Vec<PassTemplate>,
    pub(crate) export_sequence: Option<String>,
    pub(crate) scene3d: Option<Scene3d>,
}

/// `struct Name { field: type, ... }` declaration (V3 P2).
/// Values flatten to consecutive registers at compile time.
#[derive(Clone, Debug)]
pub(crate) struct StructDef {
    pub(crate) name: String,
    pub(crate) public: bool,
    pub(crate) fields: Vec<(String, String)>,
    pub(crate) span: Span,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ProgramAst {
    pub(crate) structs: Vec<StructDef>,
    pub(crate) functions: Vec<Function>,
    pub(crate) params: Vec<(ParamInfo, Expr)>,
    /// (name, initializer, is `pub`, optional type annotation)
    pub(crate) consts: Vec<(String, Expr, bool, Option<String>)>,
    pub(crate) imports: Vec<ImportDecl>,
    pub(crate) scene: SceneAst,
}

/// One `import` declaration (V3 P1 module graph).
#[derive(Clone, Debug)]
pub(crate) struct ImportDecl {
    pub(crate) path: ImportPath,
    pub(crate) alias: Option<String>,
    /// `pub import` — re-export the imported module's exports.
    pub(crate) public: bool,
    pub(crate) span: Span,
}

#[derive(Clone, Debug)]
pub(crate) enum ImportPath {
    /// `import "lib/helpers.pf"` — relative file path.
    File(String),
    /// `import math.noise` — dotted module path (stdlib namespace
    /// or `math/noise.pf` relative to the importing file).
    Dotted(Vec<String>),
}

impl ImportDecl {
    pub(crate) fn display_path(&self) -> String {
        match &self.path {
            ImportPath::File(path) => path.clone(),
            ImportPath::Dotted(segments) => segments.join("."),
        }
    }
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------
struct Parser<'a> {
    source: &'a str,
    map: SourceMap,
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    /// Recovered statement-level errors (V3 PR5 multi-diagnostic).
    errors: Vec<String>,
    /// Module files may omit the scene (declarations only).
    allow_no_scene: bool,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }
    fn peek2(&self) -> &Token {
        &self.tokens[(self.pos + 1).min(self.tokens.len() - 1)]
    }
    fn next(&mut self) -> Token {
        let token = self.peek().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        token
    }
    fn error(&self, span: Span, message: &str) -> anyhow::Error {
        diagnostic_with_map(&self.map, self.source, span, "E0201", message)
    }
    /// Synchronize after a statement error: skip to the next `;`
    /// (consumed) or `}` (left for the enclosing block) or EOF.
    fn synchronize(&mut self) {
        loop {
            if matches!(
                self.peek_ident(),
                Some("let" | "var" | "if" | "for" | "return" | "color" | "alpha")
            ) {
                break;
            }
            match self.peek().kind {
                TokenKind::Eof | TokenKind::Symbol('}') => break,
                TokenKind::Symbol(';') => {
                    self.next();
                    break;
                }
                _ => {
                    self.next();
                }
            }
        }
    }
    fn expect_symbol(&mut self, symbol: char) -> Result<()> {
        let token = self.next();
        if token.kind == TokenKind::Symbol(symbol) {
            Ok(())
        } else {
            Err(self.error(
                token.span,
                &format!("expected '{symbol}', found {:?}", token.kind),
            ))
        }
    }
    fn accept_symbol(&mut self, symbol: char) -> bool {
        if self.peek().kind == TokenKind::Symbol(symbol) {
            self.next();
            true
        } else {
            false
        }
    }
    fn accept_op(&mut self, op: &'static str) -> bool {
        if self.peek().kind == TokenKind::Op(op) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect_ident(&mut self) -> Result<(String, Span)> {
        let token = self.next();
        match token.kind {
            TokenKind::Ident(name) => Ok((name, token.span)),
            _ => Err(self.error(token.span, "expected identifier")),
        }
    }
    fn peek_symbol(&self, symbol: char) -> bool {
        self.peek().kind == TokenKind::Symbol(symbol)
    }

    fn peek_ident(&self) -> Option<&str> {
        match &self.peek().kind {
            TokenKind::Ident(name) => Some(name),
            _ => None,
        }
    }
    fn expect_keyword(&mut self, keyword: &str) -> Result<Span> {
        let (name, span) = self.expect_ident()?;
        if name == keyword {
            Ok(span)
        } else {
            Err(self.error(span, &format!("expected '{keyword}', found '{name}'")))
        }
    }
    fn expect_string(&mut self) -> Result<String> {
        let token = self.next();
        match token.kind {
            TokenKind::Str(s) => Ok(s),
            _ => Err(self.error(token.span, "expected string literal")),
        }
    }
    fn expect_int(&mut self) -> Result<i64> {
        let token = self.next();
        match token.kind {
            TokenKind::Int(v) => Ok(v),
            _ => Err(self.error(token.span, "expected integer")),
        }
    }
    fn skip_block(&mut self) -> Result<()> {
        self.expect_symbol('{')?;
        let mut depth = 1;
        while depth > 0 {
            let token = self.next();
            match token.kind {
                TokenKind::Symbol('{') => depth += 1,
                TokenKind::Symbol('}') => depth -= 1,
                TokenKind::Eof => return Err(self.error(token.span, "unterminated block")),
                _ => {}
            }
        }
        Ok(())
    }

    fn parse_import(&mut self, public: bool) -> Result<ImportDecl> {
        let span = self.expect_keyword("import")?;
        let path = if matches!(self.peek().kind, TokenKind::Str(_)) {
            ImportPath::File(self.expect_string()?)
        } else {
            let mut segments = vec![self.expect_ident()?.0];
            while self.accept_symbol('.') {
                segments.push(self.expect_ident()?.0);
            }
            ImportPath::Dotted(segments)
        };
        let alias = if self.peek_ident() == Some("as") {
            self.next();
            Some(self.expect_ident()?.0)
        } else {
            None
        };
        self.expect_symbol(';')?;
        Ok(ImportDecl {
            path,
            alias,
            public,
            span,
        })
    }

    fn parse_program(&mut self) -> Result<ProgramAst> {
        let mut ast = ProgramAst::default();
        loop {
            // Optional `pub` visibility prefix (V3 P1 modules).
            let public = if self.peek_ident() == Some("pub") {
                self.next();
                true
            } else {
                false
            };
            match self.peek_ident() {
                Some("import") => {
                    let import = self.parse_import(public)?;
                    ast.imports.push(import);
                }
                Some("fn") => {
                    let mut function = self.parse_function()?;
                    function.public = public;
                    ast.functions.push(function);
                }
                Some("struct") => {
                    let mut def = self.parse_struct()?;
                    def.public = public;
                    ast.structs.push(def);
                }
                Some("param") => {
                    self.next();
                    let (name, _) = self.expect_ident()?;
                    self.expect_symbol(':')?;
                    let ty = self.parse_type_name()?;
                    self.expect_symbol('=')?;
                    let default = self.parse_expr(0)?;
                    let (mut min, mut max) = (None, None);
                    if self.peek_ident() == Some("range") {
                        self.next();
                        self.expect_symbol('(')?;
                        min = Some(self.parse_number()?);
                        self.expect_symbol(',')?;
                        max = Some(self.parse_number()?);
                        self.expect_symbol(')')?;
                    }
                    self.expect_symbol(';')?;
                    let default_text = match &default.kind {
                        ExprKind::Float(v) => v.to_string(),
                        ExprKind::Int(v) => v.to_string(),
                        ExprKind::Color(c) => format!("{c:?}"),
                        _ => "expr".to_string(),
                    };
                    ast.params.push((
                        ParamInfo {
                            name,
                            public,
                            ty,
                            default: default_text,
                            min,
                            max,
                        },
                        default,
                    ));
                }
                Some("const") => {
                    self.next();
                    let (name, _) = self.expect_ident()?;
                    let annotation = if self.accept_symbol(':') {
                        Some(self.parse_type_name()?)
                    } else {
                        None
                    };
                    self.expect_symbol('=')?;
                    let expr = self.parse_expr(0)?;
                    self.expect_symbol(';')?;
                    ast.consts.push((name, expr, public, annotation));
                }
                Some("material") => {
                    let mut material = self.parse_material()?;
                    material.public = public;
                    let scene3d = ast.scene.scene3d.get_or_insert_with(Scene3d::default);
                    scene3d.materials.push(material);
                }
                Some("scene") if !public => {
                    let mut scene = self.parse_scene()?;
                    // Preserve materials declared before the scene.
                    if let Some(existing) = ast.scene.scene3d.take() {
                        let target = scene.scene3d.get_or_insert_with(Scene3d::default);
                        target.materials.splice(0..0, existing.materials);
                    }
                    ast.scene = scene;
                    break;
                }
                None if self.allow_no_scene && !public && self.peek().kind == TokenKind::Eof => {
                    break;
                }
                _ => {
                    let token = self.peek().clone();
                    return Err(self.error(
                        token.span,
                        "expected [pub] import, struct, fn, param, const, material or scene",
                    ));
                }
            }
        }
        if !self.errors.is_empty() {
            return Err(join_diagnostics(std::mem::take(&mut self.errors)));
        }
        Ok(ast)
    }

    /// Parse a type name: `float`, `vec4`, `mat3`, a struct name,
    /// or a fixed array `[color; 4]` (canonical string form).
    fn parse_type_name(&mut self) -> Result<String> {
        if self.accept_symbol('[') {
            let inner = self.parse_type_name()?;
            self.expect_symbol(';')?;
            let count = self.expect_int()?;
            self.expect_symbol(']')?;
            return Ok(format!("[{inner}; {count}]"));
        }
        let (mut name, _) = self.expect_ident()?;
        // Qualified struct type `alias.Transform2D` (modules).
        if self.peek_symbol('.') {
            self.next();
            let (member, _) = self.expect_ident()?;
            name = format!("{name}.{member}");
        }
        Ok(name)
    }

    fn parse_struct(&mut self) -> Result<StructDef> {
        let span = self.expect_keyword("struct")?;
        let (name, _) = self.expect_ident()?;
        self.expect_symbol('{')?;
        let mut fields = Vec::new();
        while !self.accept_symbol('}') {
            let (field, _) = self.expect_ident()?;
            self.expect_symbol(':')?;
            let ty = self.parse_type_name()?;
            fields.push((field, ty));
            if !self.accept_symbol(',') {
                self.expect_symbol('}')?;
                break;
            }
        }
        Ok(StructDef {
            name,
            public: false,
            fields,
            span,
        })
    }

    fn parse_number(&mut self) -> Result<f32> {
        let negative = self.accept_symbol('-');
        let token = self.next();
        let value = match token.kind {
            TokenKind::Float(v) => v as f32,
            TokenKind::Int(v) => v as f32,
            _ => return Err(self.error(token.span, "expected number")),
        };
        Ok(if negative { -value } else { value })
    }

    fn parse_function(&mut self) -> Result<Function> {
        let span = self.expect_keyword("fn")?;
        let (name, _) = self.expect_ident()?;
        self.expect_symbol('(')?;
        let mut params = Vec::new();
        if !self.accept_symbol(')') {
            loop {
                let (param_name, _) = self.expect_ident()?;
                self.expect_symbol(':')?;
                let ty = self.parse_type_name()?;
                params.push((param_name, ty));
                if self.accept_symbol(')') {
                    break;
                }
                self.expect_symbol(',')?;
            }
        }
        let return_type = if self.peek().kind == TokenKind::Arrow {
            self.next();
            self.parse_type_name()?
        } else {
            "float".to_string()
        };
        let body = self.parse_block()?;
        let _ = span;
        Ok(Function {
            name,
            public: false,
            params,
            return_type,
            body,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>> {
        self.expect_symbol('{')?;
        let mut statements = Vec::new();
        while !self.accept_symbol('}') {
            if self.peek().kind == TokenKind::Eof {
                return Err(self.error(self.peek().span, "unterminated block"));
            }
            // Statement-level recovery: record the error, skip to
            // the next statement boundary, keep parsing so one bad
            // statement does not hide later errors.
            match self.parse_statement() {
                Ok(stmt) => statements.push(stmt),
                Err(error) => {
                    self.errors.push(error.to_string());
                    if self.errors.len() >= 10 {
                        break;
                    }
                    let before = self.pos;
                    self.synchronize();
                    if self.pos == before
                        && self.peek().kind != TokenKind::Symbol('}')
                        && self.peek().kind != TokenKind::Eof
                    {
                        self.next();
                    }
                }
            }
        }
        Ok(statements)
    }

    fn parse_material(&mut self) -> Result<MaterialSpec> {
        self.expect_keyword("material")?;
        let (name, _) = self.expect_ident()?;
        let mut material = MaterialSpec {
            name,
            base_color: [0.8, 0.8, 0.8],
            metallic: 0.0,
            roughness: 0.4,
            emissive: [0.0; 3],
            ior: 1.5,
            ..Default::default()
        };
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, span) = self.expect_ident()?;
            match key.as_str() {
                "base_color" => material.base_color = self.parse_color_value()?,
                "emissive" => material.emissive = self.parse_color_value()?,
                "metallic" => material.metallic = self.parse_number()?,
                "roughness" => material.roughness = self.parse_number()?,
                "ior" => material.ior = self.parse_number()?.clamp(1.0, 3.0),
                "transmission" => material.transmission = self.parse_number()?.clamp(0.0, 1.0),
                "texture" => material.texture_stmts = self.parse_block()?,
                other => {
                    return Err(self.error(span, &format!("unknown material property '{other}'")));
                }
            }
            self.accept_symbol(';');
        }
        Ok(material)
    }

    fn parse_color_value(&mut self) -> Result<[f32; 3]> {
        let token = self.next();
        match token.kind {
            TokenKind::Color(c) => Ok(c),
            _ => Err(self.error(token.span, "expected color literal")),
        }
    }

    fn parse_pass(&mut self, scene: &SceneAst) -> Result<LayerAst> {
        let (name, span) = self.expect_ident()?;
        if self.peek().kind != TokenKind::Arrow {
            return Err(self.error(span, "pass needs a target: pass name -> target { ... }"));
        }
        self.next();
        let (target, _) = self.expect_ident()?;
        let mut layer = LayerAst {
            name,
            blend: "normal".to_string(),
            opacity: 1.0,
            statements: Vec::new(),
            target: Some(target),
            depends: Vec::new(),
            mask: None,
        };
        if self.accept_symbol('=') {
            // Reusable post pass: pass h -> b = blur(a);
            let (template_name, template_span) = self.expect_ident()?;
            self.expect_symbol('(')?;
            let (input_target, _) = self.expect_ident()?;
            self.expect_symbol(')')?;
            self.expect_symbol(';')?;
            let Some(template) = scene
                .pass_templates
                .iter()
                .find(|t| t.name == template_name)
            else {
                return Err(self.error(
                    template_span,
                    &format!("unknown pass_template '{template_name}'"),
                ));
            };
            layer.statements = template.statements.clone();
            substitute_target(&mut layer.statements, &template.input, &input_target);
            layer.depends.push(input_target);
            return Ok(layer);
        }
        self.expect_symbol('{')?;
        loop {
            if self.accept_symbol('}') {
                break;
            }
            if self.peek().kind == TokenKind::Eof {
                return Err(self.error(self.peek().span, "unterminated pass block"));
            }
            match self.peek_ident() {
                Some("blend") => {
                    self.next();
                    layer.blend = self.expect_ident()?.0;
                    self.expect_symbol(';')?;
                }
                Some("opacity") => {
                    self.next();
                    layer.opacity = self.parse_number()?;
                    self.expect_symbol(';')?;
                }
                Some("depends") => {
                    self.next();
                    loop {
                        layer.depends.push(self.expect_ident()?.0);
                        if !self.accept_symbol(',') {
                            break;
                        }
                    }
                    self.expect_symbol(';')?;
                }
                Some("mask") => {
                    self.next();
                    layer.mask = Some(self.expect_ident()?.0);
                    self.expect_symbol(';')?;
                }
                _ => match self.parse_statement() {
                    Ok(stmt) => layer.statements.push(stmt),
                    Err(error) => {
                        self.errors.push(error.to_string());
                        if self.errors.len() >= 10 {
                            break;
                        }
                        let before = self.pos;
                        self.synchronize();
                        if self.pos == before
                            && self.peek().kind != TokenKind::Symbol('}')
                            && self.peek().kind != TokenKind::Eof
                        {
                            self.next();
                        }
                    }
                },
            }
        }
        Ok(layer)
    }

    fn parse_scene(&mut self) -> Result<SceneAst> {
        self.expect_keyword("scene")?;
        let name = self.expect_string()?;
        let mut scene = SceneAst {
            has_scene: true,
            name,
            width: 1280,
            height: 720,
            seed: 82_931,
            ..Default::default()
        };
        self.expect_symbol('{')?;
        loop {
            if self.accept_symbol('}') {
                break;
            }
            let (keyword, span) = self.expect_ident()?;
            match keyword.as_str() {
                "resolution" => {
                    scene.width = self.expect_int()?.max(1) as u32;
                    self.expect_keyword("x")?;
                    scene.height = self.expect_int()?.max(1) as u32;
                    self.expect_symbol(';')?;
                }
                "seed" => {
                    scene.seed = self.expect_int()? as u64;
                    self.expect_symbol(';')?;
                }
                "background" => {
                    scene.background = self.parse_color_value()?;
                    self.expect_symbol(';')?;
                }
                "palette" => {
                    let (palette_name, _) = self.expect_ident()?;
                    self.expect_symbol('{')?;
                    let mut stops = Vec::new();
                    loop {
                        stops.push(self.parse_color_value()?);
                        if self.accept_symbol('}') {
                            break;
                        }
                        self.expect_symbol(',')?;
                        if self.accept_symbol('}') {
                            break;
                        }
                    }
                    scene.palettes.push((palette_name, stops));
                }
                "layer" => {
                    let (layer_name, _) = self.expect_ident()?;
                    let mut layer = LayerAst {
                        name: layer_name,
                        blend: "normal".to_string(),
                        opacity: 1.0,
                        statements: Vec::new(),
                        target: None,
                        depends: Vec::new(),
                        mask: None,
                    };
                    self.expect_symbol('{')?;
                    loop {
                        if self.accept_symbol('}') {
                            break;
                        }
                        if self.peek().kind == TokenKind::Eof {
                            return Err(self.error(self.peek().span, "unterminated layer block"));
                        }
                        match self.peek_ident() {
                            Some("blend") => {
                                self.next();
                                layer.blend = self.expect_ident()?.0;
                                self.expect_symbol(';')?;
                            }
                            Some("opacity") => {
                                self.next();
                                layer.opacity = self.parse_number()?;
                                self.expect_symbol(';')?;
                            }
                            _ => match self.parse_statement() {
                                Ok(stmt) => layer.statements.push(stmt),
                                Err(error) => {
                                    self.errors.push(error.to_string());
                                    if self.errors.len() >= 10 {
                                        break;
                                    }
                                    let before = self.pos;
                                    self.synchronize();
                                    if self.pos == before
                                        && self.peek().kind != TokenKind::Symbol('}')
                                        && self.peek().kind != TokenKind::Eof
                                    {
                                        self.next();
                                    }
                                }
                            },
                        }
                    }
                    scene.layers.push(layer);
                }
                "effects" => {
                    self.expect_symbol('{')?;
                    while !self.accept_symbol('}') {
                        let (effect, _) = self.expect_ident()?;
                        self.expect_symbol('(')?;
                        let value = if self.peek().kind == TokenKind::Symbol(')') {
                            0.0
                        } else {
                            // Optional named argument.
                            if matches!(self.peek().kind, TokenKind::Ident(_))
                                && self.peek2().kind == TokenKind::Symbol(':')
                            {
                                self.next();
                                self.next();
                            }
                            self.parse_number()?
                        };
                        // Skip any extra named arguments.
                        while self.accept_symbol(',') {
                            if matches!(self.peek().kind, TokenKind::Ident(_))
                                && self.peek2().kind == TokenKind::Symbol(':')
                            {
                                self.next();
                                self.next();
                            }
                            let _ = self.parse_expr(0)?;
                        }
                        self.expect_symbol(')')?;
                        self.expect_symbol(';')?;
                        scene.effects.push((effect, value));
                    }
                }
                "export" => {
                    scene.export = Some(self.expect_string()?);
                    if self.peek().kind == TokenKind::Symbol('{') {
                        self.skip_block()?;
                    } else {
                        self.expect_symbol(';')?;
                    }
                }
                "metadata" => {
                    self.expect_symbol('{')?;
                    while !self.accept_symbol('}') {
                        let (key, _) = self.expect_ident()?;
                        let value = if self.peek().kind == TokenKind::Symbol('[') {
                            self.next();
                            let mut items = Vec::new();
                            while !self.accept_symbol(']') {
                                items.push(self.expect_string()?);
                                self.accept_symbol(',');
                            }
                            items.join(", ")
                        } else if matches!(self.peek().kind, TokenKind::Str(_)) {
                            self.expect_string()?
                        } else {
                            self.expect_ident()?.0
                        };
                        self.expect_symbol(';')?;
                        scene.metadata.push((key, value));
                    }
                }
                "circle" | "rectangle" | "ring" | "line" => {
                    let layer = self.parse_shape(&keyword)?;
                    scene.layers.push(layer);
                }
                "particles" => {
                    let (_name, _) = self.expect_ident()?;
                    scene.particles = Some(self.parse_particles(scene.seed)?);
                }
                "simulation" => {
                    let (_name, _) = self.expect_ident()?;
                    scene.simulation = Some(self.parse_simulation(scene.seed)?);
                }
                "field" => {
                    let field = self.parse_field()?;
                    if scene.fields.iter().any(|f| f.name == field.name) {
                        return Err(
                            self.error(span, &format!("duplicate field name '{}'", field.name))
                        );
                    }
                    scene.fields.push(field);
                }
                "texture" => {
                    let decl = self.parse_texture_decl()?;
                    if scene.textures.iter().any(|t| t.name == decl.name) {
                        return Err(
                            self.error(span, &format!("duplicate texture name '{}'", decl.name))
                        );
                    }
                    scene.textures.push(decl);
                }
                "render_target" => {
                    let (target_name, _) = self.expect_ident()?;
                    self.expect_symbol(';')?;
                    scene.render_targets.push(target_name);
                }
                "pass_template" => {
                    let (template_name, _) = self.expect_ident()?;
                    self.expect_symbol('(')?;
                    let (input, _) = self.expect_ident()?;
                    self.expect_symbol(')')?;
                    let statements = self.parse_block()?;
                    scene.pass_templates.push(PassTemplate {
                        name: template_name,
                        input,
                        statements,
                    });
                }
                "pass" => {
                    let layer = self.parse_pass(&scene)?;
                    scene.layers.push(layer);
                }
                "animation" => {
                    if scene.animation.is_some() {
                        return Err(self.error(span, "duplicate animation declaration"));
                    }
                    scene.animation = Some(self.parse_animation()?);
                }
                "export_sequence" => {
                    if scene.export_sequence.is_some() {
                        return Err(self.error(span, "duplicate export_sequence declaration"));
                    }
                    scene.export_sequence = Some(self.expect_string()?);
                    self.expect_symbol(';')?;
                }
                "camera" | "environment" | "plane" | "sphere" | "box" | "cylinder" | "torus"
                | "area_light" | "point_light" | "render" => {
                    self.parse_scene3d_item(&mut scene, &keyword)?;
                }
                "material" => {
                    // Rewind one token: parse_material expects the keyword.
                    self.pos -= 1;
                    let material = self.parse_material()?;
                    scene
                        .scene3d
                        .get_or_insert_with(Scene3d::default)
                        .materials
                        .push(material);
                }
                other => {
                    return Err(self.error(span, &format!("unknown scene item '{other}'")));
                }
            }
        }
        Ok(scene)
    }

    fn parse_shape(&mut self, kind: &str) -> Result<LayerAst> {
        let name = if matches!(self.peek().kind, TokenKind::Ident(_)) {
            self.expect_ident()?.0
        } else {
            kind.to_string()
        };
        let mut props: HashMap<String, Expr> = HashMap::new();
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, _) = self.expect_ident()?;
            let expr = self.parse_expr(0)?;
            self.expect_symbol(';')?;
            props.insert(key, expr);
        }
        // Compile the shape as an SDF layer with alpha mask.
        let span = Span::default();
        let ident = |n: &str| Expr {
            kind: ExprKind::Ident(n.to_string()),
            span,
        };
        let call = |n: &str, args: Vec<Expr>| Expr {
            kind: ExprKind::Call(n.to_string(), args.into_iter().map(|a| (None, a)).collect()),
            span,
        };
        let bin = |l: Expr, op: &'static str, r: Expr| Expr {
            kind: ExprKind::Binary(Box::new(l), op, Box::new(r)),
            span,
        };
        let num = |v: f64| Expr {
            kind: ExprKind::Float(v),
            span,
        };
        let position = props
            .remove("position")
            .unwrap_or_else(|| call("vec2", vec![num(0.0), num(0.0)]));
        let fill = props.remove("fill").unwrap_or(Expr {
            kind: ExprKind::Color([1.0, 1.0, 1.0]),
            span,
        });
        let p = bin(ident("centered_uv"), "-", position.clone());
        let distance = match kind {
            "circle" => {
                let radius = props.remove("radius").unwrap_or(Expr {
                    kind: ExprKind::Float(0.2),
                    span,
                });
                call("sd_circle", vec![p, radius])
            }
            "ring" => {
                let radius = props.remove("radius").unwrap_or(Expr {
                    kind: ExprKind::Float(0.3),
                    span,
                });
                let width = props.remove("width").unwrap_or(Expr {
                    kind: ExprKind::Float(0.02),
                    span,
                });
                call("sd_ring", vec![p, radius, width])
            }
            "rectangle" => {
                let size = props
                    .remove("size")
                    .unwrap_or_else(|| call("vec2", vec![num(0.4), num(0.3)]));
                call("sd_box", vec![p, size])
            }
            _ => {
                // line: from position to end
                let end = props
                    .remove("end")
                    .unwrap_or_else(|| call("vec2", vec![num(0.8), num(0.0)]));
                let width = props.remove("width").unwrap_or(Expr {
                    kind: ExprKind::Float(0.01),
                    span,
                });
                call(
                    "sd_segment",
                    vec![ident("centered_uv"), position, end, width],
                )
            }
        };
        let mask = bin(
            Expr {
                kind: ExprKind::Float(1.0),
                span,
            },
            "-",
            call(
                "smoothstep",
                vec![
                    Expr {
                        kind: ExprKind::Float(-0.004),
                        span,
                    },
                    Expr {
                        kind: ExprKind::Float(0.004),
                        span,
                    },
                    ident("d"),
                ],
            ),
        );
        Ok(LayerAst {
            name,
            blend: "normal".to_string(),
            opacity: 1.0,
            target: None,
            depends: Vec::new(),
            mask: None,
            statements: vec![
                Stmt::Let("d".to_string(), false, None, distance, span),
                Stmt::AssignColor(fill),
                Stmt::AssignAlpha(mask),
            ],
        })
    }

    fn parse_particles(&mut self, scene_seed: u64) -> Result<ParticleSpec> {
        let mut spec = ParticleSpec {
            count: 10_000,
            seed: scene_seed,
            size: 2.0,
            color: [1.0, 0.85, 0.5],
            opacity: 0.5,
            steps: 60,
            flow: 0.01,
        };
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, span) = self.expect_ident()?;
            match key.as_str() {
                "count" => spec.count = self.expect_int()?.clamp(0, 2_000_000) as u32,
                "seed" => spec.seed = self.expect_int()? as u64,
                "size" => spec.size = self.parse_number()?,
                "opacity" => spec.opacity = self.parse_number()?,
                "steps" => spec.steps = self.expect_int()?.clamp(0, 10_000) as u32,
                "flow" => spec.flow = self.parse_number()?,
                "color" => spec.color = self.parse_color_value()?,
                "spawn" | "update" | "simulate" | "draw" => {
                    self.skip_block()?;
                    continue;
                }
                other => {
                    return Err(self.error(span, &format!("unknown particles property '{other}'")));
                }
            }
            self.accept_symbol(';');
        }
        Ok(spec)
    }

    fn parse_simulation(&mut self, scene_seed: u64) -> Result<SimSpec> {
        let mut spec = SimSpec {
            seed: scene_seed,
            ..Default::default()
        };
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, span) = self.expect_ident()?;
            match key.as_str() {
                "type" => {
                    let _ = self.expect_ident()?;
                }
                "resolution" => {
                    spec.resolution = self.expect_int()?.clamp(16, 1024) as u32;
                    if self.peek_ident() == Some("x") {
                        self.next();
                        spec.height = self.expect_int()?.clamp(16, 1024) as u32;
                    }
                }
                "iterations" => spec.iterations = self.expect_int()?.clamp(0, 20_000) as u32,
                "feed" => spec.feed = self.parse_number()?,
                "kill" => spec.kill = self.parse_number()?,
                "diffusion_a" => spec.diffusion_a = self.parse_number()?.clamp(0.0, 1.0),
                "diffusion_b" => spec.diffusion_b = self.parse_number()?.clamp(0.0, 1.0),
                "seed_blobs" => spec.seed_blobs = self.expect_int()?.clamp(0, 100_000) as u32,
                "seed" => spec.seed = self.expect_int()? as u64,
                "parameters" | "initial" => {
                    // Parse nested simple properties.
                    self.expect_symbol('{')?;
                    while !self.accept_symbol('}') {
                        let (inner, _) = self.expect_ident()?;
                        match inner.as_str() {
                            "feed" => spec.feed = self.parse_number()?,
                            "kill" => spec.kill = self.parse_number()?,
                            "seed" => spec.seed = self.expect_int()? as u64,
                            _ => {
                                let _ = self.parse_expr(0)?;
                            }
                        }
                        self.accept_symbol(';');
                    }
                    continue;
                }
                other => {
                    return Err(self.error(span, &format!("unknown simulation property '{other}'")));
                }
            }
            self.accept_symbol(';');
        }
        Ok(spec)
    }

    /// `field name { resolution W x H; splat { ... } }` — the
    /// splat block is ordinary PrismScript statements plus
    /// `emit(pos, radius, amount);`. Resolution is optional:
    /// without it the grid is proportional to the render size.
    fn parse_field(&mut self) -> Result<FieldAst> {
        let (name, _) = self.expect_ident()?;
        let mut field = FieldAst {
            name,
            ..Default::default()
        };
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, span) = self.expect_ident()?;
            match key.as_str() {
                "resolution" => {
                    field.width = self.expect_int()?.clamp(16, 2048) as u32;
                    self.expect_keyword("x")?;
                    field.height = self.expect_int()?.clamp(16, 2048) as u32;
                    self.expect_symbol(';')?;
                }
                "splat" => {
                    field.statements = self.parse_block()?;
                }
                other => {
                    return Err(self.error(
                        span,
                        &format!("unknown field property '{other}' (resolution|splat)"),
                    ));
                }
            }
        }
        if field.statements.is_empty() {
            return Err(self.error(
                self.peek().span,
                "field needs a splat block: field name { splat { emit(uv, 1.0, 0.1); } }",
            ));
        }
        Ok(field)
    }

    fn parse_texture_decl(&mut self) -> Result<TextureDecl> {
        let (name, _) = self.expect_ident()?;
        let mut decl = TextureDecl {
            name,
            width: 64,
            height: 64,
            cells: 8,
            seed: 82_931,
            color_a: [0.05, 0.05, 0.08],
            color_b: [0.95, 0.75, 0.35],
            ..Default::default()
        };
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, span) = self.expect_ident()?;
            self.accept_symbol(':');
            match key.as_str() {
                "path" => decl.path = Some(self.expect_string()?),
                "procedural" => decl.procedural = Some(self.expect_ident()?.0),
                "color_space" => {
                    decl.color_space = match self.expect_ident()?.0.as_str() {
                        "srgb" => TextureColorSpace::Srgb,
                        "linear" => TextureColorSpace::Linear,
                        other => {
                            return Err(self.error(
                                span,
                                &format!("unknown color_space '{other}' (srgb|linear)"),
                            ));
                        }
                    };
                }
                "filter" => {
                    decl.filter = match self.expect_ident()?.0.as_str() {
                        "nearest" => TextureFilter::Nearest,
                        "linear" => TextureFilter::Linear,
                        other => {
                            return Err(self.error(
                                span,
                                &format!("unknown filter '{other}' (nearest|linear)"),
                            ));
                        }
                    };
                }
                "wrap" => {
                    decl.wrap = match self.expect_ident()?.0.as_str() {
                        "clamp" => TextureWrap::Clamp,
                        "repeat" => TextureWrap::Repeat,
                        "mirror" => TextureWrap::Mirror,
                        other => {
                            return Err(self.error(
                                span,
                                &format!("unknown wrap '{other}' (clamp|repeat|mirror)"),
                            ));
                        }
                    };
                }
                "size" => {
                    decl.width = self.expect_int()?.clamp(1, 4096) as u32;
                    if self.peek_ident() == Some("x") {
                        self.next();
                        decl.height = self.expect_int()?.clamp(1, 4096) as u32;
                    } else {
                        decl.height = decl.width;
                    }
                }
                "cells" => decl.cells = self.expect_int()?.clamp(1, 256) as u32,
                "seed" => decl.seed = self.expect_int()? as u64,
                "color_a" => decl.color_a = self.parse_color_value()?,
                "color_b" => decl.color_b = self.parse_color_value()?,
                other => {
                    return Err(self.error(span, &format!("unknown texture property '{other}'")));
                }
            }
            self.accept_symbol(';');
        }
        if decl.path.is_some() == decl.procedural.is_some() {
            return Err(self.error(
                Span::default(),
                "texture needs exactly one of path or procedural checker|gradient|noise",
            ));
        }
        Ok(decl)
    }

    fn parse_animation(&mut self) -> Result<AnimationSpec> {
        let mut spec = AnimationSpec::default();
        self.expect_symbol('{')?;
        while !self.accept_symbol('}') {
            let (key, span) = self.expect_ident()?;
            self.accept_symbol(':');
            match key.as_str() {
                "fps" => {
                    spec.fps = self.parse_number()?;
                    if !(spec.fps > 0.0 && spec.fps <= 240.0) {
                        return Err(self.error(span, "animation fps must be in (0, 240]"));
                    }
                }
                "frames" => {
                    let frames = self.expect_int()?;
                    if !(1..=100_000).contains(&frames) {
                        return Err(self.error(span, "animation frames must be in 1..=100000"));
                    }
                    spec.frames = frames as u32;
                }
                other => {
                    return Err(self.error(span, &format!("unknown animation property '{other}'")));
                }
            }
            self.accept_symbol(';');
        }
        Ok(spec)
    }

    fn parse_vec3_value(&mut self) -> Result<[f32; 3]> {
        self.expect_keyword("vec3")?;
        self.expect_symbol('(')?;
        let x = self.parse_number()?;
        self.expect_symbol(',')?;
        let y = self.parse_number()?;
        self.expect_symbol(',')?;
        let z = self.parse_number()?;
        self.expect_symbol(')')?;
        Ok([x, y, z])
    }

    fn parse_scene3d_item(&mut self, scene: &mut SceneAst, kind: &str) -> Result<()> {
        let scene3d = scene.scene3d.get_or_insert_with(Scene3d::default);
        if scene3d.focal == 0.0 {
            scene3d.camera_pos = [0.0, 1.5, 5.0];
            scene3d.camera_target = [0.0, 0.6, 0.0];
            scene3d.focal = 50.0;
            scene3d.env_color = [0.9, 0.88, 0.85];
            scene3d.env_intensity = 0.6;
        }
        match kind {
            "camera" | "environment" | "render" => {
                self.expect_symbol('{')?;
                while !self.accept_symbol('}') {
                    let (key, _) = self.expect_ident()?;
                    match key.as_str() {
                        "position" => scene3d.camera_pos = self.parse_vec3_value()?,
                        "target" => scene3d.camera_target = self.parse_vec3_value()?,
                        "focal_length" => scene3d.focal = self.parse_number()?,
                        "aperture" => scene3d.aperture = self.parse_number()?.clamp(0.0, 2.0),
                        "focus_distance" => scene3d.focus_distance = self.parse_number()?.max(0.0),
                        "samples" => scene3d.samples = self.parse_number()?.clamp(0.0, 64.0) as u32,
                        "color" => scene3d.env_color = self.parse_color_value()?,
                        "intensity" => scene3d.env_intensity = self.parse_number()?,
                        _ => {
                            let _ = self.parse_expr(0)?;
                        }
                    }
                    self.accept_symbol(';');
                }
            }
            "area_light" | "point_light" => {
                let _ = self.expect_ident()?;
                let mut light = Light3d {
                    position: [0.0, 5.0, 3.0],
                    color: [1.0, 0.95, 0.88],
                    intensity: 10.0,
                };
                self.expect_symbol('{')?;
                while !self.accept_symbol('}') {
                    let (key, _) = self.expect_ident()?;
                    match key.as_str() {
                        "position" => light.position = self.parse_vec3_value()?,
                        "color" => light.color = self.parse_color_value()?,
                        "intensity" => light.intensity = self.parse_number()?,
                        "target" => {
                            let _ = self.parse_vec3_value()?;
                        }
                        _ => {
                            let _ = self.parse_expr(0)?;
                        }
                    }
                    self.accept_symbol(';');
                }
                scene3d.lights.push(light);
            }
            object_kind => {
                let _ = self.expect_ident()?;
                let mut object = Object3d {
                    kind: object_kind.to_string(),
                    position: [0.0; 3],
                    size: [1.0, 1.0, 1.0],
                    radius: 0.5,
                    height: 1.0,
                    material: String::new(),
                };
                self.expect_symbol('{')?;
                while !self.accept_symbol('}') {
                    let (key, _) = self.expect_ident()?;
                    match key.as_str() {
                        "position" => object.position = self.parse_vec3_value()?,
                        "size" => object.size = self.parse_vec3_value()?,
                        "radius" | "major_radius" => object.radius = self.parse_number()?,
                        "minor_radius" => object.size[0] = self.parse_number()?,
                        "height" => object.height = self.parse_number()?,
                        "material" => {
                            let (first, _) = self.expect_ident()?;
                            object.material = if self.accept_symbol('.') {
                                format!("{first}.{}", self.expect_ident()?.0)
                            } else {
                                first
                            };
                        }
                        _ => {
                            let _ = self.parse_expr(0)?;
                        }
                    }
                    self.accept_symbol(';');
                }
                scene3d.objects.push(object);
            }
        }
        Ok(())
    }

    fn parse_statement(&mut self) -> Result<Stmt> {
        let (keyword, span) = self.expect_ident()?;
        match keyword.as_str() {
            "let" | "var" => {
                let mutable = keyword == "var";
                let (name, _) = self.expect_ident()?;
                let annotation = if self.accept_symbol(':') {
                    Some(self.parse_type_name()?)
                } else {
                    None
                };
                self.expect_symbol('=')?;
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::Let(name, mutable, annotation, expr, span))
            }
            "color" => {
                self.expect_symbol('=')?;
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::AssignColor(expr))
            }
            "alpha" => {
                self.expect_symbol('=')?;
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::AssignAlpha(expr))
            }
            "albedo" | "height" | "roughness" | "metallic"
                if self.peek().kind == TokenKind::Symbol('=') =>
            {
                let output: &'static str = match keyword.as_str() {
                    "albedo" => "albedo",
                    "height" => "height",
                    "roughness" => "roughness",
                    _ => "metallic",
                };
                self.expect_symbol('=')?;
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::AssignOutput(output, expr))
            }
            "return" => {
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::Return(expr))
            }
            "emit" => {
                self.expect_symbol('(')?;
                let mut args = Vec::new();
                loop {
                    args.push(self.parse_expr(0)?);
                    if !self.accept_symbol(',') {
                        break;
                    }
                }
                self.expect_symbol(')')?;
                self.expect_symbol(';')?;
                Ok(Stmt::Emit(args, span))
            }
            "if" => {
                let cond = self.parse_expr(0)?;
                let then = self.parse_block()?;
                let otherwise = if self.peek_ident() == Some("else") {
                    self.next();
                    if self.peek_ident() == Some("if") {
                        vec![self.parse_statement()?]
                    } else {
                        self.parse_block()?
                    }
                } else {
                    Vec::new()
                };
                Ok(Stmt::If(cond, then, otherwise))
            }
            "break" => {
                self.expect_symbol(';')?;
                Ok(Stmt::Break(span))
            }
            "continue" => {
                self.expect_symbol(';')?;
                Ok(Stmt::Continue(span))
            }
            "while" => {
                let cond = self.parse_expr(0)?;
                if self.peek_ident() != Some("budget") {
                    return Err(self.error(
                        span,
                        "while needs a verifiable budget: while cond budget N { ... }",
                    ));
                }
                self.next();
                let budget = self.expect_int()?;
                if !(1..=100_000).contains(&budget) {
                    return Err(self.error(span, "while budget must be 1..=100000"));
                }
                let body = self.parse_block()?;
                Ok(Stmt::While(cond, budget as u32, body, span))
            }
            "match" => {
                let scrutinee = self.parse_expr(0)?;
                self.expect_symbol('{')?;
                let mut arms = Vec::new();
                let mut default: Option<Vec<Stmt>> = None;
                while !self.accept_symbol('}') {
                    let mut patterns = Vec::new();
                    let mut is_default = false;
                    loop {
                        if self.peek_ident() == Some("_") {
                            self.next();
                            is_default = true;
                        } else {
                            let negative = self.accept_symbol('-');
                            let token = self.next();
                            let value = match token.kind {
                                TokenKind::Int(v) => v as f64,
                                TokenKind::Float(v) => v,
                                TokenKind::Ident(ref name) if name == "true" => 1.0,
                                TokenKind::Ident(ref name) if name == "false" => 0.0,
                                _ => {
                                    return Err(self.error(
                                        token.span,
                                        "match patterns are literals or _ (e.g. 1 | 2 => { ... })",
                                    ));
                                }
                            };
                            patterns.push(if negative { -value } else { value });
                        }
                        if !self.accept_symbol('|') {
                            break;
                        }
                    }
                    if !self.accept_op("=>") {
                        return Err(self.error(span, "match arm needs => { ... }"));
                    }
                    let body = self.parse_block()?;
                    if is_default {
                        if default.is_some() {
                            return Err(self.error(span, "match has two _ default arms"));
                        }
                        default = Some(body);
                    } else {
                        arms.push((patterns, body));
                    }
                }
                let Some(default) = default else {
                    return Err(self.error(span, "match needs a _ default arm"));
                };
                Ok(Stmt::Match(scrutinee, arms, default, span))
            }
            "for" => {
                let (name, _) = self.expect_ident()?;
                self.expect_keyword("in")?;
                let start = self.parse_expr(0)?;
                if !self.accept_op("..") {
                    return Err(self.error(span, "for loop needs a bounded range: for i in 0..8"));
                }
                let end = self.parse_expr(0)?;
                let body = self.parse_block()?;
                Ok(Stmt::For(name, start, end, body, span))
            }
            name => {
                // Assignment to a variable or a path into an
                // aggregate: `t.position = p;`, `colors[i] += c;`
                let mut path = Vec::new();
                loop {
                    if self.peek_symbol('.') && self.peek2().kind != TokenKind::Symbol('.') {
                        self.next();
                        let (field, _) = self.expect_ident()?;
                        path.push(PathSeg::Field(field));
                    } else if self.accept_symbol('[') {
                        let index = self.parse_expr(0)?;
                        self.expect_symbol(']')?;
                        path.push(PathSeg::Index(index));
                    } else {
                        break;
                    }
                }
                let op: &'static str = if self.accept_symbol('=') {
                    "="
                } else if self.accept_op("+=") {
                    "+="
                } else if self.accept_op("-=") {
                    "-="
                } else if self.accept_op("*=") {
                    "*="
                } else if self.accept_op("/=") {
                    "/="
                } else {
                    return Err(self.error(
                        span,
                        &format!("unknown statement '{name}' (let|var|color|alpha|if|for|return|assignment)"),
                    ));
                };
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                if path.is_empty() {
                    Ok(Stmt::Assign(name.to_string(), op, expr, span))
                } else {
                    Ok(Stmt::AssignPath(name.to_string(), path, op, expr, span))
                }
            }
        }
    }

    fn parse_expr(&mut self, min_prec: u8) -> Result<Expr> {
        self.depth += 1;
        if self.depth > 200 {
            self.depth -= 1;
            return Err(self.error(self.peek().span, "expression nesting too deep"));
        }
        let result = self.parse_expr_inner(min_prec);
        self.depth -= 1;
        result
    }

    fn parse_expr_inner(&mut self, min_prec: u8) -> Result<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let (op, prec): (&'static str, u8) = match &self.peek().kind {
                TokenKind::Op("||") => ("||", 1),
                TokenKind::Op("&&") => ("&&", 2),
                TokenKind::Op("==") => ("==", 3),
                TokenKind::Op("!=") => ("!=", 3),
                TokenKind::Op("<=") => ("<=", 3),
                TokenKind::Op(">=") => (">=", 3),
                TokenKind::Symbol('<') => ("<", 3),
                TokenKind::Symbol('>') => (">", 3),
                TokenKind::Symbol('+') => ("+", 4),
                TokenKind::Symbol('-') => ("-", 4),
                TokenKind::Symbol('*') => ("*", 5),
                TokenKind::Symbol('/') => ("/", 5),
                TokenKind::Symbol('%') => ("%", 5),
                _ => break,
            };
            if prec < min_prec {
                break;
            }
            self.next();
            let right = self.parse_expr(prec + 1)?;
            let span = Span {
                start: left.span.start,
                end: right.span.end,
            };
            left = Expr {
                kind: ExprKind::Binary(Box::new(left), op, Box::new(right)),
                span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        if self.peek().kind == TokenKind::Symbol('-') {
            let token = self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr {
                span: Span {
                    start: token.span.start,
                    end: inner.span.end,
                },
                kind: ExprKind::Unary("-", Box::new(inner)),
            });
        }
        if self.peek().kind == TokenKind::Symbol('!') {
            let token = self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr {
                span: Span {
                    start: token.span.start,
                    end: inner.span.end,
                },
                kind: ExprKind::Unary("!", Box::new(inner)),
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            // Member access, but not the `..` range operator.
            if self.peek().kind == TokenKind::Symbol('.')
                && self.peek2().kind != TokenKind::Symbol('.')
            {
                self.next();
                let (member, span) = self.expect_ident()?;
                expr = Expr {
                    span: Span {
                        start: expr.span.start,
                        end: span.end,
                    },
                    kind: ExprKind::Member(Box::new(expr), member),
                };
            } else if self.accept_symbol('[') {
                let index = self.parse_expr(0)?;
                let end = index.span.end;
                self.expect_symbol(']')?;
                expr = Expr {
                    span: Span {
                        start: expr.span.start,
                        end,
                    },
                    kind: ExprKind::Index(Box::new(expr), Box::new(index)),
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    /// True when tokens at `pos` start a struct literal body:
    /// `{ field: ... }` or `{ }`. Guards `if x { ... }` from
    /// being misread as a struct literal.
    fn struct_lit_ahead(&self, pos: usize, allow_empty: bool) -> bool {
        let kind = |offset: usize| self.tokens.get(pos + offset).map(|token| &token.kind);
        kind(0) == Some(&TokenKind::Symbol('{'))
            && ((allow_empty && kind(1) == Some(&TokenKind::Symbol('}')))
                || (matches!(kind(1), Some(TokenKind::Ident(_)))
                    && kind(2) == Some(&TokenKind::Symbol(':'))))
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        let token = self.next();
        match token.kind {
            TokenKind::Float(v) => Ok(Expr {
                kind: ExprKind::Float(v),
                span: token.span,
            }),
            TokenKind::Int(v) => Ok(Expr {
                kind: ExprKind::Int(v),
                span: token.span,
            }),
            TokenKind::Color(c) => Ok(Expr {
                kind: ExprKind::Color(c),
                span: token.span,
            }),
            TokenKind::Symbol('(') => {
                let expr = self.parse_expr(0)?;
                self.expect_symbol(')')?;
                Ok(expr)
            }
            TokenKind::Symbol('[') => {
                let mut elems = Vec::new();
                if !self.accept_symbol(']') {
                    loop {
                        elems.push(self.parse_expr(0)?);
                        if self.accept_symbol(']') {
                            break;
                        }
                        self.expect_symbol(',')?;
                        if self.accept_symbol(']') {
                            break;
                        }
                    }
                }
                Ok(Expr {
                    kind: ExprKind::ArrayLit(elems),
                    span: token.span,
                })
            }
            TokenKind::Ident(name) => {
                if name == "true" || name == "false" {
                    return Ok(Expr {
                        kind: ExprKind::Bool(name == "true"),
                        span: token.span,
                    });
                }
                // Qualified call `alias.name(args)` (module alias
                // or stdlib namespace, V3 P1): only when a call
                // follows, so `p.x` stays member access.
                let mut name = name;
                while self.peek().kind == TokenKind::Symbol('.')
                    && matches!(self.peek2().kind, TokenKind::Ident(_))
                {
                    // Look ahead for '(' after the member name.
                    let after_member = self.tokens.get(self.pos + 2).map(|token| &token.kind);
                    if after_member == Some(&TokenKind::Symbol('('))
                        || self.struct_lit_ahead(self.pos + 2, true)
                    {
                        self.next(); // '.'
                        let (member, _) = self.expect_ident()?;
                        name = format!("{name}.{member}");
                        break;
                    }
                    // `math.noise.fbm(...)`: consume one segment
                    // only if a further `.member(` follows.
                    let further = (
                        self.tokens.get(self.pos + 2).map(|t| &t.kind),
                        self.tokens.get(self.pos + 3).map(|t| &t.kind),
                        self.tokens.get(self.pos + 4).map(|t| &t.kind),
                    );
                    if further.0 == Some(&TokenKind::Symbol('.'))
                        && matches!(further.1, Some(TokenKind::Ident(_)))
                        && further.2 == Some(&TokenKind::Symbol('('))
                    {
                        self.next(); // '.'
                        let (member, _) = self.expect_ident()?;
                        name = format!("{name}.{member}");
                        continue;
                    }
                    break;
                }
                if self.struct_lit_ahead(
                    self.pos,
                    name.rsplit('.')
                        .next()
                        .is_some_and(|last| last.starts_with(char::is_uppercase)),
                ) {
                    self.expect_symbol('{')?;
                    let mut fields = Vec::new();
                    while !self.accept_symbol('}') {
                        let (field, _) = self.expect_ident()?;
                        self.expect_symbol(':')?;
                        fields.push((field, self.parse_expr(0)?));
                        if !self.accept_symbol(',') {
                            self.expect_symbol('}')?;
                            break;
                        }
                    }
                    Ok(Expr {
                        kind: ExprKind::StructLit(name, fields),
                        span: token.span,
                    })
                } else if self.accept_symbol('(') {
                    let mut args = Vec::new();
                    if !self.accept_symbol(')') {
                        loop {
                            let arg_name = if matches!(self.peek().kind, TokenKind::Ident(_))
                                && self.peek2().kind == TokenKind::Symbol(':')
                            {
                                let (n, _) = self.expect_ident()?;
                                self.expect_symbol(':')?;
                                Some(n)
                            } else {
                                None
                            };
                            args.push((arg_name, self.parse_expr(0)?));
                            if self.accept_symbol(')') {
                                break;
                            }
                            self.expect_symbol(',')?;
                        }
                    }
                    Ok(Expr {
                        kind: ExprKind::Call(name, args),
                        span: token.span,
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(name),
                        span: token.span,
                    })
                }
            }
            _ => Err(self.error(token.span, "expected expression")),
        }
    }
}

pub(crate) fn parse(source: &str) -> Result<ProgramAst> {
    parse_tokens(source, lex(source)?)
}

fn parse_tokens(source: &str, tokens: Vec<Token>) -> Result<ProgramAst> {
    parse_tokens_mode(source, tokens, false)
}

/// Parse a module file: declarations only, scene optional
/// (V3 P1 module graph).
pub(crate) fn parse_module(source: &str) -> Result<ProgramAst> {
    parse_tokens_mode(source, lex(source)?, true)
}

fn parse_tokens_mode(source: &str, tokens: Vec<Token>, allow_no_scene: bool) -> Result<ProgramAst> {
    let mut parser = Parser {
        source,
        map: SourceMap::new(source),
        tokens,
        pos: 0,
        depth: 0,
        errors: Vec::new(),
        allow_no_scene,
    };
    parser.parse_program()
}

pub fn ast_dump(source: &str) -> Result<String> {
    let ast = parse(source)?;
    Ok(format!("{ast:#?}\n"))
}

// ---------------------------------------------------------------------------
// Types, IR, builtins
// ---------------------------------------------------------------------------
/// PrismScript types (V3 P2). Values live in `[f32; 4]` registers:
/// scalars/vectors/colors take one register, `mat3`/`mat4` take
/// 3/4 consecutive column registers (column-major, like WGSL).
/// `int` is a true integer type (distinct from `float`):
/// truncating division, remainder with the dividend's sign, exact
/// for |value| <= 2^24 (the f32 storage bound, documented).
/// Structs and fixed arrays (next P2 slice) flatten the same way,
/// so every backend keeps consuming the same register IR and
/// `.pfc` v3 encoding is unchanged for these programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Float,
    Int,
    Vec2,
    Vec3,
    Vec4,
    Color,
    Bool,
    Mat3,
    Mat4,
    /// User struct by index into the program's struct table.
    Struct(u16),
    /// Fixed array: element type code (see `Type::code`) and
    /// compile-time length. Element is never itself an array.
    Array(u16, u16),
}

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Float => "float",
            Type::Int => "int",
            Type::Vec2 => "vec2",
            Type::Vec3 => "vec3",
            Type::Vec4 => "vec4",
            Type::Color => "color",
            Type::Bool => "bool",
            Type::Mat3 => "mat3",
            Type::Mat4 => "mat4",
            Type::Struct(_) => "struct",
            Type::Array(_, _) => "array",
        }
    }
    fn from_name(name: &str) -> Option<Type> {
        Some(match name {
            "float" => Type::Float,
            "int" => Type::Int,
            "vec2" => Type::Vec2,
            "vec3" => Type::Vec3,
            "vec4" => Type::Vec4,
            "color" => Type::Color,
            "bool" => Type::Bool,
            "mat3" => Type::Mat3,
            "mat4" => Type::Mat4,
            _ => return None,
        })
    }
    /// Consecutive registers this value occupies: matrices are
    /// one register per column, structs/arrays flatten to the
    /// sum/product of their parts (V3 P2). Recursive structs are
    /// rejected by validation before this is trusted; the depth
    /// cap keeps a bad table from recursing forever.
    fn width(self, structs: &[StructDef]) -> u16 {
        self.width_depth(structs, 0)
    }

    fn width_depth(self, structs: &[StructDef], depth: u32) -> u16 {
        if depth > 32 {
            return 1024;
        }
        match self {
            Type::Mat3 => 3,
            Type::Mat4 => 4,
            Type::Struct(index) => structs
                .get(index as usize)
                .map(|def| {
                    def.fields
                        .iter()
                        .filter_map(|(_, ty)| resolve_type_name(structs, ty).ok())
                        .map(|ty| ty.width_depth(structs, depth + 1))
                        .sum()
                })
                .unwrap_or(1),
            Type::Array(code, len) => Type::from_code(code)
                .map(|elem| elem.width_depth(structs, depth + 1) * len)
                .unwrap_or(1),
            _ => 1,
        }
    }

    /// Small code for array element types; `None` for arrays
    /// themselves (no nested arrays).
    fn code(self) -> Option<u16> {
        Some(match self {
            Type::Float => 0,
            Type::Int => 1,
            Type::Bool => 2,
            Type::Vec2 => 3,
            Type::Vec3 => 4,
            Type::Vec4 => 5,
            Type::Color => 6,
            Type::Mat3 => 7,
            Type::Mat4 => 8,
            Type::Struct(index) => 16 + index,
            Type::Array(_, _) => return None,
        })
    }

    fn from_code(code: u16) -> Option<Type> {
        Some(match code {
            0 => Type::Float,
            1 => Type::Int,
            2 => Type::Bool,
            3 => Type::Vec2,
            4 => Type::Vec3,
            5 => Type::Vec4,
            6 => Type::Color,
            7 => Type::Mat3,
            8 => Type::Mat4,
            16..=1023 => Type::Struct(code - 16),
            _ => return None,
        })
    }

    fn is_aggregate(self) -> bool {
        matches!(self, Type::Struct(_) | Type::Array(_, _))
    }
    fn is_scalar(self) -> bool {
        matches!(self, Type::Float | Type::Int | Type::Bool)
    }
    /// Lane count for swizzle validation; color has an alpha lane.
    fn lanes(self) -> usize {
        match self {
            Type::Vec2 => 2,
            Type::Vec3 => 3,
            Type::Vec4 | Type::Color => 4,
            _ => 1,
        }
    }
    fn mat_dim(self) -> Option<usize> {
        match self {
            Type::Mat3 => Some(3),
            Type::Mat4 => Some(4),
            _ => None,
        }
    }
    /// Can a value of type `src` be stored in a `self` slot?
    /// int/bool promote to float; everything else is exact.
    fn accepts(self, src: Type) -> bool {
        self == src || (self == Type::Float && matches!(src, Type::Int | Type::Bool))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Instr {
    ConstFloat(u16, f32),
    ConstColor(u16, [f32; 3]),
    LoadUv(u16),
    LoadCenteredUv(u16),
    LoadSeed(u16),
    Move(u16, u16),
    Neg(u16, u16),
    Not(u16, u16),
    Add(u16, u16, u16),
    Sub(u16, u16, u16),
    Mul(u16, u16, u16),
    Div(u16, u16, u16),
    Mod(u16, u16, u16),
    Cmp(u16, u8, u16, u16),
    And(u16, u16, u16),
    Or(u16, u16, u16),
    Member(u16, u16, u8),
    CallBuiltin(u16, u8, [u16; 4], u8),
    PaletteSample(u16, u8, u16),
    SampleField(u16, u16),
    Jump(u32),
    JumpIfFalse(u16, u32),
    StoreColor(u16),
    StoreAlpha(u16),
    /// Material texture scalar output: kind 0=height, 1=roughness,
    /// 2=metallic. (Albedo reuses StoreColor.)
    StoreOutput(u8, u16),
    LoadSurfacePos(u16),
    LoadSurfaceNormal(u16),
    /// Animation input (V3 P2): kind 0 = time (seconds, float),
    /// 1 = frame (int), 2 = fps (float). Not encodable in
    /// `.pfc` v3; `encode_checked` errors clearly (v4 later).
    LoadTime(u16, u8),
    /// Texture sample (V3 P3, opcode 30, v4 only):
    /// out, texture index, uv register, kind 0=color 1=vec4.
    SampleTexture(u16, u8, u16, u8),
    /// Sample a render target: out, target index, uv reg,
    /// kind (0 color, 1 vec4). Opcode 31, v4 only.
    SampleTarget(u16, u8, u16, u8),
    /// Splat into the field being computed: pos (vec2) reg,
    /// radius reg, amount reg. Only inside a field block.
    /// Opcode 32, v4 only (FEATURE_FIELDS).
    Splat(u16, u16, u16),
    /// Sample a declared density field: out, field index,
    /// uv reg. Opcode 33, v4 only (FEATURE_FIELDS).
    SampleNamedField(u16, u8, u16),
}

/// Centralized builtin signatures (V3 PR5): parameter names,
/// types, optionality and return type for every builtin, used by
/// the typechecker (argument validation + named-argument
/// reordering), the LSP (completion/hover/signature help) and
/// docs. Order is part of the bytecode format; append only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParamType {
    Float,
    Vec2,
    Vec3,
    Vec4,
    Color,
    /// vec2, vec3 or vec4 (length/dot/distance/normalize inputs).
    Vec,
    /// Any numeric/vector/color type (mix/lerp endpoints, checked
    /// for mutual compatibility separately).
    Any,
    /// A palette name, not an expression value (gradient/palette).
    Palette,
    /// A field name, not an expression value (field_sample).
    Field,
}

impl ParamType {
    fn name(self) -> &'static str {
        match self {
            ParamType::Float => "float",
            ParamType::Vec2 => "vec2",
            ParamType::Vec3 => "vec3",
            ParamType::Vec4 => "vec4",
            ParamType::Color => "color",
            ParamType::Vec => "vec2|vec3|vec4",
            ParamType::Any => "float|int|vec2|vec3|vec4|color",
            ParamType::Palette => "palette",
            ParamType::Field => "field",
        }
    }
    fn accepts(self, ty: Type) -> bool {
        match self {
            // int/bool promote to float arguments.
            ParamType::Float => matches!(ty, Type::Float | Type::Int | Type::Bool),
            ParamType::Vec2 => ty == Type::Vec2,
            ParamType::Vec3 => ty == Type::Vec3,
            ParamType::Vec4 => ty == Type::Vec4,
            ParamType::Color => ty == Type::Color,
            ParamType::Vec => matches!(ty, Type::Vec2 | Type::Vec3 | Type::Vec4),
            ParamType::Any => matches!(
                ty,
                Type::Float | Type::Int | Type::Vec2 | Type::Vec3 | Type::Vec4 | Type::Color
            ),
            ParamType::Palette | ParamType::Field => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BuiltinParam {
    name: &'static str,
    ty: ParamType,
    optional: bool,
}

const fn bp(name: &'static str, ty: ParamType) -> BuiltinParam {
    BuiltinParam {
        name,
        ty,
        optional: false,
    }
}
const fn bpo(name: &'static str, ty: ParamType) -> BuiltinParam {
    BuiltinParam {
        name,
        ty,
        optional: true,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReturnType {
    Float,
    Int,
    Vec2,
    Vec3,
    Vec4,
    Color,
    Mat3,
    Mat4,
    SameAsFirst,
    SameAsFourth,
}

impl ReturnType {
    fn name(self) -> &'static str {
        match self {
            ReturnType::Float => "float",
            ReturnType::Int => "int",
            ReturnType::Vec2 => "vec2",
            ReturnType::Vec3 => "vec3",
            ReturnType::Vec4 => "vec4",
            ReturnType::Color => "color",
            ReturnType::Mat3 => "mat3",
            ReturnType::Mat4 => "mat4",
            ReturnType::SameAsFirst => "same as first argument",
            ReturnType::SameAsFourth => "same as fourth argument",
        }
    }
    fn resolve(self, arg_types: &[Type]) -> Type {
        match self {
            ReturnType::Float => Type::Float,
            ReturnType::Int => Type::Int,
            ReturnType::Vec2 => Type::Vec2,
            ReturnType::Vec3 => Type::Vec3,
            ReturnType::Vec4 => Type::Vec4,
            ReturnType::Color => Type::Color,
            ReturnType::Mat3 => Type::Mat3,
            ReturnType::Mat4 => Type::Mat4,
            ReturnType::SameAsFirst => arg_types.first().copied().unwrap_or(Type::Float),
            ReturnType::SameAsFourth => arg_types.get(3).copied().unwrap_or(Type::Float),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BuiltinSig {
    name: &'static str,
    params: &'static [BuiltinParam],
    ret: ReturnType,
}

impl BuiltinSig {
    fn min_args(&self) -> usize {
        self.params.iter().filter(|param| !param.optional).count()
    }
    fn max_args(&self) -> usize {
        self.params.len()
    }
}

use ParamType as PT;
use ReturnType as RT;

const BUILTIN_SIGS: &[BuiltinSig] = &[
    BuiltinSig {
        name: "sin",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "cos",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "abs",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "exp",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sqrt",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "length",
        params: &[bp("v", PT::Vec)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "mix",
        params: &[bp("a", PT::Any), bp("b", PT::Any), bp("t", PT::Float)],
        ret: RT::SameAsFirst,
    },
    BuiltinSig {
        name: "clamp",
        params: &[
            bp("x", PT::Float),
            bp("min", PT::Float),
            bp("max", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "smoothstep",
        params: &[
            bp("edge0", PT::Float),
            bp("edge1", PT::Float),
            bp("x", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "vec2",
        params: &[bp("x", PT::Float), bpo("y", PT::Float)],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "pow",
        params: &[bp("x", PT::Float), bp("y", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "min",
        params: &[bp("a", PT::Float), bp("b", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "max",
        params: &[bp("a", PT::Float), bp("b", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "fract",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "floor",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "noise",
        params: &[bp("p", PT::Vec2), bpo("salt", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "fbm",
        params: &[
            bp("p", PT::Vec2),
            bpo("octaves", PT::Float),
            bpo("salt", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "tan",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "atan2",
        params: &[bp("y", PT::Float), bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "step",
        params: &[bp("edge", PT::Float), bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "lerp",
        params: &[bp("a", PT::Any), bp("b", PT::Any), bp("t", PT::Float)],
        ret: RT::SameAsFirst,
    },
    BuiltinSig {
        name: "remap",
        params: &[
            bp("x", PT::Float),
            bp("in_min", PT::Float),
            bp("in_max", PT::Float),
            bp("out_min", PT::Float),
            bp("out_max", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "luminance",
        params: &[bp("color", PT::Color)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "rgb",
        params: &[bp("r", PT::Float), bp("g", PT::Float), bp("b", PT::Float)],
        ret: RT::Color,
    },
    BuiltinSig {
        name: "hsv",
        params: &[bp("h", PT::Float), bp("s", PT::Float), bp("v", PT::Float)],
        ret: RT::Color,
    },
    BuiltinSig {
        name: "vec3",
        params: &[bp("x", PT::Float), bpo("y", PT::Float), bpo("z", PT::Float)],
        ret: RT::Vec3,
    },
    BuiltinSig {
        name: "ceil",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "round",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sign",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "log",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "saturate",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "dot",
        params: &[bp("a", PT::Vec), bp("b", PT::Vec)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "normalize",
        params: &[bp("v", PT::Vec)],
        ret: RT::SameAsFirst,
    },
    BuiltinSig {
        name: "distance",
        params: &[bp("a", PT::Vec), bp("b", PT::Vec)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "rotate",
        params: &[bp("p", PT::Vec2), bp("angle", PT::Float)],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "random",
        params: &[bp("p", PT::Vec2), bpo("salt", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "worley",
        params: &[bp("p", PT::Vec2), bpo("salt", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "ridged",
        params: &[
            bp("p", PT::Vec2),
            bpo("octaves", PT::Float),
            bpo("salt", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "curl",
        params: &[bp("p", PT::Vec2), bpo("salt", PT::Float)],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "glow",
        params: &[bp("d", PT::Float), bp("intensity", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sd_circle",
        params: &[bp("p", PT::Vec2), bp("radius", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sd_box",
        params: &[bp("p", PT::Vec2), bp("size", PT::Vec2)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sd_ring",
        params: &[
            bp("p", PT::Vec2),
            bp("radius", PT::Float),
            bp("width", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sd_segment",
        params: &[
            bp("p", PT::Vec2),
            bp("a", PT::Vec2),
            bp("b", PT::Vec2),
            bp("width", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sdf_union",
        params: &[bp("a", PT::Float), bp("b", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sdf_smooth_union",
        params: &[bp("a", PT::Float), bp("b", PT::Float), bp("k", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sdf_intersection",
        params: &[bp("a", PT::Float), bp("b", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sdf_difference",
        params: &[bp("a", PT::Float), bp("b", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "float",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "gradient",
        params: &[bp("palette", PT::Palette), bp("t", PT::Float)],
        ret: RT::Color,
    },
    BuiltinSig {
        name: "sample_field",
        params: &[bp("p", PT::Vec2)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "domain_warp",
        params: &[
            bp("p", PT::Vec2),
            bp("strength", PT::Float),
            bpo("salt", PT::Float),
        ],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "palette",
        params: &[bp("palette", PT::Palette), bp("t", PT::Float)],
        ret: RT::Color,
    },
    // V3 P2 (ids 53+): vec4/int/trunc have VM forms; matrix
    // constructors, transform helpers and transpose are lowered
    // to existing instructions by the compiler and never reach a
    // backend as a builtin call (the table entry drives LSP,
    // namespaces and documentation).
    BuiltinSig {
        name: "vec4",
        params: &[
            bp("x", PT::Float),
            bpo("y", PT::Float),
            bpo("z", PT::Float),
            bpo("w", PT::Float),
        ],
        ret: RT::Vec4,
    },
    BuiltinSig {
        name: "int",
        params: &[bp("x", PT::Float)],
        ret: RT::Int,
    },
    BuiltinSig {
        name: "trunc",
        params: &[bp("x", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "mat3",
        params: &[
            bpo("c0", PT::Vec3),
            bpo("c1", PT::Vec3),
            bpo("c2", PT::Vec3),
        ],
        ret: RT::Mat3,
    },
    BuiltinSig {
        name: "mat4",
        params: &[
            bpo("c0", PT::Vec4),
            bpo("c1", PT::Vec4),
            bpo("c2", PT::Vec4),
            bpo("c3", PT::Vec4),
        ],
        ret: RT::Mat4,
    },
    BuiltinSig {
        name: "mat3_translate",
        params: &[bp("p", PT::Vec2)],
        ret: RT::Mat3,
    },
    BuiltinSig {
        name: "mat3_rotate",
        params: &[bp("angle", PT::Float)],
        ret: RT::Mat3,
    },
    BuiltinSig {
        name: "mat3_scale",
        params: &[bp("s", PT::Vec2)],
        ret: RT::Mat3,
    },
    BuiltinSig {
        name: "mat4_translate",
        params: &[bp("p", PT::Vec3)],
        ret: RT::Mat4,
    },
    BuiltinSig {
        name: "mat4_rotate_x",
        params: &[bp("angle", PT::Float)],
        ret: RT::Mat4,
    },
    BuiltinSig {
        name: "mat4_rotate_y",
        params: &[bp("angle", PT::Float)],
        ret: RT::Mat4,
    },
    BuiltinSig {
        name: "mat4_rotate_z",
        params: &[bp("angle", PT::Float)],
        ret: RT::Mat4,
    },
    BuiltinSig {
        name: "mat4_scale",
        params: &[bp("s", PT::Vec3)],
        ret: RT::Mat4,
    },
    BuiltinSig {
        name: "transpose",
        params: &[bp("m", PT::Any)],
        ret: RT::SameAsFirst,
    },
    // V3 P2 animation helpers (ids 67+): compiler-lowered to
    // existing instructions, never emitted as builtin calls;
    // VM/WGSL/JIT forms exist for completeness. `.pfc` v3
    // export rejects these ids (see `encode_checked`).
    BuiltinSig {
        name: "ease_in",
        params: &[bp("t", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "ease_out",
        params: &[bp("t", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "ease_in_out",
        params: &[bp("t", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "ease_out_back",
        params: &[bp("t", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "keyframe",
        params: &[
            bp("t", PT::Float),
            bp("start", PT::Float),
            bp("end", PT::Float),
            bp("from", PT::Any),
            bp("to", PT::Any),
        ],
        ret: RT::SameAsFourth,
    },
    BuiltinSig {
        name: "pulse",
        params: &[bp("t", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "loop_time",
        params: &[bp("t", PT::Float), bp("period", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "pingpong",
        params: &[bp("t", PT::Float), bp("period", PT::Float)],
        ret: RT::Float,
    },
    // V3 P3 geometry (ids >= 75, FEATURE_GEOMETRY).
    BuiltinSig {
        name: "sd_bezier",
        params: &[
            bp("p", PT::Vec2),
            bp("a", PT::Vec2),
            bp("b", PT::Vec2),
            bp("c", PT::Vec2),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "bezier_point",
        params: &[
            bp("a", PT::Vec2),
            bp("b", PT::Vec2),
            bp("c", PT::Vec2),
            bp("t", PT::Float),
        ],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "stroke",
        params: &[bp("d", PT::Float), bp("half_width", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "fill",
        params: &[bp("d", PT::Float), bp("softness", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "linear_gradient",
        params: &[bp("p", PT::Vec2), bp("a", PT::Vec2), bp("b", PT::Vec2)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "radial_gradient",
        params: &[
            bp("p", PT::Vec2),
            bp("center", PT::Vec2),
            bp("radius", PT::Float),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "repeat_uv",
        params: &[bp("p", PT::Vec2), bp("cells", PT::Float)],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "repeat_id",
        params: &[bp("p", PT::Vec2), bp("cells", PT::Float)],
        ret: RT::Vec2,
    },
    BuiltinSig {
        name: "sd_triangle",
        params: &[
            bp("p", PT::Vec2),
            bp("a", PT::Vec2),
            bp("b", PT::Vec2),
            bp("c", PT::Vec2),
        ],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "sd_rounded_box",
        params: &[
            bp("p", PT::Vec2),
            bp("size", PT::Vec2),
            bp("radius", PT::Float),
        ],
        ret: RT::Float,
    },
    // Density-field slice (ids 85+): salted lattice hash,
    // voronoi F1/F2/id, vec3 cross, named-field sampling.
    // Valid in .pfc v4 under FEATURE_FIELDS.
    BuiltinSig {
        name: "hash2",
        params: &[bp("cell", PT::Vec2), bpo("salt", PT::Float)],
        ret: RT::Float,
    },
    BuiltinSig {
        name: "voronoi",
        params: &[bp("p", PT::Vec2), bpo("salt", PT::Float)],
        ret: RT::Vec3,
    },
    BuiltinSig {
        name: "cross",
        params: &[bp("a", PT::Vec3), bp("b", PT::Vec3)],
        ret: RT::Vec3,
    },
    BuiltinSig {
        name: "field_sample",
        params: &[bp("field", PT::Field), bp("p", PT::Vec2)],
        ret: RT::Float,
    },
];

fn builtin_sig(name: &str) -> Option<(usize, &'static BuiltinSig)> {
    BUILTIN_SIGS
        .iter()
        .enumerate()
        .find(|(_, sig)| sig.name == name)
}

pub fn builtin_names() -> Vec<&'static str> {
    BUILTIN_SIGS.iter().map(|sig| sig.name).collect()
}

/// Builtin signatures for tooling (LSP completion/hover/signature
/// help): (name, min_args, max_args), in bytecode-table order.
pub fn builtin_signatures() -> Vec<(&'static str, usize, usize)> {
    BUILTIN_SIGS
        .iter()
        .map(|sig| (sig.name, sig.min_args(), sig.max_args()))
        .collect()
}

/// One builtin parameter for tooling/docs.
#[derive(Clone, Debug)]
pub struct BuiltinParamInfo {
    pub name: &'static str,
    pub ty: &'static str,
    pub optional: bool,
}

/// Full centralized builtin signature for tooling/docs.
#[derive(Clone, Debug)]
pub struct BuiltinSignatureInfo {
    pub name: &'static str,
    pub params: Vec<BuiltinParamInfo>,
    pub return_type: &'static str,
}

pub fn builtin_signature_table() -> Vec<BuiltinSignatureInfo> {
    BUILTIN_SIGS
        .iter()
        .map(|sig| BuiltinSignatureInfo {
            name: sig.name,
            params: sig
                .params
                .iter()
                .map(|param| BuiltinParamInfo {
                    name: param.name,
                    ty: param.ty.name(),
                    optional: param.optional,
                })
                .collect(),
            return_type: sig.ret.name(),
        })
        .collect()
}

/// Parameter labels for LSP signature help, from the centralized
/// table: `["p", "[octaves]"]` for fbm.
pub fn builtin_param_labels(name: &str) -> Vec<String> {
    match builtin_sig(name) {
        Some((_, sig)) => sig
            .params
            .iter()
            .map(|param| {
                if param.optional {
                    format!("[{}]", param.name)
                } else {
                    param.name.to_string()
                }
            })
            .collect(),
        None => Vec::new(),
    }
}

/// One source-map entry (bytecode v4 debug section): the first
/// instruction emitted for a statement, with its 1-based source
/// line/column. `layer` indexes `Program::layers`; `u16::MAX`
/// marks material-texture programs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceMapEntry {
    pub layer: u16,
    pub instr: u32,
    pub line: u32,
    pub col: u32,
}

/// Debug/module metadata carried by `.pfc` v4 (absent in v3,
/// where it decodes as empty). Function entries are
/// (name, module) pairs; functions are inlined into layer IR,
/// so the table is descriptive, not a call target list.
#[derive(Clone, Debug, Default)]
pub struct DebugInfo {
    pub modules: Vec<String>,
    pub functions: Vec<(String, String)>,
    pub source_map: Vec<SourceMapEntry>,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub blend: String,
    pub opacity: f32,
    pub(crate) instrs: Vec<Instr>,
    pub(crate) registers: u16,
    /// Render-graph pass target; see `LayerAst::target`.
    pub target: Option<String>,
    pub depends: Vec<String>,
    pub mask: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub export: Option<String>,
    pub background: [f32; 3],
    pub layers: Vec<Layer>,
    pub palettes: Vec<(String, Vec<[f32; 3]>)>,
    pub params: Vec<ParamInfo>,
    pub effects: Vec<(String, f32)>,
    pub metadata: Vec<(String, String)>,
    pub particles: Option<ParticleSpec>,
    pub simulation: Option<SimSpec>,
    /// Declared density fields (computed once per render).
    pub fields: Vec<FieldSpec>,
    /// Seed stream for field splat blocks: derived from `seed`
    /// (derive_seed(seed, "particle")) unless the host sets it.
    /// Noise/hash inside a field block use this stream, so
    /// particle placement is independent of layer shading.
    pub particle_seed: u64,
    /// Declared animation timing; `None` renders frame 0 at the
    /// default 30 fps (`time`/`frame`/`fps` still work).
    pub animation: Option<AnimationSpec>,
    /// `export_sequence "frames/frame-{frame:04}.png"` pattern.
    pub export_sequence: Option<String>,
    pub scene3d: Option<Scene3d>,
    /// Declared texture resources (V3 P3), sampled via
    /// `sample_texture(name, uv)`.
    pub textures: Vec<TextureResource>,
    /// Declared render targets (V3 P3 slice 4), sampled via
    /// `sample_target(name, uv)` from later passes/layers.
    pub render_targets: Vec<String>,
    /// v4 debug/module metadata (empty for v3-decoded programs).
    pub debug: DebugInfo,
}

/// Loop compilation context for break/continue patching.
struct LoopCtx {
    break_jumps: Vec<usize>,
    /// Known continue target (while head); `None` patches
    /// `continue_jumps` to the for-increment block.
    continue_target: Option<u32>,
    continue_jumps: Vec<usize>,
}

/// Assignment path segment with dynamic indices precompiled.
enum CompiledSeg {
    Field(String),
    Index(u16, Option<i64>),
}

/// Constant index value of an index expression, if literal.
fn const_index(expr: &Expr) -> Option<i64> {
    match &expr.kind {
        ExprKind::Int(value) => Some(*value),
        ExprKind::Unary("-", inner) => match &inner.kind {
            ExprKind::Int(value) => Some(-*value),
            _ => None,
        },
        _ => None,
    }
}

/// Swizzle lanes for `xyzw`/`rgba` (no mixing), 1-4 components.
fn parse_swizzle(member: &str) -> Option<Vec<u8>> {
    if member.is_empty() || member.len() > 4 {
        return None;
    }
    let xyzw = member.chars().all(|c| "xyzw".contains(c));
    let rgba = member.chars().all(|c| "rgba".contains(c));
    if !(xyzw || rgba) {
        return None;
    }
    Some(
        member
            .chars()
            .map(|c| match c {
                'x' | 'r' => 0,
                'y' | 'g' => 1,
                'z' | 'b' => 2,
                _ => 3,
            })
            .collect(),
    )
}

/// Return-path analysis: a statement list definitely returns
/// when some statement in it does; if/match need every branch;
/// loops never count (they may run zero times or break).
fn definitely_returns(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|stmt| match stmt {
        Stmt::Return(_) => true,
        Stmt::If(_, then, otherwise) => {
            !otherwise.is_empty() && definitely_returns(then) && definitely_returns(otherwise)
        }
        Stmt::Match(_, arms, default, _) => {
            definitely_returns(default) && arms.iter().all(|(_, body)| definitely_returns(body))
        }
        _ => false,
    })
}

fn stmt_span(stmt: &Stmt) -> Option<Span> {
    match stmt {
        Stmt::Let(.., span)
        | Stmt::Assign(.., span)
        | Stmt::AssignPath(.., span)
        | Stmt::For(.., span)
        | Stmt::While(.., span)
        | Stmt::Emit(_, span)
        | Stmt::Match(.., span)
        | Stmt::Break(span)
        | Stmt::Continue(span) => Some(*span),
        Stmt::AssignColor(expr)
        | Stmt::AssignAlpha(expr)
        | Stmt::AssignOutput(_, expr)
        | Stmt::Return(expr) => Some(expr.span),
        Stmt::If(cond, ..) => Some(cond.span),
    }
}

struct Compiler<'a> {
    source: &'a str,
    map: SourceMap,
    instrs: Vec<Instr>,
    /// Lexical scope stack (V3 PR5): function inlining and loop
    /// variables push a scope instead of cloning the whole
    /// variable map. Inner declarations shadow outer ones.
    scopes: Vec<HashMap<String, (u16, Type, bool)>>,
    next_reg: u16,
    functions: &'a [Function],
    structs: &'a [StructDef],
    /// Name -> index into `functions` (no linear scan per call).
    function_index: &'a HashMap<String, usize>,
    palettes: &'a [(String, Vec<[f32; 3]>)],
    textures: &'a [TextureResource],
    targets: &'a [String],
    /// Declared field names, for `field_sample(name, uv)`.
    field_names: &'a [String],
    /// True while compiling a field splat block (`emit` valid,
    /// `color`/`alpha` invalid).
    field_mode: bool,
    call_stack: Vec<String>,
    loops: Vec<LoopCtx>,
    return_slot: Option<(u16, Type)>,
    return_jumps: Vec<usize>,
    texture_mode: bool,
    /// (instr index, line, col) per statement, for v4 debug.
    source_map: Vec<(u32, u32, u32)>,
    used_vars: HashSet<String>,
    declared: Vec<(String, Span)>,
}

impl<'a> Compiler<'a> {
    fn alloc(&mut self) -> u16 {
        let reg = self.next_reg;
        self.next_reg = self.next_reg.saturating_add(1);
        reg
    }
    /// Resource caps checked during lowering (fuzz-found:
    /// exponential function inlining from a mutated call graph
    /// must hit a diagnostic, not an allocation failure).
    fn check_limits(&self, span: Span) -> Result<()> {
        if self.instrs.len() > 100_000 {
            return Err(self.error(
                span,
                "E0801",
                "program exceeds instruction limit (100000);                  reduce function inlining or split layers",
            ));
        }
        if self.next_reg > 8192 {
            return Err(self.error(span, "E0801", "program exceeds register limit (8192)"));
        }
        Ok(())
    }
    /// Allocate `count` consecutive registers (aggregate value).
    fn alloc_n(&mut self, count: u16) -> u16 {
        let base = self.next_reg;
        self.next_reg = self.next_reg.saturating_add(count);
        base
    }
    fn copy_regs(&mut self, dst: u16, src: u16, width: u16) {
        for offset in 0..width {
            if dst + offset != src + offset {
                self.instrs.push(Instr::Move(dst + offset, src + offset));
            }
        }
    }
    fn const_float(&mut self, value: f32) -> u16 {
        let reg = self.alloc();
        self.instrs.push(Instr::ConstFloat(reg, value));
        reg
    }
    fn member_reg(&mut self, reg: u16, lane: u8) -> u16 {
        let out = self.alloc();
        self.instrs.push(Instr::Member(out, reg, lane));
        out
    }
    fn emit_builtin(&mut self, name: &str, args: &[u16]) -> u16 {
        let (index, _) = builtin_sig(name).expect("known builtin");
        let mut arg_regs = [0u16; 4];
        arg_regs[..args.len()].copy_from_slice(args);
        let out = self.alloc();
        self.instrs.push(Instr::CallBuiltin(
            out,
            index as u8,
            arg_regs,
            args.len() as u8,
        ));
        out
    }
    /// Assemble a vec2/vec3/vec4 from scalar lane registers using
    /// only existing instructions (vec4 = vec3 + w basis lane), so
    /// `.pfc` v3 encoding is unchanged.
    fn make_vec(&mut self, lanes: &[u16]) -> u16 {
        match lanes.len() {
            2 => self.emit_builtin("vec2", lanes),
            3 => self.emit_builtin("vec3", lanes),
            4 => {
                let xyz = self.emit_builtin("vec3", &lanes[..3]);
                let basis = self.alloc();
                self.instrs.push(Instr::ConstColor(basis, [0.0, 0.0, 0.0]));
                let w_lane = self.alloc();
                self.instrs.push(Instr::Mul(w_lane, lanes[3], basis));
                let out = self.alloc();
                self.instrs.push(Instr::Add(out, xyz, w_lane));
                out
            }
            _ => unreachable!("make_vec lane count"),
        }
    }
    /// trunc(x) = sign(x) * floor(abs(x)) with existing builtins.
    fn trunc_reg(&mut self, reg: u16) -> u16 {
        let abs = self.emit_builtin("abs", &[reg]);
        let floored = self.emit_builtin("floor", &[abs]);
        let sign = self.emit_builtin("sign", &[reg]);
        let out = self.alloc();
        self.instrs.push(Instr::Mul(out, floored, sign));
        out
    }
    fn binop_reg(&mut self, op: &str, a: u16, b: u16) -> u16 {
        let out = self.alloc();
        self.instrs.push(match op {
            "+" => Instr::Add(out, a, b),
            "-" => Instr::Sub(out, a, b),
            "*" => Instr::Mul(out, a, b),
            _ => Instr::Div(out, a, b),
        });
        out
    }
    fn clamp01_reg(&mut self, reg: u16) -> u16 {
        let zero = self.const_float(0.0);
        let one = self.const_float(1.0);
        self.emit_builtin("clamp", &[reg, zero, one])
    }
    /// Easing curves on clamped t, lowered to arithmetic so
    /// every backend (and `.pfc` v3 for the curve itself) sees
    /// only existing instructions.
    fn ease_reg(&mut self, name: &str, t_reg: u16) -> u16 {
        let t = self.clamp01_reg(t_reg);
        let one = self.const_float(1.0);
        match name {
            "ease_in" => self.binop_reg("*", t, t),
            "ease_out" => {
                let u = self.binop_reg("-", one, t);
                let uu = self.binop_reg("*", u, u);
                self.binop_reg("-", one, uu)
            }
            "ease_in_out" => {
                // t*t*(3-2t) (smoothstep curve).
                let two = self.const_float(2.0);
                let three = self.const_float(3.0);
                let two_t = self.binop_reg("*", two, t);
                let curve = self.binop_reg("-", three, two_t);
                let tt = self.binop_reg("*", t, t);
                self.binop_reg("*", tt, curve)
            }
            _ => {
                // ease_out_back: 1 + c3*(t-1)^3 + c1*(t-1)^2,
                // c1 = 1.70158, c3 = c1 + 1 (overshoots past 1).
                let u = self.binop_reg("-", t, one);
                let uu = self.binop_reg("*", u, u);
                let uuu = self.binop_reg("*", uu, u);
                let c1 = self.const_float(1.70158);
                let c3 = self.const_float(2.70158);
                let a = self.binop_reg("*", c3, uuu);
                let b = self.binop_reg("*", c1, uu);
                let sum = self.binop_reg("+", a, b);
                self.binop_reg("+", one, sum)
            }
        }
    }
    fn resolve_type(&self, span: Span, name: &str) -> Result<Type> {
        resolve_type_name(self.structs, name).map_err(|message| self.error(span, "E0402", &message))
    }

    fn type_name(&self, ty: Type) -> String {
        match ty {
            Type::Struct(index) => self
                .structs
                .get(index as usize)
                .map(|def| def.name.clone())
                .unwrap_or_else(|| "struct".to_string()),
            Type::Array(code, len) => {
                let elem = Type::from_code(code)
                    .map(|elem| self.type_name(elem))
                    .unwrap_or_else(|| "?".to_string());
                format!("[{elem}; {len}]")
            }
            other => other.name().to_string(),
        }
    }
    fn check_assignable(&self, span: Span, dst: Type, src: Type, what: &str) -> Result<()> {
        if dst.accepts(src) {
            Ok(())
        } else {
            Err(self.error(
                span,
                "E0402",
                &format!(
                    "{what}: cannot use {} as {}",
                    self.type_name(src),
                    self.type_name(dst)
                ),
            ))
        }
    }
    fn error(&self, span: Span, code: &str, message: &str) -> anyhow::Error {
        diagnostic_with_map(&self.map, self.source, span, code, message)
    }
    fn lookup_var(&self, name: &str) -> Option<(u16, Type, bool)> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }
    fn declare_var(&mut self, name: String, value: (u16, Type, bool)) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, value);
        }
    }
    fn in_current_scope(&self, name: &str) -> bool {
        self.scopes
            .last()
            .is_some_and(|scope| scope.contains_key(name))
    }

    fn compile_stmts(&mut self, stmts: &[Stmt]) -> Result<Option<(u16, Type)>> {
        for stmt in stmts {
            if let Some(span) = stmt_span(stmt) {
                self.check_limits(span)?;
                let (line, col) = self.map.line_col(self.source, span.start);
                self.source_map
                    .push((self.instrs.len() as u32, line as u32, col as u32));
            }
            if let Some(ret) = self.compile_stmt(stmt)? {
                return Ok(Some(ret));
            }
        }
        Ok(None)
    }

    fn compile_stmt(&mut self, stmt: &Stmt) -> Result<Option<(u16, Type)>> {
        match stmt {
            Stmt::Let(name, mutable, annotation, expr, span) => {
                if self.in_current_scope(name) {
                    return Err(self.error(
                        *span,
                        "E0901",
                        &format!("duplicate variable '{name}'"),
                    ));
                }
                let (reg, ty) = self.compile_expr(expr)?;
                let ty = match annotation {
                    Some(type_name) => {
                        let declared = self.resolve_type(*span, type_name)?;
                        self.check_assignable(*span, declared, ty, &format!("variable '{name}'"))?;
                        declared
                    }
                    None => ty,
                };
                // Mutable vars get their own registers so += does
                // not clobber the initializer's registers;
                // aggregates always copy (value semantics).
                let reg = if *mutable || ty.is_aggregate() || ty.width(self.structs) > 1 {
                    let own = self.alloc_n(ty.width(self.structs));
                    self.copy_regs(own, reg, ty.width(self.structs));
                    own
                } else {
                    reg
                };
                self.declare_var(name.clone(), (reg, ty, *mutable));
                self.declared.push((name.clone(), *span));
                Ok(None)
            }
            Stmt::Assign(name, op, expr, span) => {
                let Some((reg, ty, mutable)) = self.lookup_var(name) else {
                    return Err(self.error(*span, "E0301", &format!("unknown variable '{name}'")));
                };
                if !mutable {
                    return Err(self.error(
                        *span,
                        "E0504",
                        &format!("variable '{name}' is immutable; declare it with `var`"),
                    ));
                }
                let (value_reg, value_ty) = self.compile_expr(expr)?;
                match *op {
                    "=" => {
                        self.check_assignable(*span, ty, value_ty, &format!("variable '{name}'"))?;
                        self.copy_regs(reg, value_reg, ty.width(self.structs));
                    }
                    compound => {
                        // Compound assignment uses binary-operator
                        // semantics (mat *= vec, int /= truncates).
                        let binary_op = match compound {
                            "+=" => "+",
                            "-=" => "-",
                            "*=" => "*",
                            "/=" => "/",
                            _ => unreachable!(),
                        };
                        let (result_reg, result_ty) = self
                            .compile_binary_regs(*span, binary_op, reg, ty, value_reg, value_ty)?;
                        self.check_assignable(*span, ty, result_ty, &format!("variable '{name}'"))?;
                        self.copy_regs(reg, result_reg, ty.width(self.structs));
                    }
                }
                Ok(None)
            }
            Stmt::AssignPath(name, path, op, expr, span) => {
                let Some((reg, ty, mutable)) = self.lookup_var(name) else {
                    return Err(self.error(*span, "E0301", &format!("unknown variable '{name}'")));
                };
                if !mutable {
                    return Err(self.error(
                        *span,
                        "E0504",
                        &format!("variable '{name}' is immutable; declare it with `var`"),
                    ));
                }
                self.used_vars.insert(name.clone());
                // Compile dynamic indices once, before the value.
                let mut segments = Vec::new();
                for seg in path {
                    segments.push(match seg {
                        PathSeg::Field(field) => CompiledSeg::Field(field.clone()),
                        PathSeg::Index(index) => {
                            let (index_reg, index_ty) = self.compile_expr(index)?;
                            if !index_ty.is_scalar() {
                                return Err(self.error(
                                    index.span,
                                    "E0402",
                                    "array index must be an int",
                                ));
                            }
                            CompiledSeg::Index(index_reg, const_index(index))
                        }
                    });
                }
                let (value_reg, value_ty) = self.compile_expr(expr)?;
                self.assign_path(*span, reg, ty, &segments, op, (value_reg, value_ty))?;
                Ok(None)
            }
            Stmt::Emit(args, span) => {
                if !self.field_mode {
                    return Err(self.error(
                        *span,
                        "E0901",
                        "emit(...) is only valid inside a field splat block",
                    ));
                }
                if args.len() != 3 {
                    return Err(self.error(
                        *span,
                        "E0601",
                        "emit needs 3 arguments: emit(pos: vec2, radius: float, amount: float)",
                    ));
                }
                let (pos_reg, pos_ty) = self.compile_expr(&args[0])?;
                if pos_ty != Type::Vec2 {
                    return Err(self.error(
                        args[0].span,
                        "E0402",
                        &format!("emit argument 'pos' expects vec2, got {}", pos_ty.name()),
                    ));
                }
                let (radius_reg, radius_ty) = self.compile_expr(&args[1])?;
                let (amount_reg, amount_ty) = self.compile_expr(&args[2])?;
                if !Type::Float.accepts(radius_ty) || !Type::Float.accepts(amount_ty) {
                    return Err(self.error(
                        *span,
                        "E0402",
                        "emit radius and amount must be floats",
                    ));
                }
                self.instrs
                    .push(Instr::Splat(pos_reg, radius_reg, amount_reg));
                Ok(None)
            }
            Stmt::AssignColor(expr) => {
                let (reg, ty) = self.compile_expr(expr)?;
                if ty != Type::Color {
                    return Err(self.error(
                        expr.span,
                        "E0402",
                        &format!("color must be assigned a color, got {}", ty.name()),
                    ));
                }
                // A local variable named `color` shadows the layer
                // output: `color = ...` assigns the variable.
                if let Some((var_reg, var_ty, mutable)) = self.lookup_var("color") {
                    if !mutable {
                        return Err(self.error(
                            expr.span,
                            "E0504",
                            "variable 'color' is immutable; declare it with `var`",
                        ));
                    }
                    self.check_assignable(expr.span, var_ty, ty, "variable 'color'")?;
                    self.copy_regs(var_reg, reg, var_ty.width(self.structs));
                } else {
                    self.instrs.push(Instr::StoreColor(reg));
                }
                Ok(None)
            }
            Stmt::AssignAlpha(expr) => {
                let (reg, ty) = self.compile_expr(expr)?;
                if !Type::Float.accepts(ty) {
                    return Err(self.error(expr.span, "E0402", "alpha must be a float"));
                }
                self.instrs.push(Instr::StoreAlpha(reg));
                Ok(None)
            }
            Stmt::AssignOutput(output, expr) => {
                if !self.texture_mode {
                    return Err(self.error(
                        expr.span,
                        "E0901",
                        &format!("'{output} =' is only valid inside a material texture block"),
                    ));
                }
                let (reg, ty) = self.compile_expr(expr)?;
                match *output {
                    "albedo" => {
                        if ty != Type::Color {
                            return Err(self.error(
                                expr.span,
                                "E0402",
                                &format!("albedo must be a color, got {}", ty.name()),
                            ));
                        }
                        self.instrs.push(Instr::StoreColor(reg));
                    }
                    _ => {
                        if !Type::Float.accepts(ty) {
                            return Err(self.error(
                                expr.span,
                                "E0402",
                                &format!("{output} must be a float"),
                            ));
                        }
                        let kind = match *output {
                            "height" => 0,
                            "roughness" => 1,
                            _ => 2,
                        };
                        self.instrs.push(Instr::StoreOutput(kind, reg));
                    }
                }
                Ok(None)
            }
            Stmt::Return(expr) => {
                if self.call_stack.is_empty() {
                    return Err(self.error(
                        expr.span,
                        "E0901",
                        "return is only valid inside a function",
                    ));
                }
                let result = self.compile_expr(expr)?;
                if self.return_slot.is_none() {
                    // The slot owns its registers: a later return
                    // (or the caller) must not alias a branch-local
                    // temporary that another path overwrites.
                    let slot = self.alloc_n(result.1.width(self.structs));
                    self.copy_regs(slot, result.0, result.1.width(self.structs));
                    self.return_slot = Some((slot, result.1));
                } else if let Some((slot_reg, slot_ty)) = self.return_slot {
                    self.check_assignable(expr.span, slot_ty, result.1, "return value")?;
                    self.copy_regs(slot_reg, result.0, slot_ty.width(self.structs));
                }
                self.return_jumps.push(self.instrs.len());
                self.instrs.push(Instr::Jump(0));
                Ok(Some(result))
            }
            Stmt::If(cond, then, otherwise) => {
                let (cond_reg, _) = self.compile_expr(cond)?;
                let jump_false_at = self.instrs.len();
                self.instrs.push(Instr::JumpIfFalse(cond_reg, 0));
                self.compile_stmts(then)?;
                if otherwise.is_empty() {
                    let target = self.instrs.len() as u32;
                    self.instrs[jump_false_at] = Instr::JumpIfFalse(cond_reg, target);
                } else {
                    let jump_end_at = self.instrs.len();
                    self.instrs.push(Instr::Jump(0));
                    let else_start = self.instrs.len() as u32;
                    self.instrs[jump_false_at] = Instr::JumpIfFalse(cond_reg, else_start);
                    self.compile_stmts(otherwise)?;
                    let target = self.instrs.len() as u32;
                    self.instrs[jump_end_at] = Instr::Jump(target);
                }
                Ok(None)
            }
            Stmt::For(name, start, end, body, span) => {
                let (start_reg, start_ty) = self.compile_expr(start)?;
                if !start_ty.is_scalar() {
                    return Err(self.error(
                        *span,
                        "E0402",
                        &format!("for loop start must be a number, got {}", start_ty.name()),
                    ));
                }
                let counter = self.alloc();
                self.instrs.push(Instr::Move(counter, start_reg));
                let (end_reg, end_ty) = self.compile_expr(end)?;
                if !end_ty.is_scalar() {
                    return Err(self.error(
                        *span,
                        "E0402",
                        &format!("for loop end must be a number, got {}", end_ty.name()),
                    ));
                }
                // Integer bounds give an int counter (V3 P2);
                // float bounds keep the float counter.
                let counter_ty = if start_ty == Type::Int && end_ty == Type::Int {
                    Type::Int
                } else {
                    Type::Float
                };
                self.scopes
                    .push(HashMap::from([(name.clone(), (counter, counter_ty, true))]));
                let loop_start = self.instrs.len();
                let cmp_reg = self.alloc();
                self.instrs.push(Instr::Cmp(cmp_reg, 0, counter, end_reg));
                let jump_false_at = self.instrs.len();
                self.instrs.push(Instr::JumpIfFalse(cmp_reg, 0));
                self.loops.push(LoopCtx {
                    break_jumps: Vec::new(),
                    continue_target: None,
                    continue_jumps: Vec::new(),
                });
                let body_result = self.compile_stmts(body);
                let ctx = self.loops.pop().expect("loop ctx");
                body_result?;
                let increment = self.instrs.len() as u32;
                for jump_at in ctx.continue_jumps {
                    self.instrs[jump_at] = Instr::Jump(increment);
                }
                let one = self.alloc();
                self.instrs.push(Instr::ConstFloat(one, 1.0));
                self.instrs.push(Instr::Add(counter, counter, one));
                self.instrs.push(Instr::Jump(loop_start as u32));
                let target = self.instrs.len() as u32;
                self.instrs[jump_false_at] = Instr::JumpIfFalse(cmp_reg, target);
                for jump_at in ctx.break_jumps {
                    self.instrs[jump_at] = Instr::Jump(target);
                }
                self.scopes.pop();
                let _ = span;
                Ok(None)
            }
            Stmt::While(cond, budget, body, span) => {
                // Budget counter increments at the head, so
                // `continue` consumes budget too: iterations are
                // verifiably <= budget.
                let counter = self.const_float(0.0);
                let head = self.instrs.len();
                let one = self.const_float(1.0);
                self.instrs.push(Instr::Add(counter, counter, one));
                let budget_reg = self.const_float(*budget as f32);
                let within = self.alloc();
                self.instrs.push(Instr::Cmp(within, 2, counter, budget_reg));
                let budget_jump = self.instrs.len();
                self.instrs.push(Instr::JumpIfFalse(within, 0));
                let (cond_reg, cond_ty) = self.compile_expr(cond)?;
                if !cond_ty.is_scalar() {
                    return Err(self.error(
                        *span,
                        "E0402",
                        &format!(
                            "while condition must be bool/float/int, got {}",
                            cond_ty.name()
                        ),
                    ));
                }
                let cond_jump = self.instrs.len();
                self.instrs.push(Instr::JumpIfFalse(cond_reg, 0));
                self.loops.push(LoopCtx {
                    break_jumps: Vec::new(),
                    continue_target: Some(head as u32),
                    continue_jumps: Vec::new(),
                });
                let body_result = self.compile_stmts(body);
                let ctx = self.loops.pop().expect("loop ctx");
                body_result?;
                self.instrs.push(Instr::Jump(head as u32));
                let target = self.instrs.len() as u32;
                self.instrs[budget_jump] = Instr::JumpIfFalse(within, target);
                self.instrs[cond_jump] = Instr::JumpIfFalse(cond_reg, target);
                for jump_at in ctx.break_jumps {
                    self.instrs[jump_at] = Instr::Jump(target);
                }
                Ok(None)
            }
            Stmt::Match(scrutinee, arms, default, span) => {
                let (reg, ty) = self.compile_expr(scrutinee)?;
                if !ty.is_scalar() {
                    return Err(self.error(
                        *span,
                        "E0402",
                        &format!(
                            "match scrutinee must be int/float/bool, got {}",
                            self.type_name(ty)
                        ),
                    ));
                }
                let mut seen: Vec<f64> = Vec::new();
                let mut end_jumps = Vec::new();
                for (patterns, body) in arms {
                    let mut matched: Option<u16> = None;
                    for pattern in patterns {
                        if seen.contains(pattern) {
                            return Err(self.error(
                                *span,
                                "E0901",
                                &format!("duplicate match pattern {pattern}"),
                            ));
                        }
                        seen.push(*pattern);
                        let is_pattern = self.compare_const(reg, *pattern as f32);
                        matched = Some(match matched {
                            None => is_pattern,
                            Some(previous) => {
                                let out = self.alloc();
                                self.instrs.push(Instr::Or(out, previous, is_pattern));
                                out
                            }
                        });
                    }
                    let matched = matched.expect("arm has patterns");
                    let next_jump = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(matched, 0));
                    self.compile_stmts(body)?;
                    end_jumps.push(self.instrs.len());
                    self.instrs.push(Instr::Jump(0));
                    let next = self.instrs.len() as u32;
                    self.instrs[next_jump] = Instr::JumpIfFalse(matched, next);
                }
                self.compile_stmts(default)?;
                let target = self.instrs.len() as u32;
                for jump_at in end_jumps {
                    self.instrs[jump_at] = Instr::Jump(target);
                }
                Ok(None)
            }
            Stmt::Break(span) => {
                let Some(ctx) = self.loops.last_mut() else {
                    return Err(self.error(*span, "E0901", "break outside a loop"));
                };
                ctx.break_jumps.push(self.instrs.len());
                self.instrs.push(Instr::Jump(0));
                Ok(None)
            }
            Stmt::Continue(span) => {
                let Some(ctx) = self.loops.last_mut() else {
                    return Err(self.error(*span, "E0901", "continue outside a loop"));
                };
                match ctx.continue_target {
                    Some(target) => self.instrs.push(Instr::Jump(target)),
                    None => {
                        ctx.continue_jumps.push(self.instrs.len());
                        self.instrs.push(Instr::Jump(0));
                    }
                }
                Ok(None)
            }
        }
    }

    fn compile_expr(&mut self, expr: &Expr) -> Result<(u16, Type)> {
        match &expr.kind {
            ExprKind::Float(v) => {
                let reg = self.alloc();
                self.instrs.push(Instr::ConstFloat(reg, *v as f32));
                Ok((reg, Type::Float))
            }
            ExprKind::Int(v) => {
                // Literals beyond the exact int range are float
                // literals (existing programs use huge loop
                // bounds); assigning one to an int is a type error.
                let reg = self.alloc();
                self.instrs.push(Instr::ConstFloat(reg, *v as f32));
                let ty = if v.abs() <= (1 << 24) {
                    Type::Int
                } else {
                    Type::Float
                };
                Ok((reg, ty))
            }
            ExprKind::Bool(v) => {
                let reg = self.alloc();
                self.instrs
                    .push(Instr::ConstFloat(reg, if *v { 1.0 } else { 0.0 }));
                Ok((reg, Type::Bool))
            }
            ExprKind::Color(c) => {
                let reg = self.alloc();
                self.instrs.push(Instr::ConstColor(reg, *c));
                Ok((reg, Type::Color))
            }
            ExprKind::Ident(name) => match name.as_str() {
                "uv" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadUv(reg));
                    Ok((reg, Type::Vec2))
                }
                "centered_uv" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadCenteredUv(reg));
                    Ok((reg, Type::Vec2))
                }
                "seed" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadSeed(reg));
                    Ok((reg, Type::Float))
                }
                "time" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadTime(reg, 0));
                    Ok((reg, Type::Float))
                }
                "frame" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadTime(reg, 1));
                    Ok((reg, Type::Int))
                }
                "fps" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadTime(reg, 2));
                    Ok((reg, Type::Float))
                }
                "aspect" => {
                    // Render width / height (LoadTime kind 3).
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadTime(reg, 3));
                    Ok((reg, Type::Float))
                }
                "surface_uv" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadUv(reg));
                    Ok((reg, Type::Vec2))
                }
                "surface_pos" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadSurfacePos(reg));
                    Ok((reg, Type::Vec3))
                }
                "surface_normal" => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::LoadSurfaceNormal(reg));
                    Ok((reg, Type::Vec3))
                }
                "pi" => {
                    let reg = self.alloc();
                    self.instrs
                        .push(Instr::ConstFloat(reg, std::f32::consts::PI));
                    Ok((reg, Type::Float))
                }
                _ => match self.lookup_var(name) {
                    Some((reg, ty, _)) => {
                        self.used_vars.insert(name.clone());
                        Ok((reg, ty))
                    }
                    None => {
                        Err(self.error(expr.span, "E0301", &format!("unknown variable '{name}'")))
                    }
                },
            },
            ExprKind::Unary(op, inner) => {
                let (reg, ty) = self.compile_expr(inner)?;
                if *op == "!" {
                    if !ty.is_scalar() {
                        return Err(self.error(
                            expr.span,
                            "E0402",
                            &format!("! needs a bool/float/int, got {}", ty.name()),
                        ));
                    }
                    let out = self.alloc();
                    self.instrs.push(Instr::Not(out, reg));
                    Ok((out, Type::Bool))
                } else {
                    if ty.is_aggregate() {
                        return Err(self.error(
                            expr.span,
                            "E0402",
                            &format!("cannot negate {}", self.type_name(ty)),
                        ));
                    }
                    let out = self.alloc_n(ty.width(self.structs));
                    for offset in 0..ty.width(self.structs) {
                        self.instrs.push(Instr::Neg(out + offset, reg + offset));
                    }
                    Ok((out, ty))
                }
            }
            ExprKind::Member(object, member) => self.compile_member(expr.span, object, member),
            ExprKind::Binary(left, op, right) => {
                let (lreg, lty) = self.compile_expr(left)?;
                let (rreg, rty) = self.compile_expr(right)?;
                self.compile_binary_regs(expr.span, op, lreg, lty, rreg, rty)
            }
            ExprKind::Call(name, args) => self.compile_call(expr.span, name, args),
            ExprKind::ArrayLit(elems) => {
                if elems.is_empty() {
                    return Err(self.error(
                        expr.span,
                        "E0402",
                        "empty array literal has no element type (write [a, b, ...])",
                    ));
                }
                if elems.len() > 64 {
                    return Err(self.error(
                        expr.span,
                        "E0801",
                        &format!("array literal has {} elements (max 64)", elems.len()),
                    ));
                }
                let mut values = Vec::new();
                let mut elem_ty: Option<Type> = None;
                for elem in elems {
                    let value = self.compile_expr(elem)?;
                    match elem_ty {
                        None => elem_ty = Some(value.1),
                        Some(current) => {
                            if current == Type::Int && value.1 == Type::Float {
                                elem_ty = Some(Type::Float);
                            } else if !current.accepts(value.1) {
                                return Err(self.error(
                                    elem.span,
                                    "E0402",
                                    &format!(
                                        "array elements must share a type: {} vs {}",
                                        self.type_name(current),
                                        self.type_name(value.1)
                                    ),
                                ));
                            }
                        }
                    }
                    values.push(value);
                }
                let elem_ty = elem_ty.expect("non-empty literal");
                let Some(code) = elem_ty.code() else {
                    return Err(self.error(
                        expr.span,
                        "E0402",
                        "nested arrays are not supported (array of structs is)",
                    ));
                };
                let width = elem_ty.width(self.structs);
                if width * elems.len() as u16 > 64 {
                    return Err(self.error(
                        expr.span,
                        "E0801",
                        "array flattens to more than 64 registers (max 64)",
                    ));
                }
                let out = self.alloc_n(width * elems.len() as u16);
                for (index, value) in values.iter().enumerate() {
                    self.copy_regs(out + index as u16 * width, value.0, width);
                }
                Ok((out, Type::Array(code, elems.len() as u16)))
            }
            ExprKind::StructLit(name, fields) => {
                let Some(index) = self.structs.iter().position(|def| &def.name == name) else {
                    return Err(self.error(
                        expr.span,
                        "E0301",
                        &format!("unknown struct '{name}'"),
                    ));
                };
                let def = self.structs[index].clone();
                let mut provided: HashMap<&str, &Expr> = HashMap::new();
                for (field, value) in fields {
                    if provided.insert(field.as_str(), value).is_some() {
                        return Err(self.error(
                            expr.span,
                            "E0901",
                            &format!("duplicate field '{field}' in {name} literal"),
                        ));
                    }
                    if !def.fields.iter().any(|(known, _)| known == field) {
                        return Err(self.error(
                            expr.span,
                            "E0402",
                            &format!("struct {name} has no field '{field}'"),
                        ));
                    }
                }
                let ty = Type::Struct(index as u16);
                let out = self.alloc_n(ty.width(self.structs));
                let mut offset = 0;
                for (field, field_ty_name) in &def.fields {
                    let Some(value_expr) = provided.get(field.as_str()) else {
                        return Err(self.error(
                            expr.span,
                            "E0402",
                            &format!("{name} literal is missing field '{field}'"),
                        ));
                    };
                    let field_ty = self.resolve_type(expr.span, field_ty_name)?;
                    let (value_reg, value_ty) = self.compile_expr(value_expr)?;
                    self.check_assignable(
                        value_expr.span,
                        field_ty,
                        value_ty,
                        &format!("field '{field}'"),
                    )?;
                    self.copy_regs(out + offset, value_reg, field_ty.width(self.structs));
                    offset += field_ty.width(self.structs);
                }
                Ok((out, ty))
            }
            ExprKind::Index(object, index) => {
                let (reg, ty) = self.compile_expr(object)?;
                self.compile_index(expr.span, reg, ty, index)
            }
        }
    }

    /// Indexing (V3 P2): arrays (constant index bounds-checked
    /// at compile time; dynamic index clamped to range and
    /// lowered to a compare/select chain — no dynamic
    /// allocation), vector/color lanes, matrix columns.
    fn compile_index(
        &mut self,
        span: Span,
        reg: u16,
        ty: Type,
        index: &Expr,
    ) -> Result<(u16, Type)> {
        match ty {
            Type::Array(code, len) => {
                let elem_ty = Type::from_code(code).expect("array elem code");
                let width = elem_ty.width(self.structs);
                if let Some(constant) = const_index(index) {
                    if constant < 0 || constant >= i64::from(len) {
                        return Err(self.error(
                            span,
                            "E0801",
                            &format!(
                                "index {constant} out of bounds for {} (length {len})",
                                self.type_name(ty)
                            ),
                        ));
                    }
                    return Ok((reg + constant as u16 * width, elem_ty));
                }
                let (index_reg, index_ty) = self.compile_expr(index)?;
                if !index_ty.is_scalar() {
                    return Err(self.error(index.span, "E0402", "array index must be an int"));
                }
                let clamped = self.clamp_index(index_reg, len);
                let out = self.alloc_n(width);
                // Zero-init: the clamped index always selects an
                // element, but the verifier's definite-init
                // dataflow needs the fallthrough path defined.
                for offset in 0..width {
                    self.instrs
                        .push(Instr::ConstColor(out + offset, [0.0, 0.0, 0.0]));
                }
                for element in 0..len {
                    let is_element = self.compare_const(clamped, f32::from(element));
                    let next = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(is_element, 0));
                    self.copy_regs(out, reg + element * width, width);
                    let after = self.instrs.len();
                    self.instrs[next] = Instr::JumpIfFalse(is_element, after as u32);
                }
                Ok((out, elem_ty))
            }
            Type::Vec2 | Type::Vec3 | Type::Vec4 | Type::Color => {
                let lanes = ty.lanes() as u16;
                if let Some(constant) = const_index(index) {
                    if constant < 0 || constant >= i64::from(lanes) {
                        return Err(self.error(
                            span,
                            "E0801",
                            &format!("lane index {constant} out of bounds for {}", ty.name()),
                        ));
                    }
                    let out = self.member_reg(reg, constant as u8);
                    return Ok((out, Type::Float));
                }
                let (index_reg, index_ty) = self.compile_expr(index)?;
                if !index_ty.is_scalar() {
                    return Err(self.error(index.span, "E0402", "index must be an int"));
                }
                let clamped = self.clamp_index(index_reg, lanes);
                let out = self.alloc();
                self.instrs.push(Instr::ConstFloat(out, 0.0));
                for lane in 0..lanes {
                    let is_lane = self.compare_const(clamped, f32::from(lane));
                    let next = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(is_lane, 0));
                    let lane_reg = self.member_reg(reg, lane as u8);
                    self.instrs.push(Instr::Move(out, lane_reg));
                    let after = self.instrs.len();
                    self.instrs[next] = Instr::JumpIfFalse(is_lane, after as u32);
                }
                Ok((out, Type::Float))
            }
            Type::Mat3 | Type::Mat4 => {
                let dim = ty.mat_dim().expect("matrix") as u16;
                let column_ty = if dim == 3 { Type::Vec3 } else { Type::Vec4 };
                if let Some(constant) = const_index(index) {
                    if constant < 0 || constant >= i64::from(dim) {
                        return Err(self.error(
                            span,
                            "E0801",
                            &format!("column index {constant} out of bounds for {}", ty.name()),
                        ));
                    }
                    return Ok((reg + constant as u16, column_ty));
                }
                let (index_reg, index_ty) = self.compile_expr(index)?;
                if !index_ty.is_scalar() {
                    return Err(self.error(index.span, "E0402", "index must be an int"));
                }
                let clamped = self.clamp_index(index_reg, dim);
                let out = self.alloc();
                self.instrs.push(Instr::ConstColor(out, [0.0, 0.0, 0.0]));
                for column in 0..dim {
                    let is_column = self.compare_const(clamped, f32::from(column));
                    let next = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(is_column, 0));
                    self.instrs.push(Instr::Move(out, reg + column));
                    let after = self.instrs.len();
                    self.instrs[next] = Instr::JumpIfFalse(is_column, after as u32);
                }
                Ok((out, column_ty))
            }
            other => Err(self.error(
                span,
                "E0402",
                &format!("{} cannot be indexed", self.type_name(other)),
            )),
        }
    }

    /// trunc(clamp(index, 0, len-1)) as a register.
    fn clamp_index(&mut self, index_reg: u16, len: u16) -> u16 {
        let zero = self.const_float(0.0);
        let max = self.const_float(f32::from(len - 1));
        let low = self.emit_builtin("max", &[index_reg, zero]);
        let high = self.emit_builtin("min", &[low, max]);
        self.trunc_reg(high)
    }

    fn compare_const(&mut self, reg: u16, value: f32) -> u16 {
        let constant = self.const_float(value);
        let out = self.alloc();
        self.instrs.push(Instr::Cmp(out, 4, reg, constant));
        out
    }

    /// Field offset/type inside a struct value.
    fn struct_field(&self, span: Span, index: u16, field: &str) -> Result<(u16, Type)> {
        let def = &self.structs[index as usize];
        let mut offset = 0;
        for (name, ty_name) in &def.fields {
            let ty = resolve_type_name(self.structs, ty_name)
                .map_err(|message| self.error(span, "E0402", &message))?;
            if name == field {
                return Ok((offset, ty));
            }
            offset += ty.width(self.structs);
        }
        Err(self.error(
            span,
            "E0402",
            &format!("struct {} has no field '{field}'", def.name),
        ))
    }

    /// Write `value` into `dst` (plain or compound operator).
    fn assign_value(
        &mut self,
        span: Span,
        dst_reg: u16,
        dst_ty: Type,
        op: &str,
        value_reg: u16,
        value_ty: Type,
    ) -> Result<()> {
        match op {
            "=" => {
                self.check_assignable(span, dst_ty, value_ty, "assignment")?;
                self.copy_regs(dst_reg, value_reg, dst_ty.width(self.structs));
            }
            compound => {
                let binary_op = match compound {
                    "+=" => "+",
                    "-=" => "-",
                    "*=" => "*",
                    "/=" => "/",
                    _ => unreachable!(),
                };
                let (result_reg, result_ty) = self
                    .compile_binary_regs(span, binary_op, dst_reg, dst_ty, value_reg, value_ty)?;
                self.check_assignable(span, dst_ty, result_ty, "assignment")?;
                self.copy_regs(dst_reg, result_reg, dst_ty.width(self.structs));
            }
        }
        Ok(())
    }

    /// Recursive path assignment: struct fields and constant
    /// indices are offsets; a dynamic index branches per element
    /// (clamped), so nested paths work without allocation.
    /// Vector lane paths rebuild the vector with replaced lanes.
    fn assign_path(
        &mut self,
        span: Span,
        reg: u16,
        ty: Type,
        path: &[CompiledSeg],
        op: &str,
        value: (u16, Type),
    ) -> Result<()> {
        let Some((first, rest)) = path.split_first() else {
            return self.assign_value(span, reg, ty, op, value.0, value.1);
        };
        match (ty, first) {
            (Type::Struct(index), CompiledSeg::Field(field)) => {
                let (offset, field_ty) = self.struct_field(span, index, field)?;
                self.assign_path(span, reg + offset, field_ty, rest, op, value)
            }
            (Type::Array(_, _), CompiledSeg::Field(field)) if field == "len" => {
                Err(self.error(span, "E0504", "array length is read-only"))
            }
            (Type::Array(code, len), CompiledSeg::Index(index_reg, constant)) => {
                let elem_ty = Type::from_code(code).expect("array elem code");
                let width = elem_ty.width(self.structs);
                if let Some(constant) = constant {
                    if *constant < 0 || *constant >= i64::from(len) {
                        return Err(self.error(
                            span,
                            "E0801",
                            &format!("index {constant} out of bounds (length {len})"),
                        ));
                    }
                    return self.assign_path(
                        span,
                        reg + *constant as u16 * width,
                        elem_ty,
                        rest,
                        op,
                        value,
                    );
                }
                let clamped = self.clamp_index(*index_reg, len);
                let mut end_jumps = Vec::new();
                for element in 0..len {
                    let is_element = self.compare_const(clamped, f32::from(element));
                    let next = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(is_element, 0));
                    self.assign_path(span, reg + element * width, elem_ty, rest, op, value)?;
                    end_jumps.push(self.instrs.len());
                    self.instrs.push(Instr::Jump(0));
                    let after = self.instrs.len();
                    self.instrs[next] = Instr::JumpIfFalse(is_element, after as u32);
                }
                let end = self.instrs.len() as u32;
                for jump in end_jumps {
                    self.instrs[jump] = Instr::Jump(end);
                }
                Ok(())
            }
            (Type::Mat3 | Type::Mat4, CompiledSeg::Field(field)) => {
                let dim = ty.mat_dim().expect("matrix") as u16;
                let column = match field.as_str() {
                    "x" => 0,
                    "y" => 1,
                    "z" => 2,
                    "w" if dim == 4 => 3,
                    _ => {
                        return Err(self.error(
                            span,
                            "E0402",
                            &format!("{} has no column '{field}'", ty.name()),
                        ));
                    }
                };
                let column_ty = if dim == 3 { Type::Vec3 } else { Type::Vec4 };
                self.assign_path(span, reg + column, column_ty, rest, op, value)
            }
            (Type::Mat3 | Type::Mat4, CompiledSeg::Index(index_reg, constant)) => {
                let dim = ty.mat_dim().expect("matrix") as u16;
                let column_ty = if dim == 3 { Type::Vec3 } else { Type::Vec4 };
                if let Some(constant) = constant {
                    if *constant < 0 || *constant >= i64::from(dim) {
                        return Err(self.error(span, "E0801", "column index out of bounds"));
                    }
                    return self.assign_path(
                        span,
                        reg + *constant as u16,
                        column_ty,
                        rest,
                        op,
                        value,
                    );
                }
                let clamped = self.clamp_index(*index_reg, dim);
                let mut end_jumps = Vec::new();
                for column in 0..dim {
                    let is_column = self.compare_const(clamped, f32::from(column));
                    let next = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(is_column, 0));
                    self.assign_path(span, reg + column, column_ty, rest, op, value)?;
                    end_jumps.push(self.instrs.len());
                    self.instrs.push(Instr::Jump(0));
                    let after = self.instrs.len();
                    self.instrs[next] = Instr::JumpIfFalse(is_column, after as u32);
                }
                let end = self.instrs.len() as u32;
                for jump in end_jumps {
                    self.instrs[jump] = Instr::Jump(end);
                }
                Ok(())
            }
            (Type::Vec2 | Type::Vec3 | Type::Vec4 | Type::Color, CompiledSeg::Field(field)) => {
                if !rest.is_empty() {
                    return Err(self.error(span, "E0402", "cannot assign through a vector lane"));
                }
                self.assign_lanes(span, reg, ty, field, op, value)
            }
            (
                Type::Vec2 | Type::Vec3 | Type::Vec4 | Type::Color,
                CompiledSeg::Index(index_reg, constant),
            ) => {
                if !rest.is_empty() {
                    return Err(self.error(span, "E0402", "cannot assign through a vector lane"));
                }
                let lanes = ty.lanes() as u16;
                if let Some(constant) = constant {
                    if *constant < 0 || *constant >= i64::from(lanes) {
                        return Err(self.error(span, "E0801", "lane index out of bounds"));
                    }
                    let lane = "xyzw".chars().nth(*constant as usize).expect("lane");
                    return self.assign_lanes(span, reg, ty, &lane.to_string(), op, value);
                }
                let clamped = self.clamp_index(*index_reg, lanes);
                let mut end_jumps = Vec::new();
                for lane in 0..lanes {
                    let is_lane = self.compare_const(clamped, f32::from(lane));
                    let next = self.instrs.len();
                    self.instrs.push(Instr::JumpIfFalse(is_lane, 0));
                    let name = "xyzw".chars().nth(lane as usize).expect("lane");
                    self.assign_lanes(span, reg, ty, &name.to_string(), op, value)?;
                    end_jumps.push(self.instrs.len());
                    self.instrs.push(Instr::Jump(0));
                    let after = self.instrs.len();
                    self.instrs[next] = Instr::JumpIfFalse(is_lane, after as u32);
                }
                let end = self.instrs.len() as u32;
                for jump in end_jumps {
                    self.instrs[jump] = Instr::Jump(end);
                }
                Ok(())
            }
            _ => Err(self.error(
                span,
                "E0402",
                &format!("cannot assign into {} this way", self.type_name(ty)),
            )),
        }
    }

    /// `v.x = 1.0`, `c.rgb = rgb(...)`, `p.yx += q`: rebuild the
    /// vector register with the named lanes replaced.
    fn assign_lanes(
        &mut self,
        span: Span,
        reg: u16,
        ty: Type,
        field: &str,
        op: &str,
        value: (u16, Type),
    ) -> Result<()> {
        let lanes = parse_swizzle(field).ok_or_else(|| {
            self.error(
                span,
                "E0402",
                &format!("{} has no member '{field}'", ty.name()),
            )
        })?;
        if lanes.iter().any(|lane| usize::from(*lane) >= ty.lanes()) {
            return Err(self.error(
                span,
                "E0402",
                &format!("swizzle '{field}' exceeds {} lanes", ty.name()),
            ));
        }
        let mut seen = [false; 4];
        for lane in &lanes {
            if seen[*lane as usize] {
                return Err(self.error(
                    span,
                    "E0402",
                    &format!("swizzle assignment '{field}' repeats a lane"),
                ));
            }
            seen[*lane as usize] = true;
        }
        let value_ty_expected = match lanes.len() {
            1 => Type::Float,
            2 => Type::Vec2,
            3 => {
                if ty == Type::Color {
                    Type::Color
                } else {
                    Type::Vec3
                }
            }
            _ => Type::Vec4,
        };
        // Current lane values, then apply the operator.
        let current = if lanes.len() == 1 {
            self.member_reg(reg, lanes[0])
        } else {
            let regs: Vec<u16> = lanes
                .iter()
                .map(|lane| self.member_reg(reg, *lane))
                .collect();
            self.make_vec(&regs)
        };
        let computed = match op {
            "=" => {
                self.check_assignable(span, value_ty_expected, value.1, "lane assignment")?;
                value.0
            }
            compound => {
                let binary_op = match compound {
                    "+=" => "+",
                    "-=" => "-",
                    "*=" => "*",
                    "/=" => "/",
                    _ => unreachable!(),
                };
                let (result_reg, result_ty) = self.compile_binary_regs(
                    span,
                    binary_op,
                    current,
                    value_ty_expected,
                    value.0,
                    value.1,
                )?;
                self.check_assignable(span, value_ty_expected, result_ty, "lane assignment")?;
                result_reg
            }
        };
        let mut lane_regs: Vec<u16> = (0..ty.lanes())
            .map(|lane| self.member_reg(reg, lane as u8))
            .collect();
        for (position, lane) in lanes.iter().enumerate() {
            lane_regs[*lane as usize] = if lanes.len() == 1 {
                computed
            } else {
                self.member_reg(computed, position as u8)
            };
        }
        // Color rebuilds all four lanes (alpha lives in w).
        let rebuilt = self.make_vec(&lane_regs[..ty.lanes()]);
        self.instrs.push(Instr::Move(reg, rebuilt));
        Ok(())
    }

    /// Member access and swizzles (V3 P2): `.x/.y/.z/.w` and
    /// `.r/.g/.b/.a`, multi-component (`p.yx`, `c.rgb`, `v.wzyx`).
    /// Single-component access keeps the legacy permissive lane
    /// rule; multi-component swizzles are lane-checked and cannot
    /// mix xyzw with rgba. Matrix `.x/.y/.z/.w` reads a column.
    fn compile_member(&mut self, span: Span, object: &Expr, member: &str) -> Result<(u16, Type)> {
        let (reg, ty) = self.compile_expr(object)?;
        if let Type::Struct(index) = ty {
            let (offset, field_ty) = self.struct_field(span, index, member)?;
            return Ok((reg + offset, field_ty));
        }
        if let Type::Array(_, len) = ty {
            if member == "len" {
                return Ok((self.const_float(f32::from(len)), Type::Int));
            }
            return Err(self.error(
                span,
                "E0402",
                &format!(
                    "{} has no member '{member}' (only .len)",
                    self.type_name(ty)
                ),
            ));
        }
        if let Some(dim) = ty.mat_dim() {
            let lane = match member {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                "w" => 3,
                _ => {
                    return Err(self.error(
                        span,
                        "E0402",
                        &format!(
                            "{} has no member '{member}' (columns are .x/.y/.z{})",
                            ty.name(),
                            if dim == 4 { "/.w" } else { "" }
                        ),
                    ));
                }
            };
            if lane >= dim {
                return Err(self.error(
                    span,
                    "E0402",
                    &format!("{} has no column .{member}", ty.name()),
                ));
            }
            let column_ty = if dim == 3 { Type::Vec3 } else { Type::Vec4 };
            return Ok((reg + lane as u16, column_ty));
        }
        if ty.is_scalar() {
            return Err(self.error(
                span,
                "E0402",
                &format!("member access .{member} on {}", ty.name()),
            ));
        }
        let xyzw = member.chars().all(|c| "xyzw".contains(c));
        let rgba = member.chars().all(|c| "rgba".contains(c));
        if member.is_empty() || member.len() > 4 || !(xyzw || rgba) {
            return Err(self.error(
                span,
                "E0402",
                &format!(
                    "{} has no member '{member}' (swizzles use xyzw or rgba, 1-4 components, no mixing)",
                    ty.name()
                ),
            ));
        }
        let lanes: Vec<u8> = member
            .chars()
            .map(|c| match c {
                'x' | 'r' => 0,
                'y' | 'g' => 1,
                'z' | 'b' => 2,
                _ => 3,
            })
            .collect();
        if lanes.len() > 1 && lanes.iter().any(|lane| *lane as usize >= ty.lanes()) {
            return Err(self.error(
                span,
                "E0402",
                &format!(
                    "swizzle .{member} reads past the {} lanes of {}",
                    ty.lanes(),
                    ty.name()
                ),
            ));
        }
        if lanes.len() == 1 {
            let out = self.member_reg(reg, lanes[0]);
            return Ok((out, Type::Float));
        }
        let lane_regs: Vec<u16> = lanes
            .iter()
            .map(|lane| self.member_reg(reg, *lane))
            .collect();
        let out = self.make_vec(&lane_regs);
        let out_ty = match lanes.len() {
            2 => Type::Vec2,
            3 if rgba => Type::Color,
            3 => Type::Vec3,
            _ => Type::Vec4,
        };
        Ok((out, out_ty))
    }

    fn arith_instr(&mut self, op: &str, out: u16, lreg: u16, rreg: u16) {
        let instr = match op {
            "+" => Instr::Add(out, lreg, rreg),
            "-" => Instr::Sub(out, lreg, rreg),
            "*" => Instr::Mul(out, lreg, rreg),
            "/" => Instr::Div(out, lreg, rreg),
            "%" => Instr::Mod(out, lreg, rreg),
            _ => unreachable!("arith op"),
        };
        self.instrs.push(instr);
    }

    /// Sum of products of scalar registers: `terms` are
    /// (a, b) register pairs; result is a scalar register.
    fn dot_terms(&mut self, terms: &[(u16, u16)]) -> u16 {
        let mut acc: Option<u16> = None;
        for (a, b) in terms {
            let product = self.alloc();
            self.instrs.push(Instr::Mul(product, *a, *b));
            acc = Some(match acc {
                None => product,
                Some(previous) => {
                    let sum = self.alloc();
                    self.instrs.push(Instr::Add(sum, previous, product));
                    sum
                }
            });
        }
        acc.unwrap_or_else(|| self.const_float(0.0))
    }

    /// Matrix * vector (column-major). A vec2 under mat3 and a
    /// vec3 under mat4 are homogeneous points (implicit 1);
    /// mat4 * vec3 divides by the resulting w (0 keeps xyz).
    fn mat_vec_mul(&mut self, mreg: u16, dim: usize, vreg: u16, vty: Type) -> (u16, Type) {
        let v_lanes = vty.lanes();
        let inputs: Vec<u16> = (0..dim)
            .map(|k| {
                if k < v_lanes {
                    self.member_reg(vreg, k as u8)
                } else {
                    self.const_float(1.0)
                }
            })
            .collect();
        let out_lanes = if dim == 4 && vty == Type::Vec3 {
            3
        } else if dim == 3 && vty == Type::Vec2 {
            2
        } else {
            dim
        };
        let mut lanes = Vec::new();
        for i in 0..dim {
            let terms: Vec<(u16, u16)> = (0..dim)
                .map(|k| (self.member_reg(mreg + k as u16, i as u8), inputs[k]))
                .collect();
            lanes.push(self.dot_terms(&terms));
        }
        if dim == 4 && vty == Type::Vec3 {
            let w = lanes[3];
            for lane in lanes.iter_mut().take(3) {
                let divided = self.alloc();
                self.instrs.push(Instr::Div(divided, *lane, w));
                *lane = divided;
            }
        }
        let out = self.make_vec(&lanes[..out_lanes]);
        let out_ty = match out_lanes {
            2 => Type::Vec2,
            3 => Type::Vec3,
            _ => Type::Vec4,
        };
        (out, out_ty)
    }

    /// Vector * matrix (row vector), same homogeneous rules.
    fn vec_mat_mul(&mut self, vreg: u16, vty: Type, mreg: u16, dim: usize) -> (u16, Type) {
        let v_lanes = vty.lanes();
        let inputs: Vec<u16> = (0..dim)
            .map(|k| {
                if k < v_lanes {
                    self.member_reg(vreg, k as u8)
                } else {
                    self.const_float(1.0)
                }
            })
            .collect();
        let out_lanes = if dim == 4 && vty == Type::Vec3 {
            3
        } else if dim == 3 && vty == Type::Vec2 {
            2
        } else {
            dim
        };
        let mut lanes = Vec::new();
        for j in 0..dim {
            let terms: Vec<(u16, u16)> = (0..dim)
                .map(|k| (inputs[k], self.member_reg(mreg + j as u16, k as u8)))
                .collect();
            lanes.push(self.dot_terms(&terms));
        }
        if dim == 4 && vty == Type::Vec3 {
            let w = lanes[3];
            for lane in lanes.iter_mut().take(3) {
                let divided = self.alloc();
                self.instrs.push(Instr::Div(divided, *lane, w));
                *lane = divided;
            }
        }
        let out = self.make_vec(&lanes[..out_lanes]);
        let out_ty = match out_lanes {
            2 => Type::Vec2,
            3 => Type::Vec3,
            _ => Type::Vec4,
        };
        (out, out_ty)
    }

    fn mat_mat_mul(&mut self, lreg: u16, rreg: u16, dim: usize) -> (u16, Type) {
        let out = self.alloc_n(dim as u16);
        for j in 0..dim {
            let mut lanes = Vec::new();
            for i in 0..dim {
                let terms: Vec<(u16, u16)> = (0..dim)
                    .map(|k| {
                        (
                            self.member_reg(lreg + k as u16, i as u8),
                            self.member_reg(rreg + j as u16, k as u8),
                        )
                    })
                    .collect();
                lanes.push(self.dot_terms(&terms));
            }
            let column = self.make_vec(&lanes);
            self.instrs.push(Instr::Move(out + j as u16, column));
        }
        (out, if dim == 3 { Type::Mat3 } else { Type::Mat4 })
    }

    /// Typed binary operators (V3 P2): int arithmetic (truncating
    /// `/`, remainder `%`), vec4/color componentwise ops, matrix
    /// algebra (`mat * vec`, `vec * mat`, `mat * mat`, columnwise
    /// `+`/`-`, scalar broadcast). Comparisons and logic are
    /// scalar-only.
    #[allow(clippy::too_many_arguments)]
    fn compile_binary_regs(
        &mut self,
        span: Span,
        op: &str,
        lreg: u16,
        lty: Type,
        rreg: u16,
        rty: Type,
    ) -> Result<(u16, Type)> {
        let incompatible = |compiler: &Self| {
            compiler.error(
                span,
                "E0402",
                &format!(
                    "incompatible types: {} {op} {}",
                    compiler.type_name(lty),
                    compiler.type_name(rty)
                ),
            )
        };
        match op {
            "<" | ">" | "<=" | ">=" | "==" | "!=" => {
                if !lty.is_scalar() || !rty.is_scalar() {
                    return Err(incompatible(self));
                }
                let code = match op {
                    "<" => 0,
                    ">" => 1,
                    "<=" => 2,
                    ">=" => 3,
                    "==" => 4,
                    _ => 5,
                };
                let out = self.alloc();
                self.instrs.push(Instr::Cmp(out, code, lreg, rreg));
                return Ok((out, Type::Bool));
            }
            "&&" | "||" => {
                if !lty.is_scalar() || !rty.is_scalar() {
                    return Err(incompatible(self));
                }
                let out = self.alloc();
                if op == "&&" {
                    self.instrs.push(Instr::And(out, lreg, rreg));
                } else {
                    self.instrs.push(Instr::Or(out, lreg, rreg));
                }
                return Ok((out, Type::Bool));
            }
            _ => {}
        }
        if lty.is_aggregate() || rty.is_aggregate() {
            return Err(self.error(
                span,
                "E0402",
                &format!(
                    "operator {op} does not apply to {} and {} (structs/arrays have no arithmetic)",
                    self.type_name(lty),
                    self.type_name(rty)
                ),
            ));
        }
        // int op int: true integer semantics.
        if lty == Type::Int && rty == Type::Int {
            let out = match op {
                "/" => {
                    let quotient = self.alloc();
                    self.instrs.push(Instr::Div(quotient, lreg, rreg));
                    self.trunc_reg(quotient)
                }
                "%" => {
                    let quotient = self.alloc();
                    self.instrs.push(Instr::Div(quotient, lreg, rreg));
                    let truncated = self.trunc_reg(quotient);
                    let product = self.alloc();
                    self.instrs.push(Instr::Mul(product, truncated, rreg));
                    let remainder = self.alloc();
                    self.instrs.push(Instr::Sub(remainder, lreg, product));
                    remainder
                }
                _ => {
                    let out = self.alloc();
                    self.arith_instr(op, out, lreg, rreg);
                    out
                }
            };
            return Ok((out, Type::Int));
        }
        if lty.is_scalar() && rty.is_scalar() {
            let out = self.alloc();
            self.arith_instr(op, out, lreg, rreg);
            return Ok((out, Type::Float));
        }
        // Matrix algebra.
        if let (Some(ldim), Some(rdim)) = (lty.mat_dim(), rty.mat_dim()) {
            if ldim != rdim {
                return Err(incompatible(self));
            }
            return Ok(match op {
                "*" => self.mat_mat_mul(lreg, rreg, ldim),
                "+" | "-" => {
                    let out = self.alloc_n(ldim as u16);
                    for column in 0..ldim as u16 {
                        self.arith_instr(op, out + column, lreg + column, rreg + column);
                    }
                    (out, lty)
                }
                _ => return Err(incompatible(self)),
            });
        }
        if let Some(dim) = lty.mat_dim() {
            if op == "*" && matches!(rty, Type::Vec2 | Type::Vec3 | Type::Vec4) {
                let valid = (dim == 3 && matches!(rty, Type::Vec2 | Type::Vec3))
                    || (dim == 4 && matches!(rty, Type::Vec3 | Type::Vec4));
                if !valid {
                    return Err(incompatible(self));
                }
                return Ok(self.mat_vec_mul(lreg, dim, rreg, rty));
            }
            if rty.is_scalar() && op != "%" {
                let out = self.alloc_n(dim as u16);
                for column in 0..dim as u16 {
                    self.arith_instr(op, out + column, lreg + column, rreg);
                }
                return Ok((out, lty));
            }
            return Err(incompatible(self));
        }
        if let Some(dim) = rty.mat_dim() {
            if op == "*" && matches!(lty, Type::Vec2 | Type::Vec3 | Type::Vec4) {
                let valid = (dim == 3 && matches!(lty, Type::Vec2 | Type::Vec3))
                    || (dim == 4 && matches!(lty, Type::Vec3 | Type::Vec4));
                if !valid {
                    return Err(incompatible(self));
                }
                return Ok(self.vec_mat_mul(lreg, lty, rreg, dim));
            }
            if lty.is_scalar() && matches!(op, "+" | "*" | "-" | "/") {
                let out = self.alloc_n(dim as u16);
                for column in 0..dim as u16 {
                    self.arith_instr(op, out + column, lreg, rreg + column);
                }
                return Ok((out, rty));
            }
            return Err(incompatible(self));
        }
        // Vector/color componentwise with scalar broadcast.
        let out_ty = if !lty.is_scalar() && (lty == rty || rty.is_scalar()) {
            lty
        } else if lty.is_scalar() && !rty.is_scalar() {
            rty
        } else {
            return Err(incompatible(self));
        };
        let out = self.alloc();
        self.arith_instr(op, out, lreg, rreg);
        Ok((out, out_ty))
    }

    /// Validate and reorder call arguments against a parameter
    /// list `(name, optional)` (V3 PR5): positional arguments fill
    /// the next unfilled parameter, named arguments fill by name.
    /// Unknown names, duplicates, too many positional arguments
    /// and missing required parameters are E0601 diagnostics
    /// naming the expected signature. Returns one slot per
    /// parameter; `None` only for omitted optional parameters.
    fn reorder_args<'arg>(
        &self,
        span: Span,
        callee: &str,
        params: &[(&str, bool)],
        args: &'arg [(Option<String>, Expr)],
    ) -> Result<Vec<Option<&'arg Expr>>> {
        let signature = params
            .iter()
            .map(|(name, optional)| {
                if *optional {
                    format!("[{name}]")
                } else {
                    name.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut slots: Vec<Option<&Expr>> = vec![None; params.len()];
        for (arg_name, expr) in args {
            match arg_name {
                Some(arg_name) => {
                    let Some(index) = params.iter().position(|(name, _)| name == arg_name) else {
                        return Err(self.error(
                            expr.span,
                            "E0601",
                            &format!("unknown argument '{arg_name}' for {callee}({signature})"),
                        ));
                    };
                    if slots[index].is_some() {
                        return Err(self.error(
                            expr.span,
                            "E0601",
                            &format!("duplicate argument '{arg_name}' for {callee}"),
                        ));
                    }
                    slots[index] = Some(expr);
                }
                None => {
                    let Some(index) = slots.iter().position(|slot| slot.is_none()) else {
                        return Err(self.error(
                            expr.span,
                            "E0601",
                            &format!(
                                "too many arguments for {callee}({signature}): got {}",
                                args.len()
                            ),
                        ));
                    };
                    slots[index] = Some(expr);
                }
            }
        }
        let missing: Vec<&str> = params
            .iter()
            .zip(slots.iter())
            .filter(|((_, optional), slot)| !optional && slot.is_none())
            .map(|((name, _), _)| *name)
            .collect();
        if !missing.is_empty() {
            return Err(self.error(
                span,
                "E0601",
                &format!(
                    "missing required argument(s) {} for {callee}({signature})",
                    missing
                        .iter()
                        .map(|name| format!("'{name}'"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        Ok(slots)
    }

    /// Compile positional arguments to (register, type) pairs;
    /// named arguments are rejected for constructor forms whose
    /// parameter list is shape-dependent.
    fn compile_positional(
        &mut self,
        span: Span,
        name: &str,
        args: &[(Option<String>, Expr)],
    ) -> Result<Vec<(u16, Type)>> {
        if args.iter().any(|(arg_name, _)| arg_name.is_some()) {
            return Err(self.error(
                span,
                "E0601",
                &format!("{name} constructor arguments are positional"),
            ));
        }
        let mut compiled = Vec::new();
        for (_, arg) in args {
            compiled.push(self.compile_expr(arg)?);
        }
        Ok(compiled)
    }

    fn scalar_lane(&mut self, span: Span, value: (u16, Type), what: &str) -> Result<u16> {
        if value.1.is_scalar() {
            Ok(value.0)
        } else {
            Err(self.error(
                span,
                "E0402",
                &format!("{what} expects a number, got {}", value.1.name()),
            ))
        }
    }

    /// Build a matrix from column lane-register lists.
    fn make_mat(&mut self, columns: Vec<Vec<u16>>) -> (u16, Type) {
        let dim = columns.len();
        let out = self.alloc_n(dim as u16);
        for (index, lanes) in columns.iter().enumerate() {
            let column = self.make_vec(lanes);
            self.instrs.push(Instr::Move(out + index as u16, column));
        }
        (out, if dim == 3 { Type::Mat3 } else { Type::Mat4 })
    }

    fn compile_special_call(
        &mut self,
        span: Span,
        name: &str,
        args: &[(Option<String>, Expr)],
    ) -> Result<(u16, Type)> {
        match name {
            "vec2" | "vec3" => {
                // Scalar forms emit the same builtin instruction
                // as before (identical IR); vec3(vec2, z) is new.
                let dim = if name == "vec2" { 2 } else { 3 };
                if args.iter().any(|(arg_name, _)| arg_name.is_some()) {
                    let params: &[(&str, bool)] = if dim == 2 {
                        &[("x", false), ("y", true)]
                    } else {
                        &[("x", false), ("y", true), ("z", true)]
                    };
                    let slots = self.reorder_args(span, name, params, args)?;
                    let mut regs = Vec::new();
                    for slot in slots.iter().flatten() {
                        let value = self.compile_expr(slot)?;
                        regs.push(self.scalar_lane(slot.span, value, name)?);
                    }
                    let out = self.emit_builtin(name, &regs);
                    return Ok((out, if dim == 2 { Type::Vec2 } else { Type::Vec3 }));
                }
                let values = self.compile_positional(span, name, args)?;
                if dim == 3
                    && values.len() == 2
                    && values[0].1 == Type::Vec2
                    && values[1].1.is_scalar()
                {
                    let lanes = vec![
                        self.member_reg(values[0].0, 0),
                        self.member_reg(values[0].0, 1),
                        values[1].0,
                    ];
                    let out = self.make_vec(&lanes);
                    return Ok((out, Type::Vec3));
                }
                if values.is_empty()
                    || values.len() > dim
                    || !values.iter().all(|value| value.1.is_scalar())
                {
                    return Err(self.error(
                        span,
                        "E0402",
                        &format!(
                            "{name} forms: {name}(s), {name}({}){}",
                            if dim == 2 { "x, y" } else { "x, y, z" },
                            if dim == 3 { ", vec3(vec2, z)" } else { "" }
                        ),
                    ));
                }
                let regs: Vec<u16> = values.iter().map(|value| value.0).collect();
                let out = self.emit_builtin(name, &regs);
                Ok((out, if dim == 2 { Type::Vec2 } else { Type::Vec3 }))
            }
            "int" | "trunc" => {
                let slots = self.reorder_args(span, name, &[("x", false)], args)?;
                let arg = slots[0].expect("required argument checked");
                let value = self.compile_expr(arg)?;
                let reg = self.scalar_lane(arg.span, value, name)?;
                let out = self.trunc_reg(reg);
                Ok((
                    out,
                    if name == "int" {
                        Type::Int
                    } else {
                        Type::Float
                    },
                ))
            }
            "vec4" => {
                // Named form: vec4(x: .., y: .., z: .., w: ..).
                if args.iter().any(|(arg_name, _)| arg_name.is_some()) {
                    let slots = self.reorder_args(
                        span,
                        name,
                        &[("x", false), ("y", true), ("z", true), ("w", true)],
                        args,
                    )?;
                    let mut lanes = Vec::new();
                    for slot in &slots {
                        match slot {
                            Some(arg) => {
                                let value = self.compile_expr(arg)?;
                                lanes.push(self.scalar_lane(arg.span, value, "vec4")?);
                            }
                            None => lanes.push(self.const_float(0.0)),
                        }
                    }
                    let out = self.make_vec(&lanes);
                    return Ok((out, Type::Vec4));
                }
                let values = self.compile_positional(span, name, args)?;
                let types: Vec<Type> = values.iter().map(|value| value.1).collect();
                let mut lanes: Vec<u16> = Vec::new();
                let push_vec =
                    |compiler: &mut Self, lanes: &mut Vec<u16>, value: (u16, Type), count: u8| {
                        for lane in 0..count {
                            lanes.push(compiler.member_reg(value.0, lane));
                        }
                    };
                match types.as_slice() {
                    [t] if t.is_scalar() => {
                        lanes = vec![values[0].0; 4];
                    }
                    [a, b] if a.is_scalar() && b.is_scalar() => {
                        lanes = vec![values[0].0, values[1].0];
                        lanes.push(self.const_float(0.0));
                        lanes.push(self.const_float(0.0));
                    }
                    [a, b, c] if a.is_scalar() && b.is_scalar() && c.is_scalar() => {
                        lanes = vec![values[0].0, values[1].0, values[2].0];
                        lanes.push(self.const_float(0.0));
                    }
                    [a, b, c, d]
                        if a.is_scalar() && b.is_scalar() && c.is_scalar() && d.is_scalar() =>
                    {
                        lanes = values.iter().map(|value| value.0).collect();
                    }
                    [Type::Vec3 | Type::Color, t] if t.is_scalar() => {
                        push_vec(self, &mut lanes, values[0], 3);
                        lanes.push(values[1].0);
                    }
                    [Type::Vec2, Type::Vec2] => {
                        push_vec(self, &mut lanes, values[0], 2);
                        push_vec(self, &mut lanes, values[1], 2);
                    }
                    [Type::Vec2, a, b] if a.is_scalar() && b.is_scalar() => {
                        push_vec(self, &mut lanes, values[0], 2);
                        lanes.push(values[1].0);
                        lanes.push(values[2].0);
                    }
                    _ => {
                        return Err(self.error(
                            span,
                            "E0402",
                            "vec4 forms: vec4(s), vec4(x, y, z, w), vec4(vec3, w),                              vec4(color, a), vec4(vec2, vec2), vec4(vec2, z, w)",
                        ));
                    }
                }
                let out = self.make_vec(&lanes);
                Ok((out, Type::Vec4))
            }
            "mat3" | "mat4" => {
                let dim = if name == "mat3" { 3 } else { 4 };
                let mat_ty = if dim == 3 { Type::Mat3 } else { Type::Mat4 };
                let column_ty = if dim == 3 { Type::Vec3 } else { Type::Vec4 };
                let values = self.compile_positional(span, name, args)?;
                let zero = self.const_float(0.0);
                let one = self.const_float(1.0);
                if values.is_empty() {
                    // Identity.
                    let columns: Vec<Vec<u16>> = (0..dim)
                        .map(|column| {
                            (0..dim)
                                .map(|row| if row == column { one } else { zero })
                                .collect()
                        })
                        .collect();
                    return Ok(self.make_mat(columns));
                }
                if values.len() == 1 && values[0].1.is_scalar() {
                    // Diagonal (homogeneous lane stays 1).
                    let diagonal = values[0].0;
                    let columns: Vec<Vec<u16>> = (0..dim)
                        .map(|column| {
                            (0..dim)
                                .map(|row| {
                                    if row == column {
                                        if column == dim - 1 && dim == 4 {
                                            one
                                        } else {
                                            diagonal
                                        }
                                    } else {
                                        zero
                                    }
                                })
                                .collect()
                        })
                        .collect();
                    return Ok(self.make_mat(columns));
                }
                if values.len() == 1 && values[0].1 == mat_ty {
                    let out = self.alloc_n(dim as u16);
                    self.copy_regs(out, values[0].0, dim as u16);
                    return Ok((out, mat_ty));
                }
                if values.len() == dim && values.iter().all(|value| value.1 == column_ty) {
                    let out = self.alloc_n(dim as u16);
                    for (index, value) in values.iter().enumerate() {
                        self.instrs.push(Instr::Move(out + index as u16, value.0));
                    }
                    return Ok((out, mat_ty));
                }
                if values.len() == dim * dim && values.iter().all(|value| value.1.is_scalar()) {
                    // Column-major scalar list.
                    let columns: Vec<Vec<u16>> = (0..dim)
                        .map(|column| (0..dim).map(|row| values[column * dim + row].0).collect())
                        .collect();
                    return Ok(self.make_mat(columns));
                }
                Err(self.error(
                    span,
                    "E0402",
                    &format!(
                        "{name} forms: {name}() identity, {name}(s) diagonal,                          {name}({} columns), {name}({} scalars, column-major)",
                        dim,
                        dim * dim
                    ),
                ))
            }
            "transpose" => {
                let slots = self.reorder_args(span, name, &[("m", false)], args)?;
                let arg = slots[0].expect("required argument checked");
                let (reg, ty) = self.compile_expr(arg)?;
                let Some(dim) = ty.mat_dim() else {
                    return Err(self.error(
                        arg.span,
                        "E0402",
                        &format!("transpose expects mat3 or mat4, got {}", ty.name()),
                    ));
                };
                let columns: Vec<Vec<u16>> = (0..dim)
                    .map(|row| {
                        (0..dim)
                            .map(|column| self.member_reg(reg + column as u16, row as u8))
                            .collect()
                    })
                    .collect();
                Ok(self.make_mat(columns))
            }
            "mat3_translate" | "mat3_scale" | "mat4_translate" | "mat4_scale" => {
                let param = if name.ends_with("translate") {
                    "p"
                } else {
                    "s"
                };
                let slots = self.reorder_args(span, name, &[(param, false)], args)?;
                let arg = slots[0].expect("required argument checked");
                let (reg, ty) = self.compile_expr(arg)?;
                let zero = self.const_float(0.0);
                let one = self.const_float(1.0);
                let lane = |compiler: &mut Self, index: u8| compiler.member_reg(reg, index);
                match (name, ty) {
                    ("mat3_translate", Type::Vec2) => {
                        let x = lane(self, 0);
                        let y = lane(self, 1);
                        Ok(self.make_mat(vec![
                            vec![one, zero, zero],
                            vec![zero, one, zero],
                            vec![x, y, one],
                        ]))
                    }
                    ("mat3_scale", Type::Vec2) => {
                        let x = lane(self, 0);
                        let y = lane(self, 1);
                        Ok(self.make_mat(vec![
                            vec![x, zero, zero],
                            vec![zero, y, zero],
                            vec![zero, zero, one],
                        ]))
                    }
                    ("mat4_translate", Type::Vec3) => {
                        let x = lane(self, 0);
                        let y = lane(self, 1);
                        let z = lane(self, 2);
                        Ok(self.make_mat(vec![
                            vec![one, zero, zero, zero],
                            vec![zero, one, zero, zero],
                            vec![zero, zero, one, zero],
                            vec![x, y, z, one],
                        ]))
                    }
                    ("mat4_scale", Type::Vec3) => {
                        let x = lane(self, 0);
                        let y = lane(self, 1);
                        let z = lane(self, 2);
                        Ok(self.make_mat(vec![
                            vec![x, zero, zero, zero],
                            vec![zero, y, zero, zero],
                            vec![zero, zero, z, zero],
                            vec![zero, zero, zero, one],
                        ]))
                    }
                    _ => Err(self.error(
                        arg.span,
                        "E0402",
                        &format!(
                            "{name} expects {}, got {}",
                            if name.starts_with("mat3") {
                                "vec2"
                            } else {
                                "vec3"
                            },
                            ty.name()
                        ),
                    )),
                }
            }
            "mat3_rotate" | "mat4_rotate_x" | "mat4_rotate_y" | "mat4_rotate_z" => {
                let slots = self.reorder_args(span, name, &[("angle", false)], args)?;
                let arg = slots[0].expect("required argument checked");
                let value = self.compile_expr(arg)?;
                let angle = self.scalar_lane(arg.span, value, name)?;
                let cos = self.emit_builtin("cos", &[angle]);
                let sin = self.emit_builtin("sin", &[angle]);
                let neg_sin = self.alloc();
                self.instrs.push(Instr::Neg(neg_sin, sin));
                let zero = self.const_float(0.0);
                let one = self.const_float(1.0);
                Ok(match name {
                    "mat3_rotate" => self.make_mat(vec![
                        vec![cos, sin, zero],
                        vec![neg_sin, cos, zero],
                        vec![zero, zero, one],
                    ]),
                    "mat4_rotate_x" => self.make_mat(vec![
                        vec![one, zero, zero, zero],
                        vec![zero, cos, sin, zero],
                        vec![zero, neg_sin, cos, zero],
                        vec![zero, zero, zero, one],
                    ]),
                    "mat4_rotate_y" => self.make_mat(vec![
                        vec![cos, zero, neg_sin, zero],
                        vec![zero, one, zero, zero],
                        vec![sin, zero, cos, zero],
                        vec![zero, zero, zero, one],
                    ]),
                    _ => self.make_mat(vec![
                        vec![cos, sin, zero, zero],
                        vec![neg_sin, cos, zero, zero],
                        vec![zero, zero, one, zero],
                        vec![zero, zero, zero, one],
                    ]),
                })
            }
            "length" | "normalize" => {
                let slots = self.reorder_args(span, name, &[("v", false)], args)?;
                let arg = slots[0].expect("required argument checked");
                let (reg, ty) = self.compile_expr(arg)?;
                if !matches!(ty, Type::Vec2 | Type::Vec3 | Type::Vec4) {
                    return Err(self.error(
                        arg.span,
                        "E0402",
                        &format!("{name} expects vec2, vec3 or vec4, got {}", ty.name()),
                    ));
                }
                if ty == Type::Vec4 || (name == "length" && ty == Type::Vec3) {
                    // Full length via dot (the length builtin is
                    // the legacy xy length; vec3/vec4 need z/w).
                    // normalize(vec3) already uses xyz in the VM.
                    let squared = self.emit_builtin("dot", &[reg, reg]);
                    let len = self.emit_builtin("sqrt", &[squared]);
                    if name == "length" {
                        return Ok((len, Type::Float));
                    }
                    let out = self.alloc();
                    self.instrs.push(Instr::Div(out, reg, len));
                    return Ok((out, Type::Vec4));
                }
                let out = self.emit_builtin(name, &[reg]);
                Ok((out, if name == "length" { Type::Float } else { ty }))
            }
            "distance" => {
                let slots = self.reorder_args(span, name, &[("a", false), ("b", false)], args)?;
                let a_arg = slots[0].expect("required argument checked");
                let b_arg = slots[1].expect("required argument checked");
                let (a_reg, a_ty) = self.compile_expr(a_arg)?;
                let (b_reg, b_ty) = self.compile_expr(b_arg)?;
                if a_ty != b_ty || !matches!(a_ty, Type::Vec2 | Type::Vec3 | Type::Vec4) {
                    return Err(self.error(
                        span,
                        "E0402",
                        &format!(
                            "distance expects two vectors of the same type, got {} and {}",
                            a_ty.name(),
                            b_ty.name()
                        ),
                    ));
                }
                if a_ty == Type::Vec4 || a_ty == Type::Vec3 {
                    let delta = self.alloc();
                    self.instrs.push(Instr::Sub(delta, a_reg, b_reg));
                    let squared = self.emit_builtin("dot", &[delta, delta]);
                    let out = self.emit_builtin("sqrt", &[squared]);
                    return Ok((out, Type::Float));
                }
                let out = self.emit_builtin("distance", &[a_reg, b_reg]);
                Ok((out, Type::Float))
            }
            "ease_in" | "ease_out" | "ease_in_out" | "ease_out_back" | "pulse" => {
                let slots = self.reorder_args(span, name, &[("t", false)], args)?;
                let arg = slots[0].expect("required argument checked");
                let value = self.compile_expr(arg)?;
                let reg = self.scalar_lane(arg.span, value, name)?;
                if name == "pulse" {
                    // 0.5 + 0.5*sin(t * 2pi): period 1 second.
                    let two_pi = self.const_float(std::f32::consts::TAU);
                    let angle = self.binop_reg("*", reg, two_pi);
                    let wave = self.emit_builtin("sin", &[angle]);
                    let half = self.const_float(0.5);
                    let scaled = self.binop_reg("*", half, wave);
                    let out = self.binop_reg("+", half, scaled);
                    return Ok((out, Type::Float));
                }
                let out = self.ease_reg(name, reg);
                Ok((out, Type::Float))
            }
            "loop_time" | "pingpong" => {
                let slots =
                    self.reorder_args(span, name, &[("t", false), ("period", false)], args)?;
                let t_arg = slots[0].expect("required argument checked");
                let p_arg = slots[1].expect("required argument checked");
                let t_value = self.compile_expr(t_arg)?;
                let t_reg = self.scalar_lane(t_arg.span, t_value, name)?;
                let p_value = self.compile_expr(p_arg)?;
                let p_reg = self.scalar_lane(p_arg.span, p_value, name)?;
                let epsilon = self.const_float(1e-9);
                let period = self.emit_builtin("max", &[p_reg, epsilon]);
                if name == "loop_time" {
                    // t - floor(t/period)*period, in [0, period).
                    let ratio = self.binop_reg("/", t_reg, period);
                    let whole = self.emit_builtin("floor", &[ratio]);
                    let offset = self.binop_reg("*", whole, period);
                    let out = self.binop_reg("-", t_reg, offset);
                    return Ok((out, Type::Float));
                }
                // pingpong: triangle 0 -> 1 -> 0 over 2*period.
                let two = self.const_float(2.0);
                let span_reg = self.binop_reg("*", two, period);
                let ratio = self.binop_reg("/", t_reg, span_reg);
                let whole = self.emit_builtin("floor", &[ratio]);
                let offset = self.binop_reg("*", whole, span_reg);
                let wrapped = self.binop_reg("-", t_reg, offset);
                let x = self.binop_reg("/", wrapped, period);
                let one = self.const_float(1.0);
                let delta = self.binop_reg("-", one, x);
                let abs = self.emit_builtin("abs", &[delta]);
                let out = self.binop_reg("-", one, abs);
                Ok((out, Type::Float))
            }
            "keyframe" => {
                let slots = self.reorder_args(
                    span,
                    name,
                    &[
                        ("t", false),
                        ("start", false),
                        ("end", false),
                        ("from", false),
                        ("to", false),
                    ],
                    args,
                )?;
                let mut scalar_regs = [0u16; 3];
                for (index, slot) in slots[..3].iter().enumerate() {
                    let arg = slot.expect("required argument checked");
                    let value = self.compile_expr(arg)?;
                    scalar_regs[index] = self.scalar_lane(arg.span, value, name)?;
                }
                let from_arg = slots[3].expect("required argument checked");
                let to_arg = slots[4].expect("required argument checked");
                let (from_reg, from_ty) = self.compile_expr(from_arg)?;
                let (to_reg, to_ty) = self.compile_expr(to_arg)?;
                let result_ty = if from_ty == to_ty && from_ty != Type::Int {
                    from_ty
                } else if matches!(from_ty, Type::Float | Type::Bool) {
                    to_ty
                } else if matches!(to_ty, Type::Float | Type::Bool) {
                    from_ty
                } else {
                    return Err(self.error(
                        span,
                        "E0402",
                        &format!(
                            "keyframe arguments 'from' and 'to' must have compatible types, got {} and {}",
                            from_ty.name(),
                            to_ty.name()
                        ),
                    ));
                };
                // u = clamp((t-start)/max(end-start,1e-9),0,1),
                // eased in-out, then mix(from, to, eased).
                let span_raw = self.binop_reg("-", scalar_regs[2], scalar_regs[1]);
                let epsilon = self.const_float(1e-9);
                let span_reg = self.emit_builtin("max", &[span_raw, epsilon]);
                let offset = self.binop_reg("-", scalar_regs[0], scalar_regs[1]);
                let ratio = self.binop_reg("/", offset, span_reg);
                let eased = self.ease_reg("ease_in_out", ratio);
                let out = self.emit_builtin("mix", &[from_reg, to_reg, eased]);
                Ok((out, result_ty))
            }
            _ => unreachable!("special call dispatch"),
        }
    }

    fn compile_call(
        &mut self,
        span: Span,
        name: &str,
        args: &[(Option<String>, Expr)],
    ) -> Result<(u16, Type)> {
        // Stdlib namespace-qualified access (V3 P1): `noise.fbm`,
        // `math.sin`, `color.hsv`, `sdf.sd_circle`,
        // `math.noise.fbm` resolve to the flat builtin, with the
        // same signature/type checking. No import needed; module
        // aliases are rewritten before this point, so a dotted
        // name reaching here is stdlib or an error (E0302).
        let flat_name: Option<String> =
            match crate::compiler::types::resolve_qualified_builtin(name) {
                Some(Ok(flat)) => Some(flat.to_string()),
                Some(Err(message)) => return Err(self.error(span, "E0302", &message)),
                None => None,
            };
        let name: &str = flat_name.as_deref().unwrap_or(name);
        // Palette sampling: gradient(palette_name, t). The palette
        // parameter is a name, not a value; named arguments still
        // reorder, e.g. gradient(t: 0.5, palette: ramp).
        if name == "gradient" || name == "palette" {
            let slots = self.reorder_args(span, name, &[("palette", false), ("t", false)], args)?;
            let palette_expr = slots[0].expect("required argument checked");
            let palette_name = match &palette_expr.kind {
                ExprKind::Ident(n) => n.clone(),
                _ => {
                    return Err(self.error(
                        palette_expr.span,
                        "E0402",
                        "argument 'palette' must be a palette name",
                    ));
                }
            };
            let Some(index) = self.palettes.iter().position(|(n, _)| n == &palette_name) else {
                return Err(self.error(
                    palette_expr.span,
                    "E0301",
                    &format!("unknown palette '{palette_name}'"),
                ));
            };
            let t_expr = slots[1].expect("required argument checked");
            let (t_reg, t_ty) = self.compile_expr(t_expr)?;
            if !matches!(t_ty, Type::Float | Type::Bool) {
                return Err(self.error(
                    t_expr.span,
                    "E0402",
                    &format!("{name} argument 't' expects float, got {}", t_ty.name()),
                ));
            }
            let out = self.alloc();
            self.instrs
                .push(Instr::PaletteSample(out, index as u8, t_reg));
            return Ok((out, Type::Color));
        }
        if name == "sample_texture" || name == "sample_texture4" {
            let slots = self.reorder_args(span, name, &[("texture", false), ("p", false)], args)?;
            let texture_expr = slots[0].expect("required argument checked");
            let texture_name = match &texture_expr.kind {
                ExprKind::Ident(n) => n.clone(),
                _ => {
                    return Err(self.error(
                        texture_expr.span,
                        "E0402",
                        "argument 'texture' must be a texture name",
                    ));
                }
            };
            let Some(index) = self.textures.iter().position(|t| t.name == texture_name) else {
                return Err(self.error(
                    texture_expr.span,
                    "E0301",
                    &format!("unknown texture '{texture_name}'"),
                ));
            };
            let p_expr = slots[1].expect("required argument checked");
            let (uv_reg, uv_ty) = self.compile_expr(p_expr)?;
            if uv_ty != Type::Vec2 {
                return Err(self.error(
                    p_expr.span,
                    "E0402",
                    &format!("{name} argument 'p' expects vec2, got {}", uv_ty.name()),
                ));
            }
            let out = self.alloc();
            let kind = u8::from(name == "sample_texture4");
            self.instrs
                .push(Instr::SampleTexture(out, index as u8, uv_reg, kind));
            return Ok((out, if kind == 1 { Type::Vec4 } else { Type::Color }));
        }
        if name == "sample_target" || name == "sample_target4" {
            let slots = self.reorder_args(span, name, &[("target", false), ("p", false)], args)?;
            let target_expr = slots[0].expect("required argument checked");
            let target_name = match &target_expr.kind {
                ExprKind::Ident(n) => n.clone(),
                _ => {
                    return Err(self.error(
                        target_expr.span,
                        "E0402",
                        "argument 'target' must be a render target name",
                    ));
                }
            };
            let Some(index) = self.targets.iter().position(|t| t == &target_name) else {
                return Err(self.error(
                    target_expr.span,
                    "E0301",
                    &format!("unknown render target '{target_name}'"),
                ));
            };
            let p_expr = slots[1].expect("required argument checked");
            let (uv_reg, uv_ty) = self.compile_expr(p_expr)?;
            if uv_ty != Type::Vec2 {
                return Err(self.error(
                    p_expr.span,
                    "E0402",
                    &format!("{name} argument 'p' expects vec2, got {}", uv_ty.name()),
                ));
            }
            let out = self.alloc();
            let kind = u8::from(name == "sample_target4");
            self.instrs
                .push(Instr::SampleTarget(out, index as u8, uv_reg, kind));
            return Ok((out, if kind == 1 { Type::Vec4 } else { Type::Color }));
        }
        if name == "sample_field" {
            let slots = self.reorder_args(span, name, &[("p", false)], args)?;
            let p_expr = slots[0].expect("required argument checked");
            let (uv_reg, uv_ty) = self.compile_expr(p_expr)?;
            if uv_ty != Type::Vec2 {
                return Err(self.error(
                    p_expr.span,
                    "E0402",
                    &format!(
                        "sample_field argument 'p' expects vec2, got {}",
                        uv_ty.name()
                    ),
                ));
            }
            let out = self.alloc();
            self.instrs.push(Instr::SampleField(out, uv_reg));
            return Ok((out, Type::Float));
        }
        if name == "field_sample" {
            if self.field_mode {
                return Err(self.error(
                    span,
                    "E0402",
                    "field_sample cannot be used inside a field splat block",
                ));
            }
            let slots = self.reorder_args(span, name, &[("field", false), ("p", false)], args)?;
            let field_expr = slots[0].expect("required argument checked");
            let field_name = match &field_expr.kind {
                ExprKind::Ident(n) => n.clone(),
                _ => {
                    return Err(self.error(
                        field_expr.span,
                        "E0402",
                        "argument 'field' must be a field name",
                    ));
                }
            };
            let Some(index) = self.field_names.iter().position(|n| n == &field_name) else {
                return Err(self.error(
                    field_expr.span,
                    "E0301",
                    &format!("unknown field '{field_name}'"),
                ));
            };
            let p_expr = slots[1].expect("required argument checked");
            let (uv_reg, uv_ty) = self.compile_expr(p_expr)?;
            if uv_ty != Type::Vec2 {
                return Err(self.error(
                    p_expr.span,
                    "E0402",
                    &format!(
                        "field_sample argument 'p' expects vec2, got {}",
                        uv_ty.name()
                    ),
                ));
            }
            let out = self.alloc();
            self.instrs
                .push(Instr::SampleNamedField(out, index as u8, uv_reg));
            return Ok((out, Type::Float));
        }
        // User function: indexed lookup, inline with a fresh scope
        // (no cloning of the caller's variable map).
        if let Some(function) = self
            .function_index
            .get(name)
            .map(|index| self.functions[*index].clone())
        {
            let params: Vec<(&str, bool)> = function
                .params
                .iter()
                .map(|(param_name, _)| (param_name.as_str(), false))
                .collect();
            self.check_limits(span)?;
            let slots = self.reorder_args(span, name, &params, args)?;
            if self.call_stack.iter().any(|n| n == name) {
                return Err(self.error(
                    span,
                    "E0701",
                    &format!("recursive call to '{name}' is not allowed"),
                ));
            }
            let mut bindings = Vec::new();
            for ((param_name, param_ty), slot) in function.params.iter().zip(slots.iter()) {
                let arg = slot.expect("required argument checked");
                let (reg, ty) = self.compile_expr(arg)?;
                let expected = self.resolve_type(arg.span, param_ty)?;
                self.check_assignable(arg.span, expected, ty, &format!("argument '{param_name}'"))?;
                bindings.push((param_name.clone(), (reg, expected, false)));
            }
            if !definitely_returns(&function.body) {
                return Err(self.error(
                    span,
                    "E0901",
                    &format!(
                        "function '{name}' may finish without returning (every path must return; loops do not count)"
                    ),
                ));
            }
            self.scopes.push(bindings.into_iter().collect());
            self.call_stack.push(name.to_string());
            let saved_slot = self.return_slot.take();
            let saved_jumps = std::mem::take(&mut self.return_jumps);
            let result = self.compile_stmts(&function.body);
            self.call_stack.pop();
            self.scopes.pop();
            let end = self.instrs.len() as u32;
            for jump_at in std::mem::take(&mut self.return_jumps) {
                self.instrs[jump_at] = Instr::Jump(end);
            }
            let slot = self.return_slot.take();
            self.return_slot = saved_slot;
            self.return_jumps = saved_jumps;
            result?;
            let (reg, ty) = slot.ok_or_else(|| {
                self.error(
                    span,
                    "E0901",
                    &format!("function '{name}' never returns a value"),
                )
            })?;
            let expected = self.resolve_type(span, &function.return_type)?;
            self.check_assignable(span, expected, ty, &format!("function '{name}' return"))?;
            return Ok((reg, expected));
        }
        // V3 P2 special forms lowered to existing instructions:
        // vec4/mat constructors, transform helpers, transpose,
        // int/trunc conversion, vec4 length/distance/normalize.
        if matches!(
            name,
            "vec2"
                | "vec3"
                | "vec4"
                | "mat3"
                | "mat4"
                | "int"
                | "trunc"
                | "transpose"
                | "mat3_translate"
                | "mat3_rotate"
                | "mat3_scale"
                | "mat4_translate"
                | "mat4_rotate_x"
                | "mat4_rotate_y"
                | "mat4_rotate_z"
                | "mat4_scale"
                | "length"
                | "distance"
                | "normalize"
                | "ease_in"
                | "ease_out"
                | "ease_in_out"
                | "ease_out_back"
                | "keyframe"
                | "pulse"
                | "loop_time"
                | "pingpong"
        ) {
            return self.compile_special_call(span, name, args);
        }
        // Builtin: centralized signature drives arity, named
        // argument reordering and argument type checking.
        let Some((index, sig)) = builtin_sig(name) else {
            return Err(self.error(span, "E0301", &format!("unknown function '{name}'")));
        };
        let params: Vec<(&str, bool)> = sig
            .params
            .iter()
            .map(|param| (param.name, param.optional))
            .collect();
        let slots = self.reorder_args(span, name, &params, args)?;
        // Trailing omitted optional parameters are not passed
        // (the VM/JIT/WGSL defaults apply); an omitted optional
        // parameter before a provided one is filled with 0.0.
        let argc = slots
            .iter()
            .rposition(|slot| slot.is_some())
            .map_or(0, |last| last + 1);
        let mut regs: Vec<u16> = Vec::new();
        let mut types: Vec<Type> = Vec::new();
        for (param, slot) in sig.params.iter().zip(slots.iter()).take(argc) {
            match slot {
                Some(arg) => {
                    let (reg, ty) = self.compile_expr(arg)?;
                    if !param.ty.accepts(ty) {
                        return Err(self.error(
                            arg.span,
                            "E0402",
                            &format!(
                                "{name} argument '{}' expects {}, got {}",
                                param.name,
                                param.ty.name(),
                                ty.name()
                            ),
                        ));
                    }
                    regs.push(reg);
                    types.push(ty);
                }
                None => {
                    let reg = self.alloc();
                    self.instrs.push(Instr::ConstFloat(reg, 0.0));
                    regs.push(reg);
                    types.push(Type::Float);
                }
            }
        }
        // Cross-argument type rules the per-parameter table cannot
        // express: mix/lerp endpoints must be compatible (float
        // promotes to the other endpoint's type), dot/distance
        // operands must be the same vector type.
        let return_type = if name == "mix" || name == "lerp" {
            let (a, b) = (types[0], types[1]);
            if a == b && a != Type::Int {
                a
            } else if matches!(a, Type::Float | Type::Bool) {
                b
            } else if matches!(b, Type::Float | Type::Bool) {
                a
            } else {
                return Err(self.error(
                    span,
                    "E0402",
                    &format!(
                        "{name} arguments 'a' and 'b' must have compatible types, got {} and {}",
                        a.name(),
                        b.name()
                    ),
                ));
            }
        } else if (name == "dot" || name == "distance") && types[0] != types[1] {
            return Err(self.error(
                span,
                "E0402",
                &format!(
                    "{name} arguments 'a' and 'b' must be the same vector type, got {} and {}",
                    types[0].name(),
                    types[1].name()
                ),
            ));
        } else {
            sig.ret.resolve(&types)
        };
        // remap has 5 args; register file holds 4, so fold: remap(x,a,b,c,d)
        // is compiled as mix(c, d, (x-a)/(b-a)) via arithmetic instrs.
        if name == "remap" {
            let span_reg = self.alloc();
            self.instrs.push(Instr::Sub(span_reg, regs[2], regs[1]));
            let offset = self.alloc();
            self.instrs.push(Instr::Sub(offset, regs[0], regs[1]));
            let t = self.alloc();
            self.instrs.push(Instr::Div(t, offset, span_reg));
            let range = self.alloc();
            self.instrs.push(Instr::Sub(range, regs[4], regs[3]));
            let scaled = self.alloc();
            self.instrs.push(Instr::Mul(scaled, t, range));
            let out = self.alloc();
            self.instrs.push(Instr::Add(out, regs[3], scaled));
            return Ok((out, Type::Float));
        }
        let mut arg_regs = [0u16; 4];
        arg_regs[..regs.len()].copy_from_slice(&regs);
        let out = self.alloc();
        self.instrs
            .push(Instr::CallBuiltin(out, index as u8, arg_regs, argc as u8));
        Ok((out, return_type))
    }
}

pub fn compile(source: &str) -> Result<Program> {
    compile_with(source, &HashMap::new())
}

pub fn compile_with(source: &str, overrides: &HashMap<String, String>) -> Result<Program> {
    let ast = parse(source)?;
    let program = compile_ast(source, &ast, overrides)?;
    ensure_textures_loaded(&program)?;
    Ok(program)
}

/// Wall-clock time spent in each compiler stage, measured inside
/// [`compile_timed`]. `typecheck_lower` is AST -> typed register IR
/// (name resolution, type checking and lowering are one pass today).
#[derive(Clone, Copy, Debug, Default)]
pub struct CompileStageTimings {
    pub lex: std::time::Duration,
    pub parse: std::time::Duration,
    pub typecheck_lower: std::time::Duration,
    pub optimize: std::time::Duration,
}

/// Compile + optimize with per-stage timings, for `prismforge bench`
/// and profiling. Semantically identical to `compile` followed by
/// `optimize(program, opt_level)`.
pub fn compile_timed(source: &str, opt_level: u8) -> Result<(Program, CompileStageTimings)> {
    let started = std::time::Instant::now();
    let tokens = lex(source)?;
    let lex_time = started.elapsed();
    let started = std::time::Instant::now();
    let ast = parse_tokens(source, tokens)?;
    let parse_time = started.elapsed();
    let started = std::time::Instant::now();
    let mut program = compile_ast(source, &ast, &HashMap::new())?;
    ensure_textures_loaded(&program)?;
    let lower_time = started.elapsed();
    let started = std::time::Instant::now();
    optimize(&mut program, opt_level);
    let optimize_time = started.elapsed();
    Ok((
        program,
        CompileStageTimings {
            lex: lex_time,
            parse: parse_time,
            typecheck_lower: lower_time,
            optimize: optimize_time,
        },
    ))
}

/// Total IR instructions across layers and material texture
/// programs (the optimizer rewrites both).
pub fn instruction_count(program: &Program) -> usize {
    let layers: usize = program.layers.iter().map(|l| l.instrs.len()).sum::<usize>()
        + program.fields.iter().map(|f| f.instrs.len()).sum::<usize>();
    let textures: usize = program
        .scene3d
        .as_ref()
        .map(|scene| {
            scene
                .materials
                .iter()
                .filter_map(|m| m.texture.as_ref())
                .map(|t| t.instrs.len())
                .sum()
        })
        .unwrap_or(0);
    layers + textures
}

/// Largest register file any layer or texture program needs.
pub fn max_registers(program: &Program) -> u16 {
    let layers = program
        .layers
        .iter()
        .map(|l| l.registers)
        .max()
        .unwrap_or(0);
    let textures = program
        .scene3d
        .as_ref()
        .map(|scene| {
            scene
                .materials
                .iter()
                .filter_map(|m| m.texture.as_ref())
                .map(|t| t.registers)
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    layers.max(textures)
}

/// Deterministic BLAKE3 hash of a framebuffer's exact f32 pixels
/// (plus dimensions). Golden/determinism checks and the benchmark
/// correctness gate compare this, never a lossy image encoding.
pub fn framebuffer_hash(fb: &Framebuffer) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&fb.width.to_le_bytes());
    hasher.update(&fb.height.to_le_bytes());
    for pixel in &fb.pixels {
        hasher.update(&pixel.r.to_bits().to_le_bytes());
        hasher.update(&pixel.g.to_bits().to_le_bytes());
        hasher.update(&pixel.b.to_bits().to_le_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Deterministic hash of the program's optimized IR and every
/// render-relevant field (seed, palettes, effects, background,
/// layers, texture programs), via the canonical `.pfc` encoding.
/// Backend compile caches (JIT today) key on this plus target
/// features and compiler version; a cache hit therefore renders
/// bit-identical pixels to a miss. Irrelevant metadata (name,
/// export path) is included by the encoding, which can only cause
/// an extra cache miss, never a wrong hit.
pub fn program_ir_hash(program: &Program) -> String {
    blake3::hash(&encode_v3_canonical(program))
        .to_hex()
        .to_string()
}

/// A parameter override after validation against the declared
/// type/range (V3 PR5). CLI `--param`, Studio and playground all
/// funnel through `compile_with`, so enforcement here covers
/// every entry point.
#[derive(Clone, Copy, Debug)]
enum ParamOverride {
    Float(f32),
    Int(i64),
    Color([f32; 3]),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Bool(bool),
}

impl ParamOverride {
    fn emit(&self, compiler: &mut Compiler) -> (u16, Type) {
        match *self {
            ParamOverride::Float(value) => {
                let reg = compiler.alloc();
                compiler.instrs.push(Instr::ConstFloat(reg, value));
                (reg, Type::Float)
            }
            ParamOverride::Int(value) => {
                let reg = compiler.alloc();
                compiler.instrs.push(Instr::ConstFloat(reg, value as f32));
                (reg, Type::Int)
            }
            ParamOverride::Vec4(values) => {
                let lanes: Vec<u16> = values
                    .iter()
                    .map(|value| compiler.const_float(*value))
                    .collect();
                (compiler.make_vec(&lanes), Type::Vec4)
            }
            ParamOverride::Bool(value) => {
                let reg = compiler.alloc();
                compiler
                    .instrs
                    .push(Instr::ConstFloat(reg, if value { 1.0 } else { 0.0 }));
                (reg, Type::Bool)
            }
            ParamOverride::Color(color) => {
                let reg = compiler.alloc();
                compiler.instrs.push(Instr::ConstColor(reg, color));
                (reg, Type::Color)
            }
            ParamOverride::Vec2(values) => {
                let mut regs = [0u16; 4];
                for (index, value) in values.iter().enumerate() {
                    let reg = compiler.alloc();
                    compiler.instrs.push(Instr::ConstFloat(reg, *value));
                    regs[index] = reg;
                }
                let out = compiler.alloc();
                let id = builtin_sig("vec2").map_or(9, |(index, _)| index) as u8;
                compiler.instrs.push(Instr::CallBuiltin(out, id, regs, 2));
                (out, Type::Vec2)
            }
            ParamOverride::Vec3(values) => {
                let mut regs = [0u16; 4];
                for (index, value) in values.iter().enumerate() {
                    let reg = compiler.alloc();
                    compiler.instrs.push(Instr::ConstFloat(reg, *value));
                    regs[index] = reg;
                }
                let out = compiler.alloc();
                let id = builtin_sig("vec3").map_or(25, |(index, _)| index) as u8;
                compiler.instrs.push(Instr::CallBuiltin(out, id, regs, 3));
                (out, Type::Vec3)
            }
        }
    }
}

/// Index user functions by name once per compile; duplicate
/// function names are an error instead of silently shadowing.
fn build_function_index(ast: &ProgramAst) -> Result<HashMap<String, usize>> {
    let mut index = HashMap::new();
    for (position, function) in ast.functions.iter().enumerate() {
        if index.insert(function.name.clone(), position).is_some() {
            bail!("error[E0901]: duplicate function name '{}'", function.name);
        }
    }
    Ok(index)
}

fn param_range_text(info: &ParamInfo) -> String {
    match (info.min, info.max) {
        (Some(min), Some(max)) => format!(" in range({min}, {max})"),
        (Some(min), None) => format!(" >= {min}"),
        (None, Some(max)) => format!(" <= {max}"),
        (None, None) => String::new(),
    }
}

fn check_param_range(info: &ParamInfo, what: &str, value: f32) -> Result<()> {
    if !value.is_finite() {
        bail!(
            "error[E0402]: {what} for param '{}' must be finite, got {value}",
            info.name
        );
    }
    if info.min.is_some_and(|min| value < min) || info.max.is_some_and(|max| value > max) {
        bail!(
            "error[E0402]: {what} {value} for param '{}' is outside declared range{}",
            info.name,
            param_range_text(info)
        );
    }
    Ok(())
}

/// Validate parameter declarations and overrides once per compile
/// (V3 PR5): duplicate names, unknown declared types, inverted or
/// non-finite ranges, literal defaults outside their range, and
/// overrides that are unknown, wrongly typed, non-finite or out
/// of range all fail with clear errors before any layer compiles.
/// Resolve a written type name against the struct table:
/// builtin types, struct names, `[elem; n]` fixed arrays
/// (length 1..=64, element never an array).
fn resolve_type_name(structs: &[StructDef], name: &str) -> std::result::Result<Type, String> {
    if let Some(inner) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let Some((elem_name, count)) = inner.rsplit_once(';') else {
            return Err(format!("malformed array type '{name}' (write [color; 4])"));
        };
        let len: u16 = count
            .trim()
            .parse()
            .map_err(|_| format!("malformed array length in '{name}'"))?;
        if !(1..=64).contains(&len) {
            return Err(format!(
                "array length {len} out of range (1..=64) in '{name}'"
            ));
        }
        let elem = resolve_type_name(structs, elem_name.trim())?;
        let Some(code) = elem.code() else {
            return Err(format!("nested arrays are not supported: '{name}'"));
        };
        return Ok(Type::Array(code, len));
    }
    if let Some(ty) = Type::from_name(name) {
        return Ok(ty);
    }
    if let Some(index) = structs.iter().position(|def| def.name == name) {
        return Ok(Type::Struct(index as u16));
    }
    Err(format!(
        "unknown type '{name}' (float, int, bool, vec2, vec3, vec4, color, mat3, mat4, a struct name, or [elem; n])"
    ))
}

/// Struct table validation (V3 P2): unique names/fields, field
/// count cap, resolvable field types, no recursion, flattened
/// width cap. Runs before any layer compiles.
fn validate_structs(ast: &ProgramAst) -> Result<()> {
    if ast.structs.len() > 256 {
        bail!("error[E0402]: too many struct declarations (max 256)");
    }
    let mut names = HashSet::new();
    for def in &ast.structs {
        if !names.insert(def.name.clone()) {
            bail!("error[E0901]: duplicate struct name '{}'", def.name);
        }
        if def.fields.is_empty() || def.fields.len() > 16 {
            bail!(
                "error[E0402]: struct '{}' has {} fields (1..=16)",
                def.name,
                def.fields.len()
            );
        }
        let mut fields = HashSet::new();
        for (field, ty) in &def.fields {
            if !fields.insert(field.clone()) {
                bail!(
                    "error[E0901]: duplicate field '{field}' in struct '{}'",
                    def.name
                );
            }
            resolve_type_name(&ast.structs, ty).map_err(|message| {
                anyhow::anyhow!(
                    "error[E0402]: struct '{}' field '{field}': {message}",
                    def.name
                )
            })?;
        }
    }
    for (index, def) in ast.structs.iter().enumerate() {
        fn visit(
            structs: &[StructDef],
            index: usize,
            stack: &mut Vec<usize>,
        ) -> std::result::Result<(), String> {
            if stack.contains(&index) {
                return Err(structs[index].name.clone());
            }
            stack.push(index);
            for (_, ty) in &structs[index].fields {
                match resolve_type_name(structs, ty) {
                    Ok(Type::Struct(next)) => visit(structs, next as usize, stack)?,
                    Ok(Type::Array(code, _)) => {
                        if let Some(Type::Struct(next)) = Type::from_code(code) {
                            visit(structs, next as usize, stack)?;
                        }
                    }
                    _ => {}
                }
            }
            stack.pop();
            Ok(())
        }
        if let Err(cycle) = visit(&ast.structs, index, &mut Vec::new()) {
            bail!(
                "error[E0402]: struct '{}' is recursive (through '{cycle}'); structs must have a fixed size",
                def.name
            );
        }
        let width = Type::Struct(index as u16).width(&ast.structs);
        if width > 64 {
            bail!(
                "error[E0402]: struct '{}' flattens to {width} registers (max 64)",
                def.name
            );
        }
    }
    Ok(())
}

fn validate_params(
    ast: &ProgramAst,
    overrides: &HashMap<String, String>,
) -> Result<HashMap<String, ParamOverride>> {
    let mut seen = HashSet::new();
    for (info, default) in &ast.params {
        if !seen.insert(info.name.clone()) {
            bail!("error[E0901]: duplicate param name '{}'", info.name);
        }
        let Some(declared) = Type::from_name(&info.ty) else {
            if info.ty.starts_with('[') || ast.structs.iter().any(|def| def.name == info.ty) {
                bail!(
                    "error[E0402]: param '{}' of aggregate type {} is not supported (params are float, int, vec2, vec3, vec4, color or bool)",
                    info.name,
                    info.ty
                );
            }
            bail!(
                "error[E0402]: param '{}' has unknown type '{}' (expected float, int, vec2, vec3, vec4, color or bool)",
                info.name,
                info.ty
            );
        };
        if let (Some(min), Some(max)) = (info.min, info.max)
            && (!min.is_finite() || !max.is_finite() || min > max)
        {
            bail!(
                "error[E0402]: param '{}' has invalid range({min}, {max})",
                info.name
            );
        }
        if matches!(declared, Type::Mat3 | Type::Mat4) {
            bail!(
                "error[E0402]: param '{}' of type {} is not supported                  (matrix params cannot be overridden; use vec params)",
                info.name,
                info.ty
            );
        }
        if (info.min.is_some() || info.max.is_some())
            && !matches!(declared, Type::Float | Type::Int)
        {
            bail!(
                "error[E0402]: param '{}' of type {} cannot declare a range (ranges are for float/int params)",
                info.name,
                info.ty
            );
        }
        // Literal defaults are checked here; expression defaults
        // are type-checked when the prelude compiles them.
        let literal_number = match &default.kind {
            ExprKind::Float(value) => Some(*value as f32),
            ExprKind::Int(value) => Some(*value as f32),
            ExprKind::Unary("-", inner) => match &inner.kind {
                ExprKind::Float(value) => Some(-(*value as f32)),
                ExprKind::Int(value) => Some(-(*value as f32)),
                _ => None,
            },
            _ => None,
        };
        if let Some(value) = literal_number {
            if !matches!(declared, Type::Float | Type::Int) {
                bail!(
                    "error[E0402]: param '{}' declared {} but its default is a number",
                    info.name,
                    info.ty
                );
            }
            if info.ty == "int" && value.fract() != 0.0 {
                bail!(
                    "error[E0402]: param '{}' declared int but its default {value} is not an integer",
                    info.name
                );
            }
            check_param_range(info, "default", value)?;
        }
        match (&default.kind, declared) {
            (ExprKind::Color(_), ty) if ty != Type::Color => {
                bail!(
                    "error[E0402]: param '{}' declared {} but its default is a color",
                    info.name,
                    info.ty
                );
            }
            (ExprKind::Bool(_), ty) if !matches!(ty, Type::Bool | Type::Float | Type::Int) => {
                bail!(
                    "error[E0402]: param '{}' declared {} but its default is a bool",
                    info.name,
                    info.ty
                );
            }
            _ => {}
        }
    }
    let known: Vec<&str> = ast
        .params
        .iter()
        .map(|(info, _)| info.name.as_str())
        .collect();
    for name in overrides.keys() {
        if !known.contains(&name.as_str()) {
            bail!(
                "error[E0301]: unknown param override '{name}' (declared params: {})",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            );
        }
    }
    let mut validated = HashMap::new();
    for (info, _) in &ast.params {
        let Some(value) = overrides.get(&info.name) else {
            continue;
        };
        let declared = Type::from_name(&info.ty).expect("validated above");
        let parsed = match declared {
            Type::Mat3 | Type::Mat4 | Type::Struct(_) | Type::Array(_, _) => {
                bail!(
                    "error[E0402]: param '{}' of type {} cannot be overridden                      (matrix params are not supported; use vec params)",
                    info.name,
                    info.ty
                );
            }
            Type::Float | Type::Int => {
                let number: f32 = value.trim().parse().map_err(|_| {
                    anyhow::anyhow!(
                        "error[E0402]: invalid value '{value}' for param '{}': expected {} {}",
                        info.name,
                        info.ty,
                        param_range_text(info)
                    )
                })?;
                if info.ty == "int" && number.fract() != 0.0 {
                    bail!(
                        "error[E0402]: value '{value}' for param '{}' is not an integer",
                        info.name
                    );
                }
                check_param_range(info, "value", number)?;
                if declared == Type::Int {
                    ParamOverride::Int(number as i64)
                } else {
                    ParamOverride::Float(number)
                }
            }
            Type::Color => {
                let color = LinearRgb::from_hex(value.trim()).map_err(|_| {
                    anyhow::anyhow!(
                        "error[E0402]: invalid value '{value}' for param '{}': expected a hex color like #FF8800",
                        info.name
                    )
                })?;
                ParamOverride::Color([color.r, color.g, color.b])
            }
            Type::Vec2 | Type::Vec3 | Type::Vec4 => {
                let want = match declared {
                    Type::Vec2 => 2,
                    Type::Vec3 => 3,
                    _ => 4,
                };
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                if parts.len() != want {
                    bail!(
                        "error[E0402]: invalid value '{value}' for param '{}': expected {} comma-separated numbers",
                        info.name,
                        want
                    );
                }
                let mut numbers = [0.0f32; 4];
                for (index, part) in parts.iter().enumerate() {
                    let number: f32 = part.parse().map_err(|_| {
                        anyhow::anyhow!(
                            "error[E0402]: invalid component '{part}' in value '{value}' for param '{}'",
                            info.name
                        )
                    })?;
                    if !number.is_finite() {
                        bail!(
                            "error[E0402]: component '{part}' for param '{}' must be finite",
                            info.name
                        );
                    }
                    numbers[index] = number;
                }
                match declared {
                    Type::Vec2 => ParamOverride::Vec2([numbers[0], numbers[1]]),
                    Type::Vec3 => ParamOverride::Vec3([numbers[0], numbers[1], numbers[2]]),
                    _ => ParamOverride::Vec4(numbers),
                }
            }
            Type::Bool => match value.trim() {
                "true" => ParamOverride::Bool(true),
                "false" => ParamOverride::Bool(false),
                _ => bail!(
                    "error[E0402]: invalid value '{value}' for param '{}': expected true or false",
                    info.name
                ),
            },
        };
        validated.insert(info.name.clone(), parsed);
    }
    Ok(validated)
}

/// Compile consts and params into a layer/texture compiler as
/// prelude bindings. Default expressions are always compiled and
/// type-checked against the declared type, even when an override
/// replaces the value (the override binding wins).
fn compile_prelude(
    compiler: &mut Compiler,
    ast: &ProgramAst,
    overrides: &HashMap<String, ParamOverride>,
) -> Result<()> {
    for (name, expr, _, annotation) in &ast.consts {
        let (reg, ty) = compiler.compile_expr(expr)?;
        let ty = match annotation {
            Some(type_name) => {
                let declared = compiler.resolve_type(expr.span, type_name)?;
                compiler.check_assignable(expr.span, declared, ty, &format!("const '{name}'"))?;
                declared
            }
            None => ty,
        };
        compiler.declare_var(name.clone(), (reg, ty, false));
    }
    for (info, default) in &ast.params {
        let (default_reg, default_ty) = compiler.compile_expr(default)?;
        let declared = Type::from_name(&info.ty).expect("validated before prelude");
        // int defaults promote to float params; a float default
        // for an int param truncates (literal defaults were
        // already checked integral in validate_params).
        let (default_reg, default_ty) = if declared == Type::Int && default_ty == Type::Float {
            (compiler.trunc_reg(default_reg), Type::Int)
        } else if declared.accepts(default_ty) {
            (default_reg, declared)
        } else {
            bail!(
                "error[E0402]: param '{}' declared {} but its default has type {}",
                info.name,
                info.ty,
                default_ty.name()
            );
        };
        let (reg, ty) = match overrides.get(&info.name) {
            Some(override_value) => override_value.emit(compiler),
            None => (default_reg, default_ty),
        };
        compiler.declare_var(info.name.clone(), (reg, ty, false));
    }
    Ok(())
}

/// Sequence pattern: must contain `{frame}` or `{frame:0N}`
/// (zero-padded width N, 1..=10); no other braces.
pub fn validate_sequence_pattern(pattern: &str) -> Result<()> {
    let mut rest = pattern;
    let mut found = false;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            bail!("error[E0901]: unclosed '{{' in export_sequence pattern {pattern:?}");
        };
        let inner = &rest[open + 1..open + close];
        let valid = inner == "frame"
            || inner.strip_prefix("frame:0").is_some_and(|width| {
                !width.is_empty()
                    && width.bytes().all(|b| b.is_ascii_digit())
                    && width.parse::<usize>().is_ok_and(|w| (1..=10).contains(&w))
            });
        if !valid {
            bail!(
                "error[E0901]: unsupported placeholder '{{{inner}}}' in \
                 export_sequence pattern (use {{frame}} or {{frame:04}})"
            );
        }
        found = true;
        rest = &rest[open + close + 1..];
    }
    if rest.contains('}') {
        bail!("error[E0901]: unmatched '}}' in export_sequence pattern {pattern:?}");
    }
    if !found {
        bail!(
            "error[E0901]: export_sequence pattern {pattern:?} needs a \
             {{frame}} or {{frame:04}} placeholder"
        );
    }
    Ok(())
}

/// Expand a validated sequence pattern for one frame.
pub fn format_sequence_path(pattern: &str, frame: u32) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}').expect("validated pattern");
        let inner = &rest[open + 1..open + close];
        match inner.strip_prefix("frame:0") {
            Some(width) => {
                let width: usize = width.parse().expect("validated width");
                out.push_str(&format!("{frame:0width$}"));
            }
            None => out.push_str(&frame.to_string()),
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// Substitute a pass-template input target name into
/// `sample_target(input, ..)` calls (recursively).
fn substitute_target(stmts: &mut [Stmt], from: &str, to: &str) {
    fn expr(e: &mut Expr, from: &str, to: &str) {
        match &mut e.kind {
            ExprKind::Call(name, args) => {
                if (name == "sample_target" || name == "sample_target4")
                    && let Some((_, first)) = args.first_mut()
                    && let ExprKind::Ident(ident) = &mut first.kind
                    && ident == from
                {
                    *ident = to.to_string();
                }
                for (_, arg) in args {
                    expr(arg, from, to);
                }
            }
            ExprKind::Unary(_, inner) | ExprKind::Member(inner, _) => expr(inner, from, to),
            ExprKind::Binary(l, _, r) | ExprKind::Index(l, r) => {
                expr(l, from, to);
                expr(r, from, to);
            }
            ExprKind::ArrayLit(items) => {
                for item in items {
                    expr(item, from, to);
                }
            }
            ExprKind::StructLit(_, fields) => {
                for (_, value) in fields {
                    expr(value, from, to);
                }
            }
            _ => {}
        }
    }
    for stmt in stmts {
        match stmt {
            Stmt::Let(_, _, _, e, _)
            | Stmt::Assign(_, _, e, _)
            | Stmt::AssignColor(e)
            | Stmt::AssignAlpha(e)
            | Stmt::AssignOutput(_, e)
            | Stmt::Return(e) => expr(e, from, to),
            Stmt::AssignPath(_, path, _, e, _) => {
                for seg in path {
                    if let PathSeg::Index(index) = seg {
                        expr(index, from, to);
                    }
                }
                expr(e, from, to);
            }
            Stmt::If(cond, then, otherwise) => {
                expr(cond, from, to);
                substitute_target(then, from, to);
                substitute_target(otherwise, from, to);
            }
            Stmt::For(_, start, end, body, _) => {
                expr(start, from, to);
                expr(end, from, to);
                substitute_target(body, from, to);
            }
            Stmt::While(cond, _, body, _) => {
                expr(cond, from, to);
                substitute_target(body, from, to);
            }
            Stmt::Match(scrutinee, arms, default, _) => {
                expr(scrutinee, from, to);
                for (_, body) in arms {
                    substitute_target(body, from, to);
                }
                substitute_target(default, from, to);
            }
            Stmt::Emit(args, _) => {
                for arg in args {
                    expr(arg, from, to);
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }
}

/// Render-graph validation: declared targets unique and not
/// `screen`; every pass writes a declared target or `screen`;
/// dependencies, masks and sampled targets must be written by
/// an earlier pass (forward/cyclic references rejected);
/// normal layers may sample any pass-written target (they
/// composite after the graph); a graph needs a screen pass.
fn validate_render_graph(scene: &SceneAst, layers: &[Layer]) -> Result<()> {
    if scene.render_targets.len() > 32 {
        bail!("error[E0801]: too many render targets (max 32)");
    }
    let mut declared = HashSet::new();
    for target in &scene.render_targets {
        if target == "screen" {
            bail!("error[E0901]: 'screen' is reserved and cannot be declared");
        }
        if !declared.insert(target.clone()) {
            bail!("error[E0901]: duplicate render_target '{target}'");
        }
    }
    let sampled = |layer: &Layer| -> Vec<String> {
        layer
            .instrs
            .iter()
            .filter_map(|instr| match instr {
                Instr::SampleTarget(_, index, _, _) => {
                    scene.render_targets.get(*index as usize).cloned()
                }
                _ => None,
            })
            .collect()
    };
    let has_pass = layers.iter().any(|l| l.target.is_some());
    if !has_pass {
        if !scene.render_targets.is_empty() {
            bail!("error[E0901]: render_target declared but no pass writes it");
        }
        return Ok(());
    }
    if !layers.iter().any(|l| l.target.as_deref() == Some("screen")) {
        bail!("error[E0901]: render graph needs a pass writing `screen`");
    }
    let all_written: HashSet<&str> = layers
        .iter()
        .filter_map(|l| l.target.as_deref())
        .filter(|t| *t != "screen")
        .collect();
    let mut written: HashSet<String> = HashSet::new();
    for layer in layers {
        match &layer.target {
            None => {
                for name in sampled(layer) {
                    if !all_written.contains(name.as_str()) {
                        bail!(
                            "error[E0901]: layer '{}' samples render target                              '{name}' that no pass writes",
                            layer.name
                        );
                    }
                }
            }
            Some(target) => {
                if target != "screen" && !declared.contains(target) {
                    bail!(
                        "error[E0901]: pass '{}' writes undeclared render                          target '{target}'",
                        layer.name
                    );
                }
                for dep in layer.depends.iter().chain(layer.mask.iter()) {
                    if !written.contains(dep) {
                        bail!(
                            "error[E0901]: pass '{}' depends on '{dep}' which                              no earlier pass writes (dependency cycle or                              forward reference)",
                            layer.name
                        );
                    }
                }
                for name in sampled(layer) {
                    if !written.contains(&name) {
                        bail!(
                            "error[E0901]: pass '{}' samples '{name}' before                              an earlier pass writes it (dependency cycle or                              forward reference)",
                            layer.name
                        );
                    }
                }
                if target != "screen" {
                    written.insert(target.clone());
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn compile_ast(
    source: &str,
    ast: &ProgramAst,
    overrides: &HashMap<String, String>,
) -> Result<Program> {
    let scene = &ast.scene;
    if scene.width > 16384 || scene.height > 16384 {
        bail!(
            "error[E0801]: resolution {}x{} exceeds 16384 limit",
            scene.width,
            scene.height
        );
    }
    if scene.layers.len() > 64 {
        bail!("error[E0801]: too many layers (max 64)");
    }
    if scene.export_sequence.is_some() && scene.animation.is_none() {
        bail!(
            "error[E0901]: export_sequence needs an animation declaration \
             (animation {{ fps 30; frames 90; }})"
        );
    }
    if let Some(pattern) = &scene.export_sequence {
        validate_sequence_pattern(pattern)?;
    }
    let map = SourceMap::new(source);
    let function_index = build_function_index(ast)?;
    validate_structs(ast)?;
    let validated_overrides = validate_params(ast, overrides)?;
    let mut seen_layers = HashSet::new();
    for layer in &scene.layers {
        if !seen_layers.insert(layer.name.clone()) {
            bail!("error[E0901]: duplicate layer name '{}'", layer.name);
        }
    }
    if scene.textures.len() > 64 {
        bail!("error[E0801]: too many textures (max 64)");
    }
    let mut textures: Vec<TextureResource> = Vec::new();
    for decl in &scene.textures {
        if decl.procedural.is_some() {
            textures.push(generate_procedural_texture(decl)?);
        } else {
            textures.push(TextureResource {
                name: decl.name.clone(),
                path: decl.path.clone(),
                procedural: None,
                color_space: decl.color_space,
                filter: decl.filter,
                wrap: decl.wrap,
                width: 0,
                height: 0,
                pixels: Vec::new(),
            });
        }
    }
    if scene.fields.len() > 16 {
        bail!("error[E0801]: too many fields (max 16)");
    }
    let field_names: Vec<String> = scene.fields.iter().map(|f| f.name.clone()).collect();
    let mut layers = Vec::new();
    let mut debug_source_map: Vec<SourceMapEntry> = Vec::new();
    for (layer_index, layer_ast) in scene.layers.iter().enumerate() {
        let mut compiler = Compiler {
            source,
            map: map.clone(),
            instrs: Vec::new(),
            scopes: vec![HashMap::new()],
            next_reg: 0,
            functions: &ast.functions,
            structs: &ast.structs,
            function_index: &function_index,
            palettes: &scene.palettes,
            textures: &textures,
            targets: &scene.render_targets,
            field_names: &field_names,
            field_mode: false,
            call_stack: Vec::new(),
            loops: Vec::new(),
            return_slot: None,
            return_jumps: Vec::new(),
            texture_mode: false,
            source_map: Vec::new(),
            used_vars: HashSet::new(),
            declared: Vec::new(),
        };
        // Constants and params become prelude bindings in every layer.
        compile_prelude(&mut compiler, ast, &validated_overrides)?;
        compiler.compile_stmts(&layer_ast.statements)?;
        if !compiler
            .instrs
            .iter()
            .any(|i| matches!(i, Instr::StoreColor(_)))
        {
            bail!(
                "error[E0901]: layer '{}' never assigns `color`",
                layer_ast.name
            );
        }
        if compiler.instrs.len() > 100_000 {
            bail!(
                "error[E0801]: layer '{}' exceeds instruction limit",
                layer_ast.name
            );
        }
        debug_source_map.extend(compiler.source_map.iter().map(|&(instr, line, col)| {
            SourceMapEntry {
                layer: layer_index as u16,
                instr,
                line,
                col,
            }
        }));
        layers.push(Layer {
            name: layer_ast.name.clone(),
            blend: layer_ast.blend.clone(),
            opacity: layer_ast.opacity.clamp(0.0, 1.0),
            registers: compiler.next_reg,
            instrs: compiler.instrs,
            target: layer_ast.target.clone(),
            depends: layer_ast.depends.clone(),
            mask: layer_ast.mask.clone(),
        });
    }
    // Compile material texture blocks with the same prelude
    // (consts/params) and function/palette scope as layers.
    let mut scene3d = scene.scene3d.clone();
    if let Some(scene3d) = &mut scene3d {
        for material in &mut scene3d.materials {
            if material.texture_stmts.is_empty() {
                continue;
            }
            let mut compiler = Compiler {
                source,
                map: map.clone(),
                instrs: Vec::new(),
                scopes: vec![HashMap::new()],
                next_reg: 0,
                functions: &ast.functions,
                structs: &ast.structs,
                function_index: &function_index,
                palettes: &scene.palettes,
                textures: &textures,
                targets: &scene.render_targets,
                field_names: &field_names,
                field_mode: false,
                call_stack: Vec::new(),
                loops: Vec::new(),
                return_slot: None,
                return_jumps: Vec::new(),
                texture_mode: true,
                source_map: Vec::new(),
                used_vars: HashSet::new(),
                declared: Vec::new(),
            };
            compile_prelude(&mut compiler, ast, &validated_overrides)?;
            compiler.compile_stmts(&material.texture_stmts)?;
            let has_output = compiler
                .instrs
                .iter()
                .any(|i| matches!(i, Instr::StoreColor(_) | Instr::StoreOutput(..)));
            if !has_output {
                bail!(
                    "error[E0901]: texture of material '{}' never assigns \
                     albedo, height, roughness or metallic",
                    material.name
                );
            }
            if compiler.instrs.len() > 100_000 {
                bail!(
                    "error[E0801]: texture of material '{}' exceeds \
                     instruction limit",
                    material.name
                );
            }
            let has_height = compiler
                .instrs
                .iter()
                .any(|i| matches!(i, Instr::StoreOutput(0, _)));
            let has_albedo = compiler
                .instrs
                .iter()
                .any(|i| matches!(i, Instr::StoreColor(_)));
            material.texture = Some(TextureProgram {
                registers: compiler.next_reg,
                instrs: compiler.instrs,
                has_height,
                has_albedo,
            });
        }
    }
    validate_render_graph(scene, &layers)?;
    // Compile field splat blocks with the same prelude
    // (consts/params) and function/palette scope as layers.
    let mut fields = Vec::new();
    for field_ast in &scene.fields {
        let mut compiler = Compiler {
            source,
            map: map.clone(),
            instrs: Vec::new(),
            scopes: vec![HashMap::new()],
            next_reg: 0,
            functions: &ast.functions,
            structs: &ast.structs,
            function_index: &function_index,
            palettes: &scene.palettes,
            textures: &textures,
            targets: &scene.render_targets,
            field_names: &field_names,
            field_mode: true,
            call_stack: Vec::new(),
            loops: Vec::new(),
            return_slot: None,
            return_jumps: Vec::new(),
            texture_mode: false,
            source_map: Vec::new(),
            used_vars: HashSet::new(),
            declared: Vec::new(),
        };
        compile_prelude(&mut compiler, ast, &validated_overrides)?;
        compiler.compile_stmts(&field_ast.statements)?;
        if !compiler
            .instrs
            .iter()
            .any(|i| matches!(i, Instr::Splat(..)))
        {
            bail!(
                "error[E0901]: field '{}' never emits a splat",
                field_ast.name
            );
        }
        if compiler.instrs.len() > 100_000 {
            bail!(
                "error[E0801]: field '{}' exceeds instruction limit",
                field_ast.name
            );
        }
        fields.push(FieldSpec {
            name: field_ast.name.clone(),
            width: field_ast.width,
            height: field_ast.height,
            registers: compiler.next_reg,
            instrs: compiler.instrs,
        });
    }
    Ok(Program {
        name: scene.name.clone(),
        width: scene.width,
        height: scene.height,
        seed: scene.seed,
        export: scene.export.clone(),
        background: scene.background,
        layers,
        palettes: scene.palettes.clone(),
        params: ast.params.iter().map(|(info, _)| info.clone()).collect(),
        effects: scene.effects.clone(),
        metadata: scene.metadata.clone(),
        particles: scene.particles.clone(),
        simulation: scene.simulation.clone(),
        fields,
        particle_seed: crate::noise::derive_seed(scene.seed, "particle"),
        animation: scene.animation,
        export_sequence: scene.export_sequence.clone(),
        scene3d,
        textures,
        render_targets: scene.render_targets.clone(),
        debug: DebugInfo {
            modules: ast.imports.iter().map(|i| i.display_path()).collect(),
            functions: ast
                .functions
                .iter()
                .map(|f| (f.name.clone(), String::new()))
                .collect(),
            source_map: debug_source_map,
        },
    })
}

pub fn print_ir(program: &Program) -> String {
    let mut out = format!(
        "scene {:?} {}x{} seed {} ({} layers)\n",
        program.name,
        program.width,
        program.height,
        program.seed,
        program.layers.len()
    );
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            out.push_str(&format!(
                "material {} metallic={} roughness={} ior={} transmission={} texture={}\n",
                material.name,
                material.metallic,
                material.roughness,
                material.ior,
                material.transmission,
                material
                    .texture
                    .as_ref()
                    .map_or("none".to_string(), |t| format!(
                        "{} instrs, {} registers, height={}",
                        t.instrs.len(),
                        t.registers,
                        t.has_height
                    ))
            ));
        }
    }
    let hir = crate::compiler::hir::lower(program);
    out.push_str(&format!("{}\n", hir.summary()));
    out.push_str(&format!(
        "{}\n",
        crate::compiler::hir::verify(program).summary()
    ));
    for field in &program.fields {
        out.push_str(&format!(
            "field {} {}x{} registers={}\n",
            field.name, field.width, field.height, field.registers
        ));
        for (i, instr) in field.instrs.iter().enumerate() {
            out.push_str(&format!("{i:>4}  {instr:?}\n"));
        }
    }
    for layer in &program.layers {
        out.push_str(&format!(
            "layer {} blend={} opacity={} registers={}\n",
            layer.name, layer.blend, layer.opacity, layer.registers
        ));
        for (i, instr) in layer.instrs.iter().enumerate() {
            out.push_str(&format!("{i:>4}  {instr:?}\n"));
        }
    }
    out
}

pub fn lint(source: &str) -> Result<Vec<String>> {
    let ast = parse(source)?;
    let map = SourceMap::new(source);
    let function_index = build_function_index(&ast)?;
    validate_structs(&ast)?;
    validate_params(&ast, &HashMap::new())?;
    let textures: Vec<TextureResource> = ast
        .scene
        .textures
        .iter()
        .map(|decl| TextureResource {
            name: decl.name.clone(),
            ..Default::default()
        })
        .collect();
    let field_names: Vec<String> = ast.scene.fields.iter().map(|f| f.name.clone()).collect();
    let mut warnings = Vec::new();
    for layer in &ast.scene.layers {
        let mut compiler = Compiler {
            source,
            map: map.clone(),
            instrs: Vec::new(),
            scopes: vec![HashMap::new()],
            next_reg: 0,
            functions: &ast.functions,
            structs: &ast.structs,
            function_index: &function_index,
            palettes: &ast.scene.palettes,
            textures: &textures,
            targets: &ast.scene.render_targets,
            field_names: &field_names,
            field_mode: false,
            call_stack: Vec::new(),
            loops: Vec::new(),
            return_slot: None,
            return_jumps: Vec::new(),
            texture_mode: false,
            source_map: Vec::new(),
            used_vars: HashSet::new(),
            declared: Vec::new(),
        };
        compile_prelude(&mut compiler, &ast, &HashMap::new())?;
        compiler.compile_stmts(&layer.statements)?;
        for (name, span) in &compiler.declared {
            if !compiler.used_vars.contains(name) {
                let (line, col) = map.line_col(source, span.start);
                warnings.push(format!(
                    "warning: unused variable '{name}' in layer '{}' at {line}:{col}",
                    layer.name
                ));
            }
        }
    }
    Ok(warnings)
}

// ---------------------------------------------------------------------------
// Optimizer (V3 PR4): CFG-based passes over register IR.
//
// Level semantics (distinct, documented, tested):
// - O0: identity; validation only (pass verifier still runs).
// - O1: local copy propagation, constant folding (scalar + vector
//   constants), typed algebraic simplification (only identities
//   exact for every f32 incl. NaN/inf/-0: x*1, x/1, x-0, x*-1,
//   and(x,0), or(x,nonzero); no reassociation, no approximate
//   math), and branch simplification when the condition is a
//   block-local constant. Dead code is kept.
// - O2: O1 plus sparse conditional constant propagation (SCCP)
//   over the CFG with executable-edge tracking, unreachable-block
//   elimination, block-local CSE, and branch-aware dead-code
//   elimination (CFG liveness). Material texture programs are
//   optimized too.
// - O3: O2 plus small constant-trip-count loop unrolling
//   (<=8 trips, <=64 body instructions, no escaping jumps, loop
//   counter not written by the body) and register compaction
//   (dense renumbering from liveness of the final program).
//
// Every pass is verified with the bytecode verifier
// (`verify_instrs`); a pass that would produce invalid IR is
// rolled back instead of miscompiling. `optimize-report` exposes
// per-pass before/after/changed counts.
// ---------------------------------------------------------------------------

/// Per-pass optimizer statistics for `prismforge optimize-report`.
#[derive(Clone, Debug)]
pub struct PassStats {
    pub name: String,
    pub before: usize,
    pub after: usize,
    /// Instructions rewritten or removed by this pass.
    pub changed: usize,
}

/// Whole-program optimizer report (layers + texture programs).
#[derive(Clone, Debug)]
pub struct OptimizeReport {
    pub level: u8,
    pub before: usize,
    pub after: usize,
    pub passes: Vec<PassStats>,
    /// Typed HIR/CFG summary + verifier verdict (V3 P1 slice 3).
    pub hir_summary: String,
    pub hir_verify: String,
}

impl OptimizeReport {
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "optimize-report -O{}: {} -> {} instructions\n",
            self.level, self.before, self.after
        );
        for pass in &self.passes {
            out.push_str(&format!(
                "  {:<28} {} -> {} ({} changed)\n",
                pass.name, pass.before, pass.after, pass.changed
            ));
        }
        out.push_str(&format!("  {}\n  {}\n", self.hir_summary, self.hir_verify));
        out
    }
}

fn instr_dest(instr: Instr) -> Option<u16> {
    match instr {
        Instr::ConstFloat(r, _)
        | Instr::ConstColor(r, _)
        | Instr::LoadUv(r)
        | Instr::LoadCenteredUv(r)
        | Instr::LoadSeed(r)
        | Instr::LoadSurfacePos(r)
        | Instr::LoadSurfaceNormal(r)
        | Instr::LoadTime(r, _)
        | Instr::Move(r, _)
        | Instr::Neg(r, _)
        | Instr::Not(r, _)
        | Instr::Add(r, _, _)
        | Instr::Sub(r, _, _)
        | Instr::Mul(r, _, _)
        | Instr::Div(r, _, _)
        | Instr::Mod(r, _, _)
        | Instr::Cmp(r, _, _, _)
        | Instr::And(r, _, _)
        | Instr::Or(r, _, _)
        | Instr::Member(r, _, _)
        | Instr::CallBuiltin(r, _, _, _)
        | Instr::PaletteSample(r, _, _)
        | Instr::SampleField(r, _)
        | Instr::SampleTexture(r, ..)
        | Instr::SampleNamedField(r, ..)
        | Instr::SampleTarget(r, ..) => Some(r),
        Instr::Jump(_)
        | Instr::JumpIfFalse(..)
        | Instr::StoreColor(_)
        | Instr::StoreAlpha(_)
        | Instr::Splat(..)
        | Instr::StoreOutput(..) => None,
    }
}

fn instr_sources(instr: Instr) -> Vec<u16> {
    match instr {
        Instr::ConstFloat(..)
        | Instr::ConstColor(..)
        | Instr::LoadUv(_)
        | Instr::LoadCenteredUv(_)
        | Instr::LoadSeed(_)
        | Instr::LoadSurfacePos(_)
        | Instr::LoadSurfaceNormal(_)
        | Instr::LoadTime(..)
        | Instr::Jump(_) => Vec::new(),
        Instr::Move(_, a)
        | Instr::Neg(_, a)
        | Instr::Not(_, a)
        | Instr::Member(_, a, _)
        | Instr::PaletteSample(_, _, a)
        | Instr::SampleField(_, a)
        | Instr::SampleTexture(_, _, a, _)
        | Instr::SampleNamedField(_, _, a)
        | Instr::SampleTarget(_, _, a, _)
        | Instr::JumpIfFalse(a, _)
        | Instr::StoreColor(a)
        | Instr::StoreAlpha(a)
        | Instr::StoreOutput(_, a) => vec![a],
        Instr::Splat(a, b, c) => vec![a, b, c],
        Instr::Add(_, a, b)
        | Instr::Sub(_, a, b)
        | Instr::Mul(_, a, b)
        | Instr::Div(_, a, b)
        | Instr::Mod(_, a, b)
        | Instr::And(_, a, b)
        | Instr::Or(_, a, b)
        | Instr::Cmp(_, _, a, b) => vec![a, b],
        Instr::CallBuiltin(_, _, args, argc) => args[..argc.min(4) as usize].to_vec(),
    }
}

fn rewrite_sources(instr: &mut Instr, map: &dyn Fn(u16) -> u16) {
    match instr {
        Instr::Move(_, a)
        | Instr::Neg(_, a)
        | Instr::Not(_, a)
        | Instr::Member(_, a, _)
        | Instr::PaletteSample(_, _, a)
        | Instr::SampleField(_, a)
        | Instr::SampleTexture(_, _, a, _)
        | Instr::SampleNamedField(_, _, a)
        | Instr::SampleTarget(_, _, a, _)
        | Instr::JumpIfFalse(a, _)
        | Instr::StoreColor(a)
        | Instr::StoreAlpha(a)
        | Instr::StoreOutput(_, a) => *a = map(*a),
        Instr::Splat(a, b, c) => {
            *a = map(*a);
            *b = map(*b);
            *c = map(*c);
        }
        Instr::Add(_, a, b)
        | Instr::Sub(_, a, b)
        | Instr::Mul(_, a, b)
        | Instr::Div(_, a, b)
        | Instr::Mod(_, a, b)
        | Instr::And(_, a, b)
        | Instr::Or(_, a, b)
        | Instr::Cmp(_, _, a, b) => {
            *a = map(*a);
            *b = map(*b);
        }
        Instr::CallBuiltin(_, _, args, argc) => {
            for arg in &mut args[..(*argc).min(4) as usize] {
                *arg = map(*arg);
            }
        }
        _ => {}
    }
}

fn rewrite_dest(instr: &mut Instr, map: &dyn Fn(u16) -> u16) {
    match instr {
        Instr::ConstFloat(r, _)
        | Instr::ConstColor(r, _)
        | Instr::LoadUv(r)
        | Instr::LoadCenteredUv(r)
        | Instr::LoadSeed(r)
        | Instr::LoadSurfacePos(r)
        | Instr::LoadSurfaceNormal(r)
        | Instr::LoadTime(r, _)
        | Instr::Move(r, _)
        | Instr::Neg(r, _)
        | Instr::Not(r, _)
        | Instr::Add(r, _, _)
        | Instr::Sub(r, _, _)
        | Instr::Mul(r, _, _)
        | Instr::Div(r, _, _)
        | Instr::Mod(r, _, _)
        | Instr::Cmp(r, _, _, _)
        | Instr::And(r, _, _)
        | Instr::Or(r, _, _)
        | Instr::Member(r, _, _)
        | Instr::CallBuiltin(r, _, _, _)
        | Instr::PaletteSample(r, _, _)
        | Instr::SampleField(r, _) => *r = map(*r),
        Instr::SampleTexture(r, ..)
        | Instr::SampleNamedField(r, ..)
        | Instr::SampleTarget(r, ..) => *r = map(*r),
        _ => {}
    }
}

fn is_side_effect(instr: Instr) -> bool {
    matches!(
        instr,
        Instr::Jump(_)
            | Instr::JumpIfFalse(..)
            | Instr::StoreColor(_)
            | Instr::StoreAlpha(_)
            | Instr::Splat(..)
            | Instr::StoreOutput(..)
    )
}

/// Basic blocks over the instruction stream.
struct CfgBlock {
    start: usize,
    end: usize,
    succs: Vec<usize>,
}

fn build_cfg(instrs: &[Instr]) -> (Vec<CfgBlock>, Vec<usize>) {
    let mut leaders = std::collections::BTreeSet::from([0usize]);
    for (pc, instr) in instrs.iter().enumerate() {
        match *instr {
            Instr::Jump(target) => {
                if (target as usize) < instrs.len() {
                    leaders.insert(target as usize);
                }
                if pc + 1 < instrs.len() {
                    leaders.insert(pc + 1);
                }
            }
            Instr::JumpIfFalse(_, target) => {
                if (target as usize) < instrs.len() {
                    leaders.insert(target as usize);
                }
                if pc + 1 < instrs.len() {
                    leaders.insert(pc + 1);
                }
            }
            _ => {}
        }
    }
    let starts: Vec<usize> = leaders.into_iter().filter(|s| *s < instrs.len()).collect();
    let mut block_of_pc = vec![0usize; instrs.len()];
    let mut blocks: Vec<CfgBlock> = Vec::new();
    for (index, start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(instrs.len());
        for slot in &mut block_of_pc[*start..end] {
            *slot = index;
        }
        blocks.push(CfgBlock {
            start: *start,
            end,
            succs: Vec::new(),
        });
    }
    for block in blocks.iter_mut() {
        let (start, end) = (block.start, block.end);
        let mut succs = Vec::new();
        if end > start {
            match instrs[end - 1] {
                Instr::Jump(target) => {
                    if (target as usize) < instrs.len() {
                        succs.push(block_of_pc[target as usize]);
                    }
                }
                Instr::JumpIfFalse(_, target) => {
                    if (target as usize) < instrs.len() {
                        succs.push(block_of_pc[target as usize]);
                    }
                    if end < instrs.len() {
                        succs.push(block_of_pc[end]);
                    }
                }
                _ => {
                    if end < instrs.len() {
                        succs.push(block_of_pc[end]);
                    }
                }
            }
        }
        succs.sort_unstable();
        succs.dedup();
        block.succs = succs;
    }
    (blocks, block_of_pc)
}

/// Remove instructions where `keep` is false, remapping jump
/// targets to the next kept instruction (or the new end).
fn compact_instrs(instrs: &[Instr], keep: &[bool]) -> Vec<Instr> {
    let mut new_pc = vec![usize::MAX; instrs.len() + 1];
    let mut next = 0usize;
    for (pc, kept) in keep.iter().enumerate() {
        if *kept {
            new_pc[pc] = next;
            next += 1;
        }
    }
    new_pc[instrs.len()] = next;
    // A jump to a removed instruction lands on the next kept one.
    let mut following = next;
    for (pc, kept) in keep.iter().enumerate().rev() {
        if *kept {
            following = new_pc[pc];
        } else {
            new_pc[pc] = following;
        }
    }
    let mut out = Vec::with_capacity(next);
    for (pc, instr) in instrs.iter().enumerate() {
        if !keep[pc] {
            continue;
        }
        let mut instr = *instr;
        match &mut instr {
            Instr::Jump(target) => {
                *target = new_pc[(*target as usize).min(instrs.len())] as u32;
            }
            Instr::JumpIfFalse(_, target) => {
                *target = new_pc[(*target as usize).min(instrs.len())] as u32;
            }
            _ => {}
        }
        out.push(instr);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum ConstVal {
    Scalar(f32),
    Vec([f32; 4]),
}

impl ConstVal {
    fn lanes(self) -> [f32; 4] {
        match self {
            ConstVal::Scalar(v) => [v; 4],
            ConstVal::Vec(v) => v,
        }
    }
    fn from_lanes(lanes: [f32; 4]) -> Option<ConstVal> {
        if !lanes.iter().all(|v| v.is_finite()) {
            return None;
        }
        if lanes.iter().all(|v| *v == lanes[0]) {
            Some(ConstVal::Scalar(lanes[0]))
        } else {
            Some(ConstVal::Vec(lanes))
        }
    }
    fn scalar(self) -> f32 {
        self.lanes()[0]
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Lattice {
    Undef,
    Const(ConstVal),
    Over,
}

fn lattice_meet(a: Lattice, b: Lattice) -> Lattice {
    match (a, b) {
        (Lattice::Undef, other) | (other, Lattice::Undef) => other,
        (Lattice::Over, _) | (_, Lattice::Over) => Lattice::Over,
        (Lattice::Const(x), Lattice::Const(y)) => {
            if x == y {
                Lattice::Const(x)
            } else {
                Lattice::Over
            }
        }
    }
}

/// Evaluate a pure instruction under constant inputs. `None` means
/// not constant-foldable here (side effects, input-dependent
/// loads, non-finite results, and builtin calls other than the
/// pure constructors/identity, which stay host calls so random /
/// noise semantics are never folded).
fn eval_const(instr: Instr, state: &[Lattice], seed: u64) -> Option<Lattice> {
    let get = |reg: u16| -> Option<ConstVal> {
        match state.get(reg as usize) {
            Some(Lattice::Const(value)) => Some(*value),
            _ => None,
        }
    };
    let undef_input = instr_sources(instr)
        .iter()
        .any(|reg| matches!(state.get(*reg as usize), Some(Lattice::Undef) | None));
    let value: Option<ConstVal> = match instr {
        Instr::ConstFloat(_, v) => ConstVal::from_lanes([v; 4]),
        Instr::ConstColor(_, c) => ConstVal::from_lanes([c[0], c[1], c[2], 1.0]),
        Instr::LoadSeed(_) => ConstVal::from_lanes([seed as f32; 4]),
        Instr::Move(_, a) => get(a),
        Instr::Neg(_, a) => get(a).and_then(|v| {
            let l = v.lanes();
            ConstVal::from_lanes([-l[0], -l[1], -l[2], -l[3]])
        }),
        Instr::Not(_, a) => get(a)
            .and_then(|v| ConstVal::from_lanes([if v.scalar() == 0.0 { 1.0 } else { 0.0 }; 4])),
        Instr::Member(_, a, index) => {
            get(a).and_then(|v| ConstVal::from_lanes([v.lanes()[index.min(3) as usize]; 4]))
        }
        Instr::Add(_, a, b)
        | Instr::Sub(_, a, b)
        | Instr::Mul(_, a, b)
        | Instr::Div(_, a, b)
        | Instr::Mod(_, a, b) => match (get(a), get(b)) {
            (Some(x), Some(y)) => {
                let (x, y) = (x.lanes(), y.lanes());
                let mut lanes = [0.0f32; 4];
                for lane in 0..4 {
                    lanes[lane] = match instr {
                        Instr::Add(..) => x[lane] + y[lane],
                        Instr::Sub(..) => x[lane] - y[lane],
                        Instr::Mul(..) => x[lane] * y[lane],
                        Instr::Div(..) => x[lane] / y[lane],
                        _ => x[lane].rem_euclid(y[lane]),
                    };
                }
                ConstVal::from_lanes(lanes)
            }
            _ => None,
        },
        Instr::Cmp(_, code, a, b) => match (get(a), get(b)) {
            (Some(x), Some(y)) => {
                let (x, y) = (x.scalar(), y.scalar());
                let result = match code {
                    0 => x < y,
                    1 => x > y,
                    2 => x <= y,
                    3 => x >= y,
                    4 => x == y,
                    _ => x != y,
                };
                ConstVal::from_lanes([if result { 1.0 } else { 0.0 }; 4])
            }
            _ => None,
        },
        Instr::And(_, a, b) | Instr::Or(_, a, b) => match (get(a), get(b)) {
            (Some(x), Some(y)) => {
                let result = if matches!(instr, Instr::And(..)) {
                    x.scalar() != 0.0 && y.scalar() != 0.0
                } else {
                    x.scalar() != 0.0 || y.scalar() != 0.0
                };
                ConstVal::from_lanes([if result { 1.0 } else { 0.0 }; 4])
            }
            _ => None,
        },
        Instr::CallBuiltin(_, builtin, args, argc) => {
            // Pure constructors / identity only (ids: vec2=9,
            // vec3=25, rgb=23, float=48).
            let arg = |index: usize| get(args[index]).map(|v| v.scalar());
            match builtin {
                48 => arg(0).and_then(|v| ConstVal::from_lanes([v; 4])),
                9 => match (arg(0), if argc <= 1 { arg(0) } else { arg(1) }) {
                    (Some(x), Some(y)) => ConstVal::from_lanes([x, y, 0.0, 0.0]),
                    _ => None,
                },
                25 => {
                    if argc <= 1 {
                        arg(0).and_then(|v| ConstVal::from_lanes([v, v, v, 0.0]))
                    } else {
                        match (arg(0), arg(1), arg(2)) {
                            (Some(x), Some(y), Some(z)) => ConstVal::from_lanes([x, y, z, 0.0]),
                            _ => None,
                        }
                    }
                }
                23 => match (arg(0), arg(1), arg(2)) {
                    (Some(r), Some(g), Some(b)) => ConstVal::from_lanes([r, g, b, 1.0]),
                    _ => None,
                },
                53 => match (arg(0), arg(1), arg(2), arg(3)) {
                    (Some(x), Some(y), Some(z), Some(w)) => ConstVal::from_lanes([x, y, z, w]),
                    _ => None,
                },
                54 | 55 => arg(0).and_then(|v| ConstVal::from_lanes([v.trunc(); 4])),
                _ => None,
            }
        }
        _ => None,
    };
    match value {
        Some(value) => Some(Lattice::Const(value)),
        None => {
            if instr_dest(instr).is_none() {
                None
            } else if undef_input
                && !matches!(
                    instr,
                    Instr::LoadUv(_)
                        | Instr::LoadCenteredUv(_)
                        | Instr::LoadSurfacePos(_)
                        | Instr::LoadSurfaceNormal(_)
                        | Instr::LoadTime(..)
                        | Instr::PaletteSample(..)
                        | Instr::SampleField(..)
                        | Instr::SampleTexture(..)
                        | Instr::SampleNamedField(..)
                        | Instr::SampleTarget(..)
                )
            {
                Some(Lattice::Undef)
            } else {
                Some(Lattice::Over)
            }
        }
    }
}

/// Replace a pure instruction with a constant load when its value
/// is a representable constant. Returns true when rewritten.
fn fold_to_const(instr: &mut Instr, value: ConstVal) -> bool {
    let Some(dest) = instr_dest(*instr) else {
        return false;
    };
    if is_side_effect(*instr) {
        return false;
    }
    let replacement = match value {
        ConstVal::Scalar(v) => Instr::ConstFloat(dest, v),
        ConstVal::Vec(lanes) if lanes[3] == 1.0 => {
            Instr::ConstColor(dest, [lanes[0], lanes[1], lanes[2]])
        }
        ConstVal::Vec(_) => return false,
    };
    if format!("{:?}", *instr) == format!("{:?}", replacement) {
        return false;
    }
    *instr = replacement;
    true
}

fn leaders_of(instrs: &[Instr]) -> HashSet<usize> {
    let (blocks, _) = build_cfg(instrs);
    blocks.iter().map(|block| block.start).collect()
}

/// O1: block-local copy propagation.
fn pass_copy_prop(instrs: &mut [Instr]) -> usize {
    let leaders = leaders_of(instrs);
    let mut copies: HashMap<u16, u16> = HashMap::new();
    let mut changed = 0usize;
    for (pc, instr) in instrs.iter_mut().enumerate() {
        if leaders.contains(&pc) {
            copies.clear();
        }
        let resolve = |copies: &HashMap<u16, u16>, mut reg: u16| -> u16 {
            let mut seen = HashSet::new();
            while let Some(next) = copies.get(&reg) {
                if !seen.insert(reg) {
                    break;
                }
                reg = *next;
            }
            reg
        };
        let before = format!("{:?}", instr);
        let snapshot = copies.clone();
        rewrite_sources(instr, &|reg| resolve(&snapshot, reg));
        if format!("{:?}", instr) != before {
            changed += 1;
        }
        if let Some(dest) = instr_dest(*instr) {
            copies.retain(|key, value| *key != dest && *value != dest);
            if let Instr::Move(out, src) = *instr
                && out != src
            {
                copies.insert(out, src);
            }
        }
    }
    changed
}

/// O1: block-local constant folding + typed algebraic
/// simplification (exact identities only).
fn pass_const_fold(instrs: &mut [Instr], registers: u16, seed: u64) -> usize {
    let leaders = leaders_of(instrs);
    let mut state = vec![Lattice::Over; registers.max(1) as usize];
    let mut changed = 0usize;
    for (pc, instr) in instrs.iter_mut().enumerate() {
        if leaders.contains(&pc) {
            state.iter_mut().for_each(|slot| *slot = Lattice::Over);
        }
        let _ = pc;
        // Algebraic identities with one block-local constant.
        let algebraic = match *instr {
            Instr::Mul(out, a, b) | Instr::Div(out, a, b) => {
                // Scalar constants only: a vector constant whose
                // lane 0 is 1.0 is not a multiplicative identity.
                let const_of = |reg: u16| match state.get(reg as usize) {
                    Some(Lattice::Const(ConstVal::Scalar(value))) => Some(*value),
                    _ => None,
                };
                if const_of(b) == Some(1.0) {
                    Some(Instr::Move(out, a))
                } else if matches!(*instr, Instr::Mul(..)) && const_of(a) == Some(1.0) {
                    Some(Instr::Move(out, b))
                } else if matches!(*instr, Instr::Mul(..)) && const_of(b) == Some(-1.0) {
                    Some(Instr::Neg(out, a))
                } else if matches!(*instr, Instr::Mul(..)) && const_of(a) == Some(-1.0) {
                    Some(Instr::Neg(out, b))
                } else {
                    None
                }
            }
            Instr::Sub(out, a, b) => match state.get(b as usize) {
                Some(Lattice::Const(ConstVal::Scalar(value))) if *value == 0.0 => {
                    Some(Instr::Move(out, a))
                }
                _ => None,
            },
            Instr::And(out, a, b) => {
                let is_zero = |reg: u16| matches!(state.get(reg as usize), Some(Lattice::Const(v)) if v.scalar() == 0.0);
                if is_zero(a) || is_zero(b) {
                    Some(Instr::ConstFloat(out, 0.0))
                } else {
                    None
                }
            }
            Instr::Or(out, a, b) => {
                let is_nonzero = |reg: u16| matches!(state.get(reg as usize), Some(Lattice::Const(v)) if v.scalar() != 0.0);
                if is_nonzero(a) || is_nonzero(b) {
                    Some(Instr::ConstFloat(out, 1.0))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(replacement) = algebraic {
            *instr = replacement;
            changed += 1;
        }
        if let Some(result) = eval_const(*instr, &state, seed) {
            if let Lattice::Const(value) = result
                && fold_to_const(instr, value)
            {
                changed += 1;
            }
            if let Some(dest) = instr_dest(*instr)
                && (dest as usize) < state.len()
            {
                state[dest as usize] = result;
            }
        }
    }
    changed
}

/// O1/O2: branch simplification with block-local constants, plus
/// jump-to-next-instruction removal.
fn pass_branch_simplify(instrs: &mut Vec<Instr>, registers: u16, seed: u64) -> usize {
    let leaders = leaders_of(instrs);
    let mut state = vec![Lattice::Over; registers.max(1) as usize];
    let mut keep = vec![true; instrs.len()];
    let mut changed = 0usize;
    for (pc, (instr, keep_slot)) in instrs.iter_mut().zip(keep.iter_mut()).enumerate() {
        if leaders.contains(&pc) {
            state.iter_mut().for_each(|slot| *slot = Lattice::Over);
        }
        match *instr {
            Instr::Jump(target) if target as usize == pc + 1 => {
                *keep_slot = false;
                changed += 1;
            }
            Instr::JumpIfFalse(reg, target) => {
                if let Some(Lattice::Const(value)) = state.get(reg as usize) {
                    if value.scalar() == 0.0 {
                        if target as usize == pc + 1 {
                            *keep_slot = false;
                        } else {
                            *instr = Instr::Jump(target);
                        }
                    } else {
                        *keep_slot = false;
                    }
                    changed += 1;
                }
            }
            _ => {}
        }
        if let Some(result) = eval_const(*instr, &state, seed)
            && let Some(dest) = instr_dest(*instr)
            && (dest as usize) < state.len()
        {
            state[dest as usize] = result;
        }
    }
    if changed > 0 {
        *instrs = compact_instrs(instrs, &keep);
    }
    changed
}

/// SCCP analysis: per-instruction entry lattice state for
/// executable instructions (`None` = unreachable). Executable
/// edges only: a block reached solely through a provably-dead
/// branch contributes nothing.
fn sccp_states(instrs: &[Instr], registers: u16, seed: u64) -> Vec<Option<Vec<Lattice>>> {
    let (blocks, block_of_pc) = build_cfg(instrs);
    let width = registers.max(1) as usize;
    if blocks.is_empty() {
        return Vec::new();
    }
    // State is blocks x registers plus a per-instruction clone;
    // skip SCCP (a pure optimization) past a bounded budget
    // instead of allocating gigabytes on adversarial IR.
    if instrs.len().saturating_mul(width) > 4_000_000
        || blocks.len().saturating_mul(width) > 4_000_000
    {
        return vec![None; instrs.len()];
    }
    let mut entry: Vec<Vec<Lattice>> = vec![vec![Lattice::Undef; width]; blocks.len()];
    // Registers are zero-filled before each run.
    entry[0] = vec![Lattice::Const(ConstVal::Scalar(0.0)); width];
    let mut executable = vec![false; blocks.len()];
    executable[0] = true;
    let mut worklist: std::collections::VecDeque<usize> = std::collections::VecDeque::from([0]);
    let mut in_worklist = vec![false; blocks.len()];
    in_worklist[0] = true;
    while let Some(block_index) = worklist.pop_front() {
        in_worklist[block_index] = false;
        if !executable[block_index] {
            continue;
        }
        let block = &blocks[block_index];
        let mut state = entry[block_index].clone();
        for instr in &instrs[block.start..block.end] {
            if let Some(result) = eval_const(*instr, &state, seed)
                && let Some(dest) = instr_dest(*instr)
                && (dest as usize) < width
            {
                state[dest as usize] = result;
            }
        }
        // Which successors are executable from here?
        let mut live_succs: Vec<usize> = Vec::new();
        if block.end > block.start {
            match instrs[block.end - 1] {
                Instr::JumpIfFalse(reg, target) => {
                    let cond = state.get(reg as usize).copied();
                    // NOTE: cond register state after the block is
                    // the state at the jump (the jump writes
                    // nothing), which is what we need.
                    match cond {
                        Some(Lattice::Const(value)) => {
                            if value.scalar() == 0.0 {
                                if (target as usize) < instrs.len() {
                                    live_succs.push(block_of_pc[target as usize]);
                                }
                            } else if block.end < instrs.len() {
                                live_succs.push(block_of_pc[block.end]);
                            }
                        }
                        _ => live_succs.extend(block.succs.iter().copied()),
                    }
                }
                _ => live_succs.extend(block.succs.iter().copied()),
            }
        }
        for succ in live_succs {
            let mut changed = !executable[succ];
            executable[succ] = true;
            for reg in 0..width {
                let merged = lattice_meet(entry[succ][reg], state[reg]);
                if merged != entry[succ][reg] {
                    entry[succ][reg] = merged;
                    changed = true;
                }
            }
            if changed && !in_worklist[succ] {
                worklist.push_back(succ);
                in_worklist[succ] = true;
            }
        }
    }
    // Per-instruction states for executable blocks.
    let mut per_pc: Vec<Option<Vec<Lattice>>> = vec![None; instrs.len()];
    for (index, block) in blocks.iter().enumerate() {
        if !executable[index] {
            continue;
        }
        let mut state = entry[index].clone();
        for (offset, instr) in instrs[block.start..block.end].iter().enumerate() {
            per_pc[block.start + offset] = Some(state.clone());
            if let Some(result) = eval_const(*instr, &state, seed)
                && let Some(dest) = instr_dest(*instr)
                && (dest as usize) < width
            {
                state[dest as usize] = result;
            }
        }
    }
    per_pc
}

/// O2: SCCP folding + branch simplification from global constants.
fn pass_sccp(instrs: &mut Vec<Instr>, registers: u16, seed: u64) -> usize {
    let states = sccp_states(instrs, registers, seed);
    let mut keep = vec![true; instrs.len()];
    let mut changed = 0usize;
    for pc in 0..instrs.len() {
        let Some(state) = &states[pc] else {
            continue;
        };
        match instrs[pc] {
            Instr::JumpIfFalse(reg, target) => {
                if let Some(Lattice::Const(value)) = state.get(reg as usize) {
                    if value.scalar() == 0.0 {
                        if target as usize == pc + 1 {
                            keep[pc] = false;
                        } else {
                            instrs[pc] = Instr::Jump(target);
                        }
                    } else {
                        keep[pc] = false;
                    }
                    changed += 1;
                }
            }
            Instr::Jump(target) if target as usize == pc + 1 => {
                keep[pc] = false;
                changed += 1;
            }
            _ => {
                if let Some(Lattice::Const(value)) = eval_const(instrs[pc], state, seed)
                    && fold_to_const(&mut instrs[pc], value)
                {
                    changed += 1;
                }
            }
        }
    }
    if changed > 0 {
        *instrs = compact_instrs(instrs, &keep);
    }
    changed
}

/// O2: remove blocks unreachable from the entry block.
fn pass_unreachable(instrs: &mut Vec<Instr>) -> usize {
    let (blocks, _) = build_cfg(instrs);
    if blocks.is_empty() {
        return 0;
    }
    let mut reachable = vec![false; blocks.len()];
    let mut stack = vec![0usize];
    reachable[0] = true;
    while let Some(index) = stack.pop() {
        for succ in &blocks[index].succs {
            if !reachable[*succ] {
                reachable[*succ] = true;
                stack.push(*succ);
            }
        }
    }
    let mut keep = vec![false; instrs.len()];
    let mut removed = 0usize;
    for (index, block) in blocks.iter().enumerate() {
        for slot in &mut keep[block.start..block.end] {
            *slot = reachable[index];
            if !reachable[index] {
                removed += 1;
            }
        }
    }
    if removed > 0 {
        *instrs = compact_instrs(instrs, &keep);
    }
    removed
}

/// O2: block-local common subexpression elimination. Pure
/// instructions only; deterministic builtins (incl. random/noise,
/// whose result is a pure function of args + seed) may be shared.
fn pass_cse(instrs: &mut [Instr]) -> usize {
    let leaders = leaders_of(instrs);
    // key -> (dest register, source registers)
    let mut available: HashMap<String, (u16, Vec<u16>)> = HashMap::new();
    let mut changed = 0usize;
    for (pc, slot) in instrs.iter_mut().enumerate() {
        if leaders.contains(&pc) {
            available.clear();
        }
        let instr = *slot;
        if is_side_effect(instr) {
            continue;
        }
        let Some(dest) = instr_dest(instr) else {
            continue;
        };
        // Normalized key: same instruction with dest zeroed.
        let mut normalized = instr;
        rewrite_dest(&mut normalized, &|_| 0);
        let key = format!("{:?}", normalized);
        let sources = instr_sources(instr);
        let mut replaced = false;
        if let Some(previous) = available.get(&key).map(|(reg, _)| *reg)
            && previous != dest
        {
            *slot = Instr::Move(dest, previous);
            changed += 1;
            replaced = true;
        }
        available.retain(|_, (reg, srcs)| *reg != dest && !srcs.contains(&dest));
        if !replaced {
            available.insert(key, (dest, sources));
        }
    }
    changed
}

/// O2: branch-aware dead-code elimination via CFG liveness.
/// Side-effect instructions (stores, jumps) always stay; a pure
/// instruction stays only when its destination is live.
fn pass_dce(instrs: &mut Vec<Instr>) -> usize {
    let (blocks, _) = build_cfg(instrs);
    if blocks.is_empty() {
        return 0;
    }
    let mut live_in: Vec<HashSet<u16>> = vec![HashSet::new(); blocks.len()];
    let mut live_out: Vec<HashSet<u16>> = vec![HashSet::new(); blocks.len()];
    loop {
        let mut changed = false;
        for index in (0..blocks.len()).rev() {
            let mut out: HashSet<u16> = HashSet::new();
            for succ in &blocks[index].succs {
                out.extend(live_in[*succ].iter().copied());
            }
            let mut live = out.clone();
            for pc in (blocks[index].start..blocks[index].end).rev() {
                let instr = instrs[pc];
                if is_side_effect(instr) {
                    live.extend(instr_sources(instr));
                } else if let Some(dest) = instr_dest(instr)
                    && live.contains(&dest)
                {
                    live.remove(&dest);
                    live.extend(instr_sources(instr));
                }
            }
            if live != live_in[index] || out != live_out[index] {
                live_in[index] = live;
                live_out[index] = out;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut keep = vec![false; instrs.len()];
    let mut removed = 0usize;
    for (index, block) in blocks.iter().enumerate() {
        let mut live = live_out[index].clone();
        for pc in (block.start..block.end).rev() {
            let instr = instrs[pc];
            let needed = if is_side_effect(instr) {
                true
            } else {
                instr_dest(instr).is_some_and(|dest| live.contains(&dest))
            };
            keep[pc] = needed;
            if needed {
                if let Some(dest) = instr_dest(instr) {
                    live.remove(&dest);
                }
                live.extend(instr_sources(instr));
            } else {
                removed += 1;
            }
        }
    }
    if removed > 0 {
        *instrs = compact_instrs(instrs, &keep);
    }
    removed
}

/// O3: unroll small constant-trip-count `for` loops. Recognizes
/// the compiler's loop shape:
///   head: Cmp(cmp, <, counter, end); JumpIfFalse(cmp, exit)
///         body...
///         ConstFloat(one, 1); Add(counter, counter, one);
///         Jump(head)
///   exit:
/// with counter/end SCCP-constant at the head, <=8 trips, body
/// <=64 instructions, no body writes to counter/cmp/end/one, and
/// no jumps escaping the body. Final counter/cmp/one values are
/// materialized so post-loop register state is preserved.
fn pass_unroll(instrs: &mut Vec<Instr>, registers: u16, seed: u64) -> usize {
    let states = sccp_states(instrs, registers, seed);
    let mut pc = 0usize;
    let mut unrolled = 0usize;
    while pc < instrs.len() {
        let Instr::Jump(head) = instrs[pc] else {
            pc += 1;
            continue;
        };
        let head = head as usize;
        let exit = pc + 1;
        let shape = (|| -> Option<(u16, u16, u16, u16, f32, f32, usize)> {
            if head + 1 >= pc || exit > instrs.len() {
                return None;
            }
            let Instr::Cmp(cmp_reg, 0, counter, end_reg) = instrs[head] else {
                return None;
            };
            let Instr::JumpIfFalse(cond, target) = instrs[head + 1] else {
                return None;
            };
            if cond != cmp_reg || target as usize != exit {
                return None;
            }
            // Increment: ConstFloat(one, 1); Add(counter, counter, one)
            if pc < 2 {
                return None;
            }
            let Instr::Add(inc_dest, inc_src, one_reg) = instrs[pc - 1] else {
                return None;
            };
            if inc_dest != counter || inc_src != counter {
                return None;
            }
            let Instr::ConstFloat(one_dest, one_value) = instrs[pc - 2] else {
                return None;
            };
            if one_dest != one_reg || one_value != 1.0 {
                return None;
            }
            let body_start = head + 2;
            let body_end = pc - 2;
            if body_end < body_start || body_end - body_start > 64 {
                return None;
            }
            // End must be SCCP-constant at head (it is not written
            // in the body, checked below). The counter itself is
            // Over at head (back-edge meet), so recover its start
            // from the initializing write immediately before the
            // head: ConstFloat(counter, v) or Move(counter, src)
            // with src SCCP-constant and not written in the body.
            let state = states.get(head)?.as_ref()?;
            let mut start = None;
            let mut scan = head;
            while scan > 0 && head - scan < 24 {
                scan -= 1;
                match instrs[scan] {
                    Instr::Jump(_) | Instr::JumpIfFalse(..) => break,
                    Instr::ConstFloat(dest, value) if dest == counter => {
                        start = Some(value);
                        break;
                    }
                    Instr::Move(dest, src) if dest == counter => {
                        if let Some(Lattice::Const(value)) = state.get(src as usize) {
                            start = Some(value.scalar());
                        }
                        break;
                    }
                    instr if instr_dest(instr) == Some(counter) => break,
                    _ => {}
                }
            }
            let start = start?;
            let end = match state.get(end_reg as usize) {
                Some(Lattice::Const(value)) => value.scalar(),
                _ => return None,
            };
            if !start.is_finite() || !end.is_finite() {
                return None;
            }
            let trips = if end > start {
                (end - start).ceil()
            } else {
                0.0
            };
            if trips > 8.0 {
                return None;
            }
            // Body must not write loop registers or jump outside.
            for instr in &instrs[body_start..body_end] {
                if let Some(dest) = instr_dest(*instr)
                    && [counter, cmp_reg, end_reg, one_reg].contains(&dest)
                {
                    return None;
                }
                match *instr {
                    Instr::Jump(target) | Instr::JumpIfFalse(_, target) => {
                        let target = target as usize;
                        if target < body_start || target > body_end {
                            return None;
                        }
                    }
                    _ => {}
                }
            }
            Some((counter, cmp_reg, end_reg, one_reg, start, trips, body_start))
        })();
        let Some((counter, cmp_reg, one_reg, start, trips, body_start)) =
            shape.map(|(counter, cmp_reg, _end, one, start, trips, body)| {
                (counter, cmp_reg, one, start, trips, body)
            })
        else {
            pc += 1;
            continue;
        };
        let body_end = pc - 2;
        let body: Vec<Instr> = instrs[body_start..body_end].to_vec();
        let trips = trips as usize;
        let mut replacement: Vec<Instr> = Vec::new();
        for trip in 0..trips {
            replacement.push(Instr::ConstFloat(counter, start + trip as f32));
            let copy_start = replacement.len();
            for instr in &body {
                let mut instr = *instr;
                // Remap body-internal jumps into this copy; a jump
                // to body_end lands on the next copy / epilogue.
                let remap = |target: u32| -> u32 {
                    let target = target as usize;
                    if target >= body_start && target <= body_end {
                        (head + copy_start + (target - body_start)) as u32
                    } else {
                        target as u32
                    }
                };
                match &mut instr {
                    Instr::Jump(target) => *target = remap(*target),
                    Instr::JumpIfFalse(_, target) => *target = remap(*target),
                    _ => {}
                }
                replacement.push(instr);
            }
        }
        // Preserve post-loop register values.
        replacement.push(Instr::ConstFloat(counter, start + trips as f32));
        replacement.push(Instr::ConstFloat(cmp_reg, 0.0));
        replacement.push(Instr::ConstFloat(one_reg, 1.0));
        // Splice [head, exit) -> replacement, shifting later jump
        // targets by the size delta. Jumps into the loop from
        // outside (other than fallthrough to head) would break;
        // reject those loops.
        let delta = replacement.len() as i64 - (exit - head) as i64;
        let mut external_jump = false;
        for (index, instr) in instrs.iter().enumerate() {
            if (head..exit).contains(&index) {
                continue;
            }
            let target = match *instr {
                Instr::Jump(target) | Instr::JumpIfFalse(_, target) => target as usize,
                _ => continue,
            };
            if target > head && target < exit {
                external_jump = true;
            }
        }
        if external_jump {
            pc += 1;
            continue;
        }
        let mut next: Vec<Instr> = Vec::with_capacity(instrs.len());
        next.extend_from_slice(&instrs[..head]);
        next.extend(replacement);
        for instr in &instrs[exit..] {
            let mut instr = *instr;
            match &mut instr {
                Instr::Jump(target) | Instr::JumpIfFalse(_, target)
                    if (*target as usize) >= exit =>
                {
                    *target = (*target as i64 + delta) as u32;
                }
                _ => {}
            }
            next.push(instr);
        }
        // Jumps before the loop targeting exit-or-later shift too;
        // targeting head stays (fallthrough into unrolled body).
        for instr in &mut next[..head] {
            match instr {
                Instr::Jump(target) | Instr::JumpIfFalse(_, target)
                    if (*target as usize) >= exit =>
                {
                    *target = (*target as i64 + delta) as u32;
                }
                _ => {}
            }
        }
        *instrs = next;
        unrolled += 1;
        // States are stale after a splice; restart the scan with
        // fresh analysis on the next pass invocation. One loop
        // per call keeps this simple and safe; the pipeline calls
        // unroll repeatedly via changed-count looping below.
        break;
    }
    unrolled
}

/// O3: dense register renumbering (register reuse/compaction):
/// only registers that appear in the final program keep slots.
fn pass_register_compaction(instrs: &mut [Instr], registers: &mut u16) -> usize {
    let mut used: Vec<u16> = Vec::new();
    for instr in instrs.iter() {
        if let Some(dest) = instr_dest(*instr)
            && !used.contains(&dest)
        {
            used.push(dest);
        }
        for source in instr_sources(*instr) {
            if !used.contains(&source) {
                used.push(source);
            }
        }
    }
    used.sort_unstable();
    let map: HashMap<u16, u16> = used
        .iter()
        .enumerate()
        .map(|(index, reg)| (*reg, index as u16))
        .collect();
    let mut changed = 0usize;
    for instr in instrs.iter_mut() {
        let before = format!("{:?}", instr);
        rewrite_dest(instr, &|reg| map.get(&reg).copied().unwrap_or(reg));
        rewrite_sources(instr, &|reg| map.get(&reg).copied().unwrap_or(reg));
        if format!("{:?}", instr) != before {
            changed += 1;
        }
    }
    let new_registers = (used.len() as u16).max(1);
    if new_registers != *registers {
        changed += 1;
        *registers = new_registers;
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn optimize_instrs(
    instrs: &mut Vec<Instr>,
    registers: &mut u16,
    level: u8,
    seed: u64,
    palette_count: usize,
    texture_count: usize,
    target_count: usize,
    field_count: usize,
    allow_surface_output: bool,
) -> Vec<PassStats> {
    let mut report = Vec::new();
    if level == 0 {
        // Validation only.
        let _ = verify_instrs(
            instrs,
            *registers,
            palette_count,
            texture_count,
            target_count,
            field_count,
            allow_surface_output,
        );
        report.push(PassStats {
            name: "validate".to_string(),
            before: instrs.len(),
            after: instrs.len(),
            changed: 0,
        });
        return report;
    }
    // Run one pass with verifier rollback.
    macro_rules! run_pass {
        ($name:expr, $body:expr) => {{
            let before = instrs.len();
            let snapshot = instrs.clone();
            let snapshot_registers = *registers;
            let changed: usize = $body;
            match verify_instrs(
                instrs,
                *registers,
                palette_count,
                texture_count,
                target_count,
                field_count,
                allow_surface_output,
            ) {
                Ok(()) => report.push(PassStats {
                    name: $name.to_string(),
                    before,
                    after: instrs.len(),
                    changed,
                }),
                Err(_) => {
                    *instrs = snapshot;
                    *registers = snapshot_registers;
                    report.push(PassStats {
                        name: format!("{} (verifier rollback)", $name),
                        before,
                        after: before,
                        changed: 0,
                    });
                }
            }
        }};
    }
    // O1
    run_pass!("copy-propagation", pass_copy_prop(instrs));
    run_pass!(
        "constant-folding",
        pass_const_fold(instrs, *registers, seed)
    );
    run_pass!(
        "branch-simplification",
        pass_branch_simplify(instrs, *registers, seed)
    );
    if level >= 2 {
        run_pass!("sccp", pass_sccp(instrs, *registers, seed));
        run_pass!("unreachable-elimination", pass_unreachable(instrs));
        run_pass!("cse", pass_cse(instrs));
        run_pass!("copy-propagation-2", pass_copy_prop(instrs));
        run_pass!("cfg-dce", pass_dce(instrs));
        run_pass!("sccp-2", pass_sccp(instrs, *registers, seed));
        run_pass!("unreachable-elimination-2", pass_unreachable(instrs));
        run_pass!("cfg-dce-2", pass_dce(instrs));
    }
    if level >= 3 {
        // Unroll one loop per call (fresh SCCP states each time),
        // bounded so pathological programs stay cheap to compile.
        let unroll_before = instrs.len();
        let mut total_unrolled = 0usize;
        for _ in 0..16 {
            let before_len = instrs.len();
            let snapshot = instrs.clone();
            let changed = pass_unroll(instrs, *registers, seed);
            if changed == 0 {
                break;
            }
            if verify_instrs(
                instrs,
                *registers,
                palette_count,
                texture_count,
                target_count,
                field_count,
                allow_surface_output,
            )
            .is_err()
            {
                *instrs = snapshot;
                break;
            }
            total_unrolled += changed;
            let _ = before_len;
        }
        report.push(PassStats {
            name: "loop-unroll".to_string(),
            before: unroll_before,
            after: instrs.len(),
            changed: total_unrolled,
        });
        run_pass!("cse-2", pass_cse(instrs));
        run_pass!("copy-propagation-3", pass_copy_prop(instrs));
        run_pass!("cfg-dce-3", pass_dce(instrs));
        run_pass!(
            "register-compaction",
            pass_register_compaction(instrs, registers)
        );
    }
    report
}

/// Optimize with a per-pass report (layers + material textures).
pub fn optimize_with_report(program: &mut Program, level: u8) -> OptimizeReport {
    let level = level.min(3);
    if level > 0 {
        // Instruction indices change; a stale source map would lie.
        program.debug.source_map.clear();
    }
    let before = instruction_count(program);
    let mut passes: Vec<PassStats> = Vec::new();
    let mut merge = |stats: Vec<PassStats>| {
        for stat in stats {
            if let Some(existing) = passes.iter_mut().find(|p| p.name == stat.name) {
                existing.before += stat.before;
                existing.after += stat.after;
                existing.changed += stat.changed;
            } else {
                passes.push(stat);
            }
        }
    };
    let palette_count = program.palettes.len();
    let texture_count = program.textures.len();
    let target_count = program.render_targets.len();
    let field_count = program.fields.len();
    let seed = program.seed;
    for layer in &mut program.layers {
        let stats = optimize_instrs(
            &mut layer.instrs,
            &mut layer.registers,
            level,
            seed,
            palette_count,
            texture_count,
            target_count,
            field_count,
            false,
        );
        merge(stats);
    }
    for field in &mut program.fields {
        let stats = optimize_instrs(
            &mut field.instrs,
            &mut field.registers,
            level,
            program.particle_seed,
            palette_count,
            texture_count,
            target_count,
            field_count,
            false,
        );
        merge(stats);
    }
    if let Some(scene) = &mut program.scene3d {
        for material in &mut scene.materials {
            if let Some(texture) = &mut material.texture {
                let stats = optimize_instrs(
                    &mut texture.instrs,
                    &mut texture.registers,
                    level,
                    seed,
                    palette_count,
                    texture_count,
                    target_count,
                    field_count,
                    true,
                );
                texture.has_height = texture
                    .instrs
                    .iter()
                    .any(|i| matches!(i, Instr::StoreOutput(0, _)));
                texture.has_albedo = texture
                    .instrs
                    .iter()
                    .any(|i| matches!(i, Instr::StoreColor(_)));
                merge(stats);
            }
        }
    }
    let hir = crate::compiler::hir::lower(program);
    let verify = crate::compiler::hir::verify(program);
    debug_assert!(verify.is_ok(), "HIR verifier: {:?}", verify.errors);
    OptimizeReport {
        level,
        before,
        after: instruction_count(program),
        passes,
        hir_summary: hir.summary(),
        hir_verify: verify.summary(),
    }
}

pub fn optimize(program: &mut Program, level: u8) -> (usize, usize) {
    let report = optimize_with_report(program, level);
    (report.before, report.after)
}

// ---------------------------------------------------------------------------
// Bytecode (.pfc) format v3: versioned, checksummed, verified.
// v3 adds camera aperture/focus/samples, material ior/transmission
// and compiled material texture programs. Older files are rejected
// by the version check rather than misread.
// ---------------------------------------------------------------------------
const MAGIC: &[u8; 4] = b"PFBC";
const FORMAT_VERSION: u16 = 3;

fn put_str(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}
fn put_f32s(out: &mut Vec<u8>, values: &[f32]) {
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

/// Canonical v3-layout encoding (internal IR identity for
/// `program_ir_hash`; includes the ANIM trailer when declared).
/// Export goes through `encode_checked` (v4) or
/// `encode_v3_checked`.
pub(crate) fn encode_v3_canonical(program: &Program) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&program.width.to_le_bytes());
    out.extend_from_slice(&program.height.to_le_bytes());
    out.extend_from_slice(&program.seed.to_le_bytes());
    put_f32s(&mut out, &program.background);
    put_str(&mut out, &program.name);
    put_str(&mut out, program.export.as_deref().unwrap_or(""));
    out.push(program.palettes.len() as u8);
    for (name, stops) in &program.palettes {
        put_str(&mut out, name);
        out.push(stops.len() as u8);
        for stop in stops {
            put_f32s(&mut out, stop);
        }
    }
    out.push(program.params.len() as u8);
    for param in &program.params {
        put_str(&mut out, &param.name);
        put_str(&mut out, &param.ty);
        put_str(&mut out, &param.default);
        put_f32s(
            &mut out,
            &[param.min.unwrap_or(f32::NAN), param.max.unwrap_or(f32::NAN)],
        );
    }
    out.push(program.effects.len() as u8);
    for (name, value) in &program.effects {
        put_str(&mut out, name);
        put_f32s(&mut out, &[*value]);
    }
    out.push(program.metadata.len() as u8);
    for (key, value) in &program.metadata {
        put_str(&mut out, key);
        put_str(&mut out, value);
    }
    match &program.particles {
        None => out.push(0),
        Some(p) => {
            out.push(1);
            out.extend_from_slice(&p.count.to_le_bytes());
            out.extend_from_slice(&p.seed.to_le_bytes());
            out.extend_from_slice(&p.steps.to_le_bytes());
            put_f32s(&mut out, &[p.size, p.opacity, p.flow]);
            put_f32s(&mut out, &p.color);
        }
    }
    match &program.simulation {
        None => out.push(0),
        Some(s) => {
            out.push(1);
            out.extend_from_slice(&s.resolution.to_le_bytes());
            out.extend_from_slice(&s.iterations.to_le_bytes());
            out.extend_from_slice(&s.seed.to_le_bytes());
            put_f32s(&mut out, &[s.feed, s.kill]);
        }
    }
    match &program.scene3d {
        None => out.push(0),
        Some(scene) => {
            out.push(1);
            put_f32s(&mut out, &scene.camera_pos);
            put_f32s(&mut out, &scene.camera_target);
            put_f32s(
                &mut out,
                &[
                    scene.focal,
                    scene.env_intensity,
                    scene.aperture,
                    scene.focus_distance,
                ],
            );
            out.extend_from_slice(&scene.samples.to_le_bytes());
            put_f32s(&mut out, &scene.env_color);
            out.push(scene.materials.len() as u8);
            for material in &scene.materials {
                put_str(&mut out, &material.name);
                put_f32s(&mut out, &material.base_color);
                put_f32s(&mut out, &material.emissive);
                put_f32s(
                    &mut out,
                    &[
                        material.metallic,
                        material.roughness,
                        material.ior,
                        material.transmission,
                    ],
                );
                match &material.texture {
                    None => out.push(0),
                    Some(texture) => {
                        out.push(1);
                        out.extend_from_slice(&texture.registers.to_le_bytes());
                        out.push(
                            u8::from(texture.has_height) | (u8::from(texture.has_albedo) << 1),
                        );
                        out.extend_from_slice(&(texture.instrs.len() as u32).to_le_bytes());
                        for instr in &texture.instrs {
                            encode_instr(&mut out, instr);
                        }
                    }
                }
            }
            out.push(scene.objects.len() as u8);
            for object in &scene.objects {
                put_str(&mut out, &object.kind);
                put_str(&mut out, &object.material);
                put_f32s(&mut out, &object.position);
                put_f32s(&mut out, &object.size);
                put_f32s(&mut out, &[object.radius, object.height]);
            }
            out.push(scene.lights.len() as u8);
            for light in &scene.lights {
                put_f32s(&mut out, &light.position);
                put_f32s(&mut out, &light.color);
                put_f32s(&mut out, &[light.intensity]);
            }
        }
    }
    out.push(program.layers.len() as u8);
    for layer in &program.layers {
        put_str(&mut out, &layer.name);
        put_str(&mut out, &layer.blend);
        put_f32s(&mut out, &[layer.opacity]);
        out.extend_from_slice(&layer.registers.to_le_bytes());
        out.extend_from_slice(&(layer.instrs.len() as u32).to_le_bytes());
        for instr in &layer.instrs {
            encode_instr(&mut out, instr);
        }
    }
    // Animation section (V3 P2): present only when declared, so
    // non-animated programs keep byte-identical .pfc v3 output.
    // This form is for the IR hash / internal identity;
    // `encode_checked` refuses to export it as .pfc v3.
    if program.animation.is_some() || program.export_sequence.is_some() {
        out.extend_from_slice(b"ANIM");
        match program.animation {
            Some(spec) => {
                out.push(1);
                put_f32s(&mut out, &[spec.fps]);
                out.extend_from_slice(&spec.frames.to_le_bytes());
            }
            None => out.push(0),
        }
        put_str(&mut out, program.export_sequence.as_deref().unwrap_or(""));
    }
    let checksum = blake3::hash(&out);
    out.extend_from_slice(checksum.as_bytes());
    out
}

/// Export `.pfc` v4 bytes (the default format), verifying the
/// program first. Animation, time/frame/fps inputs and helper
/// builtins are carried by v4 feature flags.
pub fn encode_checked(program: &Program) -> Result<Vec<u8>> {
    verify(program)?;
    Ok(encode_v4(program))
}

/// Encode `.pfc` v4 without verifying (see `encode_v4`).
pub fn encode(program: &Program) -> Vec<u8> {
    encode_v4(program)
}

/// Export `.pfc` v3 bytes, or a clear error when the program
/// uses features v3 cannot represent (animation declaration,
/// export_sequence, time/frame/fps inputs, animation helper
/// builtin ids >= 67, geometry builtins >= 75). Nothing is
/// silently dropped.
pub fn encode_v3_checked(program: &Program) -> Result<Vec<u8>> {
    if !program.render_targets.is_empty() || program.layers.iter().any(|l| l.target.is_some()) {
        bail!(
            "error[E0801]: render graph/passes cannot be exported to .pfc v3; \
             use the default v4 format"
        );
    }
    if !program.textures.is_empty() {
        bail!(
            "error[E0801]: texture resources cannot be exported to .pfc v3; \
             use the default v4 format"
        );
    }
    if !program.fields.is_empty()
        || program
            .simulation
            .as_ref()
            .is_some_and(|sim| sim.is_extended())
    {
        bail!(
            "error[E0801]: density fields / extended simulation cannot be \
             exported to .pfc v3; use the default v4 format"
        );
    }
    if program.animation.is_some() || program.export_sequence.is_some() {
        bail!(
            "error[E0801]: animation/export_sequence cannot be exported to \
             .pfc v3; use the default v4 format or render from the .pf source \
             with `run --frame N` / `run --frames A..B`"
        );
    }
    let check_instrs = |instrs: &[Instr]| -> Result<()> {
        for instr in instrs {
            match instr {
                Instr::SampleTarget(..) => bail!(
                    "error[E0801]: sample_target cannot be exported to \
                     .pfc v3; use the default v4 format"
                ),
                Instr::SampleTexture(..) => bail!(
                    "error[E0801]: sample_texture cannot be exported to \
                     .pfc v3; use the default v4 format"
                ),
                Instr::LoadTime(..) => bail!(
                    "error[E0801]: time/frame/fps inputs cannot be exported to \
                     .pfc v3; use the default v4 format"
                ),
                Instr::CallBuiltin(_, builtin, _, _) if *builtin >= 67 => bail!(
                    "error[E0801]: animation helper builtin {builtin} cannot be \
                     exported to .pfc v3; use the default v4 format"
                ),
                Instr::Splat(..) | Instr::SampleNamedField(..) => bail!(
                    "error[E0801]: density field instruction cannot be \
                     exported to .pfc v3; use the default v4 format"
                ),
                _ => {}
            }
        }
        Ok(())
    };
    for layer in &program.layers {
        check_instrs(&layer.instrs)?;
    }
    for field in &program.fields {
        check_instrs(&field.instrs)?;
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                check_instrs(&texture.instrs)?;
            }
        }
    }
    Ok(encode_v3_canonical(program))
}

fn encode_instr(out: &mut Vec<u8>, instr: &Instr) {
    let reg = |out: &mut Vec<u8>, r: u16| out.extend_from_slice(&r.to_le_bytes());
    match *instr {
        Instr::ConstFloat(r, v) => {
            out.push(1);
            reg(out, r);
            put_f32s(out, &[v]);
        }
        Instr::ConstColor(r, c) => {
            out.push(2);
            reg(out, r);
            put_f32s(out, &c);
        }
        Instr::LoadUv(r) => {
            out.push(3);
            reg(out, r);
        }
        Instr::LoadCenteredUv(r) => {
            out.push(4);
            reg(out, r);
        }
        Instr::Move(a, b) => {
            out.push(5);
            reg(out, a);
            reg(out, b);
        }
        Instr::Neg(a, b) => {
            out.push(6);
            reg(out, a);
            reg(out, b);
        }
        Instr::Add(a, b, c) => encode3(out, 7, a, b, c),
        Instr::Sub(a, b, c) => encode3(out, 8, a, b, c),
        Instr::Mul(a, b, c) => encode3(out, 9, a, b, c),
        Instr::Div(a, b, c) => encode3(out, 10, a, b, c),
        Instr::Mod(a, b, c) => encode3(out, 11, a, b, c),
        Instr::Member(a, b, index) => {
            out.push(12);
            reg(out, a);
            reg(out, b);
            out.push(index);
        }
        Instr::CallBuiltin(out_reg, builtin, args, argc) => {
            out.push(14);
            reg(out, out_reg);
            out.push(builtin);
            out.push(argc);
            for arg in args {
                reg(out, arg);
            }
        }
        Instr::StoreColor(r) => {
            out.push(15);
            reg(out, r);
        }
        Instr::LoadSeed(r) => {
            out.push(16);
            reg(out, r);
        }
        Instr::Not(a, b) => {
            out.push(17);
            reg(out, a);
            reg(out, b);
        }
        Instr::Cmp(a, code, b, c) => {
            out.push(18);
            reg(out, a);
            out.push(code);
            reg(out, b);
            reg(out, c);
        }
        Instr::And(a, b, c) => encode3(out, 19, a, b, c),
        Instr::Or(a, b, c) => encode3(out, 20, a, b, c),
        Instr::PaletteSample(a, palette, b) => {
            out.push(21);
            reg(out, a);
            out.push(palette);
            reg(out, b);
        }
        Instr::SampleField(a, b) => {
            out.push(22);
            reg(out, a);
            reg(out, b);
        }
        Instr::Jump(target) => {
            out.push(23);
            out.extend_from_slice(&target.to_le_bytes());
        }
        Instr::JumpIfFalse(r, target) => {
            out.push(24);
            reg(out, r);
            out.extend_from_slice(&target.to_le_bytes());
        }
        Instr::StoreAlpha(r) => {
            out.push(25);
            reg(out, r);
        }
        Instr::StoreOutput(kind, r) => {
            out.push(26);
            out.push(kind);
            reg(out, r);
        }
        Instr::LoadSurfacePos(r) => {
            out.push(27);
            reg(out, r);
        }
        Instr::LoadSurfaceNormal(r) => {
            out.push(28);
            reg(out, r);
        }
        Instr::LoadTime(r, kind) => {
            out.push(29);
            reg(out, r);
            out.push(kind);
        }
        Instr::SampleTexture(r, texture, uv, kind) => {
            out.push(30);
            reg(out, r);
            out.push(texture);
            reg(out, uv);
            out.push(kind);
        }
        Instr::SampleTarget(r, target, uv, kind) => {
            out.push(31);
            reg(out, r);
            out.push(target);
            reg(out, uv);
            out.push(kind);
        }
        Instr::Splat(pos, radius, amount) => {
            out.push(32);
            reg(out, pos);
            reg(out, radius);
            reg(out, amount);
        }
        Instr::SampleNamedField(r, field, uv) => {
            out.push(33);
            reg(out, r);
            out.push(field);
            reg(out, uv);
        }
    }
}

fn encode3(out: &mut Vec<u8>, opcode: u8, a: u16, b: u16, c: u16) {
    out.push(opcode);
    out.extend_from_slice(&a.to_le_bytes());
    out.extend_from_slice(&b.to_le_bytes());
    out.extend_from_slice(&c.to_le_bytes());
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self
            .pos
            .checked_add(n)
            .is_none_or(|end| end > self.data.len())
        {
            bail!("truncated .pfc file");
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32s<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = self.f32()?;
        }
        Ok(values)
    }
    fn string(&mut self) -> Result<String> {
        let len = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(len)?).into_owned())
    }
}

/// Decode `.pfc` v3 or v4 bytes (dispatch on the header
/// version; both paths verify checksum, limits and IR before
/// returning). v3 files keep working unchanged.
pub fn decode(data: &[u8]) -> Result<Program> {
    match bytecode_version(data)? {
        BYTECODE_V3 => decode_v3(data),
        BYTECODE_V4 => decode_v4(data),
        other => bail!("unsupported .pfc format version {other} (expected 3 or 4)"),
    }
}

fn decode_v3(data: &[u8]) -> Result<Program> {
    if data.len() < 32 {
        bail!("not a .pfc file (too small)");
    }
    let (body, checksum) = data.split_at(data.len() - 32);
    if blake3::hash(body).as_bytes() != checksum {
        bail!(".pfc checksum mismatch (file corrupted or modified)");
    }
    let mut r = Reader { data: body, pos: 0 };
    if r.take(4)? != MAGIC {
        bail!("not a .pfc file (bad magic)");
    }
    let version = r.u16()?;
    if version != FORMAT_VERSION {
        bail!("unsupported .pfc format version {version} (expected {FORMAT_VERSION})");
    }
    let width = r.u32()?;
    let height = r.u32()?;
    let seed = r.u64()?;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        bail!("error[E0801]: invalid resolution in .pfc: {width}x{height}");
    }
    let background = r.f32s::<3>()?;
    let name = r.string()?;
    let export_text = r.string()?;
    let export = if export_text.is_empty() {
        None
    } else {
        Some(export_text)
    };
    let palette_count = r.u8()?;
    let mut palettes = Vec::new();
    for _ in 0..palette_count {
        let palette_name = r.string()?;
        let stop_count = r.u8()?;
        let mut stops = Vec::new();
        for _ in 0..stop_count {
            stops.push(r.f32s::<3>()?);
        }
        palettes.push((palette_name, stops));
    }
    let param_count = r.u8()?;
    let mut params = Vec::new();
    for _ in 0..param_count {
        let param_name = r.string()?;
        let ty = r.string()?;
        let default = r.string()?;
        let [min, max] = r.f32s::<2>()?;
        params.push(ParamInfo {
            name: param_name,
            public: false,
            ty,
            default,
            min: if min.is_nan() { None } else { Some(min) },
            max: if max.is_nan() { None } else { Some(max) },
        });
    }
    let effect_count = r.u8()?;
    let mut effects = Vec::new();
    for _ in 0..effect_count {
        effects.push((r.string()?, r.f32()?));
    }
    let metadata_count = r.u8()?;
    let mut metadata = Vec::new();
    for _ in 0..metadata_count {
        metadata.push((r.string()?, r.string()?));
    }
    let particles = if r.u8()? == 1 {
        let count = r.u32()?;
        let particle_seed = r.u64()?;
        let steps = r.u32()?;
        let [size, opacity, flow] = r.f32s::<3>()?;
        let color = r.f32s::<3>()?;
        if count > 2_000_000 || steps > 10_000 {
            bail!("error[E0801]: particle limits exceeded in .pfc");
        }
        Some(ParticleSpec {
            count,
            seed: particle_seed,
            size,
            color,
            opacity,
            steps,
            flow,
        })
    } else {
        None
    };
    let simulation = if r.u8()? == 1 {
        let resolution = r.u32()?;
        let iterations = r.u32()?;
        let sim_seed = r.u64()?;
        let [feed, kill] = r.f32s::<2>()?;
        if resolution > 1024 || iterations > 20_000 {
            bail!("error[E0801]: simulation limits exceeded in .pfc");
        }
        Some(SimSpec {
            resolution,
            iterations,
            feed,
            kill,
            seed: sim_seed,
            ..Default::default()
        })
    } else {
        None
    };
    let scene3d = if r.u8()? == 1 {
        let camera_pos = r.f32s::<3>()?;
        let camera_target = r.f32s::<3>()?;
        let [focal, env_intensity, aperture, focus_distance] = r.f32s::<4>()?;
        let samples = r.u32()?;
        if !aperture.is_finite()
            || !(0.0..=2.0).contains(&aperture)
            || !focus_distance.is_finite()
            || focus_distance < 0.0
            || samples > 64
        {
            bail!("error[E0801]: invalid camera aperture/focus/samples in .pfc");
        }
        let env_color = r.f32s::<3>()?;
        let material_count = r.u8()?;
        let mut materials = Vec::new();
        for _ in 0..material_count {
            let material_name = r.string()?;
            let base_color = r.f32s::<3>()?;
            let emissive = r.f32s::<3>()?;
            let [metallic, roughness, ior, transmission] = r.f32s::<4>()?;
            if !ior.is_finite()
                || !(1.0..=3.0).contains(&ior)
                || !(0.0..=1.0).contains(&transmission)
            {
                bail!("error[E0801]: invalid material ior/transmission in .pfc");
            }
            let texture = match r.u8()? {
                0 => None,
                1 => {
                    let registers = r.u16()?;
                    let flags = r.u8()?;
                    if flags > 3 {
                        bail!("invalid texture flags in .pfc: {flags}");
                    }
                    let has_height = flags & 1 != 0;
                    let has_albedo = flags & 2 != 0;
                    let count = r.u32()? as usize;
                    if registers == 0 || registers > 8192 || count == 0 || count > 100_000 {
                        bail!(
                            "error[E0801]: invalid texture program size in .pfc: \
                             {registers} registers, {count} instructions"
                        );
                    }
                    if count > r.remaining() {
                        bail!("error[E0801]: truncated .pfc: instruction count exceeds file size");
                    }
                    let mut instrs = Vec::with_capacity(count);
                    for _ in 0..count {
                        instrs.push(decode_instr(&mut r)?);
                    }
                    // The flags must agree with the program they describe.
                    let actual_height =
                        instrs.iter().any(|i| matches!(i, Instr::StoreOutput(0, _)));
                    let actual_albedo = instrs.iter().any(|i| matches!(i, Instr::StoreColor(_)));
                    if actual_height != has_height || actual_albedo != has_albedo {
                        bail!("texture flags disagree with program in .pfc");
                    }
                    Some(TextureProgram {
                        instrs,
                        registers,
                        has_height,
                        has_albedo,
                    })
                }
                other => bail!("invalid texture flag in .pfc: {other}"),
            };
            materials.push(MaterialSpec {
                name: material_name,
                public: false,
                base_color,
                metallic,
                roughness,
                emissive,
                ior,
                transmission,
                texture_stmts: Vec::new(),
                texture,
            });
        }
        let object_count = r.u8()?;
        let mut objects = Vec::new();
        for _ in 0..object_count {
            let kind = r.string()?;
            let material = r.string()?;
            let position = r.f32s::<3>()?;
            let size = r.f32s::<3>()?;
            let [radius, height] = r.f32s::<2>()?;
            objects.push(Object3d {
                kind,
                position,
                size,
                radius,
                height,
                material,
            });
        }
        let light_count = r.u8()?;
        let mut lights = Vec::new();
        for _ in 0..light_count {
            let position = r.f32s::<3>()?;
            let color = r.f32s::<3>()?;
            let intensity = r.f32()?;
            lights.push(Light3d {
                position,
                color,
                intensity,
            });
        }
        Some(Scene3d {
            camera_pos,
            camera_target,
            focal,
            aperture,
            focus_distance,
            samples,
            env_color,
            env_intensity,
            objects,
            lights,
            materials,
        })
    } else {
        None
    };
    let layer_count = r.u8()?;
    let mut layers = Vec::new();
    for _ in 0..layer_count {
        let layer_name = r.string()?;
        let blend = r.string()?;
        let opacity = r.f32()?;
        let registers = r.u16()?;
        if registers == 0 || registers > 8192 {
            bail!("error[E0801]: invalid register count in .pfc: {registers}");
        }
        let count = r.u32()? as usize;
        if count > 100_000 {
            bail!("error[E0801]: instruction count too large in .pfc: {count}");
        }
        if count > r.remaining() {
            bail!("error[E0801]: truncated .pfc: instruction count exceeds file size");
        }
        let mut instrs = Vec::with_capacity(count);
        for _ in 0..count {
            instrs.push(decode_instr(&mut r)?);
        }
        layers.push(Layer {
            name: layer_name,
            blend,
            opacity,
            instrs,
            registers,
            target: None,
            depends: Vec::new(),
            mask: None,
        });
    }
    if r.pos != body.len() {
        bail!("trailing bytes in .pfc file");
    }
    let program = Program {
        name,
        width,
        height,
        seed,
        export,
        background,
        layers,
        palettes,
        params,
        effects,
        metadata,
        particles,
        simulation,
        fields: Vec::new(),
        particle_seed: crate::noise::derive_seed(seed, "particle"),
        animation: None,
        export_sequence: None,
        scene3d,
        textures: Vec::new(),
        render_targets: Vec::new(),
        debug: DebugInfo::default(),
    };
    verify(&program)?;
    Ok(program)
}

fn decode_instr(r: &mut Reader) -> Result<Instr> {
    Ok(match r.u8()? {
        1 => Instr::ConstFloat(r.u16()?, r.f32()?),
        2 => Instr::ConstColor(r.u16()?, r.f32s::<3>()?),
        3 => Instr::LoadUv(r.u16()?),
        4 => Instr::LoadCenteredUv(r.u16()?),
        5 => Instr::Move(r.u16()?, r.u16()?),
        6 => Instr::Neg(r.u16()?, r.u16()?),
        7 => Instr::Add(r.u16()?, r.u16()?, r.u16()?),
        8 => Instr::Sub(r.u16()?, r.u16()?, r.u16()?),
        9 => Instr::Mul(r.u16()?, r.u16()?, r.u16()?),
        10 => Instr::Div(r.u16()?, r.u16()?, r.u16()?),
        11 => Instr::Mod(r.u16()?, r.u16()?, r.u16()?),
        12 => Instr::Member(r.u16()?, r.u16()?, r.u8()?),
        14 => {
            let out = r.u16()?;
            let builtin = r.u8()?;
            let argc = r.u8()?;
            let args = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
            if builtin as usize >= BUILTIN_SIGS.len() {
                bail!("invalid builtin index in .pfc: {builtin}");
            }
            Instr::CallBuiltin(out, builtin, args, argc)
        }
        15 => Instr::StoreColor(r.u16()?),
        16 => Instr::LoadSeed(r.u16()?),
        17 => Instr::Not(r.u16()?, r.u16()?),
        18 => {
            let out = r.u16()?;
            let code = r.u8()?;
            Instr::Cmp(out, code, r.u16()?, r.u16()?)
        }
        19 => Instr::And(r.u16()?, r.u16()?, r.u16()?),
        20 => Instr::Or(r.u16()?, r.u16()?, r.u16()?),
        21 => {
            let out = r.u16()?;
            let palette = r.u8()?;
            Instr::PaletteSample(out, palette, r.u16()?)
        }
        22 => Instr::SampleField(r.u16()?, r.u16()?),
        23 => Instr::Jump(r.u32()?),
        24 => Instr::JumpIfFalse(r.u16()?, r.u32()?),
        25 => Instr::StoreAlpha(r.u16()?),
        26 => {
            let kind = r.u8()?;
            if kind > 2 {
                bail!("invalid surface output kind in .pfc: {kind}");
            }
            Instr::StoreOutput(kind, r.u16()?)
        }
        27 => Instr::LoadSurfacePos(r.u16()?),
        28 => Instr::LoadSurfaceNormal(r.u16()?),
        32 | 33 => bail!(
            "density field opcode in .pfc v3 file \
             (requires bytecode v4); render from the .pf source"
        ),
        31 => bail!(
            "render target sample opcode in .pfc v3 file \
             (requires bytecode v4); render from the .pf source"
        ),
        30 => bail!(
            "texture sample opcode in .pfc v3 file \
             (requires bytecode v4); render from the .pf source"
        ),
        29 => bail!(
            "animation time/frame/fps opcode in .pfc v3 file \
             (requires bytecode v4); render from the .pf source"
        ),
        other => bail!("invalid opcode in .pfc: {other}"),
    })
}

pub(crate) fn verify(program: &Program) -> Result<()> {
    if program.fields.len() > bl::MAX_FIELDS {
        bail!("too many fields (max {})", bl::MAX_FIELDS);
    }
    for field in &program.fields {
        verify_instrs(
            &field.instrs,
            field.registers,
            program.palettes.len(),
            program.textures.len(),
            program.render_targets.len(),
            program.fields.len(),
            false,
        )?;
        if !field.instrs.iter().any(|i| matches!(i, Instr::Splat(..))) {
            bail!("field '{}' never emits a splat", field.name);
        }
        if field
            .instrs
            .iter()
            .any(|i| matches!(i, Instr::StoreColor(_) | Instr::StoreAlpha(_)))
        {
            bail!("field '{}' stores a color (use emit)", field.name);
        }
    }
    for layer in &program.layers {
        if layer.instrs.iter().any(|i| matches!(i, Instr::Splat(..))) {
            bail!("layer '{}' emits a splat outside a field block", layer.name);
        }
        verify_instrs(
            &layer.instrs,
            layer.registers,
            program.palettes.len(),
            program.textures.len(),
            program.render_targets.len(),
            program.fields.len(),
            false,
        )?;
        if !layer
            .instrs
            .iter()
            .any(|i| matches!(i, Instr::StoreColor(_)))
        {
            bail!("layer '{}' never stores a color", layer.name);
        }
    }
    // Render-graph structure (decoded programs included):
    // passes write declared targets/screen, deps/masks/samples
    // reference earlier-written targets.
    if program.render_targets.len() > 32 {
        bail!("too many render targets (max 32)");
    }
    {
        let mut written: HashSet<&str> = HashSet::new();
        let mut has_pass = false;
        let mut has_screen = false;
        for layer in &program.layers {
            if let Some(target) = &layer.target {
                has_pass = true;
                if target == "screen" {
                    has_screen = true;
                } else if !program.render_targets.iter().any(|t| t == target) {
                    bail!(
                        "pass '{}' writes undeclared render target '{target}'",
                        layer.name
                    );
                }
                for dep in layer.depends.iter().chain(layer.mask.iter()) {
                    if !written.contains(dep.as_str()) {
                        bail!("pass '{}' depends on unwritten target '{dep}'", layer.name);
                    }
                }
                for instr in &layer.instrs {
                    if let Instr::SampleTarget(_, index, _, _) = instr {
                        let name = &program.render_targets[*index as usize];
                        if !written.contains(name.as_str()) {
                            bail!("pass '{}' samples unwritten target '{name}'", layer.name);
                        }
                    }
                }
                if target != "screen" {
                    written.insert(target.as_str());
                }
            }
        }
        if has_pass && !has_screen {
            bail!("render graph needs a pass writing `screen`");
        }
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                verify_instrs(
                    &texture.instrs,
                    texture.registers,
                    program.palettes.len(),
                    program.textures.len(),
                    program.render_targets.len(),
                    program.fields.len(),
                    true,
                )?;
                if !texture
                    .instrs
                    .iter()
                    .any(|i| matches!(i, Instr::StoreColor(_) | Instr::StoreOutput(..)))
                {
                    bail!(
                        "texture of material '{}' never stores an output",
                        material.name
                    );
                }
            }
        }
    }
    Ok(())
}

fn verify_instrs(
    instrs: &[Instr],
    registers: u16,
    palette_count: usize,
    texture_count: usize,
    target_count: usize,
    field_count: usize,
    allow_surface_output: bool,
) -> Result<()> {
    let check = |reg: u16| -> Result<()> {
        if reg >= registers {
            bail!("register {reg} out of range ({registers} registers)");
        }
        Ok(())
    };
    for instr in instrs {
        match *instr {
            Instr::ConstFloat(r, _)
            | Instr::ConstColor(r, _)
            | Instr::LoadUv(r)
            | Instr::LoadCenteredUv(r)
            | Instr::LoadSurfacePos(r)
            | Instr::LoadSurfaceNormal(r)
            | Instr::LoadSeed(r) => check(r)?,
            Instr::LoadTime(r, kind) => {
                check(r)?;
                if kind > 3 {
                    bail!("invalid input kind {kind} (0=time, 1=frame, 2=fps, 3=aspect)");
                }
            }
            Instr::Splat(a, b, c) => {
                check(a)?;
                check(b)?;
                check(c)?;
            }
            Instr::SampleNamedField(a, field, b) => {
                check(a)?;
                check(b)?;
                if field as usize >= field_count {
                    bail!("field index {field} out of range");
                }
            }
            Instr::SampleTexture(a, texture, b, kind) => {
                check(a)?;
                check(b)?;
                if texture as usize >= texture_count {
                    bail!("texture index {texture} out of range");
                }
                if kind > 1 {
                    bail!("invalid texture sample kind {kind} (0=color, 1=vec4)");
                }
            }
            Instr::SampleTarget(a, target, b, kind) => {
                check(a)?;
                check(b)?;
                if target as usize >= target_count {
                    bail!("render target index {target} out of range");
                }
                if kind > 1 {
                    bail!("invalid render target sample kind {kind} (0=color, 1=vec4)");
                }
            }
            Instr::Move(a, b) | Instr::Neg(a, b) | Instr::Not(a, b) | Instr::SampleField(a, b) => {
                check(a)?;
                check(b)?;
            }
            Instr::Member(a, b, index) => {
                check(a)?;
                check(b)?;
                if index > 3 {
                    bail!("member index {index} out of range (0..=3)");
                }
            }
            Instr::PaletteSample(a, palette, b) => {
                check(a)?;
                check(b)?;
                if palette as usize >= palette_count {
                    bail!("palette index {palette} out of range");
                }
            }
            Instr::Add(a, b, c)
            | Instr::Sub(a, b, c)
            | Instr::Mul(a, b, c)
            | Instr::Div(a, b, c)
            | Instr::Mod(a, b, c)
            | Instr::And(a, b, c)
            | Instr::Or(a, b, c) => {
                check(a)?;
                check(b)?;
                check(c)?;
            }
            Instr::Cmp(a, code, b, c) => {
                check(a)?;
                check(b)?;
                check(c)?;
                if code > 5 {
                    bail!("comparison code {code} out of range (0..=5)");
                }
            }
            Instr::CallBuiltin(out, builtin, args, argc) => {
                check(out)?;
                let Some(sig) = BUILTIN_SIGS.get(builtin as usize) else {
                    bail!("invalid builtin index in .pfc: {builtin}");
                };
                if (argc as usize) < sig.min_args() || (argc as usize) > sig.max_args() {
                    bail!(
                        "builtin '{}' called with {argc} arguments (expected {}..={})",
                        sig.name,
                        sig.min_args(),
                        sig.max_args()
                    );
                }
                for arg in &args[..argc.min(4) as usize] {
                    check(*arg)?;
                }
            }
            Instr::Jump(target) => {
                if target as usize > instrs.len() {
                    bail!("jump target {target} out of range");
                }
            }
            Instr::JumpIfFalse(r, target) => {
                check(r)?;
                if target as usize > instrs.len() {
                    bail!("jump target {target} out of range");
                }
            }
            Instr::StoreColor(r) | Instr::StoreAlpha(r) => check(r)?,
            Instr::StoreOutput(kind, r) => {
                if !allow_surface_output {
                    bail!("surface output instruction outside a material texture");
                }
                if kind > 2 {
                    bail!("invalid surface output kind: {kind}");
                }
                check(r)?;
            }
        }
    }
    verify_definite_init(instrs, registers)
}

/// Definite-initialization dataflow (bytecode v4 verifier
/// hardening, applied to v3 too): every register read on a
/// reachable path must be written on *all* paths reaching the
/// read. Intersection meet over CFG predecessors; unreachable
/// instructions are exempt (the optimizer may leave dead code).
/// Work is bounded: streams whose bitset state would exceed
/// the budget are rejected instead of exhausting memory.
fn verify_definite_init(instrs: &[Instr], registers: u16) -> Result<()> {
    if instrs.is_empty() {
        return Ok(());
    }
    let words = (registers as usize).div_ceil(64).max(1);
    if instrs
        .len()
        .checked_mul(words)
        .is_none_or(|n| n > 2_000_000)
    {
        bail!(
            "error[E0801]: instruction stream too complex to verify              ({} instructions x {registers} registers)",
            instrs.len()
        );
    }
    let successors = |index: usize| -> Vec<usize> {
        match instrs[index] {
            Instr::Jump(target) => vec![target as usize],
            Instr::JumpIfFalse(_, target) => vec![index + 1, target as usize],
            _ => vec![index + 1],
        }
    };
    // Reachability from entry (index == len is the exit node).
    let mut reachable = vec![false; instrs.len() + 1];
    let mut stack = vec![0usize];
    while let Some(index) = stack.pop() {
        if index > instrs.len() || reachable[index] {
            continue;
        }
        reachable[index] = true;
        if index < instrs.len() {
            stack.extend(successors(index));
        }
    }
    // in_sets[i] = registers initialized on every path to i.
    // None = not yet reached by the dataflow (treated as top).
    let mut in_sets: Vec<Option<Vec<u64>>> = vec![None; instrs.len() + 1];
    in_sets[0] = Some(vec![0; words]);
    let mut worklist = vec![0usize];
    let mut queued = vec![false; instrs.len() + 1];
    queued[0] = true;
    while let Some(index) = worklist.pop() {
        queued[index] = false;
        if index >= instrs.len() {
            continue;
        }
        let Some(mut out) = in_sets[index].clone() else {
            continue;
        };
        if let Some(dest) = instr_dest(instrs[index]) {
            out[dest as usize / 64] |= 1u64 << (dest % 64);
        }
        for succ in successors(index) {
            if succ > instrs.len() {
                continue;
            }
            let changed = match &mut in_sets[succ] {
                None => {
                    in_sets[succ] = Some(out.clone());
                    true
                }
                Some(existing) => {
                    let mut changed = false;
                    for (slot, incoming) in existing.iter_mut().zip(&out) {
                        let met = *slot & incoming;
                        if met != *slot {
                            *slot = met;
                            changed = true;
                        }
                    }
                    changed
                }
            };
            if changed && !queued[succ] {
                queued[succ] = true;
                worklist.push(succ);
            }
        }
    }
    for (index, instr) in instrs.iter().enumerate() {
        if !reachable[index] {
            continue;
        }
        let Some(in_set) = &in_sets[index] else {
            continue;
        };
        for source in instr_sources(*instr) {
            if in_set[source as usize / 64] >> (source % 64) & 1 == 0 {
                bail!(
                    "error[E0801]: register {source} may be read before                      initialization at instruction {index}"
                );
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Bytecode (.pfc) format v4 (V3 P3): sectioned, stable opcode IDs.
//
// Header (32 bytes): magic `PFBC`, u16 format version (=4),
// u16 header length (=32), u32 feature flags, u32 target
// requirements, u32 compiler version (major<<16|minor<<8|patch),
// u32 language version, u64 payload length. Then the payload:
// sections of (u32 id, u32 length, bytes); an id with the top bit
// set is optional (skipped when unknown), any other unknown id,
// unknown feature flag or unknown target bit is rejected. A
// 32-byte BLAKE3 checksum of header+payload trails the file.
//
// Opcode IDs are stable and never reused: 1..=29 keep their v3
// meanings (13 was never assigned and stays reserved), 29
// LoadTime and builtin ids >= 67 (animation helpers) are valid
// in v4 under FEATURE_ANIMATION. New opcodes append: 30
// SampleTexture, 31 SampleTarget (texture/render-graph slices).
// Builtin ids are the append-only BUILTIN_SIGS order.
//
// Sections: 1 meta, 2 typed constants, 3 string table,
// 4 palettes, 5 params, 6 effects, 7 metadata, 8 resources,
// 9 scene3d, 10 layers, 11 functions, 12 modules, 13 debug
// source map, 14 explicit limits, 15 animation. All counts are
// validated against hard caps and remaining bytes before any
// allocation sized by them.
// ---------------------------------------------------------------------------

pub const BYTECODE_V3: u16 = 3;
pub const BYTECODE_V4: u16 = 4;
pub const FEATURE_ANIMATION: u32 = 1 << 0;
pub const FEATURE_TEXTURES: u32 = 1 << 1;
pub const FEATURE_RENDER_GRAPH: u32 = 1 << 2;
pub const FEATURE_GEOMETRY: u32 = 1 << 3;
/// Density fields, extended simulation, salted-noise builtins
/// (ids >= 85) and the `aspect` input (LoadTime kind 3).
pub const FEATURE_FIELDS: u32 = 1 << 4;
const FEATURE_KNOWN: u32 =
    FEATURE_ANIMATION | FEATURE_TEXTURES | FEATURE_RENDER_GRAPH | FEATURE_GEOMETRY | FEATURE_FIELDS;
/// Target requirement bit 0: the CPU register VM semantics.
const TARGET_CPU_VM: u32 = 1 << 0;
const TARGET_KNOWN: u32 = TARGET_CPU_VM;

/// Explicit hard caps for `.pfc` decoding/verification. The v4
/// limits section repeats these; a file declaring a larger
/// limit than the hard cap is rejected.
pub mod bytecode_limits {
    pub const MAX_STRING_BYTES: usize = 1 << 20;
    pub const MAX_STRINGS: usize = 65_536;
    pub const MAX_MODULES: usize = 256;
    pub const MAX_FUNCTIONS: usize = 4_096;
    pub const MAX_LAYERS: usize = 64;
    pub const MAX_INSTRUCTIONS: usize = 100_000;
    pub const MAX_REGISTERS: u16 = 8_192;
    pub const MAX_PALETTES: usize = 64;
    pub const MAX_PALETTE_STOPS: usize = 64;
    pub const MAX_PARAMS: usize = 256;
    pub const MAX_EFFECTS: usize = 64;
    pub const MAX_METADATA: usize = 256;
    pub const MAX_TEXTURES: usize = 64;
    pub const MAX_RENDER_TARGETS: usize = 32;
    pub const MAX_FIELDS: usize = 16;
    pub const MAX_ARRAY_LEN: usize = 64;
    pub const MAX_SIM_RESOLUTION: u32 = 1_024;
    pub const MAX_SIM_ITERATIONS: u32 = 20_000;
    pub const MAX_PARTICLES: u32 = 2_000_000;
    pub const MAX_CONSTANTS: usize = 262_144;
    pub const MAX_SOURCE_MAP: usize = 262_144;
}
use bytecode_limits as bl;

fn compiler_version_packed() -> u32 {
    let mut parts = env!("CARGO_PKG_VERSION").split('.');
    let mut next = || {
        parts
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .unwrap_or(0)
    };
    (next() << 16) | (next() << 8) | next()
}

/// Feature flags a program requires, derived from its contents.
pub fn program_features(program: &Program) -> u32 {
    let mut features = 0;
    if program.animation.is_some() || program.export_sequence.is_some() {
        features |= FEATURE_ANIMATION;
    }
    if !program.textures.is_empty() {
        features |= FEATURE_TEXTURES;
    }
    if !program.render_targets.is_empty() || program.layers.iter().any(|l| l.target.is_some()) {
        features |= FEATURE_RENDER_GRAPH;
    }
    if !program.fields.is_empty()
        || program
            .simulation
            .as_ref()
            .is_some_and(|sim| sim.is_extended())
    {
        features |= FEATURE_FIELDS;
    }
    let mut scan = |instrs: &[Instr]| {
        for instr in instrs {
            match instr {
                Instr::LoadTime(_, 3) => features |= FEATURE_FIELDS,
                Instr::LoadTime(..) => features |= FEATURE_ANIMATION,
                Instr::SampleTexture(..) => features |= FEATURE_TEXTURES,
                Instr::SampleTarget(..) => features |= FEATURE_RENDER_GRAPH,
                Instr::Splat(..) | Instr::SampleNamedField(..) => {
                    features |= FEATURE_FIELDS;
                }
                Instr::CallBuiltin(_, builtin, _, _) if *builtin >= 85 => {
                    features |= FEATURE_FIELDS;
                }
                Instr::CallBuiltin(_, builtin, _, _) if *builtin >= 75 => {
                    features |= FEATURE_GEOMETRY;
                }
                Instr::CallBuiltin(_, builtin, _, _) if *builtin >= 67 => {
                    features |= FEATURE_ANIMATION;
                }
                // Salted noise calls (argc beyond the original
                // signature) need the fields feature so older
                // decoders reject instead of misreading.
                Instr::CallBuiltin(_, builtin, _, argc)
                    if matches!(
                        (*builtin, *argc),
                        (15, 2) | (16, 3) | (36, 2) | (37, 3) | (38, 2) | (51, 3)
                    ) =>
                {
                    features |= FEATURE_FIELDS;
                }
                _ => {}
            }
        }
    };
    for layer in &program.layers {
        scan(&layer.instrs);
    }
    for field in &program.fields {
        scan(&field.instrs);
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                scan(&texture.instrs);
            }
        }
    }
    features
}

/// Format version of a `.pfc` byte string, without decoding it.
pub fn bytecode_version(data: &[u8]) -> Result<u16> {
    if data.len() < 6 || &data[..4] != MAGIC {
        bail!("not a .pfc file (bad magic)");
    }
    Ok(u16::from_le_bytes([data[4], data[5]]))
}

/// Encode in the requested format (3 or 4). v3 fails clearly
/// when the program uses features v3 cannot represent.
pub fn encode_format(program: &Program, format: u16) -> Result<Vec<u8>> {
    match format {
        BYTECODE_V3 => encode_v3_checked(program),
        BYTECODE_V4 => encode_checked(program),
        other => bail!("unsupported .pfc format version {other} (expected 3 or 4)"),
    }
}

/// Convert `.pfc` bytes between formats. Decoding verifies the
/// input first; converting to v3 fails clearly when semantics
/// cannot be preserved (animation, textures, render graph,
/// geometry builtins) instead of silently dropping features.
pub fn convert_bytes(data: &[u8], to: u16) -> Result<Vec<u8>> {
    let program = decode(data)?;
    encode_format(&program, to)
        .map_err(|error| anyhow::anyhow!("cannot convert to .pfc v{to}: {error}"))
}

#[derive(Default)]
struct BWriter(Vec<u8>);
impl BWriter {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32s(&mut self, values: &[f32]) {
        for v in values {
            self.f32(*v);
        }
    }
}

/// Typed constant table entry (v4 section 2). Tags: 1 float,
/// 2 color, 3 int, 4 bool, 5 string-table index. Instruction
/// constants reference entries by index; the decoder checks the
/// tag matches the opcode.
#[derive(Clone, Copy, PartialEq)]
enum TypedConst {
    Float(f32),
    Color([f32; 3]),
}

fn collect_constants(program: &Program) -> Vec<TypedConst> {
    let mut constants: Vec<TypedConst> = Vec::new();
    let push = |c: TypedConst, constants: &mut Vec<TypedConst>| {
        let key = match c {
            TypedConst::Float(v) => (1u8, [v.to_bits(), 0, 0]),
            TypedConst::Color(rgb) => (2u8, [rgb[0].to_bits(), rgb[1].to_bits(), rgb[2].to_bits()]),
        };
        if !constants.iter().any(|existing| {
            let existing_key = match existing {
                TypedConst::Float(v) => (1u8, [v.to_bits(), 0, 0]),
                TypedConst::Color(rgb) => {
                    (2u8, [rgb[0].to_bits(), rgb[1].to_bits(), rgb[2].to_bits()])
                }
            };
            existing_key == key
        }) {
            constants.push(c);
        }
    };
    let scan = |instrs: &[Instr], constants: &mut Vec<TypedConst>| {
        for instr in instrs {
            match *instr {
                Instr::ConstFloat(_, v) => push(TypedConst::Float(v), constants),
                Instr::ConstColor(_, rgb) => push(TypedConst::Color(rgb), constants),
                _ => {}
            }
        }
    };
    for layer in &program.layers {
        scan(&layer.instrs, &mut constants);
    }
    for field in &program.fields {
        scan(&field.instrs, &mut constants);
    }
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            if let Some(texture) = &material.texture {
                scan(&texture.instrs, &mut constants);
            }
        }
    }
    constants
}

fn typed_const_index(constants: &[TypedConst], needle: TypedConst) -> u32 {
    constants
        .iter()
        .position(|c| match (*c, needle) {
            (TypedConst::Float(a), TypedConst::Float(b)) => a.to_bits() == b.to_bits(),
            (TypedConst::Color(a), TypedConst::Color(b)) => {
                a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
            }
            _ => false,
        })
        .expect("constant collected") as u32
}

fn encode_instr_v4(out: &mut BWriter, instr: &Instr, constants: &[TypedConst]) {
    match *instr {
        Instr::ConstFloat(r, v) => {
            out.u8(1);
            out.u16(r);
            out.u32(typed_const_index(constants, TypedConst::Float(v)));
        }
        Instr::ConstColor(r, rgb) => {
            out.u8(2);
            out.u16(r);
            out.u32(typed_const_index(constants, TypedConst::Color(rgb)));
        }
        other => {
            let mut bytes = Vec::new();
            encode_instr(&mut bytes, &other);
            out.0.extend_from_slice(&bytes);
        }
    }
}

/// Encode `.pfc` v4 (the default `encode`). Assumes a verified
/// program, like the v3 encoder; use `encode_checked` to verify.
pub fn encode_v4(program: &Program) -> Vec<u8> {
    // String table: intern every string the sections reference.
    let mut strings: Vec<String> = vec![String::new()];
    let intern = |text: &str, strings: &mut Vec<String>| -> u32 {
        match strings.iter().position(|s| s == text) {
            Some(index) => index as u32,
            None => {
                strings.push(text.to_string());
                (strings.len() - 1) as u32
            }
        }
    };
    let name = intern(&program.name, &mut strings);
    let export = intern(program.export.as_deref().unwrap_or(""), &mut strings);
    let sequence = intern(
        program.export_sequence.as_deref().unwrap_or(""),
        &mut strings,
    );
    let palette_names: Vec<u32> = program
        .palettes
        .iter()
        .map(|(n, _)| intern(n, &mut strings))
        .collect();
    let param_strings: Vec<(u32, u32, u32)> = program
        .params
        .iter()
        .map(|p| {
            (
                intern(&p.name, &mut strings),
                intern(&p.ty, &mut strings),
                intern(&p.default, &mut strings),
            )
        })
        .collect();
    let effect_names: Vec<u32> = program
        .effects
        .iter()
        .map(|(n, _)| intern(n, &mut strings))
        .collect();
    let metadata_strings: Vec<(u32, u32)> = program
        .metadata
        .iter()
        .map(|(k, v)| (intern(k, &mut strings), intern(v, &mut strings)))
        .collect();
    let layer_strings: Vec<(u32, u32)> = program
        .layers
        .iter()
        .map(|l| {
            (
                intern(&l.name, &mut strings),
                intern(&l.blend, &mut strings),
            )
        })
        .collect();
    let module_strings: Vec<u32> = program
        .debug
        .modules
        .iter()
        .map(|m| intern(m, &mut strings))
        .collect();
    let function_strings: Vec<(u32, u32)> = program
        .debug
        .functions
        .iter()
        .map(|(n, m)| (intern(n, &mut strings), intern(m, &mut strings)))
        .collect();
    let mut material_strings: Vec<u32> = Vec::new();
    let mut object_strings: Vec<(u32, u32)> = Vec::new();
    if let Some(scene) = &program.scene3d {
        for material in &scene.materials {
            material_strings.push(intern(&material.name, &mut strings));
        }
        for object in &scene.objects {
            object_strings.push((
                intern(&object.kind, &mut strings),
                intern(&object.material, &mut strings),
            ));
        }
    }
    let texture_strings: Vec<(u32, u32, u32)> = program
        .textures
        .iter()
        .map(|t| {
            (
                intern(&t.name, &mut strings),
                intern(t.path.as_deref().unwrap_or(""), &mut strings),
                intern(t.procedural.as_deref().unwrap_or(""), &mut strings),
            )
        })
        .collect();
    let target_strings: Vec<u32> = program
        .render_targets
        .iter()
        .map(|t| intern(t, &mut strings))
        .collect();
    let field_strings: Vec<u32> = program
        .fields
        .iter()
        .map(|f| intern(&f.name, &mut strings))
        .collect();
    let pass_strings: Vec<(u32, Vec<u32>, u32)> = program
        .layers
        .iter()
        .map(|l| {
            (
                intern(l.target.as_deref().unwrap_or(""), &mut strings),
                l.depends.iter().map(|d| intern(d, &mut strings)).collect(),
                intern(l.mask.as_deref().unwrap_or(""), &mut strings),
            )
        })
        .collect();
    let constants = collect_constants(program);

    let mut sections: Vec<(u32, Vec<u8>)> = Vec::new();
    // 1 meta
    let mut w = BWriter::default();
    w.u32(program.width);
    w.u32(program.height);
    w.u64(program.seed);
    w.f32s(&program.background);
    w.u32(name);
    w.u32(export);
    sections.push((1, w.0));
    // 15 animation
    let mut w = BWriter::default();
    match program.animation {
        Some(spec) => {
            w.u8(1);
            w.f32(spec.fps);
            w.u32(spec.frames);
        }
        None => w.u8(0),
    }
    w.u32(sequence);
    sections.push((15, w.0));
    // 2 typed constants
    let mut w = BWriter::default();
    w.u32(constants.len() as u32);
    for constant in &constants {
        match constant {
            TypedConst::Float(v) => {
                w.u8(1);
                w.f32(*v);
            }
            TypedConst::Color(rgb) => {
                w.u8(2);
                w.f32s(rgb);
            }
        }
    }
    sections.push((2, w.0));
    // 3 string table
    let mut w = BWriter::default();
    w.u32(strings.len() as u32);
    for text in &strings {
        w.u32(text.len() as u32);
        w.0.extend_from_slice(text.as_bytes());
    }
    sections.push((3, w.0));
    // 4 palettes
    let mut w = BWriter::default();
    w.u32(program.palettes.len() as u32);
    for (index, (_, stops)) in program.palettes.iter().enumerate() {
        w.u32(palette_names[index]);
        w.u32(stops.len() as u32);
        for stop in stops {
            w.f32s(stop);
        }
    }
    sections.push((4, w.0));
    // 5 params
    let mut w = BWriter::default();
    w.u32(program.params.len() as u32);
    for (index, param) in program.params.iter().enumerate() {
        let (n, ty, default) = param_strings[index];
        w.u32(n);
        w.u32(ty);
        w.u32(default);
        w.f32(param.min.unwrap_or(f32::NAN));
        w.f32(param.max.unwrap_or(f32::NAN));
        w.u8(u8::from(param.public));
    }
    sections.push((5, w.0));
    // 6 effects, 7 metadata
    let mut w = BWriter::default();
    w.u32(program.effects.len() as u32);
    for (index, (_, value)) in program.effects.iter().enumerate() {
        w.u32(effect_names[index]);
        w.f32(*value);
    }
    sections.push((6, w.0));
    let mut w = BWriter::default();
    w.u32(program.metadata.len() as u32);
    for (key, value) in &metadata_strings {
        w.u32(*key);
        w.u32(*value);
    }
    sections.push((7, w.0));
    // 8 resources: declared counts cross-checked on decode.
    let mut w = BWriter::default();
    w.u32(program.palettes.len() as u32);
    w.u32(program.textures.len() as u32); // textures
    w.u32(program.render_targets.len() as u32); // render targets
    match &program.particles {
        None => w.u8(0),
        Some(p) => {
            w.u8(1);
            w.u32(p.count);
            w.u64(p.seed);
            w.u32(p.steps);
            w.f32s(&[p.size, p.opacity, p.flow]);
            w.f32s(&p.color);
        }
    }
    match &program.simulation {
        None => w.u8(0),
        Some(s) => {
            w.u8(1);
            w.u32(s.resolution);
            w.u32(s.iterations);
            w.u64(s.seed);
            w.f32s(&[s.feed, s.kill]);
        }
    }
    sections.push((8, w.0));
    // 9 scene3d
    let mut w = BWriter::default();
    match &program.scene3d {
        None => w.u8(0),
        Some(scene) => {
            w.u8(1);
            w.f32s(&scene.camera_pos);
            w.f32s(&scene.camera_target);
            w.f32s(&[
                scene.focal,
                scene.env_intensity,
                scene.aperture,
                scene.focus_distance,
            ]);
            w.u32(scene.samples);
            w.f32s(&scene.env_color);
            w.u32(scene.materials.len() as u32);
            for (index, material) in scene.materials.iter().enumerate() {
                w.u32(material_strings[index]);
                w.f32s(&material.base_color);
                w.f32s(&material.emissive);
                w.f32s(&[
                    material.metallic,
                    material.roughness,
                    material.ior,
                    material.transmission,
                ]);
                w.u8(u8::from(material.public));
                match &material.texture {
                    None => w.u8(0),
                    Some(texture) => {
                        w.u8(1);
                        w.u16(texture.registers);
                        w.u8(u8::from(texture.has_height) | (u8::from(texture.has_albedo) << 1));
                        w.u32(texture.instrs.len() as u32);
                        for instr in &texture.instrs {
                            encode_instr_v4(&mut w, instr, &constants);
                        }
                    }
                }
            }
            w.u32(scene.objects.len() as u32);
            for (index, object) in scene.objects.iter().enumerate() {
                w.u32(object_strings[index].0);
                w.u32(object_strings[index].1);
                w.f32s(&object.position);
                w.f32s(&object.size);
                w.f32s(&[object.radius, object.height]);
            }
            w.u32(scene.lights.len() as u32);
            for light in &scene.lights {
                w.f32s(&light.position);
                w.f32s(&light.color);
                w.f32(light.intensity);
            }
        }
    }
    sections.push((9, w.0));
    // 10 layers
    let mut w = BWriter::default();
    w.u32(program.layers.len() as u32);
    for (index, layer) in program.layers.iter().enumerate() {
        w.u32(layer_strings[index].0);
        w.u32(layer_strings[index].1);
        w.f32(layer.opacity);
        w.u16(layer.registers);
        w.u32(layer.instrs.len() as u32);
        for instr in &layer.instrs {
            encode_instr_v4(&mut w, instr, &constants);
        }
    }
    sections.push((10, w.0));
    // 11 functions, 12 modules, 13 debug source map
    let mut w = BWriter::default();
    w.u32(function_strings.len() as u32);
    for (n, m) in &function_strings {
        w.u32(*n);
        w.u32(*m);
    }
    sections.push((11, w.0));
    let mut w = BWriter::default();
    w.u32(module_strings.len() as u32);
    for m in &module_strings {
        w.u32(*m);
    }
    sections.push((12, w.0));
    let mut w = BWriter::default();
    w.u32(program.debug.source_map.len() as u32);
    for entry in &program.debug.source_map {
        w.u16(entry.layer);
        w.u32(entry.instr);
        w.u32(entry.line);
        w.u32(entry.col);
    }
    sections.push((13, w.0));
    // 14 explicit limits (key, value); keys in bytecode-spec.
    let mut w = BWriter::default();
    let limits: [(u32, u32); 10] = [
        (1, bl::MAX_STRING_BYTES as u32),
        (2, bl::MAX_MODULES as u32),
        (3, bl::MAX_FUNCTIONS as u32),
        (4, bl::MAX_INSTRUCTIONS as u32),
        (5, u32::from(bl::MAX_REGISTERS)),
        (6, bl::MAX_ARRAY_LEN as u32),
        (7, bl::MAX_TEXTURES as u32),
        (8, bl::MAX_SIM_RESOLUTION),
        (9, bl::MAX_RENDER_TARGETS as u32),
        (10, bl::MAX_LAYERS as u32),
    ];
    w.u32(limits.len() as u32);
    for (key, value) in limits {
        w.u32(key);
        w.u32(value);
    }
    sections.push((14, w.0));

    // 16 textures: declarations + embedded linear pixels.
    let mut w = BWriter::default();
    w.u32(program.textures.len() as u32);
    for (index, texture) in program.textures.iter().enumerate() {
        w.u32(texture_strings[index].0);
        w.u32(texture_strings[index].1);
        w.u32(texture_strings[index].2);
        w.u8(match texture.color_space {
            TextureColorSpace::Srgb => 0,
            TextureColorSpace::Linear => 1,
        });
        w.u8(match texture.filter {
            TextureFilter::Nearest => 0,
            TextureFilter::Linear => 1,
        });
        w.u8(match texture.wrap {
            TextureWrap::Clamp => 0,
            TextureWrap::Repeat => 1,
            TextureWrap::Mirror => 2,
        });
        w.u32(texture.width);
        w.u32(texture.height);
        w.u32(texture.pixels.len() as u32);
        for pixel in &texture.pixels {
            w.f32s(pixel);
        }
    }
    sections.push((16, w.0));
    // 17 render targets, 18 pass info (per layer).
    let mut w = BWriter::default();
    w.u32(target_strings.len() as u32);
    for name in &target_strings {
        w.u32(*name);
    }
    sections.push((17, w.0));
    let mut w = BWriter::default();
    w.u32(pass_strings.len() as u32);
    for (target, depends, mask) in &pass_strings {
        w.u32(*target);
        w.u32(depends.len() as u32);
        for dep in depends {
            w.u32(*dep);
        }
        w.u32(*mask);
    }
    sections.push((18, w.0));
    // 19 density fields + extended simulation parameters.
    // Always written (possibly empty) so decoders can tell a
    // fields-aware file from an older v4 file.
    let mut w = BWriter::default();
    w.u32(program.fields.len() as u32);
    for (index, field) in program.fields.iter().enumerate() {
        w.u32(field_strings[index]);
        w.u32(field.width);
        w.u32(field.height);
        w.u16(field.registers);
        w.u32(field.instrs.len() as u32);
        for instr in &field.instrs {
            encode_instr_v4(&mut w, instr, &constants);
        }
    }
    match &program.simulation {
        None => w.u8(0),
        Some(sim) => {
            w.u8(1);
            w.u32(sim.height);
            w.u32(sim.seed_blobs);
            w.f32s(&[sim.diffusion_a, sim.diffusion_b]);
        }
    }
    sections.push((19, w.0));
    sections.sort_by_key(|(id, _)| *id);
    let payload_len: usize = sections.iter().map(|(_, body)| 8 + body.len()).sum();
    let mut out = Vec::with_capacity(32 + payload_len + 32);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&BYTECODE_V4.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&program_features(program).to_le_bytes());
    out.extend_from_slice(&TARGET_CPU_VM.to_le_bytes());
    out.extend_from_slice(&compiler_version_packed().to_le_bytes());
    out.extend_from_slice(&(3u32 << 16).to_le_bytes()); // language v3
    out.extend_from_slice(&(payload_len as u64).to_le_bytes());
    for (id, body) in &sections {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
    }
    let checksum = blake3::hash(&out);
    out.extend_from_slice(checksum.as_bytes());
    out
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    /// Read a u32 count and validate it against a hard cap and
    /// the bytes left (each entry needs at least `min_entry`
    /// bytes) *before* allocating anything sized by it.
    fn count(&mut self, cap: usize, min_entry: usize, what: &str) -> Result<usize> {
        let count = self.u32()? as usize;
        if count > cap {
            bail!("error[E0801]: {what} count {count} exceeds limit {cap} in .pfc");
        }
        if count
            .checked_mul(min_entry)
            .is_none_or(|need| need > self.remaining())
        {
            bail!("error[E0801]: truncated .pfc: {what} count {count} exceeds section size");
        }
        Ok(count)
    }
    fn done(&self, what: &str) -> Result<()> {
        if self.remaining() != 0 {
            bail!("error[E0801]: trailing bytes in .pfc {what} section");
        }
        Ok(())
    }
}

fn decode_instr_v4(r: &mut Reader, constants: &[TypedConst]) -> Result<Instr> {
    let opcode = r.u8()?;
    Ok(match opcode {
        1 => {
            let reg = r.u16()?;
            let index = r.u32()? as usize;
            match constants.get(index) {
                Some(TypedConst::Float(v)) => Instr::ConstFloat(reg, *v),
                _ => bail!("error[E0801]: constant {index} is not a float in .pfc v4"),
            }
        }
        2 => {
            let reg = r.u16()?;
            let index = r.u32()? as usize;
            match constants.get(index) {
                Some(TypedConst::Color(rgb)) => Instr::ConstColor(reg, *rgb),
                _ => bail!("error[E0801]: constant {index} is not a color in .pfc v4"),
            }
        }
        29 => {
            let reg = r.u16()?;
            let kind = r.u8()?;
            if kind > 3 {
                bail!("error[E0801]: invalid input kind {kind} in .pfc v4");
            }
            Instr::LoadTime(reg, kind)
        }
        32 => Instr::Splat(r.u16()?, r.u16()?, r.u16()?),
        33 => {
            let reg = r.u16()?;
            let field = r.u8()?;
            Instr::SampleNamedField(reg, field, r.u16()?)
        }
        30 => {
            let reg = r.u16()?;
            let texture = r.u8()?;
            let uv = r.u16()?;
            let kind = r.u8()?;
            if kind > 1 {
                bail!("error[E0801]: invalid texture sample kind {kind} in .pfc v4");
            }
            Instr::SampleTexture(reg, texture, uv, kind)
        }
        31 => {
            let reg = r.u16()?;
            let target = r.u8()?;
            let uv = r.u16()?;
            let kind = r.u8()?;
            if kind > 1 {
                bail!("error[E0801]: invalid render target sample kind {kind} in .pfc v4");
            }
            Instr::SampleTarget(reg, target, uv, kind)
        }
        // All other opcodes keep their v3 operand layout.
        _other => {
            r.pos -= 1;
            decode_instr(r)?
        }
    })
}

fn decode_v4(data: &[u8]) -> Result<Program> {
    if data.len() < 32 + 32 {
        bail!("not a .pfc v4 file (too small)");
    }
    let (body, checksum) = data.split_at(data.len() - 32);
    if blake3::hash(body).as_bytes() != checksum {
        bail!(".pfc checksum mismatch (file corrupted or modified)");
    }
    let mut header = Reader { data: body, pos: 0 };
    if header.take(4)? != MAGIC {
        bail!("not a .pfc file (bad magic)");
    }
    let version = header.u16()?;
    if version != BYTECODE_V4 {
        bail!("unsupported .pfc format version {version} (expected 4)");
    }
    let header_len = header.u16()? as usize;
    if header_len != 32 {
        bail!("error[E0801]: unsupported .pfc v4 header length {header_len}");
    }
    let features = header.u32()?;
    if features & !FEATURE_KNOWN != 0 {
        bail!(
            "error[E0801]: .pfc v4 requires unknown feature flags {:#x}; \
             upgrade PrismForge",
            features & !FEATURE_KNOWN
        );
    }
    let target = header.u32()?;
    if target & !TARGET_KNOWN != 0 {
        bail!(
            "error[E0801]: .pfc v4 requires unknown target requirements {:#x}",
            target & !TARGET_KNOWN
        );
    }
    let _compiler_version = header.u32()?;
    let language_version = header.u32()?;
    if language_version >> 16 > 3 {
        bail!(
            "error[E0801]: .pfc v4 language version {}.{} is newer than supported 3.x",
            language_version >> 16,
            (language_version >> 8) & 0xff
        );
    }
    let payload_len = header.u64()?;
    let payload = &body[32..];
    if payload_len != payload.len() as u64 {
        bail!(
            "error[E0801]: .pfc v4 payload length {payload_len} does not match \
             file size {}",
            payload.len()
        );
    }
    // Split sections; validate lengths before slicing.
    let mut sections: HashMap<u32, &[u8]> = HashMap::new();
    let mut pos = 0usize;
    while pos < payload.len() {
        if payload.len() - pos < 8 {
            bail!("error[E0801]: truncated .pfc v4 section header");
        }
        let id = u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap());
        let len = u32::from_le_bytes(payload[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if len > payload.len() - pos {
            bail!("error[E0801]: .pfc v4 section {id} length {len} exceeds payload");
        }
        let section = &payload[pos..pos + len];
        pos += len;
        if id & 0x8000_0000 != 0 {
            continue; // optional section: skip when unknown
        }
        if !(1..=19).contains(&id) {
            bail!("error[E0801]: unknown required .pfc v4 section {id}");
        }
        if sections.insert(id, section).is_some() {
            bail!("error[E0801]: duplicate .pfc v4 section {id}");
        }
    }
    let section = |id: u32| -> Result<Reader<'_>> {
        match sections.get(&id) {
            Some(bytes) => Ok(Reader {
                data: bytes,
                pos: 0,
            }),
            None => bail!("error[E0801]: .pfc v4 missing required section {id}"),
        }
    };
    // 14 limits: declared limits must not exceed hard caps.
    {
        let mut r = section(14)?;
        let count = r.count(64, 8, "limits")?;
        let hard: [(u32, u32); 10] = [
            (1, bl::MAX_STRING_BYTES as u32),
            (2, bl::MAX_MODULES as u32),
            (3, bl::MAX_FUNCTIONS as u32),
            (4, bl::MAX_INSTRUCTIONS as u32),
            (5, u32::from(bl::MAX_REGISTERS)),
            (6, bl::MAX_ARRAY_LEN as u32),
            (7, bl::MAX_TEXTURES as u32),
            (8, bl::MAX_SIM_RESOLUTION),
            (9, bl::MAX_RENDER_TARGETS as u32),
            (10, bl::MAX_LAYERS as u32),
        ];
        for _ in 0..count {
            let key = r.u32()?;
            let value = r.u32()?;
            match hard.iter().find(|(k, _)| *k == key) {
                Some((_, cap)) if value > *cap => {
                    bail!("error[E0801]: .pfc v4 limit {key}={value} exceeds hard cap {cap}")
                }
                Some(_) => {}
                None => bail!("error[E0801]: unknown .pfc v4 limit key {key}"),
            }
        }
        r.done("limits")?;
    }
    // 3 string table (needed by every other section).
    let strings: Vec<String> =
        {
            let mut r = section(3)?;
            let count = r.count(bl::MAX_STRINGS, 4, "strings")?;
            let mut strings = Vec::with_capacity(count);
            for _ in 0..count {
                let len = r.u32()? as usize;
                if len > bl::MAX_STRING_BYTES {
                    bail!("error[E0801]: string of {len} bytes exceeds limit in .pfc v4");
                }
                let bytes = r.take(len)?;
                strings.push(String::from_utf8(bytes.to_vec()).map_err(|_| {
                    anyhow::anyhow!("error[E0801]: invalid UTF-8 string in .pfc v4")
                })?);
            }
            r.done("strings")?;
            strings
        };
    let text = |index: u32| -> Result<String> {
        strings.get(index as usize).cloned().ok_or_else(|| {
            anyhow::anyhow!("error[E0801]: string index {index} out of range in .pfc v4")
        })
    };
    // 2 typed constants.
    let constants: Vec<TypedConst> = {
        let mut r = section(2)?;
        let count = r.count(bl::MAX_CONSTANTS, 5, "constants")?;
        let mut constants = Vec::with_capacity(count);
        for _ in 0..count {
            constants.push(match r.u8()? {
                1 => TypedConst::Float(r.f32()?),
                2 => TypedConst::Color(r.f32s::<3>()?),
                tag => bail!("error[E0801]: unknown constant tag {tag} in .pfc v4"),
            });
        }
        r.done("constants")?;
        constants
    };
    // 1 meta + 15 animation.
    let (width, height, seed, background, name, export) = {
        let mut r = section(1)?;
        let width = r.u32()?;
        let height = r.u32()?;
        if width == 0
            || height == 0
            || width > 16384
            || height > 16384
            || u64::from(width) * u64::from(height) > (1 << 28)
        {
            bail!("error[E0801]: invalid resolution in .pfc: {width}x{height}");
        }
        let seed = r.u64()?;
        let background = r.f32s::<3>()?;
        let name = text(r.u32()?)?;
        let export_text = text(r.u32()?)?;
        r.done("meta")?;
        (
            width,
            height,
            seed,
            background,
            name,
            if export_text.is_empty() {
                None
            } else {
                Some(export_text)
            },
        )
    };
    let (animation, export_sequence) = {
        let mut r = section(15)?;
        let animation = match r.u8()? {
            0 => None,
            1 => {
                let fps = r.f32()?;
                let frames = r.u32()?;
                if !fps.is_finite() || fps <= 0.0 || frames == 0 || frames > 100_000 {
                    bail!("error[E0801]: invalid animation fps/frames in .pfc v4");
                }
                Some(AnimationSpec { fps, frames })
            }
            other => bail!("error[E0801]: invalid animation flag {other} in .pfc v4"),
        };
        let sequence_text = text(r.u32()?)?;
        r.done("animation")?;
        let export_sequence = if sequence_text.is_empty() {
            None
        } else {
            validate_sequence_pattern(&sequence_text)?;
            Some(sequence_text)
        };
        (animation, export_sequence)
    };
    // 4 palettes, 5 params, 6 effects, 7 metadata.
    let palettes = {
        let mut r = section(4)?;
        let count = r.count(bl::MAX_PALETTES, 8, "palettes")?;
        let mut palettes = Vec::with_capacity(count);
        for _ in 0..count {
            let palette_name = text(r.u32()?)?;
            let stops = r.count(bl::MAX_PALETTE_STOPS, 12, "palette stops")?;
            let mut values = Vec::with_capacity(stops);
            for _ in 0..stops {
                values.push(r.f32s::<3>()?);
            }
            palettes.push((palette_name, values));
        }
        r.done("palettes")?;
        palettes
    };
    let params = {
        let mut r = section(5)?;
        let count = r.count(bl::MAX_PARAMS, 21, "params")?;
        let mut params = Vec::with_capacity(count);
        for _ in 0..count {
            let param_name = text(r.u32()?)?;
            let ty = text(r.u32()?)?;
            let default = text(r.u32()?)?;
            let [min, max] = r.f32s::<2>()?;
            let public = r.u8()? != 0;
            params.push(ParamInfo {
                name: param_name,
                public,
                ty,
                default,
                min: if min.is_nan() { None } else { Some(min) },
                max: if max.is_nan() { None } else { Some(max) },
            });
        }
        r.done("params")?;
        params
    };
    let effects = {
        let mut r = section(6)?;
        let count = r.count(bl::MAX_EFFECTS, 8, "effects")?;
        let mut effects = Vec::with_capacity(count);
        for _ in 0..count {
            effects.push((text(r.u32()?)?, r.f32()?));
        }
        r.done("effects")?;
        effects
    };
    let metadata = {
        let mut r = section(7)?;
        let count = r.count(bl::MAX_METADATA, 8, "metadata")?;
        let mut metadata = Vec::with_capacity(count);
        for _ in 0..count {
            metadata.push((text(r.u32()?)?, text(r.u32()?)?));
        }
        r.done("metadata")?;
        metadata
    };
    // 8 resources.
    let (particles, mut simulation, declared_textures, declared_targets) = {
        let mut r = section(8)?;
        let palette_count = r.u32()? as usize;
        let texture_count = r.u32()? as usize;
        let target_count = r.u32()? as usize;
        if palette_count != palettes.len() {
            bail!("error[E0801]: .pfc v4 resource palette count disagrees with palettes");
        }
        if target_count > bl::MAX_RENDER_TARGETS {
            bail!("error[E0801]: .pfc v4 render-target count exceeds limit");
        }
        if texture_count > bl::MAX_TEXTURES {
            bail!("error[E0801]: .pfc v4 texture count exceeds limit");
        }
        if texture_count > 0 && features & FEATURE_TEXTURES == 0 {
            bail!("error[E0801]: .pfc v4 declares textures without the texture feature flag");
        }
        if target_count > 0 && features & FEATURE_RENDER_GRAPH == 0 {
            bail!(
                "error[E0801]: .pfc v4 declares render targets without the render-graph feature flag"
            );
        }
        let particles = match r.u8()? {
            0 => None,
            1 => {
                let count = r.u32()?;
                let particle_seed = r.u64()?;
                let steps = r.u32()?;
                let [size, opacity, flow] = r.f32s::<3>()?;
                let color = r.f32s::<3>()?;
                if count > bl::MAX_PARTICLES || steps > 10_000 {
                    bail!("error[E0801]: particle limits exceeded in .pfc");
                }
                Some(ParticleSpec {
                    count,
                    seed: particle_seed,
                    size,
                    color,
                    opacity,
                    steps,
                    flow,
                })
            }
            other => bail!("error[E0801]: invalid particles flag {other} in .pfc v4"),
        };
        let simulation = match r.u8()? {
            0 => None,
            1 => {
                let resolution = r.u32()?;
                let iterations = r.u32()?;
                let sim_seed = r.u64()?;
                let [feed, kill] = r.f32s::<2>()?;
                if resolution > bl::MAX_SIM_RESOLUTION || iterations > bl::MAX_SIM_ITERATIONS {
                    bail!("error[E0801]: simulation limits exceeded in .pfc");
                }
                Some(SimSpec {
                    resolution,
                    iterations,
                    feed,
                    kill,
                    seed: sim_seed,
                    ..Default::default()
                })
            }
            other => bail!("error[E0801]: invalid simulation flag {other} in .pfc v4"),
        };
        r.done("resources")?;
        (particles, simulation, texture_count, target_count)
    };
    // 9 scene3d.
    let scene3d = {
        let mut r = section(9)?;
        let scene = match r.u8()? {
            0 => None,
            1 => {
                let camera_pos = r.f32s::<3>()?;
                let camera_target = r.f32s::<3>()?;
                let [focal, env_intensity, aperture, focus_distance] = r.f32s::<4>()?;
                let samples = r.u32()?;
                if !aperture.is_finite()
                    || !(0.0..=2.0).contains(&aperture)
                    || !focus_distance.is_finite()
                    || focus_distance < 0.0
                    || samples > 64
                {
                    bail!("error[E0801]: invalid camera aperture/focus/samples in .pfc");
                }
                let env_color = r.f32s::<3>()?;
                let material_count = r.count(64, 33, "materials")?;
                let mut materials = Vec::with_capacity(material_count);
                for _ in 0..material_count {
                    let material_name = text(r.u32()?)?;
                    let base_color = r.f32s::<3>()?;
                    let emissive = r.f32s::<3>()?;
                    let [metallic, roughness, ior, transmission] = r.f32s::<4>()?;
                    if !ior.is_finite()
                        || !(1.0..=3.0).contains(&ior)
                        || !(0.0..=1.0).contains(&transmission)
                    {
                        bail!("error[E0801]: invalid material ior/transmission in .pfc");
                    }
                    let public = r.u8()? != 0;
                    let texture = match r.u8()? {
                        0 => None,
                        1 => {
                            let registers = r.u16()?;
                            let flags = r.u8()?;
                            if flags > 3 {
                                bail!("invalid texture flags in .pfc: {flags}");
                            }
                            let count = r.count(bl::MAX_INSTRUCTIONS, 1, "instructions")?;
                            if registers == 0 || registers > bl::MAX_REGISTERS || count == 0 {
                                bail!(
                                    "error[E0801]: invalid texture program size in .pfc: \
                                     {registers} registers, {count} instructions"
                                );
                            }
                            let mut instrs = Vec::with_capacity(count);
                            for _ in 0..count {
                                instrs.push(decode_instr_v4(&mut r, &constants)?);
                            }
                            let has_height = flags & 1 != 0;
                            let has_albedo = flags & 2 != 0;
                            let actual_height =
                                instrs.iter().any(|i| matches!(i, Instr::StoreOutput(0, _)));
                            let actual_albedo =
                                instrs.iter().any(|i| matches!(i, Instr::StoreColor(_)));
                            if actual_height != has_height || actual_albedo != has_albedo {
                                bail!("texture flags disagree with program in .pfc");
                            }
                            Some(TextureProgram {
                                instrs,
                                registers,
                                has_height,
                                has_albedo,
                            })
                        }
                        other => bail!("invalid texture flag in .pfc: {other}"),
                    };
                    materials.push(MaterialSpec {
                        name: material_name,
                        public,
                        base_color,
                        metallic,
                        roughness,
                        emissive,
                        ior,
                        transmission,
                        texture_stmts: Vec::new(),
                        texture,
                    });
                }
                let object_count = r.count(256, 32, "objects")?;
                let mut objects = Vec::with_capacity(object_count);
                for _ in 0..object_count {
                    objects.push(Object3d {
                        kind: text(r.u32()?)?,
                        material: text(r.u32()?)?,
                        position: r.f32s::<3>()?,
                        size: r.f32s::<3>()?,
                        radius: r.f32()?,
                        height: r.f32()?,
                    });
                }
                let light_count = r.count(64, 28, "lights")?;
                let mut lights = Vec::with_capacity(light_count);
                for _ in 0..light_count {
                    lights.push(Light3d {
                        position: r.f32s::<3>()?,
                        color: r.f32s::<3>()?,
                        intensity: r.f32()?,
                    });
                }
                Some(Scene3d {
                    camera_pos,
                    camera_target,
                    focal,
                    aperture,
                    focus_distance,
                    samples,
                    env_color,
                    env_intensity,
                    objects,
                    lights,
                    materials,
                })
            }
            other => bail!("error[E0801]: invalid scene3d flag {other} in .pfc v4"),
        };
        r.done("scene3d")?;
        scene
    };
    // 10 layers.
    let mut layers = {
        let mut r = section(10)?;
        let count = r.count(bl::MAX_LAYERS, 15, "layers")?;
        let mut layers = Vec::with_capacity(count);
        for _ in 0..count {
            let layer_name = text(r.u32()?)?;
            let blend = text(r.u32()?)?;
            let opacity = r.f32()?;
            let registers = r.u16()?;
            if registers == 0 || registers > bl::MAX_REGISTERS {
                bail!("error[E0801]: invalid register count in .pfc: {registers}");
            }
            let instr_count = r.count(bl::MAX_INSTRUCTIONS, 1, "instructions")?;
            let mut instrs = Vec::with_capacity(instr_count);
            for _ in 0..instr_count {
                instrs.push(decode_instr_v4(&mut r, &constants)?);
            }
            layers.push(Layer {
                name: layer_name,
                blend,
                opacity,
                instrs,
                registers,
                target: None,
                depends: Vec::new(),
                mask: None,
            });
        }
        r.done("layers")?;
        layers
    };
    // 11 functions, 12 modules, 13 source map.
    let functions = {
        let mut r = section(11)?;
        let count = r.count(bl::MAX_FUNCTIONS, 8, "functions")?;
        let mut functions = Vec::with_capacity(count);
        for _ in 0..count {
            functions.push((text(r.u32()?)?, text(r.u32()?)?));
        }
        r.done("functions")?;
        functions
    };
    let modules = {
        let mut r = section(12)?;
        let count = r.count(bl::MAX_MODULES, 4, "modules")?;
        let mut modules = Vec::with_capacity(count);
        for _ in 0..count {
            modules.push(text(r.u32()?)?);
        }
        r.done("modules")?;
        modules
    };
    let source_map = {
        let mut r = section(13)?;
        let count = r.count(bl::MAX_SOURCE_MAP, 14, "source map entries")?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let entry = SourceMapEntry {
                layer: r.u16()?,
                instr: r.u32()?,
                line: r.u32()?,
                col: r.u32()?,
            };
            if entry.layer != u16::MAX {
                match layers.get(entry.layer as usize) {
                    Some(layer) if (entry.instr as usize) <= layer.instrs.len() => {}
                    _ => bail!("error[E0801]: source map entry out of range in .pfc v4"),
                }
            }
            entries.push(entry);
        }
        r.done("debug")?;
        entries
    };
    let textures = {
        match sections.get(&16) {
            None => {
                if declared_textures > 0 {
                    bail!("error[E0801]: .pfc v4 declares textures but has no texture section");
                }
                Vec::new()
            }
            Some(bytes) => {
                let mut r = Reader {
                    data: bytes,
                    pos: 0,
                };
                let count = r.count(bl::MAX_TEXTURES, 27, "textures")?;
                if count != declared_textures {
                    bail!("error[E0801]: .pfc v4 texture count disagrees with resources");
                }
                let mut textures = Vec::with_capacity(count);
                for _ in 0..count {
                    let name = text(r.u32()?)?;
                    let path_text = text(r.u32()?)?;
                    let procedural_text = text(r.u32()?)?;
                    let color_space = match r.u8()? {
                        0 => TextureColorSpace::Srgb,
                        1 => TextureColorSpace::Linear,
                        other => bail!("error[E0801]: invalid texture color space {other}"),
                    };
                    let filter = match r.u8()? {
                        0 => TextureFilter::Nearest,
                        1 => TextureFilter::Linear,
                        other => bail!("error[E0801]: invalid texture filter {other}"),
                    };
                    let wrap = match r.u8()? {
                        0 => TextureWrap::Clamp,
                        1 => TextureWrap::Repeat,
                        2 => TextureWrap::Mirror,
                        other => bail!("error[E0801]: invalid texture wrap {other}"),
                    };
                    let width = r.u32()?;
                    let height = r.u32()?;
                    if width > 4096
                        || height > 4096
                        || u64::from(width) * u64::from(height) > 16_777_216
                    {
                        bail!("error[E0801]: texture dimensions {width}x{height} exceed limits");
                    }
                    let pixel_count = r.count(16_777_216, 16, "texture pixels")?;
                    if pixel_count as u64 != u64::from(width) * u64::from(height) {
                        bail!("error[E0801]: texture pixel count disagrees with dimensions");
                    }
                    let mut pixels = Vec::with_capacity(pixel_count);
                    for _ in 0..pixel_count {
                        pixels.push(r.f32s::<4>()?);
                    }
                    textures.push(TextureResource {
                        name,
                        path: if path_text.is_empty() {
                            None
                        } else {
                            Some(path_text)
                        },
                        procedural: if procedural_text.is_empty() {
                            None
                        } else {
                            Some(procedural_text)
                        },
                        color_space,
                        filter,
                        wrap,
                        width,
                        height,
                        pixels,
                    });
                }
                r.done("textures")?;
                textures
            }
        }
    };
    // 17 render targets + 18 pass info (absent in older v4
    // files without a render graph).
    let render_targets: Vec<String> = match sections.get(&17) {
        None => {
            if declared_targets > 0 {
                bail!(
                    "error[E0801]: .pfc v4 declares render targets but has no render-target section"
                );
            }
            Vec::new()
        }
        Some(bytes) => {
            let mut r = Reader {
                data: bytes,
                pos: 0,
            };
            let count = r.count(bl::MAX_RENDER_TARGETS, 4, "render targets")?;
            if count != declared_targets {
                bail!("error[E0801]: .pfc v4 render target count disagrees with resources");
            }
            let mut targets = Vec::with_capacity(count);
            for _ in 0..count {
                targets.push(text(r.u32()?)?);
            }
            r.done("render targets")?;
            targets
        }
    };
    if let Some(bytes) = sections.get(&18) {
        let mut r = Reader {
            data: bytes,
            pos: 0,
        };
        let count = r.count(bl::MAX_LAYERS, 12, "pass info")?;
        if count != layers.len() {
            bail!("error[E0801]: .pfc v4 pass info count disagrees with layers");
        }
        for layer in &mut layers {
            let target_text = text(r.u32()?)?;
            layer.target = if target_text.is_empty() {
                None
            } else {
                Some(target_text)
            };
            let dep_count = r.count(bl::MAX_RENDER_TARGETS, 4, "pass dependencies")?;
            let mut depends = Vec::with_capacity(dep_count);
            for _ in 0..dep_count {
                depends.push(text(r.u32()?)?);
            }
            layer.depends = depends;
            let mask_text = text(r.u32()?)?;
            layer.mask = if mask_text.is_empty() {
                None
            } else {
                Some(mask_text)
            };
        }
        r.done("pass info")?;
    }
    // 19 density fields + extended simulation (absent in
    // older v4 files without fields).
    let fields: Vec<FieldSpec> = match sections.get(&19) {
        None => Vec::new(),
        Some(bytes) => {
            let mut r = Reader {
                data: bytes,
                pos: 0,
            };
            let count = r.count(bl::MAX_FIELDS, 18, "fields")?;
            let mut fields = Vec::with_capacity(count);
            for _ in 0..count {
                let field_name = text(r.u32()?)?;
                let field_width = r.u32()?;
                let field_height = r.u32()?;
                if field_width > 2048 || field_height > 2048 {
                    bail!(
                        "error[E0801]: field dimensions {field_width}x{field_height} exceed limits"
                    );
                }
                let registers = r.u16()?;
                if registers == 0 || registers > bl::MAX_REGISTERS {
                    bail!("error[E0801]: invalid field register count in .pfc: {registers}");
                }
                let instr_count = r.count(bl::MAX_INSTRUCTIONS, 1, "instructions")?;
                let mut instrs = Vec::with_capacity(instr_count);
                for _ in 0..instr_count {
                    instrs.push(decode_instr_v4(&mut r, &constants)?);
                }
                fields.push(FieldSpec {
                    name: field_name,
                    width: field_width,
                    height: field_height,
                    instrs,
                    registers,
                });
            }
            match r.u8()? {
                0 => {}
                1 => {
                    let sim_height = r.u32()?;
                    let seed_blobs = r.u32()?;
                    let [diffusion_a, diffusion_b] = r.f32s::<2>()?;
                    if sim_height > bl::MAX_SIM_RESOLUTION || seed_blobs > 100_000 {
                        bail!("error[E0801]: extended simulation limits exceeded in .pfc");
                    }
                    if let Some(sim) = &mut simulation {
                        sim.height = sim_height;
                        sim.seed_blobs = seed_blobs;
                        sim.diffusion_a = diffusion_a;
                        sim.diffusion_b = diffusion_b;
                    }
                }
                other => bail!("error[E0801]: invalid extended simulation flag {other}"),
            }
            r.done("fields")?;
            fields
        }
    };
    let program = Program {
        name,
        width,
        height,
        seed,
        export,
        background,
        layers,
        palettes,
        params,
        effects,
        metadata,
        particles,
        simulation,
        fields,
        particle_seed: crate::noise::derive_seed(seed, "particle"),
        animation,
        export_sequence,
        scene3d,
        textures,
        render_targets,
        debug: DebugInfo {
            modules,
            functions,
            source_map,
        },
    };
    // Feature compatibility: contents must not need a feature
    // the header did not declare.
    let required = program_features(&program);
    if required & !features != 0 {
        bail!(
            "error[E0801]: .pfc v4 contents require feature flags {:#x} \
             not declared in the header",
            required & !features
        );
    }
    verify(&program)?;
    Ok(program)
}

pub fn params_json(program: &Program) -> String {
    let items: Vec<String> = program
        .params
        .iter()
        .map(|param| {
            format!(
                "{{\"name\": {:?}, \"type\": {:?}, \"default\": {:?}, \"min\": {}, \"max\": {}}}",
                param.name,
                param.ty,
                param.default,
                param.min.map_or("null".to_string(), |v| v.to_string()),
                param.max.map_or("null".to_string(), |v| v.to_string())
            )
        })
        .collect();
    format!("{{\"parameters\": [{}]}}\n", items.join(", "))
}

pub fn disassemble(program: &Program) -> String {
    print_ir(program)
}

pub fn inspect(program: &Program) -> String {
    let mut out = format!(
        "scene: {}\nresolution: {}x{}\nseed: {}\nlayers: {}\n",
        program.name,
        program.width,
        program.height,
        program.seed,
        program.layers.len()
    );
    for layer in &program.layers {
        out.push_str(&format!(
            "  layer {} blend={} opacity={} instructions={} registers={}\n",
            layer.name,
            layer.blend,
            layer.opacity,
            layer.instrs.len(),
            layer.registers
        ));
    }
    out.push_str("parameters:\n");
    for param in &program.params {
        out.push_str(&format!(
            "  {}: {} = {}{}\n",
            param.name,
            param.ty,
            param.default,
            match (param.min, param.max) {
                (Some(min), Some(max)) => format!(" range({min}, {max})"),
                _ => String::new(),
            }
        ));
    }
    out.push_str(&format!(
        "effects: {:?}\nmetadata: {:?}\n",
        program.effects, program.metadata
    ));
    if let Some(spec) = program.animation {
        out.push_str(&format!(
            "animation: {} fps, {} frames, export_sequence: {:?}\n",
            spec.fps, spec.frames, program.export_sequence
        ));
    }
    for texture in &program.textures {
        out.push_str(&format!(
            "  texture {} {}x{} filter={:?} wrap={:?} color_space={:?} source={}\n",
            texture.name,
            texture.width,
            texture.height,
            texture.filter,
            texture.wrap,
            texture.color_space,
            texture
                .path
                .as_deref()
                .or(texture.procedural.as_deref())
                .unwrap_or("")
        ));
    }
    out.push_str(&format!(
        "debug: {} modules, {} functions, {} source-map entries\n",
        program.debug.modules.len(),
        program.debug.functions.len(),
        program.debug.source_map.len()
    ));
    out
}

// ---------------------------------------------------------------------------
// Register VM
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Default)]
struct Value {
    v: [f32; 4],
}

impl Value {
    fn scalar(x: f32) -> Self {
        Self { v: [x, x, x, x] }
    }
}

struct ExecContext<'a> {
    program: &'a Program,
    /// Hoisted out of `program` so the pixel loop does not chase
    /// the program pointer for every builtin call.
    seed: u64,
    /// Simulation field for `sample_field(uv)`.
    field: Option<&'a FieldData>,
    /// Computed density fields for `field_sample(name, uv)`.
    fields: &'a [FieldData],
    /// Animation inputs: time = frame / fps exactly (f32).
    time: f32,
    frame: f32,
    fps: f32,
    /// Completed render-target buffers (RGBA linear) for
    /// `sample_target`; empty outside render-graph execution.
    targets: &'a [Vec<[f32; 4]>],
    target_width: u32,
    target_height: u32,
}

/// Declared fps, or the documented default 30 without an
/// `animation` declaration.
pub fn program_fps(program: &Program) -> f32 {
    program.animation.map_or(30.0, |spec| spec.fps)
}

/// Exact animation time for a frame: `frame / fps` in f32.
pub fn frame_time(program: &Program, frame: u32) -> f32 {
    frame as f32 / program_fps(program)
}

impl<'a> ExecContext<'a> {
    fn new(program: &'a Program, field: Option<&'a FieldData>) -> Self {
        Self::with_frame(program, field, 0)
    }
    fn with_frame(program: &'a Program, field: Option<&'a FieldData>, frame: u32) -> Self {
        Self {
            program,
            seed: program.seed,
            field,
            fields: &[],
            time: frame_time(program, frame),
            frame: frame as f32,
            fps: program_fps(program),
            targets: &[],
            target_width: 0,
            target_height: 0,
        }
    }
    fn with_targets(
        program: &'a Program,
        field: Option<&'a FieldData>,
        frame: u32,
        targets: &'a [Vec<[f32; 4]>],
        target_width: u32,
        target_height: u32,
    ) -> Self {
        let mut ctx = Self::with_frame(program, field, frame);
        ctx.targets = targets;
        ctx.target_width = target_width;
        ctx.target_height = target_height;
        ctx
    }
    fn with_fields(mut self, fields: &'a [FieldData]) -> Self {
        self.fields = fields;
        self
    }
}

/// Bilinear clamp sampling of an RGBA render-target buffer.
fn sample_rgba(buffer: &[[f32; 4]], width: u32, height: u32, u: f32, v: f32) -> [f32; 4] {
    if buffer.is_empty() || width == 0 || height == 0 {
        return [1.0, 0.0, 1.0, 1.0];
    }
    let x = (u.clamp(0.0, 1.0) * width as f32 - 0.5).clamp(0.0, width as f32 - 1.0);
    let y = (v.clamp(0.0, 1.0) * height as f32 - 0.5).clamp(0.0, height as f32 - 1.0);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let at = |px: u32, py: u32| buffer[(py * width + px) as usize];
    let mut out = [0.0f32; 4];
    for (lane, slot) in out.iter_mut().enumerate() {
        let top = at(x0, y0)[lane] + (at(x1, y0)[lane] - at(x0, y0)[lane]) * fx;
        let bottom = at(x0, y1)[lane] + (at(x1, y1)[lane] - at(x0, y1)[lane]) * fx;
        *slot = top + (bottom - top) * fy;
    }
    out
}

/// Reusable VM register scratch (V3 PR2). One per rayon worker
/// task (via `map_init`), reused across pixels, layers and
/// material-texture evaluations. Common register counts run on a
/// fixed-size stack buffer; larger programs use the heap buffer,
/// grown once to the program's maximum and then reused. Stack
/// usage is bounded by `STACK_REGISTERS`, never by a
/// program-controlled register count.
struct VmScratch {
    heap: Vec<Value>,
}

const STACK_REGISTERS: usize = 64;

impl VmScratch {
    fn new() -> Self {
        Self { heap: Vec::new() }
    }

    #[allow(clippy::too_many_arguments)]
    fn execute(
        &mut self,
        ctx: &ExecContext,
        instrs: &[Instr],
        registers: u16,
        surface: SurfaceInputs,
        aspect: f32,
        trace: Option<&mut Vec<String>>,
    ) -> ExecOutputs {
        self.execute_splat(ctx, instrs, registers, surface, aspect, trace, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_splat(
        &mut self,
        ctx: &ExecContext,
        instrs: &[Instr],
        registers: u16,
        surface: SurfaceInputs,
        aspect: f32,
        trace: Option<&mut Vec<String>>,
        splat: Option<&mut FieldData>,
    ) -> ExecOutputs {
        if (registers as usize) <= STACK_REGISTERS {
            // Only the registers this program uses are initialized
            // (zeroing all 64 slots per pixel would cost more than
            // the allocation this replaces for small programs).
            let mut stack = [std::mem::MaybeUninit::<Value>::uninit(); STACK_REGISTERS];
            for slot in &mut stack[..registers as usize] {
                slot.write(Value::default());
            }
            // SAFETY: the first `registers` slots were just
            // initialized above, `Value` is `Copy` with no drop
            // glue, and `execute_instrs` slices its register file
            // to exactly `registers` entries before any access.
            let regs = unsafe {
                &mut *(&mut stack[..registers as usize] as *mut [std::mem::MaybeUninit<Value>]
                    as *mut [Value])
            };
            execute_instrs(ctx, instrs, registers, regs, surface, aspect, trace, splat)
        } else {
            if self.heap.len() < registers as usize {
                self.heap.resize(registers as usize, Value::default());
            }
            execute_instrs(
                ctx,
                instrs,
                registers,
                &mut self.heap,
                surface,
                aspect,
                trace,
                splat,
            )
        }
    }
}

/// Outputs of one VM run. Layers use color/alpha; material textures
/// use color (albedo) plus the optional scalar surface outputs.
#[derive(Clone, Copy, Default)]
struct ExecOutputs {
    color: LinearRgb,
    alpha: f32,
    height: Option<f32>,
    roughness: Option<f32>,
    metallic: Option<f32>,
}

/// Surface inputs for material texture evaluation. For layers these
/// are derived from the pixel uv (surface_pos = (u, v, 0)).
#[derive(Clone, Copy)]
struct SurfaceInputs {
    uv: [f32; 2],
    pos: [f32; 3],
    normal: [f32; 3],
}

fn execute_layer(
    ctx: &ExecContext,
    scratch: &mut VmScratch,
    layer: &Layer,
    u: f32,
    v: f32,
    aspect: f32,
    trace: Option<&mut Vec<String>>,
) -> (LinearRgb, f32) {
    let surface = SurfaceInputs {
        uv: [u, v],
        pos: [u, v, 0.0],
        normal: [0.0, 0.0, 1.0],
    };
    let out = scratch.execute(ctx, &layer.instrs, layer.registers, surface, aspect, trace);
    (out.color, out.alpha)
}

/// Hard cap on executed instructions per VM run. Accounting is
/// charged at backward branches (the only way to execute more
/// instructions than the program contains, itself capped at
/// 100k by compile/decode), so straight-line code pays no
/// per-instruction budget check. Total executed instructions stay
/// within the cap plus one loop body.
const INSTRUCTION_BUDGET: usize = 1_000_000;

#[allow(clippy::too_many_arguments)]
fn execute_instrs(
    ctx: &ExecContext,
    instrs: &[Instr],
    registers: u16,
    regs: &mut [Value],
    surface: SurfaceInputs,
    aspect: f32,
    trace: Option<&mut Vec<String>>,
    mut splat: Option<&mut FieldData>,
) -> ExecOutputs {
    let (u, v) = (surface.uv[0], surface.uv[1]);
    debug_assert!(regs.len() >= registers as usize);
    // Safe reset: unwritten registers read as zero, exactly as
    // with the old fresh `vec![Value::default(); registers]`.
    regs[..registers as usize].fill(Value::default());
    let regs = &mut regs[..registers as usize];
    let mut color = LinearRgb::new(0.0, 0.0, 0.0);
    let mut alpha = 1.0f32;
    let mut height = None;
    let mut roughness = None;
    let mut metallic = None;
    let mut pc = 0usize;
    // Splat blocks run once on the host and legitimately emit
    // tens of thousands of particles; per-pixel runs keep the
    // tight budget.
    let mut budget = if splat.is_some() {
        INSTRUCTION_BUDGET * 64
    } else {
        INSTRUCTION_BUDGET
    };
    'run: while pc < instrs.len() {
        let instr_pc = pc;
        let instr = instrs[pc];
        pc += 1;
        match instr {
            Instr::ConstFloat(r, value) => regs[r as usize] = Value::scalar(value),
            Instr::ConstColor(r, c) => {
                regs[r as usize] = Value {
                    v: [c[0], c[1], c[2], 1.0],
                }
            }
            Instr::LoadUv(r) => {
                regs[r as usize] = Value {
                    v: [u, v, 0.0, 0.0],
                }
            }
            Instr::LoadCenteredUv(r) => {
                regs[r as usize] = Value {
                    v: [(u * 2.0 - 1.0) * aspect, (0.5 - v) * 2.0, 0.0, 0.0],
                }
            }
            Instr::LoadSeed(r) => regs[r as usize] = Value::scalar(ctx.seed as f32),
            Instr::LoadTime(r, kind) => {
                regs[r as usize] = Value::scalar(match kind {
                    1 => ctx.frame,
                    2 => ctx.fps,
                    3 => aspect,
                    _ => ctx.time,
                })
            }
            Instr::Move(a, b) => regs[a as usize] = regs[b as usize],
            Instr::Neg(a, b) => {
                let x = regs[b as usize].v;
                regs[a as usize] = Value {
                    v: [-x[0], -x[1], -x[2], -x[3]],
                };
            }
            Instr::Not(a, b) => {
                regs[a as usize] = Value::scalar(if regs[b as usize].v[0] == 0.0 {
                    1.0
                } else {
                    0.0
                });
            }
            Instr::Add(a, b, c) => binop(regs, a, b, c, |x, y| x + y),
            Instr::Sub(a, b, c) => binop(regs, a, b, c, |x, y| x - y),
            Instr::Mul(a, b, c) => binop(regs, a, b, c, |x, y| x * y),
            Instr::Div(a, b, c) => binop(regs, a, b, c, |x, y| x / y),
            Instr::Mod(a, b, c) => binop(regs, a, b, c, |x, y| x.rem_euclid(y)),
            Instr::Cmp(a, code, b, c) => {
                let (x, y) = (regs[b as usize].v[0], regs[c as usize].v[0]);
                let result = match code {
                    0 => x < y,
                    1 => x > y,
                    2 => x <= y,
                    3 => x >= y,
                    4 => x == y,
                    _ => x != y,
                };
                regs[a as usize] = Value::scalar(if result { 1.0 } else { 0.0 });
            }
            Instr::And(a, b, c) => {
                let result = regs[b as usize].v[0] != 0.0 && regs[c as usize].v[0] != 0.0;
                regs[a as usize] = Value::scalar(if result { 1.0 } else { 0.0 });
            }
            Instr::Or(a, b, c) => {
                let result = regs[b as usize].v[0] != 0.0 || regs[c as usize].v[0] != 0.0;
                regs[a as usize] = Value::scalar(if result { 1.0 } else { 0.0 });
            }
            Instr::Member(a, b, index) => {
                regs[a as usize] = Value::scalar(regs[b as usize].v[index.min(3) as usize]);
            }
            Instr::CallBuiltin(out, builtin, args, argc) => {
                // Fixed-size stack arguments, dispatched by builtin
                // id: no Vec, no name string match per pixel.
                let argc = argc.min(4) as usize;
                let mut values = [[0.0f32; 4]; 4];
                for (slot, reg) in values.iter_mut().zip(&args[..argc]) {
                    *slot = regs[*reg as usize].v;
                }
                regs[out as usize] = call_builtin_id(ctx.seed, builtin, &values, argc);
            }
            Instr::PaletteSample(out, palette, t_reg) => {
                let t = regs[t_reg as usize].v[0].clamp(0.0, 1.0);
                let stops = &ctx.program.palettes[palette as usize].1;
                let color = sample_stops(stops, t);
                regs[out as usize] = Value {
                    v: [color[0], color[1], color[2], 1.0],
                };
            }
            Instr::SampleField(out, uv_reg) => {
                let uv = regs[uv_reg as usize].v;
                let value = ctx.field.map_or(0.0, |field| field.sample(uv[0], uv[1]));
                regs[out as usize] = Value::scalar(value);
            }
            Instr::SampleNamedField(out, field, uv_reg) => {
                let uv = regs[uv_reg as usize].v;
                let value = ctx
                    .fields
                    .get(field as usize)
                    .map_or(0.0, |data| data.sample(uv[0], uv[1]));
                regs[out as usize] = Value::scalar(value);
            }
            Instr::Splat(pos_reg, radius_reg, amount_reg) => {
                if let Some(data) = splat.as_deref_mut() {
                    let pos = regs[pos_reg as usize].v;
                    data.splat(
                        pos[0],
                        pos[1],
                        regs[radius_reg as usize].v[0],
                        regs[amount_reg as usize].v[0],
                    );
                }
            }
            Instr::SampleTexture(out, texture, uv_reg, _kind) => {
                let uv = regs[uv_reg as usize].v;
                let sampled = ctx
                    .program
                    .textures
                    .get(texture as usize)
                    .map(|resource| resource.sample(uv[0], uv[1]))
                    .unwrap_or([1.0, 0.0, 1.0, 1.0]);
                regs[out as usize] = Value { v: sampled };
            }
            Instr::SampleTarget(out, target, uv_reg, _kind) => {
                let uv = regs[uv_reg as usize].v;
                let sampled = ctx
                    .targets
                    .get(target as usize)
                    .map(|buffer| {
                        sample_rgba(buffer, ctx.target_width, ctx.target_height, uv[0], uv[1])
                    })
                    .unwrap_or([1.0, 0.0, 1.0, 1.0]);
                regs[out as usize] = Value { v: sampled };
            }
            Instr::Jump(target) => {
                let target = target as usize;
                if target <= instr_pc {
                    // Backward branch: charge the loop body length
                    // against the hard instruction budget.
                    budget = budget.saturating_sub(instr_pc + 1 - target);
                    if budget == 0 {
                        break 'run;
                    }
                }
                pc = target;
            }
            Instr::JumpIfFalse(r, target) => {
                if regs[r as usize].v[0] == 0.0 {
                    let target = target as usize;
                    if target <= instr_pc {
                        budget = budget.saturating_sub(instr_pc + 1 - target);
                        if budget == 0 {
                            break 'run;
                        }
                    }
                    pc = target;
                }
            }
            Instr::StoreColor(r) => {
                let c = regs[r as usize].v;
                color = LinearRgb::new(c[0], c[1], c[2]);
            }
            Instr::StoreAlpha(r) => alpha = regs[r as usize].v[0].clamp(0.0, 1.0),
            Instr::StoreOutput(kind, r) => {
                let value = regs[r as usize].v[0];
                match kind {
                    0 => height = Some(value),
                    1 => roughness = Some(value.clamp(0.0, 1.0)),
                    _ => metallic = Some(value.clamp(0.0, 1.0)),
                }
            }
            Instr::LoadSurfacePos(r) => {
                regs[r as usize] = Value {
                    v: [surface.pos[0], surface.pos[1], surface.pos[2], 0.0],
                }
            }
            Instr::LoadSurfaceNormal(r) => {
                regs[r as usize] = Value {
                    v: [surface.normal[0], surface.normal[1], surface.normal[2], 0.0],
                }
            }
        }
    }
    if let Some(trace) = trace {
        for (i, reg) in regs.iter().enumerate() {
            trace.push(format!(
                "r{i} = [{:.5}, {:.5}, {:.5}]",
                reg.v[0], reg.v[1], reg.v[2]
            ));
        }
    }
    ExecOutputs {
        color,
        alpha,
        height,
        roughness,
        metallic,
    }
}

fn binop(regs: &mut [Value], a: u16, b: u16, c: u16, f: impl Fn(f32, f32) -> f32) {
    let (x, y) = (regs[b as usize].v, regs[c as usize].v);
    regs[a as usize] = Value {
        v: [f(x[0], y[0]), f(x[1], y[1]), f(x[2], y[2]), f(x[3], y[3])],
    };
}

pub(crate) fn sample_stops(stops: &[[f32; 3]], t: f32) -> [f32; 3] {
    if stops.is_empty() {
        return [0.0; 3];
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let scaled = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let index = (scaled.floor() as usize).min(stops.len() - 2);
    // Smoothstep interpolation between stops (same curve as the
    // engine palette gradient, so designs keep their tonal shape).
    let f = scaled - index as f32;
    let frac = f * f * (3.0 - 2.0 * f);
    let (a, b) = (stops[index], stops[index + 1]);
    [
        a[0] + (b[0] - a[0]) * frac,
        a[1] + (b[1] - a[1]) * frac,
        a[2] + (b[2] - a[2]) * frac,
    ]
}

/// Builtin evaluation dispatched by bytecode builtin id (index
/// into `BUILTIN_SIGS`; ids are part of the .pfc format, append-only).
/// Arguments are a fixed-size stack array plus `argc`: no heap
/// allocation, no name string match in the pixel loop. Ids 21
/// (remap), 49 (gradient), 50 (sample_field) and 52 (palette) are
/// lowered to other instructions at compile time and never reach
/// here; they return the zero value if a hostile .pfc asks.
/// Optional salt argument at position `index`: present only
/// when argc passes it; salts are small integers XORed into
/// the seed (exact in f32 up to 2^24).
fn salt_of(argc: usize, index: usize, value: f32) -> u64 {
    if argc > index && value.is_finite() && value > 0.0 {
        value as u64
    } else {
        0
    }
}

fn call_builtin_id(seed: u64, id: u8, args: &[[f32; 4]; 4], argc: usize) -> Value {
    let (a, b, c, d) = (args[0], args[1], args[2], args[3]);
    match id {
        0 /* sin */ => Value::scalar(a[0].sin()),
        1 /* cos */ => Value::scalar(a[0].cos()),
        17 /* tan */ => Value::scalar(a[0].tan()),
        2 /* abs */ => Value::scalar(a[0].abs()),
        3 /* exp */ => Value::scalar(a[0].exp()),
        29 /* log */ => Value::scalar(a[0].max(1e-9).ln()),
        4 /* sqrt */ => Value::scalar(a[0].max(0.0).sqrt()),
        14 /* floor */ => Value::scalar(a[0].floor()),
        26 /* ceil */ => Value::scalar(a[0].ceil()),
        27 /* round */ => Value::scalar(a[0].round()),
        13 /* fract */ => Value::scalar(a[0].fract()),
        28 /* sign */ => Value::scalar(a[0].signum()),
        30 /* saturate */ => Value::scalar(a[0].clamp(0.0, 1.0)),
        48 /* float */ => Value::scalar(a[0]),
        5 /* length */ => Value::scalar(a[0].hypot(a[1])),
        33 /* distance */ => Value::scalar((a[0] - b[0]).hypot(a[1] - b[1])),
        // w term: zero for vec2/vec3, real for vec4 (V3 P2).
        31 /* dot */ => {
            Value::scalar(a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3])
        }
        32 /* normalize */ => {
            let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-9);
            Value {
                v: [a[0] / len, a[1] / len, a[2] / len, 0.0],
            }
        }
        6 | 20 /* mix | lerp */ => Value {
            v: [
                a[0] + (b[0] - a[0]) * c[0],
                a[1] + (b[1] - a[1]) * c[0],
                a[2] + (b[2] - a[2]) * c[0],
                a[3] + (b[3] - a[3]) * c[0],
            ],
        },
        7 /* clamp */ => Value::scalar(a[0].clamp(b[0], c[0])),
        19 /* step */ => Value::scalar(if b[0] >= a[0] { 1.0 } else { 0.0 }),
        8 /* smoothstep */ => {
            // Reversed edges (edge0 > edge1) invert the ramp,
            // matching the design-engine smoothstep.
            let span = b[0] - a[0];
            let span = if span.abs() < 1e-9 { 1e-9 } else { span };
            let t = ((c[0] - a[0]) / span).clamp(0.0, 1.0);
            Value::scalar(t * t * (3.0 - 2.0 * t))
        }
        9 /* vec2 */ => {
            if argc == 1 {
                Value {
                    v: [a[0], a[0], 0.0, 0.0],
                }
            } else {
                Value {
                    v: [a[0], b[0], 0.0, 0.0],
                }
            }
        }
        25 /* vec3 */ => {
            if argc == 1 {
                Value {
                    v: [a[0], a[0], a[0], 0.0],
                }
            } else {
                Value {
                    v: [a[0], b[0], c[0], 0.0],
                }
            }
        }
        23 /* rgb */ => Value {
            v: [a[0], b[0], c[0], 1.0],
        },
        24 /* hsv */ => {
            let (h, s, v) = (a[0].rem_euclid(1.0) * 6.0, b[0].clamp(0.0, 1.0), c[0]);
            let i = h.floor();
            let f = h - i;
            let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
            let rgb = match i as i32 % 6 {
                0 => [v, t, p],
                1 => [q, v, p],
                2 => [p, v, t],
                3 => [p, q, v],
                4 => [t, p, v],
                _ => [v, p, q],
            };
            Value {
                v: [rgb[0], rgb[1], rgb[2], 1.0],
            }
        }
        10 /* pow */ => Value::scalar(a[0].powf(b[0])),
        11 /* min */ => Value::scalar(a[0].min(b[0])),
        12 /* max */ => Value::scalar(a[0].max(b[0])),
        18 /* atan2 */ => Value::scalar(a[0].atan2(b[0])),
        22 /* luminance */ => Value::scalar(0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2]),
        34 /* rotate */ => {
            let (sin, cos) = b[0].sin_cos();
            Value {
                v: [a[0] * cos - a[1] * sin, a[0] * sin + a[1] * cos, 0.0, 0.0],
            }
        }
        35 /* random */ => Value::scalar(crate::noise::hash01(
            (a[0] * 1024.0) as i64,
            (a[1] * 1024.0) as i64,
            seed ^ (b[0] as u64),
        )),
        // Noise family: optional trailing salt XORs the seed, so
        // layered fields stay independent (fbm(p, 6, 0xB0D1)).
        15 /* noise */ => Value::scalar(crate::noise::value_noise(
            a[0],
            a[1],
            seed ^ salt_of(argc, 1, b[0]),
        )),
        16 /* fbm */ => Value::scalar(crate::noise::fbm(
            a[0],
            a[1],
            seed ^ salt_of(argc, 2, c[0]),
            if argc > 1 {
                b[0].clamp(1.0, 12.0) as u32
            } else {
                5
            },
        )),
        37 /* ridged */ => Value::scalar(crate::noise::ridged(
            a[0],
            a[1],
            seed ^ salt_of(argc, 2, c[0]),
            if argc > 1 {
                b[0].clamp(1.0, 12.0) as u32
            } else {
                5
            },
        )),
        36 /* worley */ => {
            Value::scalar(crate::noise::worley(a[0], a[1], seed ^ salt_of(argc, 1, b[0])).0)
        }
        38 /* curl */ => {
            let (x, y) = crate::noise::curl(a[0], a[1], seed ^ salt_of(argc, 1, b[0]));
            Value {
                v: [x, y, 0.0, 0.0],
            }
        }
        51 /* domain_warp */ => {
            let (x, y) =
                crate::noise::domain_warp(a[0], a[1], seed ^ salt_of(argc, 2, c[0]), b[0]);
            Value {
                v: [x, y, 0.0, 0.0],
            }
        }
        85 /* hash2 */ => Value::scalar(crate::noise::hash01(
            a[0] as i64,
            a[1] as i64,
            seed ^ salt_of(argc, 1, b[0]),
        )),
        86 /* voronoi */ => {
            let (f1, f2, id) =
                crate::noise::voronoi_cell(a[0], a[1], seed ^ salt_of(argc, 1, b[0]));
            Value {
                v: [f1, f2, id, 0.0],
            }
        }
        87 /* cross */ => Value {
            v: [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
                0.0,
            ],
        },
        39 /* glow */ => Value::scalar((-a[0].abs() / b[0].max(1e-6)).exp()),
        40 /* sd_circle */ => Value::scalar(a[0].hypot(a[1]) - b[0]),
        41 /* sd_box */ => {
            let dx = a[0].abs() - b[0];
            let dy = a[1].abs() - b[1];
            let outside = dx.max(0.0).hypot(dy.max(0.0));
            Value::scalar(outside + dx.max(dy).min(0.0))
        }
        42 /* sd_ring */ => Value::scalar((a[0].hypot(a[1]) - b[0]).abs() - c[0]),
        43 /* sd_segment */ => {
            let pa = [a[0] - b[0], a[1] - b[1]];
            let ba = [c[0] - b[0], c[1] - b[1]];
            let h = ((pa[0] * ba[0] + pa[1] * ba[1]) / (ba[0] * ba[0] + ba[1] * ba[1]).max(1e-9))
                .clamp(0.0, 1.0);
            let dx = pa[0] - ba[0] * h;
            let dy = pa[1] - ba[1] * h;
            Value::scalar(dx.hypot(dy) - d[0])
        }
        44 => Value::scalar(a[0].min(b[0])), // sdf_union
        46 => Value::scalar(a[0].max(b[0])), // sdf_intersection
        47 /* sdf_difference */ => Value::scalar(a[0].max(-b[0])),
        45 /* sdf_smooth_union */ => {
            let k = c[0].max(1e-6);
            let h = (0.5 + 0.5 * (b[0] - a[0]) / k).clamp(0.0, 1.0);
            Value::scalar(b[0] * (1.0 - h) + a[0] * h - k * h * (1.0 - h))
        }
        // V3 P2 ids. The compiler lowers vec4/int/trunc to
        // existing instructions; these forms exist so a .pfc
        // carrying the ids still evaluates identically.
        // Matrix constructors/helpers/transpose (56+) are
        // compile-time lowering only and never emitted.
        53 /* vec4 */ => Value {
            v: match argc {
                0 | 1 => [a[0], a[0], a[0], a[0]],
                2 => [a[0], b[0], 0.0, 0.0],
                3 => [a[0], b[0], c[0], 0.0],
                _ => [a[0], b[0], c[0], d[0]],
            },
        },
        54 /* int */ | 55 /* trunc */ => Value::scalar(a[0].trunc()),
        // Animation helpers (compiler-lowered; forms for .pfc
        // robustness). keyframe (71) has 5 args and is
        // compile-time lowering only, like the matrix helpers.
        67 /* ease_in */ => Value::scalar(a[0].clamp(0.0, 1.0).powi(2)),
        68 /* ease_out */ => {
            let u = 1.0 - a[0].clamp(0.0, 1.0);
            Value::scalar(1.0 - u * u)
        }
        69 /* ease_in_out */ => {
            let t = a[0].clamp(0.0, 1.0);
            Value::scalar(t * t * (3.0 - 2.0 * t))
        }
        70 /* ease_out_back */ => {
            let u = a[0].clamp(0.0, 1.0) - 1.0;
            Value::scalar(1.0 + 2.70158 * u * u * u + 1.70158 * u * u)
        }
        72 /* pulse */ => {
            Value::scalar(0.5 + 0.5 * (a[0] * std::f32::consts::TAU).sin())
        }
        73 /* loop_time */ => {
            let period = b[0].max(1e-9);
            Value::scalar(a[0] - (a[0] / period).floor() * period)
        }
        74 /* pingpong */ => {
            let period = b[0].max(1e-9);
            let span = 2.0 * period;
            let wrapped = a[0] - (a[0] / span).floor() * span;
            Value::scalar(1.0 - (1.0 - wrapped / period).abs())
        }
        // V3 P3 geometry (ids >= 75). sd_bezier samples the
        // quadratic curve as 24 segments (deterministic;
        // documented approximation, same on every backend).
        75 /* sd_bezier */ => {
            let point = |t: f32| {
                let u = 1.0 - t;
                [
                    u * u * b[0] + 2.0 * u * t * c[0] + t * t * d[0],
                    u * u * b[1] + 2.0 * u * t * c[1] + t * t * d[1],
                ]
            };
            let mut best = f32::MAX;
            let mut prev = point(0.0);
            for i in 1..=24 {
                let next = point(i as f32 / 24.0);
                let pa = [a[0] - prev[0], a[1] - prev[1]];
                let ba = [next[0] - prev[0], next[1] - prev[1]];
                let h = ((pa[0] * ba[0] + pa[1] * ba[1])
                    / (ba[0] * ba[0] + ba[1] * ba[1]).max(1e-9))
                .clamp(0.0, 1.0);
                let dx = pa[0] - ba[0] * h;
                let dy = pa[1] - ba[1] * h;
                best = best.min(dx.hypot(dy));
                prev = next;
            }
            Value::scalar(best)
        }
        76 /* bezier_point */ => {
            let t = d[0].clamp(0.0, 1.0);
            let u = 1.0 - t;
            Value {
                v: [
                    u * u * a[0] + 2.0 * u * t * b[0] + t * t * c[0],
                    u * u * a[1] + 2.0 * u * t * b[1] + t * t * c[1],
                    0.0,
                    0.0,
                ],
            }
        }
        77 /* stroke */ => {
            let w = b[0].max(0.0);
            let soft = (w * 0.5).max(1e-4);
            let t = ((a[0].abs() - w) / soft).clamp(0.0, 1.0);
            Value::scalar(1.0 - t * t * (3.0 - 2.0 * t))
        }
        78 /* fill */ => {
            let soft = b[0].max(1e-4);
            let t = ((a[0] + soft) / (2.0 * soft)).clamp(0.0, 1.0);
            Value::scalar(1.0 - t * t * (3.0 - 2.0 * t))
        }
        79 /* linear_gradient */ => {
            let pa = [a[0] - b[0], a[1] - b[1]];
            let ba = [c[0] - b[0], c[1] - b[1]];
            Value::scalar(
                ((pa[0] * ba[0] + pa[1] * ba[1])
                    / (ba[0] * ba[0] + ba[1] * ba[1]).max(1e-9))
                .clamp(0.0, 1.0),
            )
        }
        80 /* radial_gradient */ => Value::scalar(
            ((a[0] - b[0]).hypot(a[1] - b[1]) / c[0].max(1e-9)).clamp(0.0, 1.0),
        ),
        81 /* repeat_uv */ => {
            let cells = b[0].max(1e-6);
            let local = |x: f32| {
                let scaled = x * cells;
                (scaled - scaled.floor() - 0.5) / cells
            };
            Value {
                v: [local(a[0]), local(a[1]), 0.0, 0.0],
            }
        }
        82 /* repeat_id */ => {
            let cells = b[0].max(1e-6);
            Value {
                v: [(a[0] * cells).floor(), (a[1] * cells).floor(), 0.0, 0.0],
            }
        }
        83 /* sd_triangle */ => {
            let edge = |p0: [f32; 2], p1: [f32; 2]| {
                let pa = [a[0] - p0[0], a[1] - p0[1]];
                let ba = [p1[0] - p0[0], p1[1] - p0[1]];
                let h = ((pa[0] * ba[0] + pa[1] * ba[1])
                    / (ba[0] * ba[0] + ba[1] * ba[1]).max(1e-9))
                .clamp(0.0, 1.0);
                (pa[0] - ba[0] * h).hypot(pa[1] - ba[1] * h)
            };
            let dist = edge([b[0], b[1]], [c[0], c[1]])
                .min(edge([c[0], c[1]], [d[0], d[1]]))
                .min(edge([d[0], d[1]], [b[0], b[1]]));
            let sign = |p0: [f32; 2], p1: [f32; 2]| {
                (a[0] - p1[0]) * (p0[1] - p1[1]) - (p0[0] - p1[0]) * (a[1] - p1[1])
            };
            let s1 = sign([b[0], b[1]], [c[0], c[1]]);
            let s2 = sign([c[0], c[1]], [d[0], d[1]]);
            let s3 = sign([d[0], d[1]], [b[0], b[1]]);
            let inside = !((s1 < 0.0 || s2 < 0.0 || s3 < 0.0)
                && (s1 > 0.0 || s2 > 0.0 || s3 > 0.0));
            Value::scalar(if inside { -dist } else { dist })
        }
        84 /* sd_rounded_box */ => {
            let r = c[0].max(0.0);
            let dx = a[0].abs() - (b[0] - r).max(0.0);
            let dy = a[1].abs() - (b[1] - r).max(0.0);
            let outside = dx.max(0.0).hypot(dy.max(0.0));
            Value::scalar(outside + dx.max(dy).min(0.0) - r)
        }
        _ => Value::default(),
    }
}

/// Shared builtin evaluation for the JIT host callback: identical
/// semantics to the VM because it is the same code path, addressed
/// by bytecode builtin id.
#[cfg(feature = "jit")]
pub(crate) fn builtin_value(id: usize, seed: u64, args: &[[f32; 4]; 4], argc: usize) -> [f32; 4] {
    if id < BUILTIN_SIGS.len() {
        call_builtin_id(seed, id as u8, args, argc).v
    } else {
        [0.0; 4]
    }
}

// ---------------------------------------------------------------------------
// Simulation field (Gray-Scott), particles, 3D scene
// ---------------------------------------------------------------------------
pub(crate) fn simulate_field(spec: &SimSpec) -> FieldData {
    let w = spec.grid_width() as usize;
    let h = spec.grid_height() as usize;
    let mut a = vec![1.0f32; w * h];
    let mut b = vec![0.0f32; w * h];
    if spec.seed_blobs > 0 {
        // Random square blobs (ink-reaction style seeding).
        for i in 0..i64::from(spec.seed_blobs) {
            let cx = (crate::noise::hash01(i, 31, spec.seed) * w as f32) as usize;
            let cy = (crate::noise::hash01(i, 37, spec.seed) * h as f32) as usize;
            let r = 3 + (crate::noise::hash01(i, 41, spec.seed) * 7.0) as usize;
            for y in cy.saturating_sub(r)..=(cy + r).min(h - 1) {
                for x in cx.saturating_sub(r)..=(cx + r).min(w - 1) {
                    b[y * w + x] = 0.9;
                    a[y * w + x] = 0.4;
                }
            }
        }
    } else {
        for y in 0..h {
            for x in 0..w {
                if crate::noise::hash01(x as i64 / 8, y as i64 / 8, spec.seed) > 0.72 {
                    b[y * w + x] = 0.5;
                }
            }
        }
    }
    let mut next_a = a.clone();
    let mut next_b = b.clone();
    for _ in 0..spec.iterations {
        for y in 0..h {
            let yu = if y == 0 { h - 1 } else { y - 1 };
            let yd = if y + 1 == h { 0 } else { y + 1 };
            for x in 0..w {
                let xl = if x == 0 { w - 1 } else { x - 1 };
                let xr = if x + 1 == w { 0 } else { x + 1 };
                let idx = y * w + x;
                let lap = |grid: &[f32]| {
                    grid[y * w + xl] + grid[y * w + xr] + grid[yu * w + x] + grid[yd * w + x]
                        - 4.0 * grid[idx]
                };
                let reaction = a[idx] * b[idx] * b[idx];
                next_a[idx] = (a[idx] + spec.diffusion_a * lap(&a) - reaction
                    + spec.feed * (1.0 - a[idx]))
                    .clamp(0.0, 1.0);
                next_b[idx] = (b[idx] + spec.diffusion_b * lap(&b) + reaction
                    - (spec.kill + spec.feed) * b[idx])
                    .clamp(0.0, 1.0);
            }
        }
        std::mem::swap(&mut a, &mut next_a);
        std::mem::swap(&mut b, &mut next_b);
    }
    FieldData {
        width: w,
        height: h,
        data: b,
    }
}

/// Compute every declared density field for a render of
/// `width` x `height`. Splat blocks run once, single-threaded
/// in declaration order (deterministic), with the particle
/// seed stream. Proportional grids are half the render size,
/// clamped to 320..=960 x 180..=960.
pub(crate) fn compute_fields(program: &Program, width: u32, height: u32) -> Vec<FieldData> {
    let aspect = width as f32 / height.max(1) as f32;
    program
        .fields
        .iter()
        .map(|field| {
            let (grid_w, grid_h) = if field.width > 0 && field.height > 0 {
                (field.width as usize, field.height as usize)
            } else {
                let w = (width / 2).clamp(320, 960) as usize;
                let h = ((w as f32 / aspect) as usize).clamp(180, 960);
                (w, h)
            };
            let mut data = FieldData::new(grid_w, grid_h);
            let mut ctx = ExecContext::new(program, None);
            ctx.seed = program.particle_seed;
            let mut scratch = VmScratch::new();
            let surface = SurfaceInputs {
                uv: [0.5, 0.5],
                pos: [0.5, 0.5, 0.0],
                normal: [0.0, 0.0, 1.0],
            };
            scratch.execute_splat(
                &ctx,
                &field.instrs,
                field.registers,
                surface,
                aspect,
                None,
                Some(&mut data),
            );
            data
        })
        .collect()
}

pub(crate) fn splat_particles(fb: &mut Framebuffer, spec: &ParticleSpec) {
    for i in 0..spec.count {
        let mut x = crate::noise::hash01(i as i64, 17, spec.seed);
        let mut y = crate::noise::hash01(i as i64, 91, spec.seed);
        for _ in 0..spec.steps {
            let (cx, cy) = crate::noise::curl(x * 3.0, y * 3.0, spec.seed);
            x = (x + cx * spec.flow).rem_euclid(1.0);
            y = (y + cy * spec.flow).rem_euclid(1.0);
        }
        let radius = spec.size.max(0.5);
        let cx = x * fb.width as f32;
        let cy = y * fb.height as f32;
        let r = radius.ceil() as i32;
        for dy in -r..=r {
            for dx in -r..=r {
                let px = cx as i32 + dx;
                let py = cy as i32 + dy;
                if px < 0 || py < 0 || px >= fb.width as i32 || py >= fb.height as i32 {
                    continue;
                }
                let dist = ((dx * dx + dy * dy) as f32).sqrt() / radius;
                let falloff = (1.0 - dist).max(0.0) * spec.opacity;
                let idx = py as usize * fb.width as usize + px as usize;
                let pixel = &mut fb.pixels[idx];
                pixel.r += spec.color[0] * falloff;
                pixel.g += spec.color[1] * falloff;
                pixel.b += spec.color[2] * falloff;
            }
        }
    }
}

type V3 = [f32; 3];
fn vsub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn vadd(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn vscale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn vdot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn vcross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn vnorm(a: V3) -> V3 {
    let len = vdot(a, a).sqrt().max(1e-9);
    vscale(a, 1.0 / len)
}

fn object_distance(object: &Object3d, p: V3) -> f32 {
    let q = vsub(p, object.position);
    match object.kind.as_str() {
        "plane" => q[1],
        "sphere" => vdot(q, q).sqrt() - object.radius,
        "box" => {
            let d = [
                q[0].abs() - object.size[0],
                q[1].abs() - object.size[1],
                q[2].abs() - object.size[2],
            ];
            let outside = vdot(
                [d[0].max(0.0), d[1].max(0.0), d[2].max(0.0)],
                [d[0].max(0.0), d[1].max(0.0), d[2].max(0.0)],
            )
            .sqrt();
            outside + d[0].max(d[1]).max(d[2]).min(0.0)
        }
        "cylinder" => {
            let radial = q[0].hypot(q[2]) - object.radius;
            let vertical = q[1].abs() - object.height * 0.5;
            radial.max(vertical)
        }
        "torus" => {
            let ring = q[0].hypot(q[2]) - object.radius;
            ring.hypot(q[1]) - object.size[0].max(0.01)
        }
        _ => 1e9,
    }
}

fn scene_distance(scene: &Scene3d, p: V3) -> (f32, usize) {
    let mut best = (1e9f32, 0usize);
    for (i, object) in scene.objects.iter().enumerate() {
        let d = object_distance(object, p);
        if d < best.0 {
            best = (d, i);
        }
    }
    best
}

fn material_of<'a>(scene: &'a Scene3d, object: &Object3d) -> Option<&'a MaterialSpec> {
    scene.materials.iter().find(|m| m.name == object.material)
}

fn object_normal(object: &Object3d, point: V3) -> V3 {
    let eps = 0.002;
    vnorm([
        object_distance(object, vadd(point, [eps, 0.0, 0.0]))
            - object_distance(object, vadd(point, [-eps, 0.0, 0.0])),
        object_distance(object, vadd(point, [0.0, eps, 0.0]))
            - object_distance(object, vadd(point, [0.0, -eps, 0.0])),
        object_distance(object, vadd(point, [0.0, 0.0, eps]))
            - object_distance(object, vadd(point, [0.0, 0.0, -eps])),
    ])
}

/// Documented surface_uv mapping:
/// - plane: world XZ in world units (texture scale is authored
///   against scene units, e.g. `floor(surface_uv.x)` = 1-unit cells)
/// - sphere: spherical, u = longitude/2pi + 0.5, v = polar angle/pi
///   (both 0..1; seam at the back, -x side)
/// - box/cylinder/torus: dominant-axis (triplanar-style) projection
///   of the object-local position, in world units.
fn surface_uv(object: &Object3d, point: V3, normal: V3) -> [f32; 2] {
    let q = vsub(point, object.position);
    match object.kind.as_str() {
        "plane" => [point[0], point[2]],
        "sphere" => {
            let r = vdot(q, q).sqrt().max(1e-6);
            let u = q[2].atan2(q[0]) / std::f32::consts::TAU + 0.5;
            let v = (q[1] / r).clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
            [u, v]
        }
        _ => {
            let (ax, ay, az) = (normal[0].abs(), normal[1].abs(), normal[2].abs());
            if ay >= ax && ay >= az {
                [q[0], q[2]]
            } else if ax >= az {
                [q[2], q[1]]
            } else {
                [q[0], q[1]]
            }
        }
    }
}

fn eval_texture(
    ctx: &ExecContext,
    scratch: &mut VmScratch,
    texture: &TextureProgram,
    point: V3,
    normal: V3,
    uv: [f32; 2],
) -> ExecOutputs {
    scratch.execute(
        ctx,
        &texture.instrs,
        texture.registers,
        SurfaceInputs {
            uv,
            pos: point,
            normal,
        },
        1.0,
        None,
    )
}

fn reflect(dir: V3, normal: V3) -> V3 {
    vsub(dir, vscale(normal, 2.0 * vdot(dir, normal)))
}

/// Snell refraction. `normal` must oppose `dir`; `eta` is
/// n_incident / n_transmitted. None on total internal reflection.
fn refract(dir: V3, normal: V3, eta: f32) -> Option<V3> {
    let cos_i = -vdot(dir, normal);
    let k = 1.0 - eta * eta * (1.0 - cos_i * cos_i);
    if k < 0.0 {
        None
    } else {
        Some(vnorm(vadd(
            vscale(dir, eta),
            vscale(normal, eta * cos_i - k.sqrt()),
        )))
    }
}

fn march_scene(scene: &Scene3d, origin: V3, dir: V3) -> Option<(V3, usize, f32)> {
    let mut t = 0.0f32;
    for _ in 0..128 {
        let p = vadd(origin, vscale(dir, t));
        let (d, index) = scene_distance(scene, p);
        if d < 0.001 * t.max(1.0) {
            return Some((p, index, t));
        }
        t += d * 0.9;
        if t > 60.0 {
            break;
        }
    }
    None
}

fn trace_ray(
    ctx: &ExecContext,
    scratch: &mut VmScratch,
    scene: &Scene3d,
    origin: V3,
    dir: V3,
    depth: u32,
) -> LinearRgb {
    let env = LinearRgb::new(scene.env_color[0], scene.env_color[1], scene.env_color[2]);
    match march_scene(scene, origin, dir) {
        Some((point, index, t)) => shade_hit(ctx, scratch, scene, point, index, dir, t, depth),
        None => env,
    }
}

#[allow(clippy::too_many_arguments)]
fn shade_hit(
    ctx: &ExecContext,
    scratch: &mut VmScratch,
    scene: &Scene3d,
    point: V3,
    index: usize,
    dir: V3,
    t: f32,
    depth: u32,
) -> LinearRgb {
    let env = LinearRgb::new(scene.env_color[0], scene.env_color[1], scene.env_color[2]);
    let object = &scene.objects[index];
    let fallback = MaterialSpec {
        base_color: [0.8, 0.8, 0.8],
        roughness: 0.4,
        ior: 1.5,
        ..Default::default()
    };
    let material = material_of(scene, object).unwrap_or(&fallback);
    let mut normal = object_normal(object, point);
    let mut base = if material.base_color == [0.0; 3] {
        [0.8, 0.8, 0.8]
    } else {
        material.base_color
    };
    let mut roughness = material.roughness;
    let mut metallic = material.metallic;
    if let Some(texture) = &material.texture {
        let uv = surface_uv(object, point, normal);
        let out = eval_texture(ctx, scratch, texture, point, normal, uv);
        if texture.has_albedo {
            base = [
                out.color.r.max(0.0),
                out.color.g.max(0.0),
                out.color.b.max(0.0),
            ];
        }
        if let Some(value) = out.roughness {
            roughness = value;
        }
        if let Some(value) = out.metallic {
            metallic = value;
        }
        // Bump mapping: finite-difference the texture height along
        // surface_uv axes and tilt the normal against the gradient.
        if texture.has_height {
            if let Some(height) = out.height {
                let eps = 0.01;
                let hx = eval_texture(ctx, scratch, texture, point, normal, [uv[0] + eps, uv[1]])
                    .height
                    .unwrap_or(height);
                let hy = eval_texture(ctx, scratch, texture, point, normal, [uv[0], uv[1] + eps])
                    .height
                    .unwrap_or(height);
                let dh_du = ((hx - height) / eps).clamp(-4.0, 4.0);
                let dh_dv = ((hy - height) / eps).clamp(-4.0, 4.0);
                let helper = if normal[1].abs() < 0.9 {
                    [0.0, 1.0, 0.0]
                } else {
                    [1.0, 0.0, 0.0]
                };
                let tangent = vnorm(vcross(helper, normal));
                let bitangent = vcross(normal, tangent);
                normal = vnorm(vsub(
                    vsub(normal, vscale(tangent, dh_du * 0.08)),
                    vscale(bitangent, dh_dv * 0.08),
                ));
            }
        }
    }
    let mut color = [
        base[0] * scene.env_color[0] * scene.env_intensity * 0.5 + material.emissive[0],
        base[1] * scene.env_color[1] * scene.env_intensity * 0.5 + material.emissive[1],
        base[2] * scene.env_color[2] * scene.env_intensity * 0.5 + material.emissive[2],
    ];
    let mut specular_total = [0.0f32; 3];
    let view = vscale(dir, -1.0);
    for light in &scene.lights {
        let to_light = vsub(light.position, point);
        let distance = vdot(to_light, to_light).sqrt().max(0.001);
        let light_dir = vscale(to_light, 1.0 / distance);
        // Soft shadow march. Transmissive objects only dim the light
        // (approximation: no caustics), opaque objects block it.
        let mut shadow = 1.0f32;
        let mut st = 0.02f32;
        for _ in 0..48 {
            let p = vadd(point, vscale(light_dir, st));
            let (d, hit_index) = scene_distance(scene, p);
            if d < 0.001 {
                let hit_transmission =
                    material_of(scene, &scene.objects[hit_index]).map_or(0.0, |m| m.transmission);
                if hit_transmission > 0.5 && hit_index != index {
                    shadow = shadow.min(0.6);
                    st += 0.05;
                    if st > distance {
                        break;
                    }
                    continue;
                }
                shadow = 0.15;
                break;
            }
            shadow = shadow.min(8.0 * d / st);
            st += d.max(0.01);
            if st > distance {
                break;
            }
        }
        let diffuse = vdot(normal, light_dir).max(0.0);
        let half = vnorm(vadd(light_dir, view));
        let shininess = (1.0 - roughness.clamp(0.02, 1.0)) * 120.0 + 4.0;
        let specular = vdot(normal, half).max(0.0).powf(shininess) * (0.04 + metallic * 0.9);
        let attenuation = light.intensity / (1.0 + distance * distance * 0.08);
        for channel in 0..3 {
            let spec = specular * light.color[channel] * attenuation * shadow.clamp(0.0, 1.0);
            specular_total[channel] += spec;
            color[channel] += base[channel]
                * diffuse
                * light.color[channel]
                * attenuation
                * shadow.clamp(0.0, 1.0)
                + spec;
        }
    }
    // Refraction: bend into the object (Snell, eta = 1/ior), march
    // the negated SDF to the exit surface, bend out (eta = ior) and
    // shade whatever lies behind. Blend by transmission and Fresnel.
    // Needs a closed object; an open half-space (plane) never exits
    // and stays opaque. Total internal reflection at the exit falls
    // back to a reflected ray. Depth-bounded (no nested glass chains
    // beyond two transmissive hits).
    if material.transmission > 0.01 && depth < 2 {
        let ior = material.ior.clamp(1.0, 3.0);
        let cos_i = vdot(view, normal).clamp(0.0, 1.0);
        let f0 = ((ior - 1.0) / (ior + 1.0)).powi(2);
        let fresnel = f0 + (1.0 - f0) * (1.0 - cos_i).powi(5);
        if let Some(dir_in) = refract(dir, normal, 1.0 / ior) {
            let mut it = 0.02f32;
            let mut exit = None;
            for _ in 0..96 {
                let p = vadd(point, vscale(dir_in, it));
                let d = object_distance(object, p);
                if d > -0.001 {
                    exit = Some(p);
                    break;
                }
                it += (-d * 0.9).max(0.005);
                if it > 30.0 {
                    break;
                }
            }
            if let Some(exit_point) = exit {
                let exit_normal = object_normal(object, exit_point);
                let dir_out = refract(dir_in, vscale(exit_normal, -1.0), ior)
                    .unwrap_or_else(|| reflect(dir_in, exit_normal));
                let through = trace_ray(
                    ctx,
                    scratch,
                    scene,
                    vadd(exit_point, vscale(dir_out, 0.02)),
                    dir_out,
                    depth + 1,
                );
                let weight = material.transmission * (1.0 - fresnel);
                let through = [
                    through.r * (0.25 + 0.75 * base[0].clamp(0.0, 1.0)),
                    through.g * (0.25 + 0.75 * base[1].clamp(0.0, 1.0)),
                    through.b * (0.25 + 0.75 * base[2].clamp(0.0, 1.0)),
                ];
                for channel in 0..3 {
                    color[channel] = color[channel] * (1.0 - weight)
                        + through[channel] * weight
                        + specular_total[channel] * fresnel * material.transmission;
                }
            }
        }
    }
    let fog = 1.0 - (-t * 0.015).exp();
    LinearRgb::new(
        color[0] + (env.r - color[0]) * fog,
        color[1] + (env.g - color[1]) * fog,
        color[2] + (env.b - color[2]) * fog,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_scene3d_pixel(
    ctx: &ExecContext,
    scratch: &mut VmScratch,
    scene: &Scene3d,
    u: f32,
    v: f32,
    aspect: f32,
    px: u32,
    py: u32,
) -> LinearRgb {
    let env = LinearRgb::new(scene.env_color[0], scene.env_color[1], scene.env_color[2]);
    if scene.objects.is_empty() {
        return env;
    }
    let forward = vnorm(vsub(scene.camera_target, scene.camera_pos));
    let right = vnorm(vcross(forward, [0.0, 1.0, 0.0]));
    let up = vcross(right, forward);
    let focal = (scene.focal / 50.0).max(0.2);
    let dir = vnorm(vadd(
        vadd(
            vscale(forward, focal),
            vscale(right, (u * 2.0 - 1.0) * aspect),
        ),
        vscale(up, (0.5 - v) * 2.0),
    ));
    let origin = scene.camera_pos;
    // Depth of field: jittered samples over a lens disk of radius
    // `aperture`, each aimed through this pixel's point on the focal
    // plane. Deterministic per pixel+sample (seeded hash), so renders
    // are reproducible. aperture = 0 keeps the exact pinhole ray.
    let samples = if scene.aperture > 0.001 {
        if scene.samples == 0 {
            16
        } else {
            scene.samples
        }
        .clamp(1, 64)
    } else {
        1
    };
    if samples <= 1 {
        return trace_ray(ctx, scratch, scene, origin, dir, 0);
    }
    let focus = if scene.focus_distance > 0.0 {
        scene.focus_distance
    } else {
        vdot(
            vsub(scene.camera_target, origin),
            vsub(scene.camera_target, origin),
        )
        .sqrt()
    };
    let focal_point = vadd(origin, vscale(dir, focus / vdot(dir, forward).max(0.1)));
    let mut sum = [0.0f32; 3];
    for sample in 0..samples {
        let h1 = crate::noise::hash01(
            px as i64 * 131 + sample as i64,
            py as i64 * 197 + 17,
            ctx.program.seed ^ 0xD0F5,
        );
        let h2 = crate::noise::hash01(
            px as i64 * 197 + 31,
            py as i64 * 131 + sample as i64,
            ctx.program.seed ^ 0xB0CA,
        );
        let radius = scene.aperture * h1.sqrt();
        let (sin, cos) = (h2 * std::f32::consts::TAU).sin_cos();
        let lens_origin = vadd(
            origin,
            vadd(vscale(right, radius * cos), vscale(up, radius * sin)),
        );
        let sample_dir = vnorm(vsub(focal_point, lens_origin));
        let c = trace_ray(ctx, scratch, scene, lens_origin, sample_dir, 0);
        sum[0] += c.r;
        sum[1] += c.g;
        sum[2] += c.b;
    }
    let n = samples as f32;
    LinearRgb::new(sum[0] / n, sum[1] / n, sum[2] / n)
}

// ---------------------------------------------------------------------------
// Rendering: background/3D base, layer compositing, particles, effects
// ---------------------------------------------------------------------------
/// Blend mode parsed once per layer per render, instead of a
/// string match per pixel.
#[derive(Clone, Copy)]
enum BlendOp {
    Normal,
    Additive,
    Screen,
    Multiply,
    Overlay,
    SoftLight,
    Difference,
    Lighten,
    Darken,
}

impl BlendOp {
    fn parse(blend: &str) -> Self {
        match blend {
            "additive" => BlendOp::Additive,
            "screen" => BlendOp::Screen,
            "multiply" => BlendOp::Multiply,
            "overlay" => BlendOp::Overlay,
            "soft_light" | "soft-light" => BlendOp::SoftLight,
            "difference" => BlendOp::Difference,
            "lighten" => BlendOp::Lighten,
            "darken" => BlendOp::Darken,
            _ => BlendOp::Normal,
        }
    }
}

#[cfg(feature = "jit")]
pub(crate) fn blend_pixel(base: LinearRgb, top: LinearRgb, blend: &str, alpha: f32) -> LinearRgb {
    blend_pixel_op(base, top, BlendOp::parse(blend), alpha)
}

fn blend_pixel_op(base: LinearRgb, top: LinearRgb, blend: BlendOp, alpha: f32) -> LinearRgb {
    let a = alpha.clamp(0.0, 1.0);
    let blended = match blend {
        BlendOp::Additive => LinearRgb::new(base.r + top.r, base.g + top.g, base.b + top.b),
        BlendOp::Screen => LinearRgb::new(
            1.0 - (1.0 - base.r) * (1.0 - top.r),
            1.0 - (1.0 - base.g) * (1.0 - top.g),
            1.0 - (1.0 - base.b) * (1.0 - top.b),
        ),
        BlendOp::Multiply => LinearRgb::new(base.r * top.r, base.g * top.g, base.b * top.b),
        BlendOp::Overlay => {
            let f = |b: f32, t: f32| {
                if b < 0.5 {
                    2.0 * b * t
                } else {
                    1.0 - 2.0 * (1.0 - b) * (1.0 - t)
                }
            };
            LinearRgb::new(f(base.r, top.r), f(base.g, top.g), f(base.b, top.b))
        }
        BlendOp::SoftLight => {
            let f = |b: f32, t: f32| (1.0 - 2.0 * t) * b * b + 2.0 * t * b;
            LinearRgb::new(f(base.r, top.r), f(base.g, top.g), f(base.b, top.b))
        }
        BlendOp::Difference => LinearRgb::new(
            (base.r - top.r).abs(),
            (base.g - top.g).abs(),
            (base.b - top.b).abs(),
        ),
        BlendOp::Lighten => LinearRgb::new(base.r.max(top.r), base.g.max(top.g), base.b.max(top.b)),
        BlendOp::Darken => LinearRgb::new(base.r.min(top.r), base.g.min(top.g), base.b.min(top.b)),
        BlendOp::Normal => top,
    };
    LinearRgb::new(
        base.r + (blended.r - base.r) * a,
        base.g + (blended.g - base.g) * a,
        base.b + (blended.b - base.b) * a,
    )
}

pub fn render(program: &Program) -> Framebuffer {
    render_scaled(program, program.width, program.height)
}

/// Render one animation frame at the program resolution.
/// Deterministic: same program + seed + frame is bit-identical.
pub fn render_frame(program: &Program, frame: u32) -> Framebuffer {
    render_scaled_frame(program, program.width, program.height, frame)
}

/// Per-layer metadata resolved once per render (blend enum,
/// opacity), hoisted out of the pixel loop.
struct LayerPlan<'a> {
    layer: &'a Layer,
    blend: BlendOp,
    opacity: f32,
}

fn layer_plans(program: &Program) -> Vec<LayerPlan<'_>> {
    program
        .layers
        .iter()
        .map(|layer| LayerPlan {
            layer,
            blend: BlendOp::parse(&layer.blend),
            opacity: layer.opacity,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn render_row(
    ctx: &ExecContext,
    scratch: &mut VmScratch,
    program: &Program,
    plans: &[LayerPlan],
    width: u32,
    height: u32,
    aspect: f32,
    y: usize,
    row: &mut [LinearRgb],
) {
    let background = LinearRgb::new(
        program.background[0],
        program.background[1],
        program.background[2],
    );
    for (x, pixel) in row.iter_mut().enumerate() {
        let u = (x as f32 + 0.5) / width as f32;
        let v = (y as f32 + 0.5) / height as f32;
        let mut color = match &program.scene3d {
            Some(scene) if !scene.objects.is_empty() => {
                render_scene3d_pixel(ctx, scratch, scene, u, v, aspect, x as u32, y as u32)
            }
            _ => background,
        };
        for plan in plans {
            let (layer_color, layer_alpha) =
                execute_layer(ctx, scratch, plan.layer, u, v, aspect, None);
            color = blend_pixel_op(color, layer_color, plan.blend, plan.opacity * layer_alpha);
        }
        *pixel = color;
    }
}

pub fn render_scaled(program: &Program, width: u32, height: u32) -> Framebuffer {
    render_scaled_inner(program, width, height, 0)
}

pub fn render_scaled_frame(program: &Program, width: u32, height: u32, frame: u32) -> Framebuffer {
    render_scaled_inner(program, width, height, frame)
}

/// Render inside a dedicated rayon pool of `threads` workers.
/// Output must be bit-identical for every pool size (determinism
/// tests lock this); on wasm32 the pool is ignored and rendering
/// is sequential.
pub fn render_with_threads(
    program: &Program,
    width: u32,
    height: u32,
    threads: usize,
) -> Framebuffer {
    #[cfg(not(target_arch = "wasm32"))]
    {
        match rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .build()
        {
            Ok(pool) => pool.install(|| render_scaled_inner(program, width, height, 0)),
            Err(_) => render_scaled_inner(program, width, height, 0),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = threads;
        render_scaled_inner(program, width, height, 0)
    }
}

/// Render-graph execution: passes run in declaration order
/// (dependencies validated at compile/decode), each writing a
/// named target (replace; ping-pong by alternating targets) or
/// compositing onto `screen`; masks multiply pass alpha by the
/// mask target's luminance*alpha; normal layers composite last
/// and may sample any written target.
fn render_graph_pixels(
    program: &Program,
    width: u32,
    height: u32,
    frame: u32,
    field: Option<&FieldData>,
    fields: &[FieldData],
    parallel: bool,
) -> Vec<LinearRgb> {
    let aspect = width as f32 / height as f32;
    let background = LinearRgb::new(
        program.background[0],
        program.background[1],
        program.background[2],
    );
    let mut screen = vec![background; (width * height) as usize];
    let mut targets: Vec<Vec<[f32; 4]>> = program
        .render_targets
        .iter()
        .map(|_| vec![[0.0; 4]; (width * height) as usize])
        .collect();
    for layer in program.layers.iter().filter(|l| l.target.is_some()) {
        let ctx = ExecContext::with_targets(program, field, frame, &targets, width, height)
            .with_fields(fields);
        let mask_index = layer
            .mask
            .as_ref()
            .and_then(|name| program.render_targets.iter().position(|t| t == name));
        let mut buffer = vec![[0.0f32; 4]; (width * height) as usize];
        let render_rows = |buffer: &mut [[f32; 4]], y0: usize, scratch: &mut VmScratch| {
            for (row_index, row) in buffer.chunks_mut(width as usize).enumerate() {
                let y = y0 + row_index;
                let v = (y as f32 + 0.5) / height as f32;
                for (x, pixel) in row.iter_mut().enumerate() {
                    let u = (x as f32 + 0.5) / width as f32;
                    let (color, alpha) = execute_layer(&ctx, scratch, layer, u, v, aspect, None);
                    let mut alpha = alpha.clamp(0.0, 1.0) * layer.opacity;
                    if let Some(index) = mask_index {
                        let m = sample_rgba(&targets[index], width, height, u, v);
                        let luminance = 0.2126 * m[0] + 0.7152 * m[1] + 0.0722 * m[2];
                        alpha *= (luminance * m[3]).clamp(0.0, 1.0);
                    }
                    *pixel = [color.r, color.g, color.b, alpha];
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if parallel {
            use rayon::prelude::*;
            let rows_per_chunk = (height as usize).div_ceil(8).max(1);
            buffer
                .par_chunks_mut(width as usize * rows_per_chunk)
                .enumerate()
                .map_init(VmScratch::new, |scratch, (chunk, rows)| {
                    render_rows(rows, chunk * rows_per_chunk, scratch)
                })
                .for_each(|()| {});
        } else {
            let mut scratch = VmScratch::new();
            render_rows(&mut buffer, 0, &mut scratch);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = parallel;
            let mut scratch = VmScratch::new();
            render_rows(&mut buffer, 0, &mut scratch);
        }
        match layer.target.as_deref() {
            Some("screen") => {
                let blend = BlendOp::parse(&layer.blend);
                for (pixel, value) in screen.iter_mut().zip(&buffer) {
                    *pixel = blend_pixel_op(
                        *pixel,
                        LinearRgb::new(value[0], value[1], value[2]),
                        blend,
                        value[3],
                    );
                }
            }
            Some(name) => {
                if let Some(index) = program.render_targets.iter().position(|t| t == name) {
                    targets[index] = buffer;
                }
            }
            None => {}
        }
    }
    // Normal layers composite over the graph result.
    let ctx = ExecContext::with_targets(program, field, frame, &targets, width, height)
        .with_fields(fields);
    let plans: Vec<LayerPlan> = program
        .layers
        .iter()
        .filter(|l| l.target.is_none())
        .map(|layer| LayerPlan {
            layer,
            blend: BlendOp::parse(&layer.blend),
            opacity: layer.opacity,
        })
        .collect();
    if !plans.is_empty() {
        let mut scratch = VmScratch::new();
        for y in 0..height as usize {
            let v = (y as f32 + 0.5) / height as f32;
            for x in 0..width as usize {
                let u = (x as f32 + 0.5) / width as f32;
                let mut color = screen[y * width as usize + x];
                for plan in &plans {
                    let (layer_color, layer_alpha) =
                        execute_layer(&ctx, &mut scratch, plan.layer, u, v, aspect, None);
                    color =
                        blend_pixel_op(color, layer_color, plan.blend, plan.opacity * layer_alpha);
                }
                screen[y * width as usize + x] = color;
            }
        }
    }
    screen
}

fn render_scaled_inner(program: &Program, width: u32, height: u32, frame: u32) -> Framebuffer {
    let aspect = width as f32 / height as f32;
    let field = program.simulation.as_ref().map(simulate_field);
    let fields = compute_fields(program, width, height);
    if program.layers.iter().any(|l| l.target.is_some()) {
        let pixels =
            render_graph_pixels(program, width, height, frame, field.as_ref(), &fields, true);
        let mut fb = Framebuffer {
            width,
            height,
            pixels,
        };
        if let Some(spec) = &program.particles {
            splat_particles(&mut fb, spec);
        }
        apply_effects(&mut fb, &program.effects);
        return fb;
    }
    let ctx = ExecContext::with_frame(program, field.as_ref(), frame).with_fields(&fields);
    let plans = layer_plans(program);
    let mut pixels = vec![LinearRgb::new(0.0, 0.0, 0.0); (width * height) as usize];
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        // One VmScratch per rayon worker task, reused across the
        // rows/pixels/layers that task processes.
        pixels
            .par_chunks_mut(width as usize)
            .enumerate()
            .map_init(VmScratch::new, |scratch, (y, row)| {
                render_row(
                    &ctx, scratch, program, &plans, width, height, aspect, y, row,
                )
            })
            .for_each(|()| {});
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut scratch = VmScratch::new();
        for (y, row) in pixels.chunks_mut(width as usize).enumerate() {
            render_row(
                &ctx,
                &mut scratch,
                program,
                &plans,
                width,
                height,
                aspect,
                y,
                row,
            );
        }
    }
    let mut fb = Framebuffer {
        width,
        height,
        pixels,
    };
    if let Some(spec) = &program.particles {
        splat_particles(&mut fb, spec);
    }
    apply_effects(&mut fb, &program.effects);
    fb
}

/// Supersampled render with deterministic jitter, matching the
/// design-engine pipeline (generator examples render through
/// this so `generate` keeps the built-in image quality: jittered
/// sub-cell samples averaged per pixel). `jitter_seed_a/b` are
/// the geometry/material seed streams. Render-graph programs
/// fall back to the plain scaled render (samples ignored).
pub fn render_supersampled(
    program: &Program,
    width: u32,
    height: u32,
    samples: u32,
    jitter_seed_a: u64,
    jitter_seed_b: u64,
) -> Framebuffer {
    if samples <= 1 || program.layers.iter().any(|l| l.target.is_some()) {
        return render_scaled(program, width, height);
    }
    let aspect = width as f32 / height as f32;
    let field = program.simulation.as_ref().map(simulate_field);
    let fields = compute_fields(program, width, height);
    let ctx = ExecContext::with_frame(program, field.as_ref(), 0).with_fields(&fields);
    let plans = layer_plans(program);
    let background = LinearRgb::new(
        program.background[0],
        program.background[1],
        program.background[2],
    );
    let grid = (samples as f32).sqrt().ceil() as u32;
    let mut pixels = vec![LinearRgb::new(0.0, 0.0, 0.0); (width * height) as usize];
    let render_rows = |scratch: &mut VmScratch, y: usize, row: &mut [LinearRgb]| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let mut acc = LinearRgb::new(0.0, 0.0, 0.0);
            for s in 0..samples {
                let sx = (s % grid) as f32;
                let sy = (s / grid) as f32;
                let jx =
                    crate::noise::hash01(x as i64 * 131 + i64::from(s), y as i64, jitter_seed_a);
                let jy =
                    crate::noise::hash01(x as i64, y as i64 * 137 + i64::from(s), jitter_seed_b);
                let u = (x as f32 + (sx + 0.15 + 0.7 * jx) / grid as f32) / width as f32;
                let v = (y as f32 + (sy + 0.15 + 0.7 * jy) / grid as f32) / height as f32;
                let mut color = background;
                for plan in &plans {
                    let (layer_color, layer_alpha) =
                        execute_layer(&ctx, scratch, plan.layer, u, v, aspect, None);
                    color =
                        blend_pixel_op(color, layer_color, plan.blend, plan.opacity * layer_alpha);
                }
                acc = acc + color.sanitized();
            }
            *pixel = acc * (1.0 / samples as f32);
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        pixels
            .par_chunks_mut(width as usize)
            .enumerate()
            .map_init(VmScratch::new, |scratch, (y, row)| {
                render_rows(scratch, y, row)
            })
            .for_each(|()| {});
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut scratch = VmScratch::new();
        for (y, row) in pixels.chunks_mut(width as usize).enumerate() {
            render_rows(&mut scratch, y, row);
        }
    }
    let mut fb = Framebuffer {
        width,
        height,
        pixels,
    };
    if let Some(spec) = &program.particles {
        splat_particles(&mut fb, spec);
    }
    apply_effects(&mut fb, &program.effects);
    fb
}

/// Host post-processing shared by CPU/GPU/JIT renders:
/// particles then effects, exactly as the CPU render does.
pub fn apply_post(program: &Program, fb: &mut Framebuffer) {
    if let Some(spec) = &program.particles {
        splat_particles(fb, spec);
    }
    apply_effects(fb, &program.effects);
}

pub(crate) fn apply_effects(fb: &mut Framebuffer, effects: &[(String, f32)]) {
    for (name, value) in effects {
        match name.as_str() {
            "exposure" => {
                let factor = value.exp2();
                for pixel in &mut fb.pixels {
                    pixel.r *= factor;
                    pixel.g *= factor;
                    pixel.b *= factor;
                }
            }
            "contrast" => {
                for pixel in &mut fb.pixels {
                    pixel.r = (pixel.r - 0.18) * value + 0.18;
                    pixel.g = (pixel.g - 0.18) * value + 0.18;
                    pixel.b = (pixel.b - 0.18) * value + 0.18;
                }
            }
            "saturation" => {
                for pixel in &mut fb.pixels {
                    let gray = pixel.luminance();
                    pixel.r = gray + (pixel.r - gray) * value;
                    pixel.g = gray + (pixel.g - gray) * value;
                    pixel.b = gray + (pixel.b - gray) * value;
                }
            }
            "vignette" => {
                let (w, h) = (fb.width as f32, fb.height as f32);
                for y in 0..fb.height {
                    for x in 0..fb.width {
                        let dx = x as f32 / w - 0.5;
                        let dy = y as f32 / h - 0.5;
                        let factor = 1.0 - value * (dx * dx + dy * dy) * 4.0;
                        let pixel = &mut fb.pixels[(y * fb.width + x) as usize];
                        pixel.r *= factor;
                        pixel.g *= factor;
                        pixel.b *= factor;
                    }
                }
            }
            "bloom" => {
                // Bright-pass box blur added back, strength = value.
                let (w, h) = (fb.width as usize, fb.height as usize);
                let radius = 6usize;
                let bright: Vec<LinearRgb> = fb
                    .pixels
                    .iter()
                    .map(|p| {
                        let excess = (p.luminance() - 0.6).max(0.0);
                        LinearRgb::new(p.r * excess, p.g * excess, p.b * excess)
                    })
                    .collect();
                for y in 0..h {
                    for x in 0..w {
                        let (mut r, mut g, mut b, mut count) = (0.0, 0.0, 0.0, 0.0);
                        for dy in y.saturating_sub(radius)..=(y + radius).min(h - 1) {
                            for dx in x.saturating_sub(radius)..=(x + radius).min(w - 1) {
                                let p = bright[dy * w + dx];
                                r += p.r;
                                g += p.g;
                                b += p.b;
                                count += 1.0;
                            }
                        }
                        let pixel = &mut fb.pixels[y * w + x];
                        pixel.r += r / count * value;
                        pixel.g += g / count * value;
                        pixel.b += b / count * value;
                    }
                }
            }
            "grain" => {
                for (i, pixel) in fb.pixels.iter_mut().enumerate() {
                    let n = crate::noise::hash01(i as i64, 7, 12345) - 0.5;
                    pixel.r += n * value;
                    pixel.g += n * value;
                    pixel.b += n * value;
                }
            }
            _ => {}
        }
    }
}

/// Single-threaded reference render (scalar VM), used to measure
/// the row-parallel batched VM honestly.
pub fn render_scalar(program: &Program, width: u32, height: u32) -> Framebuffer {
    let aspect = width as f32 / height as f32;
    let field = program.simulation.as_ref().map(simulate_field);
    let fields = compute_fields(program, width, height);
    if program.layers.iter().any(|l| l.target.is_some()) {
        let pixels = render_graph_pixels(program, width, height, 0, field.as_ref(), &fields, false);
        return Framebuffer {
            width,
            height,
            pixels,
        };
    }
    let ctx = ExecContext::new(program, field.as_ref()).with_fields(&fields);
    let plans = layer_plans(program);
    let mut scratch = VmScratch::new();
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let v = (y as f32 + 0.5) / height as f32;
            let mut color = LinearRgb::new(
                program.background[0],
                program.background[1],
                program.background[2],
            );
            for plan in &plans {
                let (layer_color, layer_alpha) =
                    execute_layer(&ctx, &mut scratch, plan.layer, u, v, aspect, None);
                color = blend_pixel_op(color, layer_color, plan.blend, plan.opacity * layer_alpha);
            }
            pixels.push(color);
        }
    }
    Framebuffer {
        width,
        height,
        pixels,
    }
}

pub fn debug_pixel(program: &Program, x: u32, y: u32) -> String {
    let aspect = program.width as f32 / program.height as f32;
    let u = (x as f32 + 0.5) / program.width as f32;
    let v = (y as f32 + 0.5) / program.height as f32;
    let field = program.simulation.as_ref().map(simulate_field);
    let fields = compute_fields(program, program.width, program.height);
    let ctx = ExecContext::new(program, field.as_ref()).with_fields(&fields);
    let mut scratch = VmScratch::new();
    let mut out = format!("Pixel: ({x}, {y})\nuv = vec2({u:.5}, {v:.5})\n");
    for layer in &program.layers {
        let mut trace = Vec::new();
        let (color, alpha) =
            execute_layer(&ctx, &mut scratch, layer, u, v, aspect, Some(&mut trace));
        out.push_str(&format!(
            "layer {} color = linear_rgb({:.5}, {:.5}, {:.5}) alpha = {alpha:.5}\n",
            layer.name, color.r, color.g, color.b
        ));
        for line in trace {
            out.push_str(&format!("  {line}\n"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// WGSL code generation (supported subset; clear errors otherwise)
// ---------------------------------------------------------------------------
/// Backend capability matrix (V3 P2): single source of truth for
/// the `prismforge capabilities` command and the docs table.
/// Columns: feature, VM (cpu), WGSL (gpu), JIT.
pub fn backend_capabilities() -> &'static [(&'static str, &'static str, &'static str, &'static str)]
{
    &[
        ("2D layers + blend modes + opacity", "yes", "yes", "yes"),
        ("background", "yes", "yes", "yes"),
        (
            "all builtins (noise/fbm/ridged/worley/curl/warp)",
            "yes",
            "yes (exact hash port)",
            "yes",
        ),
        ("palettes", "yes", "yes", "yes"),
        ("if/for/while/match/break/continue", "yes", "yes", "yes"),
        ("vec4/mat3/mat4/structs/arrays/int", "yes", "yes", "yes"),
        (
            "simulation fields (sample_field)",
            "yes",
            "yes (host field)",
            "yes",
        ),
        (
            "density fields (field/emit/field_sample)",
            "yes",
            "yes (host field)",
            "yes (host field)",
        ),
        (
            "salted noise + hash2/voronoi/cross/aspect",
            "yes",
            "yes (exact hash port)",
            "yes",
        ),
        (
            "effects + particles",
            "yes",
            "yes (host post)",
            "yes (host post)",
        ),
        ("animation time/frame/fps", "yes", "yes", "yes"),
        (
            "texture resources (sample_texture)",
            "yes",
            "no: explicit error",
            "yes (host sample)",
        ),
        (
            "geometry builtins (bezier/stroke/fill/gradients/repeat)",
            "yes",
            "yes",
            "yes (host builtin)",
        ),
        (
            "render graph/passes (sample_target)",
            "yes",
            "no: explicit error",
            "no: explicit error",
        ),
        (
            "3D scenes (objects/materials)",
            "yes",
            "no: explicit error",
            "no: explicit error",
        ),
        (
            "material textures",
            "yes",
            "no: explicit error",
            "no: explicit error",
        ),
        (".pfc v4 export (v3 reader + convert)", "yes", "n/a", "n/a"),
    ]
}

/// WGSL prelude: exact ports of the CPU noise family. The CPU
/// hash is SplitMix64 over u64; WGSL has no u64, so it is
/// emulated with (lo, hi) u32 pairs — hash01 results are then
/// bit-identical to the VM, and CPU/GPU diffs stay at float
/// rounding level.
const WGSL_PRELUDE: &str = "\
struct U64 { lo: u32, hi: u32 }\n\
fn u64_add(a: U64, b: U64) -> U64 { let lo = a.lo + b.lo; let carry = select(0u, 1u, lo < a.lo); return U64(lo, a.hi + b.hi + carry); }\n\
fn u64_xor(a: U64, b: U64) -> U64 { return U64(a.lo ^ b.lo, a.hi ^ b.hi); }\n\
fn u64_shr(a: U64, k: u32) -> U64 { return U64((a.lo >> k) | (a.hi << (32u - k)), a.hi >> k); }\n\
fn mul32(a: u32, b: u32) -> U64 { let a0 = a & 0xffffu; let a1 = a >> 16u; let b0 = b & 0xffffu; let b1 = b >> 16u; let p0 = a0 * b0; let p1 = a0 * b1; let p2 = a1 * b0; let p3 = a1 * b1; let mid = (p0 >> 16u) + (p1 & 0xffffu) + (p2 & 0xffffu); return U64((p0 & 0xffffu) | (mid << 16u), p3 + (p1 >> 16u) + (p2 >> 16u) + (mid >> 16u)); }\n\
fn u64_mul(a: U64, b: U64) -> U64 { let lo = mul32(a.lo, b.lo); return U64(lo.lo, lo.hi + a.lo * b.hi + a.hi * b.lo); }\n\
fn mix64(x0: U64) -> U64 { var x = u64_add(x0, U64(0x7f4a7c15u, 0x9e3779b9u)); x = u64_mul(u64_xor(x, u64_shr(x, 30u)), U64(0x1ce4e5b9u, 0xbf58476du)); x = u64_mul(u64_xor(x, u64_shr(x, 27u)), U64(0x133111ebu, 0x94d049bbu)); return u64_xor(x, u64_shr(x, 31u)); }\n\
fn i64_of(v: i32) -> U64 { return U64(bitcast<u32>(v), select(0u, 0xffffffffu, v < 0)); }\n\
fn hash01(ix: i32, iy: i32, seed: U64) -> f32 { let h = mix64(u64_xor(u64_xor(seed, u64_mul(i64_of(ix), U64(0x7f4a7c15u, 0x9e3779b9u))), u64_mul(i64_of(iy), U64(0x27d4eb4fu, 0xc2b2ae3du)))); return f32(h.hi >> 8u) / 16777216.0; }\n\
fn pf_seed() -> U64 { return U64(uniforms.seed_lo, uniforms.seed_hi); }\n\
fn pf_lerp(a: f32, b: f32, t: f32) -> f32 { return a + (b - a) * t; }\n\
fn value_noise(x: f32, y: f32, seed: U64) -> f32 { let ix = i32(floor(x)); let iy = i32(floor(y)); let fx = x - f32(ix); let fy = y - f32(iy); let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0); let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0); let a = hash01(ix, iy, seed); let b = hash01(ix + 1, iy, seed); let c = hash01(ix, iy + 1, seed); let d = hash01(ix + 1, iy + 1, seed); return pf_lerp(pf_lerp(a, b, ux), pf_lerp(c, d, ux), uy); }\n\
fn pf_fbm(x: f32, y: f32, seed: U64, octaves: f32) -> f32 { let n = u32(clamp(octaves, 1.0, 12.0)); var sum = 0.0; var amp = 0.5; var norm = 0.0; var px = x; var py = y; for (var i = 0u; i < 12u; i++) { if (i >= n) { break; } let rx = px * 0.8 - py * 0.6; let ry = px * 0.6 + py * 0.8; sum += amp * value_noise(rx, ry, u64_add(seed, U64(i * 0x2545u, 0u))); norm += amp; px *= 2.03; py *= 2.03; amp *= 0.5; } return clamp(sum / max(norm, 0.00000011920929), 0.0, 1.0); }\n\
fn pf_ridged(x: f32, y: f32, seed: U64, octaves: f32) -> f32 { let n = u32(clamp(octaves, 1.0, 12.0)); var sum = 0.0; var amp = 0.55; var norm = 0.0; var px = x; var py = y; for (var i = 0u; i < 12u; i++) { if (i >= n) { break; } let v = value_noise(px, py, u64_add(seed, U64(i * 0x9e37u, 0u))); let r = 1.0 - abs(2.0 * v - 1.0); sum += amp * r * r; norm += amp; px = px * 2.11 + 13.7; py = py * 2.11 + 7.3; amp *= 0.52; } return clamp(sum / max(norm, 0.00000011920929), 0.0, 1.0); }\n\
fn pf_worley(x: f32, y: f32, seed: U64) -> f32 { let ix = i32(floor(x)); let iy = i32(floor(y)); var best = 3.4028235e38; for (var dy = -1; dy <= 1; dy++) { for (var dx = -1; dx <= 1; dx++) { let cx = ix + dx; let cy = iy + dy; let px = f32(cx) + hash01(cx, cy, seed); let py = f32(cy) + hash01(cx, cy, u64_xor(seed, U64(0xb529u, 0u))); let d = sqrt((x - px) * (x - px) + (y - py) * (y - py)); if (d < best) { best = d; } } } return best; }\n\
fn pf_curl(x: f32, y: f32, seed: U64) -> vec2<f32> { let e = 0.08; let dx = pf_fbm(x + e, y, seed, 4.0) - pf_fbm(x - e, y, seed, 4.0); let dy = pf_fbm(x, y + e, seed, 4.0) - pf_fbm(x, y - e, seed, 4.0); return vec2<f32>(dy / (2.0 * e), -dx / (2.0 * e)); }\n\
fn pf_warp(x: f32, y: f32, seed: U64, strength: f32) -> vec2<f32> { let qx = pf_fbm(x, y, seed, 4.0); let qy = pf_fbm(x + 5.2, y + 1.3, u64_xor(seed, U64(0x517cc1b7u, 0u)), 4.0); let rx = pf_fbm(x + strength * qx + 1.7, y + strength * qy + 9.2, u64_xor(seed, U64(0x27220a95u, 0u)), 4.0); let ry = pf_fbm(x + strength * qx + 8.3, y + strength * qy + 2.8, u64_xor(seed, U64(0x16566791u, 0u)), 4.0); return vec2<f32>(x + strength * (rx - 0.5) * 2.0, y + strength * (ry - 0.5) * 2.0); }\n\
fn pf_hsv(h: f32, s: f32, v: f32) -> vec4<f32> { let hh = (h - floor(h)) * 6.0; let ss = clamp(s, 0.0, 1.0); let i = floor(hh); let f = hh - i; let p = v * (1.0 - ss); let q = v * (1.0 - ss * f); let t = v * (1.0 - ss * (1.0 - f)); var rgb = vec3<f32>(v, t, p); if (i == 1.0) { rgb = vec3<f32>(q, v, p); } else if (i == 2.0) { rgb = vec3<f32>(p, v, t); } else if (i == 3.0) { rgb = vec3<f32>(p, q, v); } else if (i == 4.0) { rgb = vec3<f32>(t, p, v); } else if (i == 5.0) { rgb = vec3<f32>(v, p, q); } return vec4<f32>(rgb, 1.0); }\n\
fn pf_sign(x: f32) -> f32 { return select(-1.0, 1.0, x >= 0.0); }\n\
fn pf_fract(x: f32) -> f32 { return x - trunc(x); }\n\
fn pf_round(x: f32) -> f32 { return pf_sign(x) * floor(abs(x) + 0.5); }\n\
fn pf_smoothstep(e0: f32, e1: f32, x: f32) -> f32 { let span = select(e1 - e0, 0.000000001, abs(e1 - e0) < 0.000000001); let t = clamp((x - e0) / span, 0.0, 1.0); return t * t * (3.0 - 2.0 * t); }\n\
fn pf_normalize(v: vec4<f32>) -> vec4<f32> { let len = max(sqrt(v.x * v.x + v.y * v.y + v.z * v.z), 0.000000001); return vec4<f32>(v.x / len, v.y / len, v.z / len, 0.0); }\n\
fn pf_pow(x: f32, y: f32) -> f32 { if (x >= 0.0) { return pow(x, y); } let m = pow(-x, y); return select(m, -m, y == trunc(y) && (y % 2.0) != 0.0); }\n\
fn pf_salt(x: f32) -> U64 { if (x <= 0.0) { return U64(0u, 0u); } let hi = u32(x / 4294967296.0); let lo = u32(x - f32(hi) * 4294967296.0); return U64(lo, hi); }\n\
fn pf_seg_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 { let pa = p - a; let ba = b - a; let h = clamp(dot(pa, ba) / max(dot(ba, ba), 0.000000001), 0.0, 1.0); return length(pa - ba * h); }\n\
fn pf_bezier_point(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, t: f32) -> vec2<f32> { let u = 1.0 - t; return u * u * a + 2.0 * u * t * b + t * t * c; }\n\
fn pf_sd_bezier(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> f32 { var best = 3.4028235e38; var prev = pf_bezier_point(a, b, c, 0.0); for (var i = 1; i <= 24; i++) { let next = pf_bezier_point(a, b, c, f32(i) / 24.0); best = min(best, pf_seg_dist(p, prev, next)); prev = next; } return best; }\n\
fn pf_sd_triangle(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> f32 { let dist = min(pf_seg_dist(p, a, b), min(pf_seg_dist(p, b, c), pf_seg_dist(p, c, a))); let s1 = (p.x - b.x) * (a.y - b.y) - (a.x - b.x) * (p.y - b.y); let s2 = (p.x - c.x) * (b.y - c.y) - (b.x - c.x) * (p.y - c.y); let s3 = (p.x - a.x) * (c.y - a.y) - (c.x - a.x) * (p.y - a.y); let inside = !((s1 < 0.0 || s2 < 0.0 || s3 < 0.0) && (s1 > 0.0 || s2 > 0.0 || s3 > 0.0)); return select(dist, -dist, inside); }\n\
fn pf_voronoi(x: f32, y: f32, seed: U64) -> vec3<f32> { let cx = i32(floor(x)); let cy = i32(floor(y)); var f1 = 3.4028235e38; var f2 = 3.4028235e38; var id = 0.0; for (var j = cy - 1; j <= cy + 1; j++) { for (var i = cx - 1; i <= cx + 1; i++) { let px = f32(i) + hash01(i, j, seed); let py = f32(j) + hash01(i, j, u64_xor(seed, U64(0x5eedu, 0u))); let d = sqrt((x - px) * (x - px) + (y - py) * (y - py)); if (d < f1) { f2 = f1; f1 = d; id = hash01(i, j, u64_xor(seed, U64(0xce11u, 0u))); } else if (d < f2) { f2 = d; } } } return vec3<f32>(f1, f2, id); }\n\
fn pf_field_sample(offset: u32, w: u32, h: u32, p: vec2<f32>) -> f32 { if (w == 0u || h == 0u) { return 0.0; } let x = max(clamp(p.x, 0.0, 1.0) * f32(w - 1u), 0.0); let y = max(clamp(p.y, 0.0, 1.0) * f32(h - 1u), 0.0); let x0 = u32(floor(x)); let y0 = u32(floor(y)); let x1 = min(x0 + 1u, w - 1u); let y1 = min(y0 + 1u, h - 1u); let fx = x - f32(x0); let fy = y - f32(y0); let top = field[offset + y0 * w + x0] * (1.0 - fx) + field[offset + y0 * w + x1] * fx; let bottom = field[offset + y1 * w + x0] * (1.0 - fx) + field[offset + y1 * w + x1] * fx; return top * (1.0 - fy) + bottom * fy; }\n\
fn pf_blend(base: vec3<f32>, top: vec3<f32>, mode: u32, alpha: f32) -> vec3<f32> { var blended = top; if (mode == 1u) { blended = base + top; } else if (mode == 2u) { blended = vec3<f32>(1.0) - (vec3<f32>(1.0) - base) * (vec3<f32>(1.0) - top); } else if (mode == 3u) { blended = base * top; } else if (mode == 4u) { blended = vec3<f32>(select(1.0 - 2.0 * (1.0 - base.x) * (1.0 - top.x), 2.0 * base.x * top.x, base.x < 0.5), select(1.0 - 2.0 * (1.0 - base.y) * (1.0 - top.y), 2.0 * base.y * top.y, base.y < 0.5), select(1.0 - 2.0 * (1.0 - base.z) * (1.0 - top.z), 2.0 * base.z * top.z, base.z < 0.5)); } else if (mode == 5u) { blended = (vec3<f32>(1.0) - 2.0 * top) * base * base + 2.0 * top * base; } else if (mode == 6u) { blended = abs(base - top); } else if (mode == 7u) { blended = max(base, top); } else if (mode == 8u) { blended = min(base, top); } let a = clamp(alpha, 0.0, 1.0); return base + (blended - base) * a; }\n";

fn blend_mode_code(blend: &str) -> u32 {
    match blend {
        "additive" => 1,
        "screen" => 2,
        "multiply" => 3,
        "overlay" => 4,
        "soft_light" | "soft-light" => 5,
        "difference" => 6,
        "lighten" => 7,
        "darken" => 8,
        _ => 0,
    }
}

/// Emit the full 2D program as one WGSL compute shader (V3 P2
/// slice 4): every layer with blend/opacity over the
/// background, arbitrary control flow via a pc state machine,
/// palettes as generated functions, simulation field as a
/// storage buffer, exact CPU noise port. Effects/particles are
/// host post-processing (same code as CPU/JIT). 3D scenes and
/// material textures are explicit errors here (auto falls back).
pub fn emit_wgsl(program: &Program) -> Result<String> {
    if !program.render_targets.is_empty() || program.layers.iter().any(|l| l.target.is_some()) {
        bail!(
            "WGSL backend does not support render graph/passes yet; \
             use cpu or auto (capability matrix: prismforge capabilities)"
        );
    }
    if !program.textures.is_empty() {
        bail!(
            "WGSL backend does not support texture resources yet ({} declared); \
             use cpu/jit or auto (capability matrix: prismforge capabilities)",
            program.textures.len()
        );
    }
    if let Some(scene) = &program.scene3d
        && !scene.objects.is_empty()
    {
        bail!(
            "WGSL backend does not support 3D scenes ({} objects); use cpu/jit or auto",
            scene.objects.len()
        );
    }
    let mut body = String::new();
    body.push_str(
        "@group(0) @binding(0) var<storage, read_write> output: array<vec4<f32>>;\n\
         struct Uniforms { width: u32, height: u32, seed_lo: u32, seed_hi: u32, field_res: u32, field_height: u32, time: f32, frame: f32, fps: f32, pad0: u32, pad1: u32, pad2: u32, background: vec4<f32>, field_meta: array<vec4<u32>, 16> }\n\
         @group(0) @binding(1) var<uniform> uniforms: Uniforms;\n\
         @group(0) @binding(2) var<storage, read> field: array<f32>;\n",
    );
    body.push_str(WGSL_PRELUDE);
    // Palette sampler functions from stops (sample_stops port).
    for (index, (_, stops)) in program.palettes.iter().enumerate() {
        body.push_str(&format!("fn pf_palette_{index}(t0: f32) -> vec4<f32> {{\n"));
        if stops.is_empty() {
            body.push_str("return vec4<f32>(0.0, 0.0, 0.0, 1.0);\n}\n");
            continue;
        }
        if stops.len() == 1 {
            let s = stops[0];
            body.push_str(&format!(
                "return vec4<f32>({:?}, {:?}, {:?}, 1.0);\n}}\n",
                s[0], s[1], s[2]
            ));
            continue;
        }
        body.push_str(&format!(
            "let t = clamp(t0, 0.0, 1.0) * {:?};\nlet idx = min(u32(floor(t)), {}u);\nlet ff = t - f32(idx); let frac = ff * ff * (3.0 - 2.0 * ff);\nvar a = vec3<f32>(0.0);\nvar b = vec3<f32>(0.0);\n",
            (stops.len() - 1) as f32,
            stops.len() - 2
        ));
        for (stop_index, stop) in stops.iter().enumerate() {
            body.push_str(&format!(
                "if (idx == {stop_index}u) {{ a = vec3<f32>({:?}, {:?}, {:?}); }}\n",
                stop[0], stop[1], stop[2]
            ));
            if stop_index + 1 < stops.len() {
                let next = stops[stop_index + 1];
                body.push_str(&format!(
                    "if (idx == {stop_index}u) {{ b = vec3<f32>({:?}, {:?}, {:?}); }}\n",
                    next[0], next[1], next[2]
                ));
            }
        }
        body.push_str("return vec4<f32>(a + (b - a) * frac, 1.0);\n}\n");
    }
    body.push_str(
        "@compute @workgroup_size(16, 16)\n\
         fn main(@builtin(global_invocation_id) gid: vec3<u32>) {\n\
         if (gid.x >= uniforms.width || gid.y >= uniforms.height) { return; }\n\
         let uv = (vec2<f32>(f32(gid.x), f32(gid.y)) + 0.5) / vec2<f32>(f32(uniforms.width), f32(uniforms.height));\n\
         let aspect = f32(uniforms.width) / f32(uniforms.height);\n\
         let centered_uv = vec2<f32>((uv.x * 2.0 - 1.0) * aspect, (0.5 - uv.y) * 2.0);\n\
         var base = uniforms.background.rgb;\n\
         base = base + vec3<f32>(select(0.0, field[0], uniforms.field_res > 4294967294u));\n",
    );
    for layer in &program.layers {
        body.push_str(
            "{\nvar out_color: vec4<f32> = vec4<f32>(0.0, 0.0, 0.0, 1.0);\nvar out_alpha: f32 = 1.0;\n",
        );
        for i in 0..layer.registers {
            body.push_str(&format!("var r{i}: vec4<f32> = vec4<f32>(0.0);\n"));
        }
        emit_wgsl_layer(&mut body, program, layer)?;
        body.push_str(&format!(
            "base = pf_blend(base, out_color.rgb, {}u, {:?} * out_alpha);\n}}\n",
            blend_mode_code(&layer.blend),
            layer.opacity
        ));
    }
    body.push_str("output[gid.y * uniforms.width + gid.x] = vec4<f32>(base, 1.0);\n}\n");
    Ok(body)
}

/// One layer as a pc state machine: `loop { switch pc { case N:
/// ...; pc = next; } }` with the same 1M instruction budget as
/// the VM, so if/for/while/match/break/continue and function
/// return jumps all execute identically.
fn emit_wgsl_layer(body: &mut String, program: &Program, layer: &Layer) -> Result<()> {
    let reg = |r: u16| format!("r{r}");
    body.push_str("var pc: u32 = 0u;\nvar budget: u32 = 1000000u;\nloop {\nif (budget == 0u) { break; }\nbudget -= 1u;\nswitch pc {\n");
    for (pc, instr) in layer.instrs.iter().enumerate() {
        body.push_str(&format!("case {pc}u: {{\n"));
        let next = pc + 1;
        match *instr {
            Instr::ConstFloat(r, value) => {
                body.push_str(&format!("{} = vec4<f32>({value:?});\npc = {next}u;\n", reg(r)))
            }
            Instr::ConstColor(r, c) => body.push_str(&format!(
                "{} = vec4<f32>({:?}, {:?}, {:?}, 1.0);\npc = {next}u;\n",
                reg(r),
                c[0],
                c[1],
                c[2]
            )),
            Instr::LoadUv(r) => {
                body.push_str(&format!("{} = vec4<f32>(uv, 0.0, 0.0);\npc = {next}u;\n", reg(r)))
            }
            Instr::LoadCenteredUv(r) => body.push_str(&format!(
                "{} = vec4<f32>(centered_uv, 0.0, 0.0);\npc = {next}u;\n",
                reg(r)
            )),
            Instr::LoadSeed(r) => body.push_str(&format!(
                "{} = vec4<f32>(f32(uniforms.seed_lo) + f32(uniforms.seed_hi) * 4294967296.0);\npc = {next}u;\n",
                reg(r)
            )),
            Instr::Move(a, b) => {
                body.push_str(&format!("{} = {};\npc = {next}u;\n", reg(a), reg(b)))
            }
            Instr::Neg(a, b) => {
                body.push_str(&format!("{} = -{};\npc = {next}u;\n", reg(a), reg(b)))
            }
            Instr::Not(a, b) => body.push_str(&format!(
                "{} = vec4<f32>(select(0.0, 1.0, {}.x == 0.0));\npc = {next}u;\n",
                reg(a),
                reg(b)
            )),
            Instr::Add(a, b, c) => body.push_str(&format!(
                "{} = {} + {};\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c)
            )),
            Instr::Sub(a, b, c) => body.push_str(&format!(
                "{} = {} - {};\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c)
            )),
            Instr::Mul(a, b, c) => body.push_str(&format!(
                "{} = {} * {};\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c)
            )),
            Instr::Div(a, b, c) => body.push_str(&format!(
                "{} = {} / {};\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c)
            )),
            Instr::Mod(a, b, c) => body.push_str(&format!(
                "{} = {} - {} * floor({} / {});\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c),
                reg(b),
                reg(c)
            )),
            Instr::Cmp(a, code, b, c) => {
                let op = ["<", ">", "<=", ">=", "==", "!="][code.min(5) as usize];
                body.push_str(&format!(
                    "{} = vec4<f32>(select(0.0, 1.0, {}.x {op} {}.x));\npc = {next}u;\n",
                    reg(a),
                    reg(b),
                    reg(c)
                ));
            }
            Instr::And(a, b, c) => body.push_str(&format!(
                "{} = vec4<f32>(select(0.0, 1.0, {}.x != 0.0 && {}.x != 0.0));\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c)
            )),
            Instr::Or(a, b, c) => body.push_str(&format!(
                "{} = vec4<f32>(select(0.0, 1.0, {}.x != 0.0 || {}.x != 0.0));\npc = {next}u;\n",
                reg(a),
                reg(b),
                reg(c)
            )),
            Instr::Member(a, b, index) => {
                let component = ["x", "y", "z", "w"][index.min(3) as usize];
                body.push_str(&format!(
                    "{} = vec4<f32>({}.{component});\npc = {next}u;\n",
                    reg(a),
                    reg(b)
                ));
            }
            Instr::CallBuiltin(out, builtin, args, argc) => {
                let expr = wgsl_builtin_expr(builtin, &args, argc, &reg)?;
                body.push_str(&format!("{} = {expr};\npc = {next}u;\n", reg(out)));
            }
            Instr::PaletteSample(out, palette, t_reg) => {
                if (palette as usize) >= program.palettes.len() {
                    bail!("WGSL backend: palette index {palette} out of range");
                }
                body.push_str(&format!(
                    "{} = pf_palette_{palette}({}.x);\npc = {next}u;\n",
                    reg(out),
                    reg(t_reg)
                ));
            }
            Instr::SampleField(out, uv_reg) => body.push_str(&format!(
                "{} = vec4<f32>(pf_field_sample(0u, uniforms.field_res, uniforms.field_height, {}.xy));\npc = {next}u;\n",
                reg(out),
                reg(uv_reg)
            )),
            Instr::SampleNamedField(out, field, uv_reg) => body.push_str(&format!(
                "{{ let meta = uniforms.field_meta[{field}u]; {} = vec4<f32>(pf_field_sample(meta.x, meta.y, meta.z, {}.xy)); }}\npc = {next}u;\n",
                reg(out),
                reg(uv_reg)
            )),
            Instr::Splat(..) => {
                bail!("WGSL backend: emit/splat only runs in host field computation")
            }
            Instr::SampleTexture(..) => {
                bail!("WGSL backend does not support texture resources yet; use cpu/jit or auto")
            }
            Instr::SampleTarget(..) => {
                bail!("WGSL backend does not support render graph/passes yet; use cpu or auto")
            }
            Instr::Jump(target) => body.push_str(&format!("pc = {target}u;\n")),
            Instr::JumpIfFalse(r, target) => body.push_str(&format!(
                "pc = select({target}u, {next}u, {}.x != 0.0);\n",
                reg(r)
            )),
            Instr::StoreColor(r) => {
                body.push_str(&format!("out_color = {};\npc = {next}u;\n", reg(r)))
            }
            Instr::StoreAlpha(r) => body.push_str(&format!(
                "out_alpha = clamp({}.x, 0.0, 1.0);\npc = {next}u;\n",
                reg(r)
            )),
            Instr::StoreOutput(..) => {
                bail!("WGSL backend does not support material textures yet")
            }
            Instr::LoadSurfacePos(r) => body.push_str(&format!(
                "{} = vec4<f32>(uv, 0.0, 0.0);\npc = {next}u;\n",
                reg(r)
            )),
            Instr::LoadSurfaceNormal(r) => body.push_str(&format!(
                "{} = vec4<f32>(0.0, 0.0, 1.0, 0.0);\npc = {next}u;\n",
                reg(r)
            )),
            Instr::LoadTime(r, kind) => {
                if kind == 3 {
                    body.push_str(&format!(
                        "{} = vec4<f32>(aspect);\npc = {next}u;\n",
                        reg(r)
                    ));
                } else {
                    let field = match kind {
                        1 => "frame",
                        2 => "fps",
                        _ => "time",
                    };
                    body.push_str(&format!(
                        "{} = vec4<f32>(uniforms.{field});\npc = {next}u;\n",
                        reg(r)
                    ));
                }
            }
        }
        body.push_str("}\n");
    }
    let end = layer.instrs.len();
    body.push_str(&format!(
        "default: {{ break; }}\n}}\nif (pc >= {end}u) {{ break; }}\n}}\n"
    ));
    Ok(())
}

/// WGSL expression for one builtin call, mirroring
/// `call_builtin_id` exactly (including its edge semantics).
fn wgsl_builtin_expr(
    builtin: u8,
    args: &[u16; 4],
    argc: u8,
    reg: &dyn Fn(u16) -> String,
) -> Result<String> {
    let name = BUILTIN_SIGS[builtin as usize].name;
    let a = reg(args[0]);
    let b = reg(args[1]);
    let c = reg(args[2]);
    let d = reg(args[3]);
    let expr = match name {
        "sin" => format!("vec4<f32>(sin({a}.x))"),
        "cos" => format!("vec4<f32>(cos({a}.x))"),
        "tan" => format!("vec4<f32>(tan({a}.x))"),
        "abs" => format!("vec4<f32>(abs({a}.x))"),
        "exp" => format!("vec4<f32>(exp({a}.x))"),
        "log" => format!("vec4<f32>(log(max({a}.x, 0.000000001)))"),
        "sqrt" => format!("vec4<f32>(sqrt(max({a}.x, 0.0)))"),
        "floor" => format!("vec4<f32>(floor({a}.x))"),
        "ceil" => format!("vec4<f32>(ceil({a}.x))"),
        "round" => format!("vec4<f32>(pf_round({a}.x))"),
        "fract" => format!("vec4<f32>(pf_fract({a}.x))"),
        "sign" => format!("vec4<f32>(pf_sign({a}.x))"),
        "saturate" => format!("vec4<f32>(clamp({a}.x, 0.0, 1.0))"),
        "float" => format!("vec4<f32>({a}.x)"),
        "length" => format!("vec4<f32>(length({a}.xy))"),
        "distance" => format!("vec4<f32>(distance({a}.xy, {b}.xy))"),
        "dot" => format!("vec4<f32>(dot({a}, {b}))"),
        "normalize" => format!("pf_normalize({a})"),
        "mix" | "lerp" => format!("mix({a}, {b}, vec4<f32>({c}.x))"),
        "clamp" => format!("vec4<f32>(clamp({a}.x, {b}.x, {c}.x))"),
        "step" => format!("vec4<f32>(step({a}.x, {b}.x))"),
        "smoothstep" => format!("vec4<f32>(pf_smoothstep({a}.x, {b}.x, {c}.x))"),
        "vec2" => {
            if argc == 1 {
                format!("vec4<f32>({a}.x, {a}.x, 0.0, 0.0)")
            } else {
                format!("vec4<f32>({a}.x, {b}.x, 0.0, 0.0)")
            }
        }
        "vec3" => {
            if argc == 1 {
                format!("vec4<f32>({a}.x, {a}.x, {a}.x, 0.0)")
            } else {
                format!("vec4<f32>({a}.x, {b}.x, {c}.x, 0.0)")
            }
        }
        "vec4" => match argc {
            0 | 1 => format!("vec4<f32>({a}.x)"),
            2 => format!("vec4<f32>({a}.x, {b}.x, 0.0, 0.0)"),
            3 => format!("vec4<f32>({a}.x, {b}.x, {c}.x, 0.0)"),
            _ => format!("vec4<f32>({a}.x, {b}.x, {c}.x, {d}.x)"),
        },
        "int" | "trunc" => format!("vec4<f32>(trunc({a}.x))"),
        "rgb" => format!("vec4<f32>({a}.x, {b}.x, {c}.x, 1.0)"),
        "hsv" => format!("pf_hsv({a}.x, {b}.x, {c}.x)"),
        "pow" => format!("vec4<f32>(pf_pow({a}.x, {b}.x))"),
        "min" => format!("vec4<f32>(min({a}.x, {b}.x))"),
        "max" => format!("vec4<f32>(max({a}.x, {b}.x))"),
        "atan2" => format!("vec4<f32>(atan2({a}.x, {b}.x))"),
        "luminance" => format!("vec4<f32>(dot({a}.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)))"),
        "rotate" => format!(
            "vec4<f32>({a}.x * cos({b}.x) - {a}.y * sin({b}.x), {a}.x * sin({b}.x) + {a}.y * cos({b}.x), 0.0, 0.0)"
        ),
        "random" => format!(
            "vec4<f32>(hash01(i32(trunc({a}.x * 1024.0)), i32(trunc({a}.y * 1024.0)), u64_xor(pf_seed(), pf_salt({b}.x))))"
        ),
        "noise" => {
            if argc > 1 {
                format!("vec4<f32>(value_noise({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({b}.x))))")
            } else {
                format!("vec4<f32>(value_noise({a}.x, {a}.y, pf_seed()))")
            }
        }
        "fbm" => {
            if argc > 2 {
                format!(
                    "vec4<f32>(pf_fbm({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({c}.x)), {b}.x))"
                )
            } else if argc > 1 {
                format!("vec4<f32>(pf_fbm({a}.x, {a}.y, pf_seed(), {b}.x))")
            } else {
                format!("vec4<f32>(pf_fbm({a}.x, {a}.y, pf_seed(), 5.0))")
            }
        }
        "ridged" => {
            if argc > 2 {
                format!(
                    "vec4<f32>(pf_ridged({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({c}.x)), {b}.x))"
                )
            } else if argc > 1 {
                format!("vec4<f32>(pf_ridged({a}.x, {a}.y, pf_seed(), {b}.x))")
            } else {
                format!("vec4<f32>(pf_ridged({a}.x, {a}.y, pf_seed(), 5.0))")
            }
        }
        "worley" => {
            if argc > 1 {
                format!("vec4<f32>(pf_worley({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({b}.x))))")
            } else {
                format!("vec4<f32>(pf_worley({a}.x, {a}.y, pf_seed()))")
            }
        }
        "curl" => {
            if argc > 1 {
                format!(
                    "vec4<f32>(pf_curl({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({b}.x))), 0.0, 0.0)"
                )
            } else {
                format!("vec4<f32>(pf_curl({a}.x, {a}.y, pf_seed()), 0.0, 0.0)")
            }
        }
        "domain_warp" => {
            if argc > 2 {
                format!(
                    "vec4<f32>(pf_warp({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({c}.x)), {b}.x), 0.0, 0.0)"
                )
            } else {
                format!("vec4<f32>(pf_warp({a}.x, {a}.y, pf_seed(), {b}.x), 0.0, 0.0)")
            }
        }
        "hash2" => {
            if argc > 1 {
                format!(
                    "vec4<f32>(hash01(i32(trunc({a}.x)), i32(trunc({a}.y)), u64_xor(pf_seed(), pf_salt({b}.x))))"
                )
            } else {
                format!("vec4<f32>(hash01(i32(trunc({a}.x)), i32(trunc({a}.y)), pf_seed()))")
            }
        }
        "voronoi" => {
            if argc > 1 {
                format!(
                    "vec4<f32>(pf_voronoi({a}.x, {a}.y, u64_xor(pf_seed(), pf_salt({b}.x))), 0.0)"
                )
            } else {
                format!("vec4<f32>(pf_voronoi({a}.x, {a}.y, pf_seed()), 0.0)")
            }
        }
        "cross" => format!(
            "vec4<f32>({a}.y * {b}.z - {a}.z * {b}.y, {a}.z * {b}.x - {a}.x * {b}.z, {a}.x * {b}.y - {a}.y * {b}.x, 0.0)"
        ),
        "glow" => format!("vec4<f32>(exp(-abs({a}.x) / max({b}.x, 0.000001)))"),
        "sd_circle" => format!("vec4<f32>(length({a}.xy) - {b}.x)"),
        "sd_box" => format!(
            "vec4<f32>(length(max(abs({a}.xy) - {b}.xy, vec2<f32>(0.0))) + min(max(abs({a}.x) - {b}.x, abs({a}.y) - {b}.y), 0.0))"
        ),
        "sd_ring" => format!("vec4<f32>(abs(length({a}.xy) - {b}.x) - {c}.x)"),
        "sd_segment" => format!(
            "vec4<f32>(length(({a}.xy - {b}.xy) - ({c}.xy - {b}.xy) * clamp(dot({a}.xy - {b}.xy, {c}.xy - {b}.xy) / max(dot({c}.xy - {b}.xy, {c}.xy - {b}.xy), 0.000000001), 0.0, 1.0)) - {d}.x)"
        ),
        "sdf_union" => format!("vec4<f32>(min({a}.x, {b}.x))"),
        "sdf_intersection" => format!("vec4<f32>(max({a}.x, {b}.x))"),
        "sdf_difference" => format!("vec4<f32>(max({a}.x, -{b}.x))"),
        "sdf_smooth_union" => format!(
            "{{ let k = max({c}.x, 0.000001); let h = clamp(0.5 + 0.5 * ({b}.x - {a}.x) / k, 0.0, 1.0); vec4<f32>({b}.x * (1.0 - h) + {a}.x * h - k * h * (1.0 - h)) }}"
        ),
        "ease_in" => format!("{{ let t = clamp({a}.x, 0.0, 1.0); vec4<f32>(t * t) }}"),
        "ease_out" => {
            format!("{{ let u = 1.0 - clamp({a}.x, 0.0, 1.0); vec4<f32>(1.0 - u * u) }}")
        }
        "ease_in_out" => {
            format!("{{ let t = clamp({a}.x, 0.0, 1.0); vec4<f32>(t * t * (3.0 - 2.0 * t)) }}")
        }
        "ease_out_back" => format!(
            "{{ let u = clamp({a}.x, 0.0, 1.0) - 1.0; vec4<f32>(1.0 + 2.70158 * u * u * u + 1.70158 * u * u) }}"
        ),
        "pulse" => format!("vec4<f32>(0.5 + 0.5 * sin({a}.x * 6.2831855))"),
        "loop_time" => format!(
            "{{ let p = max({b}.x, 0.000000001); vec4<f32>({a}.x - floor({a}.x / p) * p) }}"
        ),
        "pingpong" => format!(
            "{{ let p = max({b}.x, 0.000000001); let s = 2.0 * p; let w = {a}.x - floor({a}.x / s) * s; vec4<f32>(1.0 - abs(1.0 - w / p)) }}"
        ),
        "sd_bezier" => format!("vec4<f32>(pf_sd_bezier({a}.xy, {b}.xy, {c}.xy, {d}.xy))"),
        "bezier_point" => format!(
            "vec4<f32>(pf_bezier_point({a}.xy, {b}.xy, {c}.xy, clamp({d}.x, 0.0, 1.0)), 0.0, 0.0)"
        ),
        "stroke" => format!(
            "{{ let w = max({b}.x, 0.0); let soft = max(w * 0.5, 0.0001); let t = clamp((abs({a}.x) - w) / soft, 0.0, 1.0); vec4<f32>(1.0 - t * t * (3.0 - 2.0 * t)) }}"
        ),
        "fill" => format!(
            "{{ let soft = max({b}.x, 0.0001); let t = clamp(({a}.x + soft) / (2.0 * soft), 0.0, 1.0); vec4<f32>(1.0 - t * t * (3.0 - 2.0 * t)) }}"
        ),
        "linear_gradient" => format!(
            "vec4<f32>(clamp(dot({a}.xy - {b}.xy, {c}.xy - {b}.xy) / max(dot({c}.xy - {b}.xy, {c}.xy - {b}.xy), 0.000000001), 0.0, 1.0))"
        ),
        "radial_gradient" => {
            format!("vec4<f32>(clamp(length({a}.xy - {b}.xy) / max({c}.x, 0.000000001), 0.0, 1.0))")
        }
        "repeat_uv" => format!(
            "{{ let cells = max({b}.x, 0.000001); let scaled = {a}.xy * cells; vec4<f32>((scaled - floor(scaled) - vec2<f32>(0.5)) / cells, 0.0, 0.0) }}"
        ),
        "repeat_id" => format!(
            "{{ let cells = max({b}.x, 0.000001); vec4<f32>(floor({a}.xy * cells), 0.0, 0.0) }}"
        ),
        "sd_triangle" => {
            format!("vec4<f32>(pf_sd_triangle({a}.xy, {b}.xy, {c}.xy, {d}.xy))")
        }
        "sd_rounded_box" => format!(
            "{{ let r = max({c}.x, 0.0); let q = abs({a}.xy) - max({b}.xy - vec2<f32>(r), vec2<f32>(0.0)); vec4<f32>(length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r) }}"
        ),
        other => bail!("WGSL backend does not support builtin '{other}'"),
    };
    Ok(expr)
}

// ---------------------------------------------------------------------------
// Formatter: canonical indentation, idempotent for formatted input
// ---------------------------------------------------------------------------
/// Token-based formatter (V3 P3 slice 6): re-emits the lexer's
/// token stream with canonical spacing/indentation instead of
/// trimming lines. Comments are recovered from the gaps between
/// tokens and preserved (trailing comments stay trailing, own-
/// line comments stay own-line); one blank line is preserved;
/// `{`/`;` force line breaks so one-liners expand. Idempotent:
/// formatting formatted output is a fixed point (tested), and
/// the result parses/renders identically.
pub fn format_source(source: &str) -> Result<String> {
    // Validate first; never format broken code into something
    // else. Module files (no scene) format too.
    if parse(source).is_err() {
        parse_module(source)?;
    }
    let (tokens, errors) = lex_recovering(source);
    if !errors.is_empty() {
        return Err(join_diagnostics(errors));
    }
    // Items: tokens plus comments found in inter-token gaps.
    enum Item {
        Tok(usize),
        Comment(String, bool), // text, was trailing on prev line
    }
    let mut items: Vec<(Item, usize)> = Vec::new(); // item, blank lines before
    let mut prev_end = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        if matches!(token.kind, TokenKind::Eof) {
            // Trailing comments after the last token.
            let gap = &source[prev_end..];
            let mut rest = gap;
            let mut blanks = gap.matches('\n').count().saturating_sub(1);
            while let Some(at) = rest.find("//").or_else(|| rest.find("/*")) {
                let (text, used) = if rest[at..].starts_with("//") {
                    let end = rest[at..].find('\n').unwrap_or(rest.len() - at);
                    (&rest[at..at + end], at + end)
                } else {
                    let end = rest[at..]
                        .find("*/")
                        .map(|e| e + 2)
                        .unwrap_or(rest.len() - at);
                    (&rest[at..at + end], at + end)
                };
                let trailing = !rest[..at].contains('\n') && !items.is_empty();
                items.push((Item::Comment(text.trim_end().to_string(), trailing), blanks));
                blanks = 0;
                rest = &rest[used..];
            }
            break;
        }
        let gap = &source[prev_end..token.span.start];
        let mut rest = gap;
        let mut blanks = gap.matches('\n').count().saturating_sub(1);
        let mut gap_newlines = gap.matches('\n').count();
        while let Some(at) = rest.find("//").or_else(|| rest.find("/*")) {
            let (text, used) = if rest[at..].starts_with("//") {
                let end = rest[at..].find('\n').unwrap_or(rest.len() - at);
                (&rest[at..at + end], at + end)
            } else {
                let end = rest[at..]
                    .find("*/")
                    .map(|e| e + 2)
                    .unwrap_or(rest.len() - at);
                (&rest[at..at + end], at + end)
            };
            let trailing = !rest[..at].contains('\n') && !items.is_empty();
            items.push((Item::Comment(text.trim_end().to_string(), trailing), blanks));
            blanks = 0;
            gap_newlines = rest[used..].matches('\n').count();
            rest = &rest[used..];
        }
        let _ = gap_newlines;
        items.push((Item::Tok(index), blanks));
        prev_end = token.span.end;
    }

    let text_of = |index: usize| -> &str {
        let token = &tokens[index];
        &source[token.span.start..token.span.end]
    };
    let mut out = String::new();
    let mut depth = 0usize;
    let mut line_start = true;
    let mut prev_text = "";
    let mut prev_kind: Option<&TokenKind> = None;
    let mut force_break = false;
    for (item, blanks) in &items {
        match item {
            Item::Comment(text, trailing) => {
                if *trailing && !line_start {
                    out.push(' ');
                    out.push_str(text);
                    if text.starts_with("//") {
                        out.push('\n');
                        line_start = true;
                    }
                } else {
                    if !line_start {
                        out.push('\n');
                    }
                    if *blanks > 0 && !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&"    ".repeat(depth));
                    out.push_str(text);
                    out.push('\n');
                    line_start = true;
                }
                force_break = false;
            }
            Item::Tok(index) => {
                let token = &tokens[*index];
                let text = text_of(*index);
                let is_close = text == "}";
                if is_close {
                    depth = depth.saturating_sub(1);
                }
                let break_before =
                    force_break || (is_close && prev_text != "{" && !line_start && !out.is_empty());
                if break_before && !line_start {
                    out.push('\n');
                    line_start = true;
                }
                if line_start {
                    if *blanks > 0 && !out.is_empty() && prev_text != "{" {
                        out.push('\n');
                    }
                    out.push_str(&"    ".repeat(depth));
                    line_start = false;
                } else if needs_space(prev_text, prev_kind, text, &token.kind) {
                    out.push(' ');
                }
                out.push_str(text);
                if text == "{" {
                    depth += 1;
                }
                force_break = text == "{" || text == ";";
                prev_text = text;
                prev_kind = Some(&token.kind);
            }
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Canonical inter-token spacing for the formatter.
fn needs_space(prev: &str, prev_kind: Option<&TokenKind>, text: &str, kind: &TokenKind) -> bool {
    if prev.is_empty() {
        return false;
    }
    // No space before closers/separators/member access/range.
    if matches!(text, ";" | "," | ")" | "]" | "." | ".." | ":") {
        return false;
    }
    // No space after openers/member access/range/unary ops.
    if matches!(prev, "(" | "[" | "." | ".." | "!" | "::") {
        return false;
    }
    // Call/index: `name(`, `name[`, `)(`, `][`.
    if text == "(" || text == "[" {
        let prev_is_value = matches!(
            prev_kind,
            Some(TokenKind::Ident(_)) | Some(TokenKind::Int(_)) | Some(TokenKind::Float(_))
        ) || matches!(prev, ")" | "]");
        // Keywords keep a space: `if (`, `for (`, `match (`.
        let keyword = matches!(prev, "if" | "for" | "while" | "match" | "return");
        return !(prev_is_value && !keyword);
    }
    // Unary minus/plus after an operator or opener binds tight.
    if matches!(prev, "=" | "," | "(" | "[" | "{" | ":" | "=>" | "->") && matches!(text, "-" | "+")
    {
        return false;
    }
    let _ = kind;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test-only counting allocator (V3 PR2 allocation evidence).
    // Thread-local count, so parallel tests on other threads do
    // not pollute a measurement taken on this thread.
    thread_local! {
        static ALLOC_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    struct CountingAllocator;

    // SAFETY: forwards every operation to the system allocator;
    // counting uses a thread-local Cell and never allocates.
    unsafe impl std::alloc::GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            let _ = ALLOC_COUNT.try_with(|count| count.set(count.get() + 1));
            unsafe { std::alloc::System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL_ALLOCATOR: CountingAllocator = CountingAllocator;

    fn alloc_count() -> usize {
        ALLOC_COUNT.with(|count| count.get())
    }

    const FIRST: &str = r#"
scene "First Image" {
    resolution 1280 x 720;
    layer main {
        let p = uv * 12.0;
        let wave = sin(p.x) + cos(p.y);
        let t = wave * 0.25 + 0.5;
        color = mix(#041122, #00DDEE, t);
    }
    export "first.png";
}
"#;

    #[test]
    fn milestone1_program_compiles_and_renders() {
        let program = compile(FIRST).expect("compile");
        assert_eq!((program.width, program.height), (1280, 720));
        let fb = render(&program);
        let first = fb.pixels[0];
        assert!(fb.pixels.iter().any(|p| (p.g - first.g).abs() > 0.01));
    }

    #[test]
    fn bytecode_roundtrip_pixels_agree() {
        let program = compile(FIRST).expect("compile");
        let decoded = decode(&encode(&program)).expect("decode");
        let a = render(&program);
        let b = render(&decoded);
        for (x, y) in a.pixels.iter().zip(b.pixels.iter()) {
            assert_eq!((x.r, x.g, x.b), (y.r, y.g, y.b));
        }
    }

    #[test]
    fn formula_change_changes_image() {
        let a = render(&compile(FIRST).unwrap());
        let b = render(&compile(&FIRST.replace("uv * 12.0", "uv * 3.0")).unwrap());
        assert!(
            a.pixels
                .iter()
                .zip(b.pixels.iter())
                .any(|(x, y)| (x.g - y.g).abs() > 0.01)
        );
    }

    #[test]
    fn functions_var_if_for_params_palettes() {
        let source = r#"
param scale: float = 4.0 range(1.0, 10.0);
fn wave(p: vec2, frequency: float) -> float {
    var total = 0.0;
    for i in 0..4 {
        total += sin(p.x * frequency + float(i));
    }
    if total > 0.0 {
        return total * 0.25;
    }
    return 0.1;
}
scene "M2" {
    resolution 320 x 180;
    seed 42;
    background #050510;
    palette ocean { #041122, #0A5C7A, #00DDEE }
    layer main {
        let t = wave(centered_uv, scale);
        color = gradient(ocean, clamp(t + 0.5, 0.0, 1.0));
    }
    effects { vignette(0.2); saturation(1.1); }
    export "m2.png";
}
"#;
        let program = compile(source).expect("compile m2");
        assert_eq!(program.params.len(), 1);
        let fb = render(&program);
        assert!(fb.pixels.iter().any(|p| p.g > 0.01));
        let decoded = decode(&encode(&program)).expect("decode m2");
        let fb2 = render(&decoded);
        assert_eq!(fb.pixels[100].g, fb2.pixels[100].g);
        // Parameter override changes output.
        let mut overrides = HashMap::new();
        overrides.insert("scale".to_string(), "9.0".to_string());
        let changed = render(&compile_with(source, &overrides).unwrap());
        assert!(
            fb.pixels
                .iter()
                .zip(changed.pixels.iter())
                .any(|(x, y)| (x.g - y.g).abs() > 0.001)
        );
    }

    #[test]
    fn recursion_and_immutability_rejected() {
        let recursive = "fn f(x: float) -> float { return f(x); } scene \"s\" { layer m { color = #FF0000 * f(1.0); } }";
        assert!(
            compile(recursive)
                .unwrap_err()
                .to_string()
                .contains("E0701")
        );
        let immutable = "scene \"s\" { layer m { let x = 1.0; x += 1.0; color = #FF0000; } }";
        assert!(
            compile(immutable)
                .unwrap_err()
                .to_string()
                .contains("E0504")
        );
    }

    #[test]
    fn layers_blend_and_shapes() {
        let source = r#"
scene "Layers" {
    resolution 320 x 180;
    background #101020;
    circle sun {
        position vec2(0.3, 0.2);
        radius 0.25;
        fill #FFAA33;
    }
    layer glow {
        blend additive;
        opacity 0.5;
        color = #224466 * exp(-length(centered_uv) * 2.0);
    }
}
"#;
        let program = compile(source).expect("compile layers");
        assert_eq!(program.layers.len(), 2);
        let fb = render(&program);
        assert!(fb.pixels.iter().any(|p| p.r > 0.2));
    }

    #[test]
    fn optimizer_preserves_pixels() {
        let source = "scene \"s\" { resolution 64 x 36; layer m { let a = 2.0 * 3.0; let unused = sin(1.0); color = mix(#000000, #FFFFFF, a * uv.x * 0.1); } }";
        let mut program = compile(source).unwrap();
        let before = render(&program);
        let (count_before, count_after) = optimize(&mut program, 2);
        assert!(count_after < count_before);
        let after = render(&program);
        for (x, y) in before.pixels.iter().zip(after.pixels.iter()) {
            assert!((x.r - y.r).abs() < 1e-6);
        }
    }

    #[test]
    fn corrupted_bytecode_rejected() {
        let program = compile(FIRST).unwrap();
        let mut bytes = encode(&program);
        bytes[20] ^= 0xFF;
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn formatter_token_based_idempotent_comment_preserving() {
        let messy = "// header comment\nscene   \"Fmt\"{resolution 64 x 36;seed 7;// trailing\nlayer main{let p=uv*2.0;/* block */color=mix(#000000,#FFFFFF,p.x);alpha=1.0;}\n\n// before export\nexport \"fmt.png\";}";
        let formatted = format_source(messy).expect("format messy");
        assert!(formatted.contains("// header comment"), "{formatted}");
        assert!(formatted.contains("// trailing"), "{formatted}");
        assert!(formatted.contains("/* block */"), "{formatted}");
        assert!(formatted.contains("// before export"), "{formatted}");
        assert!(
            formatted.contains("    layer main {\n        let p = uv * 2.0;"),
            "{formatted}"
        );
        assert_eq!(formatted, format_source(&formatted).unwrap(), "idempotent");
        // Render-identical to the unformatted source.
        let a = framebuffer_hash(&render_scaled(&compile(messy).unwrap(), 32, 18));
        let b = framebuffer_hash(&render_scaled(&compile(&formatted).unwrap(), 32, 18));
        assert_eq!(a, b);
        // Every shipped example formats idempotently.
        for source in [
            include_str!("../examples/first.pf"),
            include_str!("../examples/geometry.pf"),
            include_str!("../examples/render-graph.pf"),
            include_str!("../examples/textures.pf"),
            include_str!("../examples/animation.pf"),
        ] {
            let once = format_source(source).expect("format example");
            assert_eq!(once, format_source(&once).unwrap(), "example idempotent");
        }
        // Broken code is rejected, not mangled.
        assert!(format_source("scene \"x\" { layer ").is_err());
    }

    #[test]
    fn wgsl_emission_and_formatter_idempotent() {
        let program = compile(FIRST).unwrap();
        let wgsl = emit_wgsl(&program).expect("wgsl");
        assert!(wgsl.contains("@compute"));
        let formatted = format_source(FIRST).unwrap();
        assert_eq!(formatted, format_source(&formatted).unwrap());
    }

    #[test]
    fn particles_simulation_and_3d_render() {
        let source = r#"
material gold { base_color #D9A84A; metallic 1.0; roughness 0.2; }
scene "Studio" {
    resolution 160 x 90;
    camera { position vec3(0.0, 1.5, 5.0); target vec3(0.0, 0.5, 0.0); focal_length 50.0; }
    environment { color #F3EBE0; intensity 0.6; }
    plane floor { position vec3(0.0, 0.0, 0.0); material gold; }
    sphere orb { position vec3(0.0, 0.6, 0.0); radius 0.6; material gold; }
    point_light key { position vec3(-3.0, 5.0, 3.0); color #FFF2DB; intensity 12.0; }
    particles dust { count 500; steps 10; opacity 0.4; }
}
"#;
        let program = compile(source).expect("compile 3d");
        let fb = render(&program);
        assert!(fb.pixels.iter().any(|p| p.r > 0.05));
        let sim = "scene \"sim\" { resolution 64 x 36; simulation rd { resolution 64; iterations 50; feed 0.037; kill 0.060; } layer m { color = mix(#041723, #36F4D1, sample_field(uv) * 2.0); } }";
        let program = compile(sim).expect("compile sim");
        let fb = render(&program);
        assert_eq!(fb.pixels.len(), 64 * 36);
    }
    const TEXTURED: &str = r#"
material marble {
    base_color #EDEAE2;
    roughness 0.3;
    texture {
        let n = fbm(surface_uv * vec2(7.0, 3.5), 4);
        let vein = exp(-abs(sin((surface_uv.x * 5.0 + n * 4.5) * 3.14159)) * 4.0);
        albedo = mix(#EDEAE2, #2E3440, vein * 0.85);
        height = vein;
        roughness = 0.2 + vein * 0.4;
    }
}
scene "Textured" {
    resolution 64 x 36;
    camera { position vec3(0.0, 1.4, 5.0); target vec3(0.0, 0.6, 0.0); focal_length 50.0; }
    environment { color #EFE9DC; intensity 0.6; }
    plane floor { position vec3(0.0, 0.0, 0.0); material marble; }
    sphere orb { position vec3(0.0, 0.65, 0.0); radius 0.65; material marble; }
    point_light key { position vec3(-3.0, 5.0, 3.0); color #FFF2DB; intensity 12.0; }
}
"#;

    fn pixels_differ(a: &Framebuffer, b: &Framebuffer) -> usize {
        a.pixels
            .iter()
            .zip(b.pixels.iter())
            .filter(|(x, y)| {
                (x.r - y.r).abs() > 0.01 || (x.g - y.g).abs() > 0.01 || (x.b - y.b).abs() > 0.01
            })
            .count()
    }

    #[test]
    fn material_texture_compiles_and_roundtrips() {
        let program = compile(TEXTURED).expect("compile textured");
        let scene = program.scene3d.as_ref().expect("scene3d");
        let texture = scene.materials[0]
            .texture
            .as_ref()
            .expect("texture program");
        assert!(texture.has_albedo && texture.has_height);
        assert!(!texture.instrs.is_empty() && texture.registers > 0);
        // Bytecode roundtrip preserves the texture program exactly and
        // renders identically.
        let decoded = decode(&encode(&program)).expect("decode textured");
        let decoded_texture = decoded.scene3d.as_ref().unwrap().materials[0]
            .texture
            .as_ref()
            .expect("decoded texture");
        assert_eq!(decoded_texture.instrs.len(), texture.instrs.len());
        assert_eq!(decoded_texture.registers, texture.registers);
        assert!(decoded_texture.has_albedo && decoded_texture.has_height);
        let a = render(&program);
        let b = render(&decoded);
        assert_eq!(pixels_differ(&a, &b), 0);
        // Textured shading visibly differs from the flat base color.
        let start = TEXTURED.find("    texture {").unwrap();
        let end = TEXTURED[start..].find("\n    }\n").unwrap() + start + 7;
        let flat_source = format!("{}{}", &TEXTURED[..start], &TEXTURED[end..]);
        let flat_fb = render(&compile(&flat_source).expect("compile flat"));
        assert!(
            pixels_differ(&a, &flat_fb) > 100,
            "texture should change many pixels"
        );
        // Surface outputs outside a texture block are rejected.
        let bad =
            "scene \"s\" { resolution 16 x 16; layer m { albedo = #FF0000; color = #00FF00; } }";
        assert!(compile(bad).is_err());
    }

    #[test]
    fn refraction_and_dof_parse_and_change_pixels() {
        let glass = r#"
material checker {
    base_color #F2E8D5;
    roughness 0.6;
    texture {
        let cell = floor(surface_uv.x * 1.5) + floor(surface_uv.y * 1.5);
        let m = cell - floor(cell * 0.5) * 2.0;
        albedo = mix(#1B2A4A, #F2E8D5, m);
    }
}
material glass { base_color #DFF2FF; roughness 0.05; ior 1.5; transmission 0.95; }
scene "Glass" {
    resolution 96 x 54;
    camera { position vec3(0.0, 1.5, 5.0); target vec3(0.0, 0.7, 0.0); focal_length 50.0; }
    environment { color #DCE9F2; intensity 0.55; }
    plane floor { position vec3(0.0, 0.0, 0.0); material checker; }
    sphere orb { position vec3(0.0, 0.85, 0.0); radius 0.85; material glass; }
    point_light key { position vec3(-3.0, 5.0, 3.0); color #FFF2DB; intensity 12.0; }
}
"#;
        let program = compile(glass).expect("compile glass");
        let scene = program.scene3d.as_ref().unwrap();
        let glass_mat = scene.materials.iter().find(|m| m.name == "glass").unwrap();
        assert!((glass_mat.ior - 1.5).abs() < 1e-6);
        assert!((glass_mat.transmission - 0.95).abs() < 1e-6);
        let glass_fb = render(&program);
        let opaque = glass.replace("transmission 0.95", "transmission 0.0");
        let opaque_fb = render(&compile(&opaque).expect("compile opaque"));
        assert!(
            pixels_differ(&glass_fb, &opaque_fb) > 50,
            "refraction should change the sphere interior"
        );
        // Roundtrip keeps ior/transmission and pixels.
        let decoded = decode(&encode(&program)).expect("decode glass");
        assert_eq!(pixels_differ(&glass_fb, &render(&decoded)), 0);

        let dof = r#"
material ivory { base_color #EEE5D6; roughness 0.35; }
material gold { base_color #D9A84A; metallic 1.0; roughness 0.2; }
material teal { base_color #176B73; roughness 0.3; }
scene "DOF" {
    resolution 96 x 54;
    camera {
        position vec3(0.0, 1.4, 5.5);
        target vec3(0.0, 0.7, 0.0);
        focal_length 55.0;
        aperture 0.3;
        focus_distance 5.5;
    }
    render { samples 8; }
    environment { color #F3EBE0; intensity 0.6; }
    plane floor { position vec3(0.0, 0.0, 0.0); material ivory; }
    sphere hero { position vec3(0.0, 0.85, 0.0); radius 0.55; material gold; }
    sphere front { position vec3(-1.3, 0.55, 2.2); radius 0.55; material teal; }
    sphere back { position vec3(1.6, 0.6, -2.2); radius 0.6; material teal; }
    point_light key { position vec3(-3.0, 5.0, 3.0); color #FFF2DB; intensity 12.0; }
}
"#;
        let program = compile(dof).expect("compile dof");
        let scene = program.scene3d.as_ref().unwrap();
        assert!((scene.aperture - 0.3).abs() < 1e-6);
        assert!((scene.focus_distance - 5.5).abs() < 1e-6);
        assert_eq!(scene.samples, 8);
        let dof_fb = render(&program);
        let pinhole = dof.replace("aperture 0.3", "aperture 0.0");
        let pinhole_fb = render(&compile(&pinhole).expect("compile pinhole"));
        assert!(
            pixels_differ(&dof_fb, &pinhole_fb) > 50,
            "depth of field should blur out-of-focus objects"
        );
        // Deterministic: same render twice, and through bytecode.
        assert_eq!(pixels_differ(&dof_fb, &render(&program)), 0);
        let decoded = decode(&encode(&program)).expect("decode dof");
        assert_eq!(pixels_differ(&dof_fb, &render(&decoded)), 0);
    }

    // ---- V3 PR1: determinism + O-level locks --------------------

    const LOOP_PALETTE: &str = r#"
scene "LoopPalette" {
    resolution 96 x 54;
    seed 1234;
    background #050510;
    palette ocean { #041122, #0A5C7A, #00DDEE, #FFF3D6 }
    layer main {
        var total = 0.0;
        for i in 0..6 {
            let wave = sin(centered_uv.x * 4.0 + float(i) * 1.7)
                + cos(centered_uv.y * 3.0 - float(i));
            if wave > 0.0 {
                total += exp(-abs(wave) * 2.0);
            } else {
                total += fbm(centered_uv * 2.0 + vec2(float(i) * 0.31), 4) * 0.4;
            }
        }
        let t = clamp(total * 0.22 + noise(uv * 9.0) * 0.15, 0.0, 1.0);
        color = gradient(ocean, t);
        alpha = 0.9;
    }
    layer glow {
        blend additive;
        opacity 0.4;
        color = #224466 * exp(-length(centered_uv) * 2.5);
    }
}
"#;

    #[test]
    fn determinism_repeated_threads_and_bytecode() {
        for source in [FIRST, LOOP_PALETTE] {
            let program = compile(source).expect("compile determinism corpus");
            let reference = framebuffer_hash(&render_scaled(&program, 96, 54));
            // Repeated runs.
            for _ in 0..2 {
                assert_eq!(
                    framebuffer_hash(&render_scaled(&program, 96, 54)),
                    reference
                );
            }
            // Rayon pool sizes must not change a single bit.
            for threads in [1usize, 2, 4] {
                assert_eq!(
                    framebuffer_hash(&render_with_threads(&program, 96, 54, threads)),
                    reference,
                    "threads={threads} changed pixels"
                );
            }
            // Scalar reference path agrees with the parallel VM.
            assert_eq!(
                framebuffer_hash(&render_scalar(&program, 96, 54)),
                reference
            );
            // Fresh compile (cache miss) vs .pfc decode (cache hit
            // analogue): identical pixels.
            let decoded = decode(&encode(&program)).expect("decode determinism");
            assert_eq!(
                framebuffer_hash(&render_scaled(&decoded, 96, 54)),
                reference
            );
            let recompiled = compile(source).expect("recompile determinism");
            assert_eq!(
                framebuffer_hash(&render_scaled(&recompiled, 96, 54)),
                reference
            );
        }
        // 3D + material texture path is deterministic too.
        let program = compile(TEXTURED).expect("compile textured determinism");
        let reference = framebuffer_hash(&render_scaled(&program, 64, 36));
        assert_eq!(
            framebuffer_hash(&render_with_threads(&program, 64, 36, 1)),
            reference
        );
        assert_eq!(
            framebuffer_hash(&render_with_threads(&program, 64, 36, 4)),
            reference
        );
    }

    fn opt_counts_and_hashes(source: &str) -> Vec<(usize, String)> {
        (0..=3u8)
            .map(|level| {
                let mut program = compile(source).expect("compile opt corpus");
                optimize(&mut program, level);
                let count = instruction_count(&program);
                let hash = framebuffer_hash(&render_scaled(&program, 64, 36));
                (count, hash)
            })
            .collect()
    }

    #[test]
    fn opt_levels_distinct_semantics() {
        // Jump-free layer with dead code and foldable constants.
        let straight = "scene \"s\" { resolution 64 x 36; layer m { \
            let a = 2.0 * 3.0 + 1.0; let dead = sin(1.0) * 4.0; \
            let dead2 = dead + 2.0; \
            color = mix(#000000, #FFFFFF, a * uv.x * 0.1); } }";
        let levels = opt_counts_and_hashes(straight);
        // O1 folds but keeps dead code; O2 DCE removes it.
        assert!(
            levels[2].0 < levels[1].0,
            "O2 DCE must shrink jump-free layer: {levels:?}"
        );
        for level in &levels {
            assert_eq!(level.1, levels[0].1, "O-level changed pixels");
        }

        // Branch/loop layer: O2 CFG DCE/SCCP now shrinks it too
        // (PR1 lock asserted the old jump-layer skip).
        let levels = opt_counts_and_hashes(LOOP_PALETTE);
        assert!(
            levels[2].0 < levels[0].0,
            "O2 must shrink branch/loop layer: {levels:?}"
        );
        for level in &levels {
            assert_eq!(level.1, levels[0].1, "O-level changed pixels");
        }

        // Material texture programs are optimized at O2+ (PR1 lock
        // asserted they were untouched).
        let mut program = compile(TEXTURED).expect("compile textured opt");
        let texture_before = program.scene3d.as_ref().unwrap().materials[0]
            .texture
            .as_ref()
            .unwrap()
            .instrs
            .len();
        let report = optimize_with_report(&mut program, 2);
        let texture_after = program.scene3d.as_ref().unwrap().materials[0]
            .texture
            .as_ref()
            .unwrap()
            .instrs
            .len();
        assert!(
            texture_after < texture_before,
            "texture program must shrink at O2: {texture_before} -> {texture_after}"
        );
        assert!(report.after < report.before);
        assert!(
            report.passes.iter().any(|pass| pass.name == "cfg-dce"),
            "report must list cfg-dce: {:?}",
            report.passes
        );
        // O0 is identity with a validation pass only.
        let mut program = compile(LOOP_PALETTE).unwrap();
        let report = optimize_with_report(&mut program, 0);
        assert_eq!(report.before, report.after);
        assert_eq!(report.passes.len(), 1);
        assert_eq!(report.passes[0].name, "validate");
    }

    #[test]
    fn optimizer_o_levels_pixel_equivalence_corpus() {
        // Branch, loop, palette, params, texture and example
        // programs: O0/O1/O2/O3 must render bit-identical pixels.
        let corpus: Vec<(&str, String)> = vec![
            ("first", include_str!("../examples/first.pf").to_string()),
            ("warp", include_str!("../examples/warp.pf").to_string()),
            ("aurora", include_str!("../examples/aurora.pf").to_string()),
            ("marble", include_str!("../examples/marble.pf").to_string()),
            ("nebula", include_str!("../examples/nebula.pf").to_string()),
            ("loop-palette", LOOP_PALETTE.to_string()),
            ("textured", TEXTURED.to_string()),
            (
                "branchy",
                "scene \"b\" { resolution 64 x 36; palette r { #000000, #FF8040, #FFFFFF } \
                 layer m { var t = 0.0; \
                 for i in 0..7 { if uv.x > float(i) * 0.13 { t += sin(float(i) + uv.y * 5.0); } \
                 else { t -= cos(float(i) * 2.0); } } \
                 let dead = fbm(uv * 3.0, 4) * 2.0; \
                 color = gradient(r, clamp(t * 0.2 + 0.5, 0.0, 1.0)); \
                 alpha = clamp(uv.y * 1.2, 0.0, 1.0); } }"
                    .to_string(),
            ),
        ];
        for (name, source) in &corpus {
            let levels = opt_counts_and_hashes(source);
            for (level, (_, hash)) in levels.iter().enumerate() {
                assert_eq!(hash, &levels[0].1, "{name} -O{level} changed pixels vs -O0");
            }
        }
    }

    #[test]
    fn optimizer_sccp_cse_copy_and_algebraic() {
        // SCCP: constant condition through a variable kills the
        // dead branch at O2; pixels identical at every level.
        let source = "scene \"s\" { resolution 64 x 36; layer m { \
            var flag = 0.0; var t = uv.x; \
            if flag > 0.5 { t = sin(uv.y * 40.0); } else { t = uv.y; } \
            color = mix(#000000, #FFFFFF, t); } }";
        let levels = opt_counts_and_hashes(source);
        assert!(levels[2].0 < levels[0].0, "SCCP must shrink: {levels:?}");
        for (level, (_, hash)) in levels.iter().enumerate() {
            assert_eq!(hash, &levels[0].1, "SCCP source -O{level} changed pixels");
        }
        // CSE + copy propagation + algebraic identities.
        let source = "scene \"s\" { resolution 64 x 36; layer m { \
            let a = sin(uv.x * 6.0) * 1.0; let b = sin(uv.x * 6.0); \
            let c = a; let d = (c + b) / 1.0 - 0.0; \
            color = mix(#000000, #FFFFFF, clamp(d * 0.5 + 0.5, 0.0, 1.0)); } }";
        let mut program = compile(source).unwrap();
        let report = optimize_with_report(&mut program, 2);
        let cse = report
            .passes
            .iter()
            .find(|pass| pass.name == "cse")
            .expect("cse pass in report");
        assert!(cse.changed >= 1, "CSE must share sin(): {report:?}");
        let levels = opt_counts_and_hashes(source);
        for level in &levels {
            assert_eq!(level.1, levels[0].1);
        }
        // Unreachable code after a constant branch is eliminated.
        let source = "scene \"s\" { resolution 64 x 36; layer m { \
            var t = uv.x; if 1.0 > 2.0 { t = fbm(uv * 9.0, 6); } \
            color = mix(#000000, #FFFFFF, t); } }";
        let levels = opt_counts_and_hashes(source);
        assert!(levels[2].0 < levels[0].0);
        for level in &levels {
            assert_eq!(level.1, levels[0].1);
        }
    }

    #[test]
    fn optimizer_o3_unrolls_small_loop_and_compacts_registers() {
        let source = "scene \"s\" { resolution 64 x 36; layer m { \
            var total = 0.0; \
            for i in 0..4 { total += sin(uv.x * 5.0 + float(i)); } \
            color = mix(#000000, #FFFFFF, clamp(total * 0.25 + 0.5, 0.0, 1.0)); } }";
        let mut o2 = compile(source).unwrap();
        optimize(&mut o2, 2);
        let has_backward_jump = |program: &Program| {
            program.layers.iter().any(|layer| {
                layer.instrs.iter().enumerate().any(
                    |(pc, instr)| matches!(instr, Instr::Jump(target) if (*target as usize) <= pc),
                )
            })
        };
        assert!(has_backward_jump(&o2), "O2 keeps the loop");
        let mut o3 = compile(source).unwrap();
        let report = optimize_with_report(&mut o3, 3);
        assert!(
            !has_backward_jump(&o3),
            "O3 must unroll the 4-trip loop: {:?}",
            o3.layers[0].instrs
        );
        let unroll = report
            .passes
            .iter()
            .find(|pass| pass.name == "loop-unroll")
            .expect("loop-unroll in report");
        assert_eq!(unroll.changed, 1);
        let levels = opt_counts_and_hashes(source);
        for level in &levels {
            assert_eq!(level.1, levels[0].1, "unroll changed pixels");
        }
        // A large-trip loop is not unrolled.
        let big = source.replace("0..4", "0..64");
        let mut program = compile(&big).unwrap();
        let report = optimize_with_report(&mut program, 3);
        assert_eq!(
            report
                .passes
                .iter()
                .find(|pass| pass.name == "loop-unroll")
                .map(|pass| pass.changed),
            Some(0)
        );
        assert!(has_backward_jump(&program));
        // Register compaction: dead-code-heavy program ends with a
        // dense register file at O3.
        let source = "scene \"s\" { resolution 64 x 36; layer m { \
            let a = sin(uv.x); let b = cos(uv.y); let c = a + b; \
            let dead1 = fbm(uv * 2.0, 3); let dead2 = dead1 * 3.0; \
            let dead3 = noise(uv * 7.0); \
            color = mix(#000000, #FFFFFF, clamp(c * 0.5 + 0.5, 0.0, 1.0)); } }";
        let mut o3 = compile(source).unwrap();
        let registers_before = max_registers(&o3);
        optimize(&mut o3, 3);
        assert!(
            max_registers(&o3) < registers_before,
            "O3 compaction must shrink register file: {registers_before} -> {}",
            max_registers(&o3)
        );
        // Optimized program still encodes/decodes/renders identically.
        let decoded = decode(&encode(&o3)).expect("decode O3 program");
        assert_eq!(
            framebuffer_hash(&render_scaled(&decoded, 64, 36)),
            framebuffer_hash(&render_scaled(&o3, 64, 36))
        );
    }

    // ---- V3 PR2: allocation-free VM hot path -------------------

    #[test]
    fn vm_steady_state_allocations_do_not_scale_with_pixels() {
        // Builtin + palette + loop layer: the old VM allocated a
        // register Vec per pixel/layer and a Vec per builtin call
        // (tens of thousands of allocations at these sizes).
        let program = compile(LOOP_PALETTE).expect("compile alloc corpus");
        let _warm = render_scalar(&program, 32, 18);
        let before = alloc_count();
        let small = render_scalar(&program, 64, 64);
        let small_allocs = alloc_count() - before;
        let before = alloc_count();
        let large = render_scalar(&program, 128, 128);
        let large_allocs = alloc_count() - before;
        assert_eq!(small.pixels.len(), 64 * 64);
        assert_eq!(large.pixels.len(), 128 * 128);
        assert!(
            large_allocs <= small_allocs + 4,
            "allocations scale with pixels: 64x64={small_allocs} 128x128={large_allocs}"
        );
        assert!(
            large_allocs < 32,
            "steady-state allocations not ~zero: {large_allocs} for 16384 pixels"
        );
    }

    #[test]
    fn large_register_program_uses_heap_scratch_identically() {
        // > STACK_REGISTERS registers: heap scratch fallback path.
        let mut source =
            String::from("scene \"Big\" { resolution 64 x 36; layer main { let a0 = uv.x; ");
        for i in 1..120 {
            source.push_str(&format!(
                "let a{i} = a{} * 0.99 + sin(uv.y * {}.0) * 0.01; ",
                i - 1,
                i % 7 + 1
            ));
        }
        source.push_str("color = mix(#000000, #FFFFFF, clamp(a119, 0.0, 1.0)); } }");
        let program = compile(&source).expect("compile big-register program");
        assert!(
            max_registers(&program) as usize > STACK_REGISTERS,
            "test must exercise the heap scratch path"
        );
        let reference = framebuffer_hash(&render_scalar(&program, 64, 36));
        assert_eq!(
            framebuffer_hash(&render_with_threads(&program, 64, 36, 1)),
            reference
        );
        assert_eq!(
            framebuffer_hash(&render_with_threads(&program, 64, 36, 4)),
            reference
        );
        // Heap scratch is grown once per render, not per pixel.
        let _warm = render_scalar(&program, 16, 9);
        let before = alloc_count();
        let _fb = render_scalar(&program, 96, 54);
        assert!(
            alloc_count() - before < 32,
            "heap scratch path allocates per pixel"
        );
    }

    #[test]
    fn builtin_id_dispatch_matches_table() {
        // Spot-check ids against BUILTIN_SIGS order (bytecode format).
        let args = [
            [0.5f32, 0.25, 0.0, 0.0],
            [2.0, 0.0, 0.0, 0.0],
            [0.75, 0.0, 0.0, 0.0],
            [0.0; 4],
        ];
        let id_of = |name: &str| {
            BUILTIN_SIGS
                .iter()
                .position(|sig| sig.name == name)
                .unwrap() as u8
        };
        assert_eq!(
            call_builtin_id(1, id_of("sin"), &args, 1).v[0],
            0.5f32.sin()
        );
        assert_eq!(call_builtin_id(1, id_of("pow"), &args, 2).v[0], 0.25);
        let clamp_args = [
            [2.0f32, 0.0, 0.0, 0.0],
            [0.0; 4],
            [0.75, 0.0, 0.0, 0.0],
            [0.0; 4],
        ];
        assert_eq!(
            call_builtin_id(1, id_of("clamp"), &clamp_args, 3).v[0],
            0.75
        );
        assert_eq!(
            call_builtin_id(1, id_of("mix"), &args, 3).v[0],
            0.5 + (2.0 - 0.5) * 0.75
        );
        assert_eq!(call_builtin_id(1, id_of("sdf_union"), &args, 2).v[0], 0.5);
        assert_eq!(
            call_builtin_id(1, id_of("sdf_intersection"), &args, 2).v[0],
            2.0
        );
        // vec2 argc sensitivity and never-emitted ids return zero.
        assert_eq!(
            call_builtin_id(1, id_of("vec2"), &args, 1).v,
            [0.5, 0.5, 0.0, 0.0]
        );
        assert_eq!(
            call_builtin_id(1, id_of("vec2"), &args, 2).v,
            [0.5, 2.0, 0.0, 0.0]
        );
        for name in ["remap", "gradient", "sample_field", "palette"] {
            assert_eq!(call_builtin_id(1, id_of(name), &args, 2).v, [0.0; 4]);
        }
    }

    #[test]
    fn instruction_budget_caps_runaway_loops() {
        // Effectively unbounded loop: budget accounting at the
        // backward branch must terminate the run with a stored
        // color, not hang.
        let source = "scene \"s\" { resolution 8 x 8; layer m { \
            var total = 0.0; \
            for i in 0..2000000000 { total += 1.0; } \
            color = mix(#000000, #FFFFFF, clamp(total * 0.001, 0.0, 1.0)); } }";
        let program = compile(source).expect("compile runaway loop");
        let fb = render_scaled(&program, 8, 8);
        assert_eq!(fb.pixels.len(), 64);
        // A bounded loop well under the budget is exact.
        let source = "scene \"s\" { resolution 8 x 8; layer m { \
            var total = 0.0; \
            for i in 0..1000 { total += 0.001; } \
            color = mix(#000000, #FFFFFF, total); } }";
        let program = compile(source).expect("compile bounded loop");
        let fb = render_scaled(&program, 8, 8);
        assert!(
            (fb.pixels[0].r - 1.0).abs() < 0.01,
            "bounded loop sum wrong: {}",
            fb.pixels[0].r
        );
    }

    #[test]
    fn optimizer_does_not_fold_stale_mutable_constant() {
        // Regression: `x += uv.x` overwrites x's register with a
        // non-constant; a later `x + 2.0` must not fold using x's
        // initializer value.
        let source = "scene \"s\" { resolution 64 x 36; layer m { \
            var x = 1.0; x += uv.x; \
            color = mix(#000000, #FFFFFF, (x + 2.0) * 0.2); } }";
        let levels = opt_counts_and_hashes(source);
        for level in &levels {
            assert_eq!(level.1, levels[0].1, "stale-constant fold changed pixels");
        }
    }
    #[test]
    fn builtin_signatures_typecheck_every_builtin() {
        // V3 PR5: every builtin in the centralized table has a
        // valid call that compiles and an invalid call the
        // typechecker rejects. Coverage is asserted against the
        // table itself so a new builtin cannot skip this test.
        let valid: &[(&str, &str)] = &[
            ("sin", "sin(0.5)"),
            ("cos", "cos(0.5)"),
            ("abs", "abs(0.5)"),
            ("exp", "exp(0.5)"),
            ("sqrt", "sqrt(0.5)"),
            ("length", "length(uv)"),
            ("mix", "mix(0.0, 1.0, 0.5)"),
            ("clamp", "clamp(0.5, 0.0, 1.0)"),
            ("smoothstep", "smoothstep(0.0, 1.0, 0.5)"),
            ("vec2", "vec2(0.5)"),
            ("pow", "pow(2.0, 3.0)"),
            ("min", "min(1.0, 2.0)"),
            ("max", "max(1.0, 2.0)"),
            ("fract", "fract(0.5)"),
            ("floor", "floor(0.5)"),
            ("noise", "noise(uv)"),
            ("fbm", "fbm(uv)"),
            ("tan", "tan(0.5)"),
            ("atan2", "atan2(1.0, 2.0)"),
            ("step", "step(0.5, 0.6)"),
            ("lerp", "lerp(0.0, 1.0, 0.5)"),
            ("remap", "remap(0.5, 0.0, 1.0, 0.0, 2.0)"),
            ("luminance", "luminance(#FF0000)"),
            ("rgb", "rgb(1.0, 0.0, 0.0)"),
            ("hsv", "hsv(0.5, 1.0, 1.0)"),
            ("vec3", "vec3(0.5)"),
            ("ceil", "ceil(0.5)"),
            ("round", "round(0.5)"),
            ("sign", "sign(0.5)"),
            ("log", "log(0.5)"),
            ("saturate", "saturate(0.5)"),
            ("dot", "dot(uv, uv)"),
            ("normalize", "normalize(uv)"),
            ("distance", "distance(uv, uv)"),
            ("rotate", "rotate(uv, 0.5)"),
            ("random", "random(uv)"),
            ("worley", "worley(uv)"),
            ("ridged", "ridged(uv)"),
            ("curl", "curl(uv)"),
            ("glow", "glow(0.5, 1.0)"),
            ("sd_circle", "sd_circle(uv, 0.5)"),
            ("sd_box", "sd_box(uv, vec2(0.5))"),
            ("sd_ring", "sd_ring(uv, 0.5, 0.1)"),
            ("sd_segment", "sd_segment(uv, uv, uv, 0.1)"),
            ("sdf_union", "sdf_union(0.1, 0.2)"),
            ("sdf_smooth_union", "sdf_smooth_union(0.1, 0.2, 0.3)"),
            ("sdf_intersection", "sdf_intersection(0.1, 0.2)"),
            ("sdf_difference", "sdf_difference(0.1, 0.2)"),
            ("float", "float(1)"),
            ("gradient", "gradient(ramp, 0.5)"),
            ("sample_field", "sample_field(uv)"),
            ("domain_warp", "domain_warp(uv, 1.0)"),
            ("palette", "palette(ramp, 0.5)"),
            ("vec4", "vec4(0.5)"),
            ("int", "int(1.5)"),
            ("trunc", "trunc(1.5)"),
            ("mat3", "mat3()"),
            ("mat4", "mat4()"),
            ("mat3_translate", "mat3_translate(uv)"),
            ("mat3_rotate", "mat3_rotate(0.5)"),
            ("mat3_scale", "mat3_scale(uv)"),
            ("mat4_translate", "mat4_translate(vec3(1.0))"),
            ("mat4_rotate_x", "mat4_rotate_x(0.5)"),
            ("mat4_rotate_y", "mat4_rotate_y(0.5)"),
            ("mat4_rotate_z", "mat4_rotate_z(0.5)"),
            ("mat4_scale", "mat4_scale(vec3(1.0))"),
            ("transpose", "transpose(mat3())"),
            ("ease_in", "ease_in(0.5)"),
            ("ease_out", "ease_out(0.5)"),
            ("ease_in_out", "ease_in_out(0.5)"),
            ("ease_out_back", "ease_out_back(0.5)"),
            ("keyframe", "keyframe(0.5, 0.0, 1.0, #000000, #FFFFFF)"),
            ("pulse", "pulse(0.25)"),
            ("loop_time", "loop_time(2.5, 2.0)"),
            ("pingpong", "pingpong(2.5, 2.0)"),
            ("sd_bezier", "sd_bezier(uv, uv, uv, uv)"),
            ("bezier_point", "bezier_point(uv, uv, uv, 0.5)"),
            ("stroke", "stroke(0.1, 0.05)"),
            ("fill", "fill(-0.1, 0.01)"),
            ("linear_gradient", "linear_gradient(uv, uv, uv)"),
            ("radial_gradient", "radial_gradient(uv, uv, 0.5)"),
            ("repeat_uv", "repeat_uv(uv, 3.0)"),
            ("repeat_id", "repeat_id(uv, 3.0)"),
            ("sd_triangle", "sd_triangle(uv, uv, uv, uv)"),
            ("sd_rounded_box", "sd_rounded_box(uv, uv, 0.1)"),
            ("hash2", "hash2(uv)"),
            ("voronoi", "voronoi(uv)"),
            ("cross", "cross(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0))"),
            ("field_sample", "field_sample(glow, uv)"),
        ];
        let invalid: &[(&str, &str)] = &[
            ("sin", "sin(uv)"),
            ("cos", "cos(uv)"),
            ("abs", "abs(#FF0000)"),
            ("exp", "exp(uv)"),
            ("sqrt", "sqrt(uv)"),
            ("length", "length(0.5)"),
            ("mix", "mix(uv, #FF0000, 0.5)"),
            ("clamp", "clamp(uv, 0.0, 1.0)"),
            ("smoothstep", "smoothstep(0.0, 1.0, uv)"),
            ("vec2", "vec2(uv)"),
            ("pow", "pow(uv, 2.0)"),
            ("min", "min(uv, 1.0)"),
            ("max", "max(1.0, uv)"),
            ("fract", "fract(uv)"),
            ("floor", "floor(uv)"),
            ("noise", "noise(0.5)"),
            ("fbm", "fbm(0.5)"),
            ("tan", "tan(uv)"),
            ("atan2", "atan2(uv, 1.0)"),
            ("step", "step(uv, 0.5)"),
            ("lerp", "lerp(#FF0000, uv, 0.5)"),
            ("remap", "remap(uv, 0.0, 1.0, 0.0, 1.0)"),
            ("luminance", "luminance(0.5)"),
            ("rgb", "rgb(uv, 0.0, 0.0)"),
            ("hsv", "hsv(0.5, uv, 1.0)"),
            ("vec3", "vec3(uv)"),
            ("ceil", "ceil(uv)"),
            ("round", "round(uv)"),
            ("sign", "sign(uv)"),
            ("log", "log(uv)"),
            ("saturate", "saturate(uv)"),
            ("dot", "dot(uv, vec3(1.0))"),
            ("normalize", "normalize(0.5)"),
            ("distance", "distance(uv, vec3(1.0))"),
            ("rotate", "rotate(0.5, 1.0)"),
            ("random", "random(0.5)"),
            ("worley", "worley(0.5)"),
            ("ridged", "ridged(0.5)"),
            ("curl", "curl(0.5)"),
            ("glow", "glow(uv, 1.0)"),
            ("sd_circle", "sd_circle(0.5, 1.0)"),
            ("sd_box", "sd_box(uv, 0.5)"),
            ("sd_ring", "sd_ring(uv, 0.5, uv)"),
            ("sd_segment", "sd_segment(uv, uv, 0.5, 0.1)"),
            ("sdf_union", "sdf_union(uv, 1.0)"),
            ("sdf_smooth_union", "sdf_smooth_union(0.1, 0.2, uv)"),
            ("sdf_intersection", "sdf_intersection(uv, 1.0)"),
            ("sdf_difference", "sdf_difference(0.1, uv)"),
            ("float", "float(uv)"),
            ("gradient", "gradient(ramp, uv)"),
            ("sample_field", "sample_field(0.5)"),
            ("domain_warp", "domain_warp(0.5, 1.0)"),
            ("palette", "palette(ramp, uv)"),
            ("vec4", "vec4(uv, uv, uv)"),
            ("int", "int(uv)"),
            ("trunc", "trunc(uv)"),
            ("mat3", "mat3(uv)"),
            ("mat4", "mat4(uv)"),
            ("mat3_translate", "mat3_translate(0.5)"),
            ("mat3_rotate", "mat3_rotate(uv)"),
            ("mat3_scale", "mat3_scale(0.5)"),
            ("mat4_translate", "mat4_translate(uv)"),
            ("mat4_rotate_x", "mat4_rotate_x(uv)"),
            ("mat4_rotate_y", "mat4_rotate_y(uv)"),
            ("mat4_rotate_z", "mat4_rotate_z(uv)"),
            ("mat4_scale", "mat4_scale(uv)"),
            ("transpose", "transpose(0.5)"),
            ("ease_in", "ease_in(uv)"),
            ("ease_out", "ease_out(uv)"),
            ("ease_in_out", "ease_in_out(uv)"),
            ("ease_out_back", "ease_out_back(uv)"),
            ("keyframe", "keyframe(uv, 0.0, 1.0, 0.0, 1.0)"),
            ("pulse", "pulse(uv)"),
            ("loop_time", "loop_time(uv, 2.0)"),
            ("pingpong", "pingpong(2.5, uv)"),
            ("sd_bezier", "sd_bezier(uv, uv, uv, 0.5)"),
            ("bezier_point", "bezier_point(uv, uv, uv, uv)"),
            ("stroke", "stroke(uv, 0.05)"),
            ("fill", "fill(uv, 0.01)"),
            ("linear_gradient", "linear_gradient(uv, uv, 0.5)"),
            ("radial_gradient", "radial_gradient(uv, uv, uv)"),
            ("repeat_uv", "repeat_uv(uv, uv)"),
            ("repeat_id", "repeat_id(0.5, 3.0)"),
            ("sd_triangle", "sd_triangle(uv, uv, uv, 0.5)"),
            ("sd_rounded_box", "sd_rounded_box(uv, uv, uv)"),
            ("hash2", "hash2(0.5)"),
            ("voronoi", "voronoi(0.5)"),
            ("cross", "cross(uv, uv)"),
            ("field_sample", "field_sample(glow, 0.5)"),
        ];
        let table_names = builtin_names();
        assert_eq!(
            valid.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            table_names,
            "valid-call table must cover every builtin in table order"
        );
        assert_eq!(
            invalid.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            table_names,
            "invalid-call table must cover every builtin in table order"
        );
        let wrap = |expr: &str| {
            format!(
                "scene \"t\" {{ resolution 8 x 8; seed 1; \
                 palette ramp {{ #000000, #FFFFFF }} \
                 field glow {{ splat {{ emit(vec2(0.5, 0.5), 4.0, 1.0); }} }} \
                 layer m {{ let v = {expr}; color = rgb(0.1, 0.2, 0.3); }} }}"
            )
        };
        for (name, expr) in valid {
            compile(&wrap(expr))
                .unwrap_or_else(|error| panic!("valid {name} call {expr} rejected: {error}"));
        }
        for (name, expr) in invalid {
            let error = compile(&wrap(expr))
                .err()
                .unwrap_or_else(|| panic!("invalid {name} call {expr} compiled"));
            let text = error.to_string();
            assert!(
                text.contains("E0402") || text.contains("E0601"),
                "invalid {name} call {expr} error lacks type/arity code: {text}"
            );
        }
        // Signature table sanity: labels the LSP shows.
        assert_eq!(
            builtin_param_labels("fbm"),
            vec!["p", "[octaves]", "[salt]"]
        );
        assert_eq!(builtin_param_labels("random"), vec!["p", "[salt]"]);
        assert_eq!(builtin_param_labels("hsv"), vec!["h", "s", "v"]);
    }

    #[test]
    #[test]
    fn length_and_distance_use_z_for_vec3() {
        // The length/distance builtins are legacy xy forms; the
        // typed frontend lowers vec3 length/distance via dot so
        // SDF examples measure true 3D distances.
        let source = "scene \"t\" { resolution 4 x 4; layer m { \
                      color = rgb(length(vec3(0.0, 0.0, 2.0)) * 0.25, \
                                  distance(vec3(0.0, 0.0, 0.0), vec3(0.0, 3.0, 4.0)) * 0.1, \
                                  length(vec2(3.0, 4.0)) * 0.1); } }";
        let program = compile(source).unwrap();
        let fb = render_scaled(&program, 4, 4);
        let p = fb.pixels[0];
        assert!((p.r - 0.5).abs() < 1e-5, "{p:?}");
        assert!((p.g - 0.5).abs() < 1e-5, "{p:?}");
        assert!((p.b - 0.5).abs() < 1e-5, "{p:?}");
    }

    #[test]
    fn local_var_named_color_shadows_layer_output() {
        // `color = ...` inside a function assigns a local variable
        // named color when one is in scope (generator examples
        // accumulate into `var color`); without a local it is the
        // layer output assignment.
        let source = "fn shade(u: float) -> color { var color = rgb(0.0, 0.0, 0.0); \
                      if u < 0.5 { color = rgb(1.0, 0.0, 0.0); } \
                      if u >= 0.5 { color = rgb(0.0, 0.0, 1.0); } return color; } \
                      scene \"t\" { resolution 16 x 4; layer m { color = shade(uv.x); } }";
        let program = compile(source).unwrap();
        let fb = render_scaled(&program, 16, 4);
        assert!(
            fb.pixels[0].r > 0.9 && fb.pixels[0].b < 0.1,
            "{:?}",
            fb.pixels[0]
        );
        assert!(
            fb.pixels[15].b > 0.9 && fb.pixels[15].r < 0.1,
            "{:?}",
            fb.pixels[15]
        );
    }

    #[test]
    fn salted_noise_hash2_voronoi_cross_aspect() {
        // Generator-migration language slice: independent noise
        // streams via salt, cell hash, voronoi cells, cross
        // product and the aspect builtin.
        let render_src = |body: &str| {
            let source = format!(
                "scene \"t\" {{ resolution 32 x 18; seed 99; \
                 layer m {{ color = {body}; }} }}"
            );
            let program = compile(&source).unwrap();
            render_scaled(&program, 32, 18)
        };
        let plain = render_src("rgb(fbm(centered_uv * 3.0, 5.0), noise(centered_uv * 4.0), 0.0)");
        let salted = render_src(
            "rgb(fbm(centered_uv * 3.0, 5.0, 48879.0), noise(centered_uv * 4.0, 4660.0), 0.0)",
        );
        let salt_zero =
            render_src("rgb(fbm(centered_uv * 3.0, 5.0, 0.0), noise(centered_uv * 4.0, 0.0), 0.0)");
        let differs = plain
            .pixels
            .iter()
            .zip(&salted.pixels)
            .any(|(a, b)| (a.r - b.r).abs() > 1e-4 || (a.g - b.g).abs() > 1e-4);
        assert!(differs, "salt must select an independent noise stream");
        for (a, b) in plain.pixels.iter().zip(&salt_zero.pixels) {
            assert!((a.r - b.r).abs() < 1e-6 && (a.g - b.g).abs() < 1e-6);
        }
        // Deterministic: same source, same pixels.
        let again = render_src(
            "rgb(fbm(centered_uv * 3.0, 5.0, 48879.0), noise(centered_uv * 4.0, 4660.0), 0.0)",
        );
        for (a, b) in salted.pixels.iter().zip(&again.pixels) {
            assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b));
        }
        // hash2 is a cell hash in [0, 1); voronoi f1 <= f2, id in
        // [0, 1); cross(x, y) = z; aspect = width / height.
        let cells = render_src(
            "rgb(hash2(vec2(floor(uv.x * 8.0), floor(uv.y * 8.0)), 4660.0), voronoi(centered_uv * 3.0, 48879.0).z, \
             cross(vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0)).z)",
        );
        for pixel in &cells.pixels {
            assert!((0.0..1.0).contains(&pixel.r), "hash2 {}", pixel.r);
            assert!((0.0..1.0).contains(&pixel.g), "voronoi id {}", pixel.g);
            assert!((pixel.b - 1.0).abs() < 1e-6, "cross z {}", pixel.b);
        }
        let aspect_fb = render_src("rgb(aspect / 2.0, 0.0, 0.0)");
        let expected = (32.0f32 / 18.0) / 2.0;
        assert!((aspect_fb.pixels[0].r - expected).abs() < 1e-5);
        // Palette stops interpolate with smoothstep, matching the
        // design engine gradient (t=0.25 -> 0.15625, not 0.25).
        let stops = [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]];
        let sampled = sample_stops(&stops, 0.25);
        assert!(
            (sampled[0] - 0.15625).abs() < 1e-6,
            "smooth palette {sampled:?}"
        );
        // Reversed smoothstep edges invert the ramp (design
        // generators rely on this for falloffs).
        let ramp = render_src("rgb(smoothstep(0.8, 0.2, uv.x), smoothstep(0.2, 0.8, uv.x), 0.0)");
        let left = ramp.pixels[0];
        let right = ramp.pixels[31];
        assert!(
            left.r > 0.99 && left.g < 0.01,
            "reversed ramp left {left:?}"
        );
        assert!(
            right.r < 0.01 && right.g > 0.99,
            "reversed ramp right {right:?}"
        );
    }

    #[test]
    fn density_fields_emit_sample_and_bytecode() {
        let source = "scene \"t\" { resolution 64 x 36; seed 4242; \
            field glow { splat { for i in 0..300 { \
            let h = hash2(vec2(float(i), 7.0)); \
            emit(vec2(h, hash2(vec2(float(i), 13.0))), 6.0, 0.7); } } } \
            layer m { let d = field_sample(glow, uv); \
            color = rgb(d, d * 0.5, 0.1); } }";
        let program = compile(source).unwrap();
        assert_eq!(program.fields.len(), 1);
        let first = render_scaled(&program, 64, 36);
        let second = render_scaled(&program, 64, 36);
        let mean = first.pixels.iter().map(|p| p.r).sum::<f32>() / first.pixels.len() as f32;
        let variance = first
            .pixels
            .iter()
            .map(|p| (p.r - mean) * (p.r - mean))
            .sum::<f32>()
            / first.pixels.len() as f32;
        assert!(
            variance.sqrt() > 0.01,
            "field image must vary, stddev {}",
            variance.sqrt()
        );
        for (a, b) in first.pixels.iter().zip(&second.pixels) {
            assert_eq!(
                (a.r, a.g, a.b),
                (b.r, b.g, b.b),
                "field render deterministic"
            );
        }
        // Fixed-resolution field + .pfc v4 round-trip; v3 export
        // must refuse fields instead of dropping them.
        let fixed = compile(
            "scene \"t\" { resolution 16 x 16; seed 1; \
             field g { resolution 32 x 24; splat { emit(vec2(0.5, 0.5), 5.0, 1.0); } } \
             layer m { color = rgb(field_sample(g, uv), 0.0, 0.0); } }",
        )
        .unwrap();
        assert_eq!((fixed.fields[0].width, fixed.fields[0].height), (32, 24));
        let decoded = decode(&encode(&fixed)).unwrap();
        assert_eq!(decoded.fields.len(), 1);
        assert_eq!(decoded.fields[0].name, "g");
        let decoded_fb = render_scaled(&decoded, 16, 16);
        let fixed_fb = render_scaled(&fixed, 16, 16);
        for (a, b) in decoded_fb.pixels.iter().zip(&fixed_fb.pixels) {
            assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b));
        }
        assert!(encode_v3_checked(&fixed).is_err(), "v3 must reject fields");
        // Errors: unknown field, emit outside a splat block,
        // field_sample inside a splat block, duplicate field.
        assert!(
            compile("scene \"t\" { layer m { color = rgb(field_sample(nope, uv), 0.0, 0.0); } }")
                .is_err()
        );
        assert!(
            compile("scene \"t\" { layer m { emit(vec2(0.5, 0.5), 4.0, 1.0); color = #FF0000; } }")
                .is_err()
        );
        assert!(compile(
            "scene \"t\" { field a { splat { emit(vec2(field_sample(a, uv), 0.5), 4.0, 1.0); } } \
             layer m { color = #FF0000; } }"
        )
        .is_err());
        assert!(
            compile(
                "scene \"t\" { field a { splat { emit(vec2(0.5, 0.5), 4.0, 1.0); } } \
             field a { splat { emit(vec2(0.5, 0.5), 4.0, 1.0); } } \
             layer m { color = #FF0000; } }"
            )
            .is_err()
        );
    }

    #[test]
    fn extended_simulation_rect_diffusion_blobs() {
        // Reaction-diffusion with rectangular grid, custom
        // diffusion and blob seeding (ink-reaction port surface).
        let source = "scene \"t\" { resolution 64 x 36; seed 7; \
            simulation rd { resolution 96 x 54; iterations 120; \
            feed 0.037; kill 0.060; diffusion_a 0.16; diffusion_b 0.08; \
            seed_blobs 24; } \
            layer m { color = mix(#041723, #36F4D1, clamp(sample_field(uv) * 2.0, 0.0, 1.0)); } }";
        let program = compile(source).unwrap();
        let spec = program.simulation.as_ref().unwrap();
        assert_eq!((spec.resolution, spec.height), (96, 54));
        assert!(spec.is_extended());
        let first = render_scaled(&program, 64, 36);
        let second = render_scaled(&program, 64, 36);
        for (a, b) in first.pixels.iter().zip(&second.pixels) {
            assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b));
        }
        let decoded = decode(&encode(&program)).unwrap();
        let decoded_spec = decoded.simulation.as_ref().unwrap();
        assert_eq!((decoded_spec.resolution, decoded_spec.height), (96, 54));
        assert_eq!(decoded_spec.seed_blobs, 24);
        assert!(
            encode_v3_checked(&program).is_err(),
            "v3 must reject extended sim"
        );
    }

    #[test]
    fn stdlib_namespaces_qualified_and_flat_both_typecheck() {
        // V3 P1 slice 5: namespace-qualified access in addition to
        // flat names, same signature/type checking, identical IR.
        let wrap = |expr: &str| {
            format!(
                "scene \"t\" {{ resolution 8 x 8; seed 1; \
                 palette ramp {{ #000000, #FFFFFF }} \
                 field glow {{ splat {{ emit(vec2(0.5, 0.5), 4.0, 1.0); }} }} \
                 layer m {{ let v = {expr}; color = rgb(0.1, 0.2, 0.3); }} }}"
            )
        };
        // One representative per namespace, flat vs qualified.
        let pairs: &[(&str, &str)] = &[
            ("sin(uv.x)", "math.sin(uv.x)"),
            ("length(uv)", "vector.length(uv)"),
            ("hsv(0.5, 1.0, 1.0)", "color.hsv(0.5, 1.0, 1.0)"),
            ("fbm(uv)", "noise.fbm(uv)"),
            ("fbm(uv)", "math.noise.fbm(uv)"),
            ("sd_circle(uv, 0.5)", "sdf.sd_circle(uv, 0.5)"),
            ("glow(0.5, 1.0)", "geometry.glow(0.5, 1.0)"),
            ("random(uv)", "sampling.random(uv)"),
            (
                "smoothstep(0.0, 1.0, 0.5)",
                "animation.smoothstep(0.0, 1.0, 0.5)",
            ),
            // Special-cased builtins resolve through namespaces too.
            ("gradient(ramp, 0.5)", "color.gradient(ramp, 0.5)"),
            ("sample_field(uv)", "sampling.sample_field(uv)"),
            ("vec2(0.5)", "vector.vec2(0.5)"),
            // Named arguments work qualified.
            ("fbm(p: uv, octaves: 3)", "noise.fbm(octaves: 3, p: uv)"),
        ];
        for (flat, qualified) in pairs {
            let flat_program = compile(&wrap(flat))
                .unwrap_or_else(|error| panic!("flat {flat} rejected: {error}"));
            let qualified_program = compile(&wrap(qualified))
                .unwrap_or_else(|error| panic!("qualified {qualified} rejected: {error}"));
            assert_eq!(
                program_ir_hash(&flat_program),
                program_ir_hash(&qualified_program),
                "flat {flat} and qualified {qualified} must lower identically"
            );
        }
        // Type errors are still type errors qualified.
        let error = compile(&wrap("noise.fbm(0.5)")).unwrap_err().to_string();
        assert!(error.contains("E0402"), "{error}");
        // Unknown namespace / member diagnostics (E0302).
        for (expr, needle) in [
            ("noize.fbm(uv)", "unknown stdlib namespace 'noize'"),
            ("noise.fbmm(uv)", "unknown member 'fbmm'"),
            ("math.fbm(uv)", "unknown member 'fbm'"),
            ("bogus.thing(uv)", "unknown stdlib namespace 'bogus'"),
        ] {
            let error = compile(&wrap(expr)).unwrap_err().to_string();
            assert!(error.contains("E0302"), "{expr}: {error}");
            assert!(error.contains(needle), "{expr}: {error}");
        }
        assert!(explain("E0302").is_some());
    }

    #[test]
    fn named_arguments_reorder_and_validate() {
        let wrap = |body: &str| {
            format!(
                "fn add(a: float, b: float) -> float {{ return a - b; }} \
                 scene \"t\" {{ resolution 8 x 8; seed 1; \
                 palette ramp {{ #000000, #FFFFFF }} \
                 layer m {{ {body} }} }}"
            )
        };
        // Reordered named args for builtin, palette sampling and
        // user functions; omitted optional before a provided one.
        compile(&wrap(
            "let v = clamp(max: 1.0, x: 0.5, min: 0.0); \
             let c = gradient(t: 0.5, palette: ramp); \
             let d = add(b: 2.0, a: 5.0); \
             let w = vec3(x: 1.0, z: 3.0); \
             color = c * v * d * w.z;",
        ))
        .expect("reordered named arguments compile");
        for (body, needle) in [
            (
                "let v = clamp(x: 0.5, x: 0.6, min: 0.0, max: 1.0); color = rgb(v, v, v);",
                "duplicate argument 'x'",
            ),
            (
                "let v = clamp(x: 0.5, min: 0.0, max: 1.0, foo: 2.0); color = rgb(v, v, v);",
                "unknown argument 'foo'",
            ),
            (
                "let v = clamp(x: 0.5, min: 0.0); color = rgb(v, v, v);",
                "missing required argument(s) 'max'",
            ),
            (
                "let v = sin(0.5, 0.6); color = rgb(v, v, v);",
                "too many arguments",
            ),
            (
                "let v = add(a: 1.0); color = rgb(v, v, v);",
                "missing required argument(s) 'b'",
            ),
        ] {
            let error = compile(&wrap(body)).expect_err("invalid call compiles");
            assert!(
                error.to_string().contains(needle),
                "expected {needle:?} in: {error}"
            );
            assert!(error.to_string().contains("E0601"), "{error}");
        }
    }

    #[test]
    fn param_overrides_are_enforced() {
        let source = "param scale: float = 1.0 range(0.0, 4.0); \
            param tint: color = #FF0000; \
            param offset: vec2 = vec2(0.1, 0.2); \
            param enabled: bool = true; \
            param count: int = 3 range(1.0, 8.0); \
            scene \"t\" { resolution 8 x 8; seed 1; layer m { \
            color = tint * scale * offset.x; } }";
        let ok: HashMap<String, String> = [
            ("scale", "2.5"),
            ("tint", "#00FF88"),
            ("offset", "0.5, -0.25"),
            ("enabled", "false"),
            ("count", "4"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        compile_with(source, &ok).expect("valid overrides compile");
        for (name, value, needle) in [
            ("nope", "1.0", "unknown param override 'nope'"),
            ("scale", "9.0", "outside declared range"),
            ("scale", "inf", "must be finite"),
            ("scale", "NaN", "must be finite"),
            ("scale", "abc", "invalid value 'abc'"),
            ("tint", "red", "expected a hex color"),
            ("offset", "0.5", "comma-separated"),
            ("offset", "0.5, inf", "must be finite"),
            ("enabled", "yes", "expected true or false"),
            ("count", "1.5", "not an integer"),
        ] {
            let overrides = HashMap::from([(name.to_string(), value.to_string())]);
            let error = compile_with(source, &overrides)
                .err()
                .unwrap_or_else(|| panic!("override {name}={value} compiled"));
            assert!(
                error.to_string().contains(needle),
                "override {name}={value}: expected {needle:?} in: {error}"
            );
        }
        // Declaration-side enforcement.
        for (bad, needle) in [
            (
                "param a: float = 1.0; param a: float = 2.0; \
                 scene \"t\" { resolution 8 x 8; layer m { color = rgb(a, a, a); } }",
                "duplicate param name 'a'",
            ),
            (
                "param a: color = 0.5; \
                 scene \"t\" { resolution 8 x 8; layer m { color = a; } }",
                "declared color but its default is a number",
            ),
            (
                "param a: float = 9.0 range(0.0, 4.0); \
                 scene \"t\" { resolution 8 x 8; layer m { color = rgb(a, a, a); } }",
                "outside declared range",
            ),
            (
                "param a: float = 1.0 range(4.0, 0.0); \
                 scene \"t\" { resolution 8 x 8; layer m { color = rgb(a, a, a); } }",
                "invalid range",
            ),
            (
                "fn f(x: float) -> float { return x; } \
                 fn f(x: float) -> float { return x; } \
                 scene \"t\" { resolution 8 x 8; layer m { color = rgb(f(1.0), 0.0, 0.0); } }",
                "duplicate function name 'f'",
            ),
        ] {
            let error = compile(bad).expect_err("bad declaration compiles");
            assert!(
                error.to_string().contains(needle),
                "expected {needle:?} in: {error}"
            );
        }
    }

    #[test]
    fn lexer_non_ascii_never_stalls() {
        // Fuzz-found (seed 42 iter 0): U+FFFD from lossy decoding
        // of 0xFF bytes entered the identifier branch via its
        // UTF-8 lead byte and looped forever pushing empty
        // idents (24 GiB allocation). Must error and terminate.
        let (tokens, errors) = lex_recovering("\u{fffd}\u{fffd} scene \"x\" {}");
        assert!(!errors.is_empty(), "replacement chars are diagnostics");
        assert!(
            tokens
                .iter()
                .all(|t| t.span.end > t.span.start || matches!(t.kind, TokenKind::Eof))
        );
        assert!(token_dump("\u{fffd}").is_err());
        // Unicode identifiers and string contents lex cleanly.
        let (tokens, errors) =
            lex_recovering("let \u{03b1}\u{03b2}\u{03b3} = \"\u{03b1}\u{03b2}\u{03b3}\";");
        assert!(errors.is_empty(), "{errors:?}");
        assert!(matches!(&tokens[1].kind, TokenKind::Ident(name) if name.chars().count() == 3));
        assert!(matches!(&tokens[3].kind, TokenKind::Str(text) if text.chars().count() == 3));
    }

    #[test]
    fn lexer_and_parser_report_multiple_diagnostics() {
        let lex_error = compile(
            "scene \"t\" { resolution 8 x 8; layer m { \
             let a = @; let b = $; color = rgb(1.0, 0.0, 0.0); } }",
        )
        .expect_err("bad characters compile")
        .to_string();
        assert!(
            lex_error.matches("error[E0101]").count() >= 2,
            "lexer should report both bad characters: {lex_error}"
        );
        let parse_error = compile(
            "scene \"t\" { resolution 8 x 8; layer m { \
             let a = ; let b = ; color = rgb(1.0, 0.0, 0.0); } }",
        )
        .expect_err("bad statements compile")
        .to_string();
        assert!(
            parse_error.matches("error[E0201]").count() >= 2,
            "parser should recover and report both statements: {parse_error}"
        );
    }

    #[test]
    fn source_map_resolves_lines_and_columns() {
        let source = "one\ntwo\nthree";
        let map = SourceMap::new(source);
        assert_eq!(map.line_col(source, 0), (1, 1));
        assert_eq!(map.line_col(source, 5), (2, 2));
        assert_eq!(map.line_col(source, 8), (3, 1));
        assert_eq!(map.line_text(source, 2), "two");
        assert_eq!(map.line_text(source, 3), "three");
        assert_eq!(map.line_text(source, 9), "");
    }

    #[test]
    fn scoped_environments_shadow_without_clobbering() {
        // Function parameters/locals and loop variables live in
        // pushed scopes: outer bindings survive the call/loop.
        let source = "fn bump(x: float) -> float { let y = x + 1.0; return y; } \
            scene \"t\" { resolution 8 x 8; seed 1; layer m { \
            let x = 10.0; let a = bump(1.0); \
            let i = 5.0; var total = 0.0; \
            for i in 0..3 { total += 1.0; } \
            color = rgb(x * 0.01, a * 0.1, i * 0.1 + total * 0.01); } }";
        let program = compile(source).expect("scoped program compiles");
        let fb = render_scaled(&program, 8, 8);
        let pixel = fb.pixels[0];
        assert!((pixel.r - 0.1).abs() < 0.01, "outer x clobbered: {pixel:?}");
        assert!((pixel.g - 0.2).abs() < 0.01, "bump result wrong: {pixel:?}");
        assert!(
            (pixel.b - 0.53).abs() < 0.01,
            "outer i clobbered or loop wrong: {pixel:?}"
        );
    }

    /// Render a 1x1 layer body and return its pixel (V3 P2 tests
    /// encode exact values into color channels).
    fn pixel_of(body: &str) -> (f32, f32, f32) {
        let source = format!("scene \"t\" {{ resolution 1 x 1; seed 1; layer m {{ {body} }} }}");
        let program =
            compile(&source).unwrap_or_else(|error| panic!("body {body} rejected: {error}"));
        let fb = render_scaled(&program, 1, 1);
        (fb.pixels[0].r, fb.pixels[0].g, fb.pixels[0].b)
    }

    fn assert_pixel_source(source: &str, expected: (f32, f32, f32)) {
        let program =
            compile(source).unwrap_or_else(|error| panic!("source {source} rejected: {error}"));
        let fb = render_scaled(&program, 1, 1);
        let pixel = (fb.pixels[0].r, fb.pixels[0].g, fb.pixels[0].b);
        assert!(
            (pixel.0 - expected.0).abs() < 1e-5
                && (pixel.1 - expected.1).abs() < 1e-5
                && (pixel.2 - expected.2).abs() < 1e-5,
            "source {source}: got {pixel:?}, expected {expected:?}"
        );
    }

    fn assert_pixel(body: &str, expected: (f32, f32, f32)) {
        let pixel = pixel_of(body);
        assert!(
            (pixel.0 - expected.0).abs() < 1e-5
                && (pixel.1 - expected.1).abs() < 1e-5
                && (pixel.2 - expected.2).abs() < 1e-5,
            "body {body}: got {pixel:?}, expected {expected:?}"
        );
    }

    #[test]
    fn int_semantics_truncating_division_and_remainder() {
        // int / truncates toward zero; % keeps the dividend sign.
        assert_pixel(
            "color = rgb(float(7 / 2) * 0.1, float(-7 / 2) * 0.1 + 0.5, float(7 % 3) * 0.1);",
            (0.3, 0.2, 0.1),
        );
        assert_pixel(
            "color = rgb(float(-7 % 3) * 0.1 + 0.5, float(7 % -3) * 0.1, float(2 + 3 * 4) * 0.01);",
            (0.4, 0.1, 0.14),
        );
        // Float division is unchanged; int promotes to float.
        assert_pixel(
            "let a: int = 7; let b = a / 2; let c = float(a) / 2.0; \
             color = rgb(float(b) * 0.1, c * 0.1, a * 0.01 + 0.5);",
            (0.3, 0.35, 0.57),
        );
        // int() truncates; for-loop counters over int bounds are int.
        assert_pixel(
            "var total: int = 0; for i in 0..5 { total += i / 2; } \
             color = rgb(float(total) * 0.1, float(int(-1.9)) * 0.1 + 0.5, trunc(2.7) * 0.1);",
            (0.4, 0.4, 0.2),
        );
        // Type errors: float into int, oversized literal.
        for body in [
            "let a: int = 1.5; color = #FF0000;",
            "var a: int = 1; a = 2.5; color = #FF0000;",
            "let a: int = 20000000; color = #FF0000;",
            "let a: bogus = 1.0; color = #FF0000;",
        ] {
            let source = format!("scene \"t\" {{ resolution 1 x 1; layer m {{ {body} }} }}");
            assert!(compile(&source).is_err(), "body {body} must be rejected");
        }
    }

    #[test]
    fn vec4_and_swizzles() {
        assert_pixel(
            "let v = vec4(1.0, 2.0, 3.0, 4.0); let s = v.wzyx; \
             color = rgb(s.x * 0.1, s.y * 0.1, v.z * 0.1 + v.w * 0.0);",
            (0.4, 0.3, 0.3),
        );
        assert_pixel(
            "let c = #FF8040; let swapped = c.bgr; \
             let q = vec4(c, 0.5); let p = vec2(0.25, 0.75).yx; \
             color = rgb(q.a, p.x, p.y);",
            (0.5, 0.75, 0.25),
        );
        assert_pixel(
            "let a = vec4(1.0, 0.0, 0.0, 2.0); \
             color = rgb(length(a) * 0.1, dot(a, a) * 0.02, normalize(a).w);",
            (0.2236068, 0.1, 0.8944272),
        );
        assert_pixel(
            "let m = mix(vec4(0.0), vec4(1.0), 0.25); \
             color = rgb(m.x, m.y, distance(vec4(0.0), vec4(0.0, 0.0, 0.0, 2.0)) * 0.25);",
            (0.25, 0.25, 0.5),
        );
        for body in [
            "let s = uv.xyz; color = #FF0000;",
            "let s = vec4(1.0).xg; color = #FF0000;",
            "let s = vec4(1.0).xxxxx; color = #FF0000;",
            "let s = (1.0).x; color = #FF0000;",
            "let s = vec4(1.0) + vec3(1.0); color = #FF0000;",
            "color = vec4(1.0);",
        ] {
            let source = format!("scene \"t\" {{ resolution 1 x 1; layer m {{ {body} }} }}");
            assert!(compile(&source).is_err(), "body {body} must be rejected");
        }
    }

    #[test]
    fn matrices_transform_helpers_and_algebra() {
        // mat3 * vec2 is a homogeneous point transform.
        assert_pixel(
            "let p = mat3_translate(vec2(0.5, 0.25)) * vec2(0.0, 0.0); \
             color = rgb(p.x, p.y, 0.0);",
            (0.5, 0.25, 0.0),
        );
        assert_pixel(
            "let p = mat3_rotate(1.5707963) * vec2(1.0, 0.0); \
             color = rgb(p.x + 0.5, p.y, 0.0);",
            (0.5, 1.0, 0.0),
        );
        // Composition applies right-to-left; transpose inverts rotation.
        assert_pixel(
            "let m = mat3_translate(vec2(1.0, 0.0)) * mat3_scale(vec2(2.0, 3.0)); \
             let p = m * vec2(0.25, 0.5); \
             let back = transpose(mat3_rotate(0.0)) * vec2(0.5, 0.25); \
             color = rgb(p.x * 0.25, p.y * 0.25, back.x);",
            (0.375, 0.375, 0.5),
        );
        // mat4 * vec3 divides by w; columns read via .x/.y/.z/.w.
        assert_pixel(
            "let m = mat4_translate(vec3(0.5, 0.25, 0.0)); \
             let p = m * vec3(0.0, 0.0, 0.0); \
             color = rgb(p.x, m.w.y, m.x.x);",
            (0.5, 0.25, 1.0),
        );
        // Scalar broadcast, mat + mat, mutable compound assignment.
        assert_pixel(
            "var m: mat3 = mat3_scale(vec2(2.0, 2.0)); m *= 0.5; \
             let p = (m + mat3_translate(vec2(0.25, 0.0))) * vec2(1.0, 1.0); \
             color = rgb(p.x * 0.25, p.y * 0.25, 0.0);",
            (0.5625, 0.5, 0.0),
        );
        for body in [
            "let p = mat3() * vec4(1.0); color = #FF0000;",
            "let p = mat4() * vec2(1.0); color = #FF0000;",
            "let p = mat3() / mat3(); color = #FF0000;",
            "let p = mat3().w; color = #FF0000;",
            "let m: mat3 = mat4(); color = #FF0000;",
        ] {
            let source = format!("scene \"t\" {{ resolution 1 x 1; layer m {{ {body} }} }}");
            assert!(compile(&source).is_err(), "body {body} must be rejected");
        }
        // Flattened lowering: .pfc v3 roundtrip + O0-O3 identical.
        let source = include_str!("../examples/vec4-matrices.pf");
        let program = compile(source).expect("example compiles");
        let decoded = decode(&encode(&program)).expect("v3 roundtrip");
        assert_eq!(
            framebuffer_hash(&render_scaled(&program, 64, 36)),
            framebuffer_hash(&render_scaled(&decoded, 64, 36))
        );
        let mut hashes = Vec::new();
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            hashes.push(framebuffer_hash(&render_scaled(&optimized, 64, 36)));
        }
        assert!(
            hashes.windows(2).all(|pair| pair[0] == pair[1]),
            "O0-O3 must agree on vec4/mat/int program: {hashes:?}"
        );
        // WGSL emission accepts flattened vec4/mat code (the
        // example's user function emits a return jump, which the
        // WGSL backend rejects until P2 slice 4 control flow).
        let flat = compile(
            "scene \"t\" { resolution 8 x 8; layer m { \
             let q = mat3_rotate(0.5) * centered_uv; \
             let v = vec4(q, 0.5, 1.0); \
             color = mix(rgb(v.x, v.y, v.z), hsv(0.5, 0.7, 0.9), 0.5); } }",
        )
        .unwrap();
        let wgsl = emit_wgsl(&flat).expect("WGSL emission for vec4/mat program");
        assert!(wgsl.contains("pf_hsv"));
    }

    #[test]
    fn int_and_vec4_params_with_overrides() {
        let source = "param n: int = 3 range(0, 10); \
            param tint: vec4 = vec4(1.0, 0.5, 0.25, 1.0); \
            scene \"t\" { resolution 1 x 1; layer m { \
            color = rgb(float(n) * 0.1, tint.y, tint.w * 0.5); } }";
        let program = compile(source).unwrap();
        let fb = render_scaled(&program, 1, 1);
        assert!((fb.pixels[0].r - 0.3).abs() < 1e-5);
        let mut overrides = HashMap::new();
        overrides.insert("n".to_string(), "7".to_string());
        overrides.insert("tint".to_string(), "0.0,0.25,0.75,0.5".to_string());
        let program = compile_with(source, &overrides).unwrap();
        let fb = render_scaled(&program, 1, 1);
        assert!((fb.pixels[0].r - 0.7).abs() < 1e-5, "{:?}", fb.pixels[0]);
        assert!((fb.pixels[0].g - 0.25).abs() < 1e-5);
        let mut bad = HashMap::new();
        bad.insert("n".to_string(), "2.5".to_string());
        assert!(compile_with(source, &bad).is_err());
    }

    #[test]
    fn structs_and_fixed_arrays() {
        // Field access, path assignment, dynamic clamped index.
        assert_pixel_source(
            "struct T { pos: vec2, rot: float } \
             scene \"t\" { resolution 1 x 1; layer m { \
             var t = T { pos: vec2(0.25, 0.5), rot: 0.75 }; \
             t.rot += 0.25; t.pos.x = 0.5; \
             let colors = [#FF0000, #00FF00, #0000FF]; \
             let idx = 9; let picked = colors[idx]; \
             color = rgb(t.pos.x, t.pos.y, picked.b * t.rot); } }",
            (0.5, 0.5, 1.0),
        );
        // Array of structs, struct with array field, .len, fn
        // param/return of struct type, nested path assignment.
        assert_pixel_source(
            "struct Rig { points: [vec2; 2], gain: float } \
             fn make(g: float) -> Rig { \
               return Rig { points: [vec2(0.25, 0.5), vec2(0.75, 1.0)], gain: g }; } \
             scene \"t\" { resolution 1 x 1; layer m { \
             var rig = make(0.5); \
             rig.points[1].y = 0.25; \
             let n = rig.points.len; \
             color = rgb(rig.points[0].x, rig.points[1].y, float(n) * rig.gain); } }",
            (0.25, 0.25, 1.0),
        );
        // Dynamic index assignment + lane assignment.
        assert_pixel(
            "var values = [0.1, 0.2, 0.3]; \
             let i = 1; values[i] = 0.6; values[0] += 0.4; \
             var v = vec3(0.0, 0.5, 0.25); v.x = values[1]; v.zy = vec2(0.75, 0.5); \
             color = rgb(v.x, v.y, v.z);",
            (0.6, 0.5, 0.75),
        );
        // Value semantics: copying a struct does not alias.
        assert_pixel_source(
            "struct T { x: float } \
             scene \"t\" { resolution 1 x 1; layer m { \
             var a = T { x: 0.25 }; let b = a; a.x = 1.0; \
             color = rgb(b.x, a.x, 0.0); } }",
            (0.25, 1.0, 0.0),
        );
        // Invalid programs.
        for source in [
            // missing field
            "struct T { x: float, y: float } scene \"t\" { layer m { let t = T { x: 1.0 }; color = #FF0000; } }",
            // unknown field
            "struct T { x: float } scene \"t\" { layer m { let t = T { z: 1.0 }; color = #FF0000; } }",
            // field type mismatch
            "struct T { x: vec2 } scene \"t\" { layer m { let t = T { x: 1.0 }; color = #FF0000; } }",
            // constant index out of bounds
            "scene \"t\" { layer m { let a = [1.0, 2.0]; let b = a[2]; color = #FF0000; } }",
            // mixed element types
            "scene \"t\" { layer m { let a = [1.0, vec2(1.0)]; color = #FF0000; } }",
            // empty literal
            "scene \"t\" { layer m { let a = []; color = #FF0000; } }",
            // recursive struct
            "struct T { next: T } scene \"t\" { layer m { color = #FF0000; } }",
            // struct arithmetic
            "struct T { x: float } scene \"t\" { layer m { let a = T { x: 1.0 }; let b = a + a; color = #FF0000; } }",
            // immutable path assignment
            "struct T { x: float } scene \"t\" { layer m { let a = T { x: 1.0 }; a.x = 2.0; color = #FF0000; } }",
            // aggregate param
            "struct T { x: float } param p: T = T { x: 1.0 }; scene \"t\" { layer m { color = #FF0000; } }",
            // array length cap in type
            "scene \"t\" { layer m { let a: [float; 65] = [1.0]; color = #FF0000; } }",
            // annotation length mismatch
            "scene \"t\" { layer m { let a: [float; 3] = [1.0, 2.0]; color = #FF0000; } }",
        ] {
            assert!(compile(source).is_err(), "should reject: {source}");
        }
        // Example: .pfc v3 roundtrip + O0-O3 equivalence.
        let source = include_str!("../examples/structs-arrays.pf");
        let program = compile(source).expect("structs-arrays example compiles");
        let decoded = decode(&encode(&program)).expect("decode");
        assert_eq!(
            framebuffer_hash(&render_scaled(&program, 64, 36)),
            framebuffer_hash(&render_scaled(&decoded, 64, 36))
        );
        let mut hashes = Vec::new();
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            hashes.push(framebuffer_hash(&render_scaled(&optimized, 64, 36)));
        }
        assert!(
            hashes.windows(2).all(|pair| pair[0] == pair[1]),
            "O0-O3 must agree on struct/array program: {hashes:?}"
        );
    }

    #[test]
    fn control_flow_match_while_break_continue() {
        // match with multi-pattern arm + default.
        assert_pixel(
            "var v = 0.0; match 2 { 1 => { v = 0.1; } 2 | 3 => { v = 0.6; } _ => { v = 0.9; } } \
             color = rgb(v, 0.5, 0.25);",
            (0.6, 0.5, 0.25),
        );
        // while budget caps iterations even when cond stays true;
        // continue consumes budget.
        assert_pixel(
            "var n = 0; while true budget 5 { n += 1; continue; } \
             color = rgb(float(n) * 0.1, 0.0, 0.0);",
            (0.5, 0.0, 0.0),
        );
        // break exits for; continue skips to increment.
        assert_pixel(
            "var sum = 0; for i in 0..10 { if i == 3 { continue; } \
             if i == 6 { break; } sum += i; } \
             color = rgb(float(sum) * 0.05, 0.0, 0.0);",
            (0.6, 0.0, 0.0),
        );
        // Nested loops: break only exits the inner loop.
        assert_pixel(
            "var n = 0; for i in 0..3 { for j in 0..5 { \
             if j == 2 { break; } n += 1; } } \
             color = rgb(float(n) * 0.1, 0.0, 0.0);",
            (0.6, 0.0, 0.0),
        );
        // Invalid programs.
        for source in [
            // unbounded while
            "scene \"t\" { layer m { while true { } color = #FF0000; } }",
            // budget out of range
            "scene \"t\" { layer m { while true budget 0 { } color = #FF0000; } }",
            // break outside loop
            "scene \"t\" { layer m { break; color = #FF0000; } }",
            // continue outside loop (match does not capture it)
            "scene \"t\" { layer m { match 1 { _ => { continue; } } color = #FF0000; } }",
            // match without default
            "scene \"t\" { layer m { match 1 { 1 => { } } color = #FF0000; } }",
            // duplicate pattern
            "scene \"t\" { layer m { match 1 { 1 => { } 1 => { } _ => { } } color = #FF0000; } }",
            // return-path: only one branch returns
            "fn f(x: float) -> float { if x > 0.0 { return 1.0; } } \
             scene \"t\" { layer m { color = rgb(f(1.0), 0.0, 0.0); } }",
            // return-path: loop return does not count
            "fn f() -> float { for i in 0..3 { return 1.0; } } \
             scene \"t\" { layer m { color = rgb(f(), 0.0, 0.0); } }",
            // return in layer
            "scene \"t\" { layer m { return 1.0; } }",
        ] {
            assert!(compile(source).is_err(), "should reject: {source}");
        }
        // Return-path valid: if/else and match all return.
        assert_pixel_source(
            "fn f(x: int) -> float { match x { 0 => { return 0.25; } _ => { return 0.75; } } } \
             scene \"t\" { resolution 1 x 1; layer m { color = rgb(f(0), f(9), 0.0); } }",
            (0.25, 0.75, 0.0),
        );
        // Example: .pfc v3 roundtrip + O0-O3 equivalence.
        let source = include_str!("../examples/control-flow.pf");
        let program = compile(source).expect("control-flow example compiles");
        let decoded = decode(&encode(&program)).expect("decode");
        assert_eq!(
            framebuffer_hash(&render_scaled(&program, 64, 36)),
            framebuffer_hash(&render_scaled(&decoded, 64, 36))
        );
        let mut hashes = Vec::new();
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            hashes.push(framebuffer_hash(&render_scaled(&optimized, 64, 36)));
        }
        assert!(
            hashes.windows(2).all(|pair| pair[0] == pair[1]),
            "O0-O3 must agree on control-flow program: {hashes:?}"
        );
    }

    #[test]
    fn animation_deterministic_time_frame_fps() {
        let source = include_str!("../examples/animation.pf");
        let program = compile(source).expect("animation example compiles");
        let spec = program.animation.expect("animation declared");
        assert_eq!((spec.fps, spec.frames), (30.0, 12));
        assert_eq!(
            program.export_sequence.as_deref(),
            Some("frames/animation-{frame:04}.png")
        );
        // Exact time encoding: time = frame / fps in f32.
        assert_eq!(frame_time(&program, 0), 0.0);
        assert_eq!(frame_time(&program, 15), 0.5);
        assert_eq!(frame_time(&program, 1), 1.0f32 / 30.0);
        // Same source + seed + frame: bit-identical, twice.
        let a = framebuffer_hash(&render_frame(&program, 7));
        let b = framebuffer_hash(&render_frame(&program, 7));
        assert_eq!(a, b, "repeat frame render must be bit-identical");
        // Distinct frames differ; frame 0 is the plain render.
        let hashes: Vec<String> = (0..12)
            .map(|frame| framebuffer_hash(&render_scaled_frame(&program, 64, 36, frame)))
            .collect();
        let unique: std::collections::HashSet<&String> = hashes.iter().collect();
        assert_eq!(unique.len(), 12, "animation frames must all differ");
        assert_eq!(
            framebuffer_hash(&render_scaled(&program, 64, 36)),
            hashes[0]
        );
        // O0-O3 equivalence at a nonzero frame.
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            assert_eq!(
                framebuffer_hash(&render_scaled_frame(&optimized, 64, 36, 7)),
                hashes[7],
                "O{level} changed animation frame"
            );
        }
        // .pfc v4 (default) carries animation; v3 export errors
        // clearly; nothing silently dropped.
        let v4 = encode_checked(&program).expect("v4 encodes animation");
        assert_eq!(bytecode_version(&v4).unwrap(), BYTECODE_V4);
        let decoded = decode(&v4).expect("v4 decodes animation");
        assert_eq!(
            decoded.animation.map(|a| (a.fps, a.frames)),
            Some((30.0, 12))
        );
        assert_eq!(decoded.export_sequence, program.export_sequence);
        assert_eq!(
            framebuffer_hash(&render_frame(&decoded, 7)),
            framebuffer_hash(&render_frame(&program, 7)),
            "v4 roundtrip frame 7 must be bit-identical"
        );
        let error = encode_v3_checked(&program).expect_err("v3 must reject animation");
        assert!(error.to_string().contains(".pfc v3"), "{error}");
        let error = convert_bytes(&v4, BYTECODE_V3).expect_err("v4->v3 animation unsafe");
        assert!(error.to_string().contains("cannot convert"), "{error}");
        // time/frame/fps without a declaration: frame 0, fps 30.
        let plain = compile(
            "scene \"t\" { resolution 4 x 4; layer m { \
             color = rgb(time, float(frame), fps / 30.0); } }",
        )
        .unwrap();
        assert_eq!(program_fps(&plain), 30.0);
        assert_eq!(frame_time(&plain, 30), 1.0);
        let error = encode_v3_checked(&plain).expect_err("v3 must reject time inputs");
        assert!(error.to_string().contains("time/frame/fps"), "{error}");
        let decoded = decode(&encode_checked(&plain).unwrap()).expect("v4 time inputs");
        assert_eq!(
            framebuffer_hash(&render_frame(&decoded, 30)),
            framebuffer_hash(&render_frame(&plain, 30))
        );
        // Helpers: exact curve values at known points.
        assert_pixel_source(
            "scene \"t\" { resolution 1 x 1; layer m { \
             color = rgb(ease_in(0.5), ease_out(0.5), ease_in_out(0.5)); } }",
            (0.25, 0.75, 0.5),
        );
        assert_pixel_source(
            "scene \"t\" { resolution 1 x 1; layer m { \
             color = rgb(pulse(0.25), loop_time(2.5, 2.0), pingpong(3.0, 2.0)); } }",
            (1.0, 0.5, 0.5),
        );
        assert_pixel_source(
            "scene \"t\" { resolution 1 x 1; layer m { \
             color = keyframe(0.5, 0.0, 1.0, #000000, #FFFFFF); } }",
            (0.5, 0.5, 0.5),
        );
        // Pattern validation + formatting.
        assert_eq!(
            format_sequence_path("frames/frame-{frame:04}.png", 7),
            "frames/frame-0007.png"
        );
        assert_eq!(format_sequence_path("f-{frame}.png", 12), "f-12.png");
        for bad in [
            "frames/frame.png",
            "f-{time}.png",
            "f-{frame:}.png",
            "f-{frame.png",
        ] {
            assert!(validate_sequence_pattern(bad).is_err(), "{bad}");
        }
        // Invalid declarations.
        for source in [
            "scene \"t\" { animation { fps 0; } layer m { color = #FF0000; } }",
            "scene \"t\" { animation { frames 0; } layer m { color = #FF0000; } }",
            "scene \"t\" { animation { speed 2; } layer m { color = #FF0000; } }",
            "scene \"t\" { export_sequence \"f-{frame}.png\"; layer m { color = #FF0000; } }",
            "scene \"t\" { animation { fps 30; } export_sequence \"f.png\"; \
             layer m { color = #FF0000; } }",
        ] {
            assert!(compile(source).is_err(), "should reject: {source}");
        }
        // WGSL emission carries the animation uniforms.
        let wgsl = emit_wgsl(&program).expect("WGSL animation");
        assert!(wgsl.contains("uniforms.time"), "WGSL time uniform");
        assert!(wgsl.contains("uniforms.frame"), "WGSL frame uniform");
    }

    #[test]
    fn bytecode_v4_roundtrip_convert_and_hardening() {
        let source = "fn wave(p: vec2) -> float { return sin(p.x * 3.0); }\n\
            scene \"V4\" { resolution 32 x 18; seed 7; \
            palette warm { #000000, #FF8800, #FFFFFF } \
            layer main { let t = wave(uv); \
            color = gradient(warm, t * 0.5 + 0.5); } export \"v4.png\"; }";
        let program = compile(source).expect("compile");
        assert!(!program.debug.functions.is_empty(), "function table");
        assert!(!program.debug.source_map.is_empty(), "source map");
        // v4 default roundtrip: pixels + debug survive.
        let v4 = encode_checked(&program).expect("encode v4");
        assert_eq!(bytecode_version(&v4).unwrap(), 4);
        let decoded = decode(&v4).expect("decode v4");
        assert_eq!(decoded.debug.functions, program.debug.functions);
        assert_eq!(decoded.debug.source_map, program.debug.source_map);
        assert_eq!(
            framebuffer_hash(&render(&decoded)),
            framebuffer_hash(&render(&program))
        );
        // v3 fixture from the v3 encoder path: still decodes,
        // converts to v4, and renders identically.
        let v3 = encode_v3_checked(&program).expect("encode v3");
        assert_eq!(bytecode_version(&v3).unwrap(), 3);
        let from_v3 = decode(&v3).expect("decode v3 fixture");
        assert!(from_v3.debug.functions.is_empty(), "v3 has no debug");
        assert_eq!(
            framebuffer_hash(&render(&from_v3)),
            framebuffer_hash(&render(&program))
        );
        let converted = convert_bytes(&v3, BYTECODE_V4).expect("v3 -> v4");
        assert_eq!(bytecode_version(&converted).unwrap(), 4);
        assert_eq!(
            framebuffer_hash(&render(&decode(&converted).unwrap())),
            framebuffer_hash(&render(&program))
        );
        let back = convert_bytes(&converted, BYTECODE_V3).expect("v4 -> v3 plain");
        assert_eq!(bytecode_version(&back).unwrap(), 3);
        // Hardening: truncation, payload-length lies, unknown
        // feature flags and section-count overflow all reject.
        assert!(decode(&v4[..v4.len() - 10]).is_err(), "truncated");
        let mut corrupt = v4.clone();
        corrupt[40] ^= 0xff;
        assert!(decode(&corrupt).is_err(), "checksum");
        let resign = |bytes: &mut Vec<u8>| {
            let len = bytes.len();
            let hash = blake3::hash(&bytes[..len - 32]);
            bytes[len - 32..].copy_from_slice(hash.as_bytes());
        };
        let mut bad_payload = v4.clone();
        bad_payload[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        resign(&mut bad_payload);
        let error = decode(&bad_payload).expect_err("payload length lie");
        assert!(error.to_string().contains("payload length"), "{error}");
        let mut bad_feature = v4.clone();
        bad_feature[8..12].copy_from_slice(&(1u32 << 30).to_le_bytes());
        resign(&mut bad_feature);
        let error = decode(&bad_feature).expect_err("unknown feature");
        assert!(error.to_string().contains("feature"), "{error}");
        // Definite initialization: hand-built layer reading an
        // unwritten register must fail verification.
        let mut broken = compile(source).unwrap();
        broken.layers[0].instrs = vec![Instr::Move(1, 0), Instr::StoreColor(1)];
        broken.layers[0].registers = 2;
        let error = encode_checked(&broken).expect_err("uninitialized read");
        assert!(error.to_string().contains("before"), "{error}");
        // Builtin argc: sin with zero arguments rejects.
        let mut broken = compile(source).unwrap();
        broken.layers[0].instrs = vec![Instr::CallBuiltin(0, 0, [0; 4], 0), Instr::StoreColor(0)];
        broken.layers[0].registers = 1;
        assert!(encode_checked(&broken).is_err(), "builtin argc");
    }

    #[test]
    fn texture_resources_procedural_sampling_and_bytecode() {
        // Example compiles, renders, round-trips through v4
        // with embedded pixels; v3 rejects clearly.
        let source = include_str!("../examples/textures.pf");
        let program = compile(source).expect("textures example compiles");
        assert_eq!(program.textures.len(), 3);
        assert!(program.textures.iter().all(|t| !t.pixels.is_empty()));
        let hash = framebuffer_hash(&render_scaled(&program, 64, 36));
        let decoded = decode(&encode_checked(&program).unwrap()).expect("v4 textures");
        assert_eq!(decoded.textures.len(), 3);
        assert_eq!(framebuffer_hash(&render_scaled(&decoded, 64, 36)), hash);
        let error = encode_v3_checked(&program).expect_err("v3 rejects textures");
        assert!(error.to_string().contains("texture"), "{error}");
        assert!(
            emit_wgsl(&program).is_err(),
            "GPU texture error is explicit"
        );
        // O0-O3 equivalence with texture sampling.
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            assert_eq!(
                framebuffer_hash(&render_scaled(&optimized, 64, 36)),
                hash,
                "O{level} changed texture program"
            );
        }
        // Filter/wrap differences are real: nearest vs linear
        // and clamp vs repeat render differently.
        let variant = |filter: &str, wrap: &str| {
            compile(&format!(
                "scene \"t\" {{ resolution 32 x 32; \
                 texture c {{ procedural checker; size 8 x 8; cells 2; \
                 filter {filter}; wrap {wrap}; }} \
                 layer m {{ color = sample_texture(c, uv * 2.7); }} }}"
            ))
            .unwrap()
        };
        let nearest = framebuffer_hash(&render(&variant("nearest", "repeat")));
        let linear = framebuffer_hash(&render(&variant("linear", "repeat")));
        let clamped = framebuffer_hash(&render(&variant("nearest", "clamp")));
        assert_ne!(nearest, linear, "filter must matter");
        assert_ne!(nearest, clamped, "wrap must matter");
        // Sampler unit checks: repeat wraps, mirror folds,
        // clamp sticks to the edge.
        let tex = &variant("nearest", "repeat").textures[0];
        assert_eq!(tex.sample(0.1, 0.1), tex.sample(1.1, 2.1));
        let tex = &variant("nearest", "mirror").textures[0];
        assert_eq!(tex.sample(0.1, 0.1), tex.sample(1.9, 0.1));
        let tex = &variant("nearest", "clamp").textures[0];
        assert_eq!(tex.sample(-5.0, 0.1), tex.sample(0.0, 0.1));
        // Path textures need file-based compile; unknown
        // texture and wrong uv type are diagnostics.
        let error = compile(
            "scene \"t\" { texture a { path \"a.png\"; } \
             layer m { color = sample_texture(a, uv); } }",
        )
        .expect_err("path texture via source compile");
        assert!(error.to_string().contains("file"), "{error}");
        assert!(compile("scene \"t\" { layer m { color = sample_texture(nope, uv); } }").is_err());
        assert!(
            compile(
                "scene \"t\" { texture c { procedural checker; } \
             layer m { color = sample_texture(c, 1.0); } }"
            )
            .is_err()
        );
        // Host-mediated loading: sRGB decode, traversal and
        // absolute paths rejected.
        let dir = std::env::temp_dir().join(format!("pf-tex-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut image = image::RgbaImage::new(2, 1);
        image.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 0, image::Rgba([0, 0, 255, 128]));
        image.save(dir.join("asset.png")).unwrap();
        let load = |path: &str| {
            let mut program = compile_ast(
                "scene \"t\" { layer m { color = #FF0000; } }",
                &parse(&format!(
                    "scene \"t\" {{ texture a {{ path \"{path}\"; }} \
                     layer m {{ color = sample_texture(a, uv); }} }}"
                ))
                .unwrap(),
                &HashMap::new(),
            )
            .unwrap();
            load_texture_assets(&mut program, &dir).map(|()| program)
        };
        let program = load("asset.png").expect("asset loads");
        let tex = &program.textures[0];
        assert_eq!((tex.width, tex.height), (2, 1));
        assert!(
            (tex.pixels[0][0] - 1.0).abs() < 1e-6,
            "srgb red -> linear 1"
        );
        assert!(
            (tex.pixels[1][3] - 128.0 / 255.0).abs() < 1e-6,
            "alpha kept"
        );
        assert!(load("../asset.png").is_err(), "traversal rejected");
        assert!(load("/etc/passwd").is_err(), "absolute rejected");
        assert!(load("missing.png").is_err(), "missing rejected");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_graph_passes_pingpong_mask_and_bytecode() {
        let source = include_str!("../examples/render-graph.pf");
        let program = compile(source).expect("render graph compiles");
        assert_eq!(program.render_targets.len(), 4);
        let hash = framebuffer_hash(&render_scaled(&program, 64, 36));
        // Scalar and parallel graph execution agree.
        assert_eq!(framebuffer_hash(&render_scalar(&program, 64, 36)), hash);
        // v4 roundtrip preserves graph + pixels; v3 rejects.
        let bytes = encode_checked(&program).expect("v4 encode");
        assert_eq!(bytecode_version(&bytes).unwrap(), BYTECODE_V4);
        let decoded = decode(&bytes).expect("v4 decode");
        assert_eq!(decoded.render_targets, program.render_targets);
        assert_eq!(framebuffer_hash(&render_scaled(&decoded, 64, 36)), hash);
        assert!(encode_v3_checked(&program).is_err(), "v3 rejects graph");
        assert!(emit_wgsl(&program).is_err(), "GPU graph error explicit");
        // O0-O3 equivalence.
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            assert_eq!(
                framebuffer_hash(&render_scaled(&optimized, 64, 36)),
                hash,
                "O{level} changed graph program"
            );
        }
        // Blur actually spreads: graph differs from base-only.
        let single = compile(
            "scene \"t\" { resolution 64 x 36; layer m { \
             color = #FFCE62 * glow(abs(length(centered_uv) - 0.42), 0.03); } }",
        )
        .unwrap();
        assert_ne!(framebuffer_hash(&render_scaled(&single, 64, 36)), hash);
        // Dependency validation: forward reference, cycle via
        // depends, undeclared target, missing screen, reserved.
        for bad in [
            "scene \"t\" { render_target a; \
             pass p -> screen { color = sample_target(a, uv); } }",
            "scene \"t\" { render_target a; render_target b; \
             pass p -> a { depends b; color = #FF0000; } \
             pass q -> b { depends a; color = #00FF00; } \
             pass s -> screen { color = sample_target(a, uv); } }",
            "scene \"t\" { pass p -> nope { color = #FF0000; } \
             pass s -> screen { color = #00FF00; } }",
            "scene \"t\" { render_target a; \
             pass p -> a { color = #FF0000; } }",
            "scene \"t\" { render_target screen; \
             pass s -> screen { color = #FF0000; } }",
            "scene \"t\" { render_target a; \
             pass p -> a { color = #FF0000; } \
             pass s -> screen { mask a; color = sample_target(nope, uv); } }",
        ] {
            assert!(compile(bad).is_err(), "must reject: {bad}");
        }
        // Mask matters: masked composite differs from unmasked.
        let masked = compile(
            "scene \"t\" { resolution 32 x 32; render_target a; \
             render_target m; \
             pass p -> a { color = #FFFFFF; } \
             pass q -> m { color = rgb(uv.x, uv.x, uv.x); } \
             pass s -> screen { depends a; mask m; \
             color = sample_target(a, uv); } }",
        )
        .unwrap();
        let unmasked = compile(
            "scene \"t\" { resolution 32 x 32; render_target a; \
             pass p -> a { color = #FFFFFF; } \
             pass s -> screen { depends a; \
             color = sample_target(a, uv); } }",
        )
        .unwrap();
        assert_ne!(
            framebuffer_hash(&render_scaled(&masked, 32, 32)),
            framebuffer_hash(&render_scaled(&unmasked, 32, 32)),
            "mask must change output"
        );
    }

    #[test]
    fn geometry_builtins_paths_gradients_repeat() {
        let source = include_str!("../examples/geometry.pf");
        let program = compile(source).expect("geometry compiles");
        let hash = framebuffer_hash(&render_scaled(&program, 64, 36));
        // Scalar reference skips post effects; compare effect-free.
        let mut no_effects = program.clone();
        no_effects.effects.clear();
        assert_eq!(
            framebuffer_hash(&render_scalar(&no_effects, 64, 36)),
            framebuffer_hash(&render_scaled(&no_effects, 64, 36))
        );
        // v4 carries geometry feature; v3 rejects ids >= 75.
        let bytes = encode_checked(&program).expect("v4 encode");
        let decoded = decode(&bytes).expect("v4 decode");
        assert_eq!(framebuffer_hash(&render_scaled(&decoded, 64, 36)), hash);
        assert!(encode_v3_checked(&program).is_err(), "v3 rejects geometry");
        // WGSL emission supports the geometry builtins.
        assert!(emit_wgsl(&program).is_ok(), "WGSL geometry supported");
        for level in 0..=3 {
            let mut optimized = compile(source).unwrap();
            optimize(&mut optimized, level);
            assert_eq!(
                framebuffer_hash(&render_scaled(&optimized, 64, 36)),
                hash,
                "O{level} changed geometry program"
            );
        }
        // Semantic spot checks via 1x1 renders.
        let pixel = |expr: &str| {
            let src = format!(
                "scene \"t\" {{ resolution 1 x 1; layer m {{ color = rgb({expr}, {expr}, {expr}); }} }}"
            );
            render_scaled(&compile(&src).unwrap(), 1, 1).pixels[0].r
        };
        assert!(pixel("stroke(0.0, 0.05)") > 0.99, "stroke center is opaque");
        assert!(pixel("stroke(0.5, 0.05)") < 0.01, "stroke far is clear");
        assert!(pixel("fill(-0.5, 0.01)") > 0.99, "fill inside opaque");
        assert!(pixel("fill(0.5, 0.01)") < 0.01, "fill outside clear");
        assert!(
            (pixel("linear_gradient(vec2(0.5, 0.0), vec2(0.0, 0.0), vec2(1.0, 0.0))") - 0.5).abs()
                < 1e-6
        );
        assert!(
            pixel("sd_bezier(vec2(0.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 0.0), vec2(1.0, 0.0))")
                < 0.01,
            "point on straight bezier has ~0 distance"
        );
        assert!(
            pixel("sd_triangle(vec2(0.0, 0.0), vec2(-1.0, -1.0), vec2(0.0, 1.0), vec2(1.0, -1.0))")
                < 0.0,
            "triangle interior is negative"
        );
    }

    #[test]
    fn exponential_inlining_hits_limit_not_oom() {
        // Fuzz-found: a doubling call graph must produce a
        // diagnostic at the instruction cap, not allocate
        // gigabytes during lowering/optimization.
        let mut source = String::from("fn f0(x: float) -> float { return x + 1.0; }\n");
        for i in 1..18 {
            source.push_str(&format!(
                "fn f{i}(x: float) -> float {{ return f{}(x) + f{}(x); }}\n",
                i - 1,
                i - 1
            ));
        }
        source.push_str(
            "scene \"t\" { resolution 4 x 4; layer m { \
             color = rgb(f17(uv.x), 0.0, 0.0); } }",
        );
        // Fuzz-found: unterminated layer at EOF must error,
        // not loop pushing diagnostics forever.
        assert!(compile("scene \"t\" { layer m { color = rgb(1.0,").is_err());
        assert!(compile("scene \"t\" { layer m {").is_err());
        let error = compile(&source).expect_err("inlining explosion must be capped");
        assert!(error.to_string().contains("limit"), "{error}");
    }
}
