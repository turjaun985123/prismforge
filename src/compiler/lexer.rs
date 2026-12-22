//! Shared lexer facade (V3 P1): the compiler and the LSP consume
//! the exact same token stream from `script::lex_recovering`.
//! There is no second scanner to drift out of sync.

pub(crate) use crate::script::{Token, TokenKind};

/// Tokens plus lexical diagnostics; never fails, so tooling keeps
/// working on mid-edit documents. The compiler rejects the same
/// diagnostics through `script::lex`.
pub(crate) fn lex_recovering(source: &str) -> (Vec<Token>, Vec<String>) {
    crate::script::lex_recovering(source)
}

pub(crate) fn ident_name(token: &Token) -> Option<&str> {
    match &token.kind {
        TokenKind::Ident(name) => Some(name),
        _ => None,
    }
}

pub(crate) fn is_symbol(token: &Token, symbol: char) -> bool {
    token.kind == TokenKind::Symbol(symbol)
}
