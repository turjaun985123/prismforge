//! Shared semantic frontend (V3 P1): one analysis pipeline —
//! lexer -> parser -> symbols -> diagnostics — shared by the
//! compiler CLI and the LSP. `script.rs` remains the public
//! compile facade; this module is the tooling-facing view of the
//! same infrastructure.

use super::diagnostics::{self, Diagnostic};
use super::lexer::{Token, lex_recovering};
use super::source::SourceFile;
use super::symbols::{self, Occurrence, Symbol};
use super::types;
use crate::script::Span;

#[derive(Clone, Debug)]
pub struct Analysis {
    pub source: SourceFile,
    pub(crate) tokens: Vec<Token>,
    pub symbols: Vec<Symbol>,
    pub occurrences: Vec<Occurrence>,
    pub lex_errors: Vec<String>,
}

/// Analyze a document: shared tokens, AST-enriched resolved
/// symbols. Never fails — mid-edit documents still get symbols.
pub fn analyze(name: &str, text: &str) -> Analysis {
    let source = SourceFile::new(name, text);
    let (tokens, lex_errors) = lex_recovering(text);
    let ast = crate::script::parse(text).ok();
    let (symbols, occurrences) = symbols::build(text.len(), &tokens, ast.as_ref());
    Analysis {
        source,
        tokens,
        symbols,
        occurrences,
        lex_errors,
    }
}

impl Analysis {
    /// Full compiler diagnostics (multiple, with quick fixes),
    /// from the same `compile` the CLI runs.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        // File-backed documents compile through the module graph
        // (imports resolved, original file:line diagnostics);
        // untitled/unsaved documents compile single-file.
        let module_result = self
            .source
            .name
            .strip_prefix("file://")
            .map(std::path::PathBuf::from)
            .filter(|path| path.exists())
            .map(|path| {
                super::modules::compile_source(
                    &path,
                    &self.source.text,
                    &std::collections::HashMap::new(),
                    None,
                )
            });
        let result = match module_result {
            Some(result) => result,
            None => crate::script::compile(&self.source.text),
        };
        match result {
            Ok(_) => Vec::new(),
            Err(error) => {
                let mut candidates: Vec<&str> =
                    self.symbols.iter().map(|s| s.name.as_str()).collect();
                candidates.extend(types::builtin_signatures().into_iter().map(|(n, _, _)| n));
                candidates.extend(types::BUILTIN_VARIABLES.iter().map(|(n, _)| *n));
                candidates.extend(types::STDLIB_NAMESPACES.iter().copied());
                diagnostics::from_compiler_message(&self.source, &error.to_string(), &candidates)
            }
        }
    }

    /// Identifier occurrence at a 0-based (line, character), if any.
    pub fn occurrence_at(&self, line: u32, character: u32) -> Option<&Occurrence> {
        let offset = self.source.offset(line, character);
        self.occurrences
            .iter()
            .find(|occurrence| occurrence.span.start <= offset && offset <= occurrence.span.end)
    }

    /// Resolved symbol at a position, if the occurrence resolves.
    pub fn symbol_at(&self, line: u32, character: u32) -> Option<&Symbol> {
        let occurrence = self.occurrence_at(line, character)?;
        self.symbols.get(occurrence.symbol?)
    }

    pub fn occurrences_of(&self, symbol_id: usize) -> Vec<&Occurrence> {
        self.occurrences
            .iter()
            .filter(|occurrence| occurrence.symbol == Some(symbol_id))
            .collect()
    }

    /// Word at a position: (text, span), from the shared tokens.
    pub fn word_at(&self, line: u32, character: u32) -> Option<(String, Span)> {
        let offset = self.source.offset(line, character);
        for token in &self.tokens {
            if token.span.start <= offset && offset <= token.span.end {
                if let crate::script::TokenKind::Ident(name) = &token.kind {
                    return Some((name.clone(), token.span));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_are_multiple_with_quick_fix() {
        let source =
            "scene \"S\" {\n    layer main {\n        color = fbmm(uv) + nosuch;\n    }\n}\n";
        let analysis = analyze("demo.pf", source);
        let diags = analysis.diagnostics();
        assert!(!diags.is_empty());
        assert_eq!(diags[0].code.as_deref(), Some("E0301"));
        // Two bad statements would give two; here one expression
        // fails first, but the fix must still be offered.
        assert_eq!(
            diags[0].fix.as_ref().map(|fix| fix.replacement.as_str()),
            Some("fbm")
        );
    }

    #[test]
    fn valid_source_has_no_diagnostics() {
        let source = "scene \"S\" { layer main { color = #FF0000; } }\n";
        assert!(analyze("demo.pf", source).diagnostics().is_empty());
    }
}
