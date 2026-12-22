//! Shared source management (V3 P1): one `SourceFile`/`SourceMap`
//! pair per document or module, used by the compiler, the module
//! graph and the LSP so positions can never drift between them.

use crate::script::{SourceMap, Span};

#[derive(Clone, Debug)]
pub struct SourceFile {
    /// Display name: a path for modules, a URI for LSP documents.
    pub name: String,
    pub text: String,
    pub map: SourceMap,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let map = SourceMap::new(&text);
        Self {
            name: name.into(),
            text,
            map,
        }
    }

    /// 0-based (line, character column) for a byte offset (LSP).
    pub fn position(&self, offset: usize) -> (u32, u32) {
        let (line, col) = self.map.line_col(&self.text, offset);
        ((line - 1) as u32, (col - 1) as u32)
    }

    /// 0-based ((start line, col), (end line, col)) for a span.
    pub fn range(&self, span: Span) -> ((u32, u32), (u32, u32)) {
        (self.position(span.start), self.position(span.end))
    }

    /// Byte offset of a 0-based (line, character column), clamped.
    pub fn offset(&self, line: u32, character: u32) -> usize {
        let mut offset = 0usize;
        for (index, text) in self.text.split_inclusive('\n').enumerate() {
            if index as u32 == line {
                let mut col = 0u32;
                for ch in text.chars() {
                    if col >= character || ch == '\n' {
                        break;
                    }
                    offset += ch.len_utf8();
                    col += 1;
                }
                return offset.min(self.text.len());
            }
            offset += text.len();
        }
        self.text.len()
    }

    pub fn span_text(&self, span: Span) -> &str {
        let start = span.start.min(self.text.len());
        let end = span.end.clamp(start, self.text.len());
        &self.text[start..end]
    }
}

/// Registry of every source file in one compilation / LSP session.
#[derive(Clone, Debug, Default)]
pub struct SourceManager {
    files: Vec<SourceFile>,
}

impl SourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> usize {
        self.files.push(SourceFile::new(name, text));
        self.files.len() - 1
    }

    pub fn get(&self, id: usize) -> Option<&SourceFile> {
        self.files.get(id)
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_round_trip() {
        let file = SourceFile::new("demo.pf", "scene \"S\" {\n    layer main {\n");
        assert_eq!(file.position(0), (0, 0));
        let layer = file.text.find("layer").unwrap();
        assert_eq!(file.position(layer), (1, 4));
        assert_eq!(file.offset(1, 4), layer);
        assert_eq!(file.offset(99, 99), file.text.len());
        assert_eq!(
            file.span_text(Span {
                start: layer,
                end: layer + 5
            }),
            "layer"
        );
    }
}
