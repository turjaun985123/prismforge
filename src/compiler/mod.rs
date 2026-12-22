//! Shared compiler frontend (V3 P1).
//!
//! `script.rs` stays the public compile/render facade. This module
//! owns the infrastructure the compiler and the LSP share: source
//! management, the lexer token stream, structured diagnostics,
//! resolved symbols and the builtin type vocabulary — so editor
//! and compiler semantics cannot drift apart. Later P1 slices add
//! the module graph, typed HIR/CFG and stdlib namespaces here.

pub mod cfg;
pub mod diagnostics;
pub mod frontend;
pub mod hir;
pub mod lexer;
pub mod modules;
pub mod source;
pub mod symbols;
pub mod types;

pub use diagnostics::{Diagnostic, QuickFix};
pub use frontend::{Analysis, analyze};
pub use hir::{HirProgram, HirType, VerifyReport};
pub use modules::{CacheStats, ModuleCache, ModuleRunStats};
pub use source::{SourceFile, SourceManager};
pub use symbols::{Occurrence, Symbol, SymbolKind};
