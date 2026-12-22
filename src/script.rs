//! PrismScript (`.pf`) — Milestone 1 compiler.
//!
//! Pipeline: lexer -> parser -> AST -> static type checking -> typed
//! register IR -> portable `.pfc` bytecode -> verifier -> register VM
//! -> framebuffer. Changing a formula in a `.pf` file changes the
//! image without recompiling this application.

use crate::color::LinearRgb;
use crate::engine::Framebuffer;
use anyhow::{Result, bail};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Spans and diagnostics
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

fn line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, ch) in source.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn diagnostic(source: &str, span: Span, message: &str) -> anyhow::Error {
    let (line, col) = line_col(source, span.start);
    let text = source.lines().nth(line - 1).unwrap_or("");
    anyhow::anyhow!(
        "error: {message}\n  --> {line}:{col}\n   |\n{line:>3} | {text}\n   | {}^",
        " ".repeat(col - 1)
    )
}

// ---------------------------------------------------------------------------
// Lexer
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
enum TokenKind {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    Color([f32; 3]),
    Symbol(char),
    Arrow,
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    span: Span,
}

fn lex(source: &str) -> Result<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let c = bytes[i] as char;
        if c.is_whitespace() {
            i += 1;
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
                    return Err(diagnostic(
                        source,
                        Span {
                            start,
                            end: start + 2,
                        },
                        "unterminated block comment",
                    ));
                }
            }
        }
        if source[i..].starts_with("->") {
            tokens.push(Token {
                kind: TokenKind::Arrow,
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
                    return Err(diagnostic(
                        source,
                        Span {
                            start,
                            end: start + 1,
                        },
                        "unterminated string",
                    ));
                }
                match bytes[i] as char {
                    '"' => {
                        i += 1;
                        break;
                    }
                    '\\' if i + 1 < bytes.len() => {
                        text.push(bytes[i + 1] as char);
                        i += 2;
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
            let parse_pair = |s: &str| u8::from_str_radix(s, 16).unwrap_or(0) as f32 / 255.0;
            let srgb_to_linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            let color = match hex.len() {
                3 => {
                    let ch: Vec<char> = hex.chars().collect();
                    [
                        srgb_to_linear(parse_pair(&format!("{}{}", ch[0], ch[0]))),
                        srgb_to_linear(parse_pair(&format!("{}{}", ch[1], ch[1]))),
                        srgb_to_linear(parse_pair(&format!("{}{}", ch[2], ch[2]))),
                    ]
                }
                6 | 8 => [
                    srgb_to_linear(parse_pair(&hex[0..2])),
                    srgb_to_linear(parse_pair(&hex[2..4])),
                    srgb_to_linear(parse_pair(&hex[4..6])),
                ],
                _ => {
                    return Err(diagnostic(
                        source,
                        Span { start, end: i },
                        "invalid hex color (expected #RGB, #RRGGBB or #RRGGBBAA)",
                    ));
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
                    // Stop before `..` range or member access on ints.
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
                let value: f64 = text.parse().map_err(|_| {
                    diagnostic(source, Span { start, end: i }, "invalid float literal")
                })?;
                tokens.push(Token {
                    kind: TokenKind::Float(value),
                    span: Span { start, end: i },
                });
            } else {
                let value: i64 = text.parse().map_err(|_| {
                    diagnostic(source, Span { start, end: i }, "invalid integer literal")
                })?;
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
        if "{}()[],;:=+-*/%.<>!".contains(c) {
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
        return Err(diagnostic(
            source,
            Span {
                start,
                end: start + 1,
            },
            &format!("unexpected character '{c}'"),
        ));
    }
    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span {
            start: source.len(),
            end: source.len(),
        },
    });
    Ok(tokens)
}

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------
#[derive(Clone, Debug)]
enum ExprKind {
    Float(f64),
    Int(i64),
    Color([f32; 3]),
    Ident(String),
    UnaryNeg(Box<Expr>),
    Binary(Box<Expr>, char, Box<Expr>),
    Call(String, Vec<Expr>),
    Member(Box<Expr>, String),
}

#[derive(Clone, Debug)]
struct Expr {
    kind: ExprKind,
    span: Span,
}

#[derive(Clone, Debug)]
enum Stmt {
    Let(String, Expr, Span),
    AssignColor(Expr),
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub export: Option<String>,
    statements: Vec<Stmt>,
}

// ---------------------------------------------------------------------------
// Parser (recursive descent + precedence climbing)
// ---------------------------------------------------------------------------
struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }
    fn next(&mut self) -> Token {
        let token = self.peek().clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        token
    }
    fn error(&self, span: Span, message: &str) -> anyhow::Error {
        diagnostic(self.source, span, message)
    }
    fn expect_symbol(&mut self, symbol: char) -> Result<()> {
        let token = self.next();
        if token.kind == TokenKind::Symbol(symbol) {
            Ok(())
        } else {
            Err(self.error(token.span, &format!("expected '{symbol}'")))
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
    fn expect_ident(&mut self) -> Result<(String, Span)> {
        let token = self.next();
        match token.kind {
            TokenKind::Ident(name) => Ok((name, token.span)),
            _ => Err(self.error(token.span, "expected identifier")),
        }
    }
    fn expect_keyword(&mut self, keyword: &str) -> Result<()> {
        let (name, span) = self.expect_ident()?;
        if name == keyword {
            Ok(())
        } else {
            Err(self.error(span, &format!("expected '{keyword}', found '{name}'")))
        }
    }

    fn parse_program(&mut self) -> Result<Scene> {
        self.expect_keyword("scene")?;
        let name_token = self.next();
        let name = match name_token.kind {
            TokenKind::Str(s) => s,
            _ => return Err(self.error(name_token.span, "expected scene name string")),
        };
        let mut scene = Scene {
            name,
            width: 1280,
            height: 720,
            seed: 82_931,
            export: None,
            statements: Vec::new(),
        };
        self.expect_symbol('{')?;
        loop {
            if self.accept_symbol('}') {
                break;
            }
            let (keyword, span) = self.expect_ident()?;
            match keyword.as_str() {
                "resolution" => {
                    let w = self.next();
                    let width = match w.kind {
                        TokenKind::Int(v) if v > 0 => v as u32,
                        _ => return Err(self.error(w.span, "expected resolution width")),
                    };
                    self.expect_keyword("x")?;
                    let h = self.next();
                    let height = match h.kind {
                        TokenKind::Int(v) if v > 0 => v as u32,
                        _ => return Err(self.error(h.span, "expected resolution height")),
                    };
                    scene.width = width;
                    scene.height = height;
                    self.expect_symbol(';')?;
                }
                "seed" => {
                    let token = self.next();
                    match token.kind {
                        TokenKind::Int(v) => scene.seed = v as u64,
                        _ => return Err(self.error(token.span, "expected seed integer")),
                    }
                    self.expect_symbol(';')?;
                }
                "layer" => {
                    let (_layer_name, _) = self.expect_ident()?;
                    self.expect_symbol('{')?;
                    loop {
                        if self.accept_symbol('}') {
                            break;
                        }
                        scene.statements.push(self.parse_statement()?);
                    }
                }
                "export" => {
                    let token = self.next();
                    match token.kind {
                        TokenKind::Str(path) => scene.export = Some(path),
                        _ => return Err(self.error(token.span, "expected export path string")),
                    }
                    if self.accept_symbol('{') {
                        // Skip export settings block (quality etc.).
                        let mut depth = 1;
                        while depth > 0 {
                            let token = self.next();
                            match token.kind {
                                TokenKind::Symbol('{') => depth += 1,
                                TokenKind::Symbol('}') => depth -= 1,
                                TokenKind::Eof => {
                                    return Err(self.error(token.span, "unterminated export block"));
                                }
                                _ => {}
                            }
                        }
                    } else {
                        self.expect_symbol(';')?;
                    }
                }
                other => {
                    return Err(self.error(
                        span,
                        &format!("unknown scene item '{other}' (resolution|seed|layer|export)"),
                    ));
                }
            }
        }
        Ok(scene)
    }

    fn parse_statement(&mut self) -> Result<Stmt> {
        let (keyword, span) = self.expect_ident()?;
        match keyword.as_str() {
            "let" => {
                let (name, _) = self.expect_ident()?;
                if self.accept_symbol(':') {
                    let _ = self.expect_ident()?; // optional type annotation
                }
                self.expect_symbol('=')?;
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::Let(name, expr, span))
            }
            "color" => {
                self.expect_symbol('=')?;
                let expr = self.parse_expr(0)?;
                self.expect_symbol(';')?;
                Ok(Stmt::AssignColor(expr))
            }
            other => Err(self.error(span, &format!("unknown statement '{other}' (let|color)"))),
        }
    }

    fn parse_expr(&mut self, min_prec: u8) -> Result<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let (op, prec) = match self.peek().kind {
                TokenKind::Symbol('+') => ('+', 1),
                TokenKind::Symbol('-') => ('-', 1),
                TokenKind::Symbol('*') => ('*', 2),
                TokenKind::Symbol('/') => ('/', 2),
                TokenKind::Symbol('%') => ('%', 2),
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
                kind: ExprKind::UnaryNeg(Box::new(inner)),
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.accept_symbol('.') {
                let (member, span) = self.expect_ident()?;
                expr = Expr {
                    span: Span {
                        start: expr.span.start,
                        end: span.end,
                    },
                    kind: ExprKind::Member(Box::new(expr), member),
                };
            } else {
                break;
            }
        }
        Ok(expr)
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
            TokenKind::Ident(name) => {
                if self.accept_symbol('(') {
                    let mut args = Vec::new();
                    if !self.accept_symbol(')') {
                        loop {
                            // Named argument `name: expr` — name accepted, order kept.
                            if let TokenKind::Ident(_) = self.peek().kind {
                                let save = self.pos;
                                self.next();
                                if !self.accept_symbol(':') {
                                    self.pos = save;
                                }
                            }
                            args.push(self.parse_expr(0)?);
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

pub fn parse(source: &str) -> Result<Scene> {
    let tokens = lex(source)?;
    let mut parser = Parser {
        source,
        tokens,
        pos: 0,
    };
    parser.parse_program()
}

// ---------------------------------------------------------------------------
// Types + IR
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Float,
    Vec2,
    Color,
}

impl Type {
    fn name(self) -> &'static str {
        match self {
            Type::Float => "float",
            Type::Vec2 => "vec2",
            Type::Color => "color",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Instr {
    ConstFloat(u16, f32),
    ConstColor(u16, [f32; 3]),
    LoadUv(u16),
    LoadCenteredUv(u16),
    Move(u16, u16),
    Neg(u16, u16),
    Add(u16, u16, u16),
    Sub(u16, u16, u16),
    Mul(u16, u16, u16),
    Div(u16, u16, u16),
    Mod(u16, u16, u16),
    MemberX(u16, u16),
    MemberY(u16, u16),
    CallBuiltin(u16, u8, [u16; 3], u8),
    StoreColor(u16),
}

const BUILTINS: &[(&str, usize)] = &[
    ("sin", 1),
    ("cos", 1),
    ("abs", 1),
    ("exp", 1),
    ("sqrt", 1),
    ("length", 1),
    ("mix", 3),
    ("clamp", 3),
    ("smoothstep", 3),
    ("vec2", 2),
    ("pow", 2),
    ("min", 2),
    ("max", 2),
    ("fract", 1),
    ("floor", 1),
    ("noise", 1),
    ("fbm", 2),
];

struct Compiler<'a> {
    source: &'a str,
    instrs: Vec<Instr>,
    vars: HashMap<String, (u16, Type)>,
    next_reg: u16,
}

impl<'a> Compiler<'a> {
    fn alloc(&mut self) -> u16 {
        let reg = self.next_reg;
        self.next_reg += 1;
        reg
    }
    fn error(&self, span: Span, message: &str) -> anyhow::Error {
        diagnostic(self.source, span, message)
    }

    fn compile_expr(&mut self, expr: &Expr) -> Result<(u16, Type)> {
        match &expr.kind {
            ExprKind::Float(v) => {
                let reg = self.alloc();
                self.instrs.push(Instr::ConstFloat(reg, *v as f32));
                Ok((reg, Type::Float))
            }
            ExprKind::Int(v) => {
                let reg = self.alloc();
                self.instrs.push(Instr::ConstFloat(reg, *v as f32));
                Ok((reg, Type::Float))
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
                _ => match self.vars.get(name) {
                    Some(&(reg, ty)) => Ok((reg, ty)),
                    None => Err(self.error(expr.span, &format!("unknown variable '{name}'"))),
                },
            },
            ExprKind::UnaryNeg(inner) => {
                let (reg, ty) = self.compile_expr(inner)?;
                let out = self.alloc();
                self.instrs.push(Instr::Neg(out, reg));
                Ok((out, ty))
            }
            ExprKind::Member(object, member) => {
                let (reg, ty) = self.compile_expr(object)?;
                if ty != Type::Vec2 {
                    return Err(self.error(
                        expr.span,
                        &format!("member access .{member} on {} (only vec2)", ty.name()),
                    ));
                }
                let out = self.alloc();
                match member.as_str() {
                    "x" => self.instrs.push(Instr::MemberX(out, reg)),
                    "y" => self.instrs.push(Instr::MemberY(out, reg)),
                    other => {
                        return Err(
                            self.error(expr.span, &format!("vec2 has no member '{other}' (x|y)"))
                        );
                    }
                }
                Ok((out, Type::Float))
            }
            ExprKind::Binary(left, op, right) => {
                let (lreg, lty) = self.compile_expr(left)?;
                let (rreg, rty) = self.compile_expr(right)?;
                let out_ty = match (lty, rty) {
                    (Type::Float, Type::Float) => Type::Float,
                    (Type::Vec2, Type::Vec2) => Type::Vec2,
                    (Type::Vec2, Type::Float) | (Type::Float, Type::Vec2) => Type::Vec2,
                    (Type::Color, Type::Color) => Type::Color,
                    (Type::Color, Type::Float) | (Type::Float, Type::Color) => Type::Color,
                    _ => {
                        return Err(self.error(
                            expr.span,
                            &format!("incompatible types: {} {op} {}", lty.name(), rty.name()),
                        ));
                    }
                };
                let out = self.alloc();
                let instr = match op {
                    '+' => Instr::Add(out, lreg, rreg),
                    '-' => Instr::Sub(out, lreg, rreg),
                    '*' => Instr::Mul(out, lreg, rreg),
                    '/' => Instr::Div(out, lreg, rreg),
                    '%' => Instr::Mod(out, lreg, rreg),
                    _ => unreachable!(),
                };
                self.instrs.push(instr);
                Ok((out, out_ty))
            }
            ExprKind::Call(name, args) => {
                let Some((index, &(_, arity))) =
                    BUILTINS.iter().enumerate().find(|(_, (n, _))| n == name)
                else {
                    return Err(self.error(expr.span, &format!("unknown function '{name}'")));
                };
                // fbm accepts optional named octaves as second argument.
                if args.len() != arity {
                    return Err(self.error(
                        expr.span,
                        &format!("{name} expects {arity} arguments, got {}", args.len()),
                    ));
                }
                let mut regs = [0u16; 3];
                let mut types = Vec::new();
                for (i, arg) in args.iter().enumerate() {
                    let (reg, ty) = self.compile_expr(arg)?;
                    regs[i] = reg;
                    types.push(ty);
                }
                let out_ty = match name.as_str() {
                    "vec2" => Type::Vec2,
                    "mix" => types[0],
                    _ => Type::Float,
                };
                let out = self.alloc();
                self.instrs
                    .push(Instr::CallBuiltin(out, index as u8, regs, args.len() as u8));
                Ok((out, out_ty))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub export: Option<String>,
    instrs: Vec<Instr>,
    registers: u16,
}

pub fn compile(source: &str) -> Result<Program> {
    let scene = parse(source)?;
    let mut compiler = Compiler {
        source,
        instrs: Vec::new(),
        vars: HashMap::new(),
        next_reg: 0,
    };
    let mut assigned_color = false;
    for stmt in &scene.statements {
        match stmt {
            Stmt::Let(name, expr, span) => {
                if compiler.vars.contains_key(name) {
                    return Err(compiler.error(*span, &format!("duplicate variable '{name}'")));
                }
                let (reg, ty) = compiler.compile_expr(expr)?;
                compiler.vars.insert(name.clone(), (reg, ty));
            }
            Stmt::AssignColor(expr) => {
                let (reg, ty) = compiler.compile_expr(expr)?;
                if ty != Type::Color {
                    return Err(compiler.error(
                        expr.span,
                        &format!("color must be assigned a color, got {}", ty.name()),
                    ));
                }
                compiler.instrs.push(Instr::StoreColor(reg));
                assigned_color = true;
            }
        }
    }
    if !assigned_color {
        bail!("scene layer never assigns `color`");
    }
    Ok(Program {
        name: scene.name,
        width: scene.width,
        height: scene.height,
        seed: scene.seed,
        export: scene.export,
        registers: compiler.next_reg,
        instrs: compiler.instrs,
    })
}

pub fn print_ir(program: &Program) -> String {
    let mut out = format!(
        "scene {:?} {}x{} seed {} ({} registers)\n",
        program.name, program.width, program.height, program.seed, program.registers
    );
    for (i, instr) in program.instrs.iter().enumerate() {
        out.push_str(&format!("{i:>4}  {instr:?}\n"));
    }
    out
}

// ---------------------------------------------------------------------------
// Bytecode (.pfc): versioned, checksummed, verified
// ---------------------------------------------------------------------------
const MAGIC: &[u8; 4] = b"PFBC";
const FORMAT_VERSION: u16 = 1;

pub fn encode(program: &Program) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&program.width.to_le_bytes());
    out.extend_from_slice(&program.height.to_le_bytes());
    out.extend_from_slice(&program.seed.to_le_bytes());
    out.extend_from_slice(&program.registers.to_le_bytes());
    let name = program.name.as_bytes();
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name);
    let export = program.export.clone().unwrap_or_default();
    out.extend_from_slice(&(export.len() as u16).to_le_bytes());
    out.extend_from_slice(export.as_bytes());
    out.extend_from_slice(&(program.instrs.len() as u32).to_le_bytes());
    for instr in &program.instrs {
        match *instr {
            Instr::ConstFloat(r, v) => {
                out.push(1);
                out.extend_from_slice(&r.to_le_bytes());
                out.extend_from_slice(&v.to_le_bytes());
            }
            Instr::ConstColor(r, c) => {
                out.push(2);
                out.extend_from_slice(&r.to_le_bytes());
                for v in c {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            Instr::LoadUv(r) => {
                out.push(3);
                out.extend_from_slice(&r.to_le_bytes());
            }
            Instr::LoadCenteredUv(r) => {
                out.push(4);
                out.extend_from_slice(&r.to_le_bytes());
            }
            Instr::Move(a, b) => {
                out.push(5);
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
            }
            Instr::Neg(a, b) => {
                out.push(6);
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
            }
            Instr::Add(a, b, c) => encode3(&mut out, 7, a, b, c),
            Instr::Sub(a, b, c) => encode3(&mut out, 8, a, b, c),
            Instr::Mul(a, b, c) => encode3(&mut out, 9, a, b, c),
            Instr::Div(a, b, c) => encode3(&mut out, 10, a, b, c),
            Instr::Mod(a, b, c) => encode3(&mut out, 11, a, b, c),
            Instr::MemberX(a, b) => {
                out.push(12);
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
            }
            Instr::MemberY(a, b) => {
                out.push(13);
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
            }
            Instr::CallBuiltin(out_reg, builtin, args, argc) => {
                out.push(14);
                out.extend_from_slice(&out_reg.to_le_bytes());
                out.push(builtin);
                out.push(argc);
                for arg in args {
                    out.extend_from_slice(&arg.to_le_bytes());
                }
            }
            Instr::StoreColor(r) => {
                out.push(15);
                out.extend_from_slice(&r.to_le_bytes());
            }
        }
    }
    let checksum = blake3::hash(&out);
    out.extend_from_slice(checksum.as_bytes());
    out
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
        if self.pos + n > self.data.len() {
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
}

pub fn decode(data: &[u8]) -> Result<Program> {
    if data.len() < 32 {
        bail!("not a .pfc file (too small)");
    }
    let (body, checksum) = data.split_at(data.len() - 32);
    if blake3::hash(body).as_bytes() != checksum {
        bail!(".pfc checksum mismatch (file corrupted or modified)");
    }
    let mut reader = Reader { data: body, pos: 0 };
    if reader.take(4)? != MAGIC {
        bail!("not a .pfc file (bad magic)");
    }
    let version = reader.u16()?;
    if version != FORMAT_VERSION {
        bail!("unsupported .pfc format version {version} (expected {FORMAT_VERSION})");
    }
    let width = reader.u32()?;
    let height = reader.u32()?;
    let seed = reader.u64()?;
    let registers = reader.u16()?;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        bail!("invalid resolution in .pfc: {width}x{height}");
    }
    if registers == 0 || registers > 4096 {
        bail!("invalid register count in .pfc: {registers}");
    }
    let name_len = reader.u16()? as usize;
    let name = String::from_utf8_lossy(reader.take(name_len)?).into_owned();
    let export_len = reader.u16()? as usize;
    let export_text = String::from_utf8_lossy(reader.take(export_len)?).into_owned();
    let export = if export_text.is_empty() {
        None
    } else {
        Some(export_text)
    };
    let count = reader.u32()? as usize;
    if count > 1_000_000 {
        bail!("instruction count too large in .pfc: {count}");
    }
    let mut instrs = Vec::with_capacity(count);
    for _ in 0..count {
        let opcode = reader.u8()?;
        let instr = match opcode {
            1 => Instr::ConstFloat(reader.u16()?, reader.f32()?),
            2 => Instr::ConstColor(reader.u16()?, [reader.f32()?, reader.f32()?, reader.f32()?]),
            3 => Instr::LoadUv(reader.u16()?),
            4 => Instr::LoadCenteredUv(reader.u16()?),
            5 => Instr::Move(reader.u16()?, reader.u16()?),
            6 => Instr::Neg(reader.u16()?, reader.u16()?),
            7 => Instr::Add(reader.u16()?, reader.u16()?, reader.u16()?),
            8 => Instr::Sub(reader.u16()?, reader.u16()?, reader.u16()?),
            9 => Instr::Mul(reader.u16()?, reader.u16()?, reader.u16()?),
            10 => Instr::Div(reader.u16()?, reader.u16()?, reader.u16()?),
            11 => Instr::Mod(reader.u16()?, reader.u16()?, reader.u16()?),
            12 => Instr::MemberX(reader.u16()?, reader.u16()?),
            13 => Instr::MemberY(reader.u16()?, reader.u16()?),
            14 => {
                let out_reg = reader.u16()?;
                let builtin = reader.u8()?;
                let argc = reader.u8()?;
                let args = [reader.u16()?, reader.u16()?, reader.u16()?];
                if builtin as usize >= BUILTINS.len() {
                    bail!("invalid builtin index in .pfc: {builtin}");
                }
                Instr::CallBuiltin(out_reg, builtin, args, argc)
            }
            15 => Instr::StoreColor(reader.u16()?),
            other => bail!("invalid opcode in .pfc: {other}"),
        };
        instrs.push(instr);
    }
    if reader.pos != body.len() {
        bail!("trailing bytes in .pfc file");
    }
    let program = Program {
        name,
        width,
        height,
        seed,
        export,
        instrs,
        registers,
    };
    verify(&program)?;
    Ok(program)
}

fn verify(program: &Program) -> Result<()> {
    let check = |reg: u16| -> Result<()> {
        if reg >= program.registers {
            bail!(
                "register {reg} out of range ({} registers)",
                program.registers
            );
        }
        Ok(())
    };
    let mut stores = 0;
    for instr in &program.instrs {
        match *instr {
            Instr::ConstFloat(r, _)
            | Instr::ConstColor(r, _)
            | Instr::LoadUv(r)
            | Instr::LoadCenteredUv(r) => check(r)?,
            Instr::Move(a, b) | Instr::Neg(a, b) | Instr::MemberX(a, b) | Instr::MemberY(a, b) => {
                check(a)?;
                check(b)?;
            }
            Instr::Add(a, b, c)
            | Instr::Sub(a, b, c)
            | Instr::Mul(a, b, c)
            | Instr::Div(a, b, c)
            | Instr::Mod(a, b, c) => {
                check(a)?;
                check(b)?;
                check(c)?;
            }
            Instr::CallBuiltin(out, _, args, argc) => {
                check(out)?;
                for arg in &args[..argc.min(3) as usize] {
                    check(*arg)?;
                }
            }
            Instr::StoreColor(r) => {
                check(r)?;
                stores += 1;
            }
        }
    }
    if stores == 0 {
        bail!("program never stores a color");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Register VM
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Default)]
struct Value {
    // x, y for vec2; r, g, b for color; x for float.
    v: [f32; 3],
}

impl Value {
    fn scalar(x: f32) -> Self {
        Self { v: [x, x, x] }
    }
}

fn execute(program: &Program, u: f32, v: f32, aspect: f32) -> LinearRgb {
    let mut regs = vec![Value::default(); program.registers as usize];
    let mut color = LinearRgb::new(0.0, 0.0, 0.0);
    for instr in &program.instrs {
        match *instr {
            Instr::ConstFloat(r, value) => regs[r as usize] = Value::scalar(value),
            Instr::ConstColor(r, c) => regs[r as usize] = Value { v: c },
            Instr::LoadUv(r) => regs[r as usize] = Value { v: [u, v, 0.0] },
            Instr::LoadCenteredUv(r) => {
                regs[r as usize] = Value {
                    v: [(u * 2.0 - 1.0) * aspect, v * 2.0 - 1.0, 0.0],
                }
            }
            Instr::Move(a, b) => regs[a as usize] = regs[b as usize],
            Instr::Neg(a, b) => {
                let x = regs[b as usize].v;
                regs[a as usize] = Value {
                    v: [-x[0], -x[1], -x[2]],
                };
            }
            Instr::Add(a, b, c) => {
                let (x, y) = (regs[b as usize].v, regs[c as usize].v);
                regs[a as usize] = Value {
                    v: [x[0] + y[0], x[1] + y[1], x[2] + y[2]],
                };
            }
            Instr::Sub(a, b, c) => {
                let (x, y) = (regs[b as usize].v, regs[c as usize].v);
                regs[a as usize] = Value {
                    v: [x[0] - y[0], x[1] - y[1], x[2] - y[2]],
                };
            }
            Instr::Mul(a, b, c) => {
                let (x, y) = (regs[b as usize].v, regs[c as usize].v);
                regs[a as usize] = Value {
                    v: [x[0] * y[0], x[1] * y[1], x[2] * y[2]],
                };
            }
            Instr::Div(a, b, c) => {
                let (x, y) = (regs[b as usize].v, regs[c as usize].v);
                regs[a as usize] = Value {
                    v: [x[0] / y[0], x[1] / y[1], x[2] / y[2]],
                };
            }
            Instr::Mod(a, b, c) => {
                let (x, y) = (regs[b as usize].v, regs[c as usize].v);
                regs[a as usize] = Value {
                    v: [
                        x[0].rem_euclid(y[0]),
                        x[1].rem_euclid(y[1]),
                        x[2].rem_euclid(y[2]),
                    ],
                };
            }
            Instr::MemberX(a, b) => regs[a as usize] = Value::scalar(regs[b as usize].v[0]),
            Instr::MemberY(a, b) => regs[a as usize] = Value::scalar(regs[b as usize].v[1]),
            Instr::CallBuiltin(out, builtin, args, _argc) => {
                let a = regs[args[0] as usize].v;
                let b = regs[args[1] as usize].v;
                let c = regs[args[2] as usize].v;
                let name = BUILTINS[builtin as usize].0;
                let result = match name {
                    "sin" => Value::scalar(a[0].sin()),
                    "cos" => Value::scalar(a[0].cos()),
                    "abs" => Value::scalar(a[0].abs()),
                    "exp" => Value::scalar(a[0].exp()),
                    "sqrt" => Value::scalar(a[0].max(0.0).sqrt()),
                    "length" => Value::scalar(a[0].hypot(a[1])),
                    "mix" => Value {
                        v: [
                            a[0] + (b[0] - a[0]) * c[0],
                            a[1] + (b[1] - a[1]) * c[0],
                            a[2] + (b[2] - a[2]) * c[0],
                        ],
                    },
                    "clamp" => Value::scalar(a[0].clamp(b[0], c[0])),
                    "smoothstep" => {
                        let t = ((c[0] - a[0]) / (b[0] - a[0]).max(1e-9)).clamp(0.0, 1.0);
                        Value::scalar(t * t * (3.0 - 2.0 * t))
                    }
                    "vec2" => Value {
                        v: [a[0], b[0], 0.0],
                    },
                    "pow" => Value::scalar(a[0].powf(b[0])),
                    "min" => Value::scalar(a[0].min(b[0])),
                    "max" => Value::scalar(a[0].max(b[0])),
                    "fract" => Value::scalar(a[0].fract()),
                    "floor" => Value::scalar(a[0].floor()),
                    "noise" => Value::scalar(crate::noise::value_noise(a[0], a[1], program.seed)),
                    "fbm" => Value::scalar(crate::noise::fbm(
                        a[0],
                        a[1],
                        program.seed,
                        b[0].clamp(1.0, 12.0) as u32,
                    )),
                    _ => Value::default(),
                };
                regs[out as usize] = result;
            }
            Instr::StoreColor(r) => {
                let c = regs[r as usize].v;
                color = LinearRgb::new(c[0], c[1], c[2]);
            }
        }
    }
    color
}

pub fn render(program: &Program) -> Framebuffer {
    let aspect = program.width as f32 / program.height as f32;
    let mut pixels = vec![LinearRgb::new(0.0, 0.0, 0.0); (program.width * program.height) as usize];
    let width = program.width as usize;
    use rayon::prelude::*;
    pixels
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, pixel) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) / program.width as f32;
                let v = (y as f32 + 0.5) / program.height as f32;
                *pixel = execute(program, u, v, aspect);
            }
        });
    Framebuffer {
        width: program.width,
        height: program.height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let varied = fb
            .pixels
            .iter()
            .any(|p| (p.r - first.r).abs() > 0.01 || (p.g - first.g).abs() > 0.01);
        assert!(varied, "image must not be uniform");
    }

    #[test]
    fn bytecode_roundtrip_pixels_agree() {
        let program = compile(FIRST).expect("compile");
        let decoded = decode(&encode(&program)).expect("decode");
        let a = render(&program);
        let b = render(&decoded);
        assert_eq!(a.pixels.len(), b.pixels.len());
        for (x, y) in a.pixels.iter().zip(b.pixels.iter()) {
            assert_eq!((x.r, x.g, x.b), (y.r, y.g, y.b));
        }
    }

    #[test]
    fn formula_change_changes_image() {
        let a = render(&compile(FIRST).unwrap());
        let changed = FIRST.replace("uv * 12.0", "uv * 3.0");
        let b = render(&compile(&changed).unwrap());
        let different = a
            .pixels
            .iter()
            .zip(b.pixels.iter())
            .any(|(x, y)| (x.g - y.g).abs() > 0.01);
        assert!(different);
    }

    #[test]
    fn type_errors_are_diagnosed() {
        let bad = FIRST.replace("sin(p.x)", "sin(#FFAA00) + unknown_var");
        assert!(compile(&bad).is_err());
        let bad2 = "scene \"x\" { layer m { color = 0.5; } }";
        let err = compile(bad2).unwrap_err().to_string();
        assert!(err.contains("color must be assigned"), "{err}");
    }

    #[test]
    fn corrupted_bytecode_rejected() {
        let program = compile(FIRST).unwrap();
        let mut bytes = encode(&program);
        bytes[20] ^= 0xFF;
        assert!(decode(&bytes).is_err());
    }
}
