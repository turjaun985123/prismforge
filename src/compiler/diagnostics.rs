//! Structured diagnostics (V3 P1): the compiler renders errors as
//! `error[Exxxx]: message` blocks with `-->` locations (possibly
//! several, from lexer/parser recovery). This module parses that
//! rendering back into structured diagnostics with spans, codes
//! and quick fixes, so the LSP publishes exactly what the CLI
//! prints — multiple diagnostics, not just the first.

use super::source::SourceFile;
use crate::script::Span;

#[derive(Clone, Debug)]
pub struct QuickFix {
    pub span: Span,
    pub replacement: String,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: Option<String>,
    pub message: String,
    pub span: Span,
    /// 1 = error, 2 = warning (LSP DiagnosticSeverity).
    pub severity: u32,
    pub fix: Option<QuickFix>,
}

/// Levenshtein distance, bounded inputs (identifiers).
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Closest candidate for an unknown name, if plausibly a typo.
pub fn suggestion<'a>(name: &str, candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .copied()
        .filter(|candidate| *candidate != name)
        .map(|candidate| (edit_distance(name, candidate), candidate))
        .filter(|(distance, candidate)| {
            *distance <= 2 || candidate.starts_with(name) || name.starts_with(candidate)
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

/// Extract the quoted name from `unknown function 'fbmm'` style
/// messages.
fn unknown_name(message: &str) -> Option<String> {
    if !message.contains("unknown") {
        return None;
    }
    let start = message.find('\'')? + 1;
    let end = message[start..].find('\'')? + start;
    Some(message[start..end].to_string())
}

/// Parse a rendered compiler error (one or more diagnostic blocks)
/// into structured diagnostics against `source`. `candidates` are
/// names a quick fix may suggest for unknown-name errors.
pub fn from_compiler_message(
    source: &SourceFile,
    rendered: &str,
    candidates: &[&str],
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut current: Option<(Option<String>, String)> = None;
    let flush = |current: &mut Option<(Option<String>, String)>,
                 location: Option<(u32, u32)>,
                 diagnostics: &mut Vec<Diagnostic>| {
        if let Some((code, message)) = current.take() {
            let (line, col) = location.unwrap_or((0, 0));
            let start = source.offset(line, col);
            // Span covers the identifier at the location if any.
            let mut end = start;
            for ch in source.text[start..].chars() {
                if ch.is_alphanumeric() || ch == '_' {
                    end += ch.len_utf8();
                } else {
                    break;
                }
            }
            if end == start {
                end = (start + 1).min(source.text.len());
            }
            let span = Span { start, end };
            let fix = unknown_name(&message).and_then(|name| {
                suggestion(&name, candidates).map(|candidate| QuickFix {
                    span,
                    replacement: candidate.to_string(),
                    title: format!("Change '{name}' to '{candidate}'"),
                })
            });
            diagnostics.push(Diagnostic {
                code,
                message,
                span,
                severity: 1,
                fix,
            });
        }
    };
    for line in rendered.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("error[") {
            flush(&mut current, None, &mut diagnostics);
            let (code, message) = match rest.split_once("]: ") {
                Some((code, message)) => (Some(code.to_string()), message.to_string()),
                None => (None, rest.to_string()),
            };
            current = Some((code, message));
        } else if let Some(rest) = trimmed.strip_prefix("-->") {
            // `-->` may carry a file prefix from the module
            // graph: `path/to/lib.pf:3:17`.
            let location = {
                let parts: Vec<&str> = rest.trim().rsplitn(3, ':').collect();
                match parts.as_slice() {
                    [col, line, ..] => match (
                        line.trim().parse::<u32>(),
                        col.trim().parse::<u32>(),
                    ) {
                        (Ok(line), Ok(col)) => {
                            Some((line.saturating_sub(1), col.saturating_sub(1)))
                        }
                        _ => None,
                    },
                    _ => None,
                }
            };
            flush(&mut current, location, &mut diagnostics);
        } else if current.is_none() && !trimmed.is_empty() && diagnostics.is_empty() {
            // Unstructured error (no code/location): keep it whole.
            current = Some((None, rendered.trim().to_string()));
            flush(&mut current, None, &mut diagnostics);
            break;
        }
    }
    flush(&mut current, None, &mut diagnostics);
    if diagnostics.is_empty() && !rendered.trim().is_empty() {
        diagnostics.push(Diagnostic {
            code: None,
            message: rendered.trim().to_string(),
            span: Span { start: 0, end: 1 },
            severity: 1,
            fix: None,
        });
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_diagnostics_with_fixes() {
        let source = SourceFile::new(
            "demo.pf",
            "scene \"S\" {\n    layer main {\n        color = fbmm(uv);\n        alpha = nosuch;\n    }\n}\n",
        );
        let rendered = "error[E0301]: unknown function 'fbmm'\n  --> 3:17\n   |\n  3 |         color = fbmm(uv);\n   |                 ^\nerror[E0301]: unknown variable 'nosuch'\n  --> 4:17\n";
        let diags = from_compiler_message(&source, rendered, &["fbm", "noise", "uv"]);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].code.as_deref(), Some("E0301"));
        assert_eq!(source.position(diags[0].span.start), (2, 16));
        assert_eq!(source.span_text(diags[0].span), "fbmm");
        let fix = diags[0].fix.as_ref().expect("quick fix");
        assert_eq!(fix.replacement, "fbm");
        assert!(diags[1].fix.is_none());
    }

    #[test]
    fn suggestion_rejects_far_names() {
        assert_eq!(suggestion("fbmm", &["fbm", "noise"]), Some("fbm"));
        assert_eq!(suggestion("zzzzzz", &["fbm", "noise"]), None);
    }
}
