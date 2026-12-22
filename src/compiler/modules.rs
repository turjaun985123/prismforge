//! Module graph + incremental cache (V3 P1 slice 2).
//!
//! Real modules on top of the shared frontend:
//! - `import "lib/helpers.pf";` brings exported declarations into
//!   scope unqualified; `import "lib/helpers.pf" as helpers;`
//!   namespaces them (`helpers.glow(...)`, `helpers.GAIN`);
//!   `import math.noise as noise;` aliases a stdlib namespace.
//! - `pub fn/const/param/material` are exported; non-`pub`
//!   declarations are private to their module. Compatibility: a
//!   module with no `pub` declaration at all exports everything
//!   (pre-module helper files keep working).
//! - `pub import ...;` re-exports another module's exports.
//! - Cycles, duplicate/ambiguous exports, private access and
//!   missing files are E1001 diagnostics naming the original
//!   file and line. Compiler diagnostics from imported modules
//!   are remapped to their original file:line.
//! - Content-hash incremental cache: parsed modules are cached by
//!   canonical path + BLAKE3(content) + compiler version, bounded
//!   by entry count and bytes with LRU eviction, clearable via
//!   [`ModuleCache::clear`]. Cache hits produce byte-identical
//!   bytecode and pixels to misses (deterministic merge order).
//!
//! Merge model: each imported module's declarations are renamed
//! to a module-unique prefix and every reference (own-module,
//! unqualified import, alias-qualified) is rewritten in the AST;
//! the entry module keeps its names and scene. Imported scenes
//! are dropped — modules export declarations, not scenes.

use super::types;
use crate::script::{Expr, ExprKind, ImportDecl, ImportPath, Program, ProgramAst, Span, Stmt};
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// Bump when AST/merge semantics change; part of the cache key.
const COMPILER_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "-modules1");
const MAX_IMPORT_DEPTH: usize = 16;
const DEFAULT_CACHE_ENTRIES: usize = 256;
const DEFAULT_CACHE_BYTES: usize = 32 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Cache
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    path: PathBuf,
    content_hash: String,
    compiler_version: &'static str,
}

#[derive(Clone)]
struct CachedModule {
    /// Shared so a cache hit is an Arc clone, not an AST clone.
    ast: std::sync::Arc<ProgramAst>,
    bytes: usize,
}

/// Bounded LRU cache of parsed modules, keyed by content hash.
#[derive(Clone, Debug, Default)]
pub struct CacheStats {
    pub hits: usize,
    pub misses: usize,
    pub evictions: usize,
    pub entries: usize,
    pub bytes: usize,
}

pub struct ModuleCache {
    entries: HashMap<CacheKey, CachedModule>,
    order: VecDeque<CacheKey>,
    bytes: usize,
    capacity_entries: usize,
    capacity_bytes: usize,
    stats: CacheStats,
    /// Content hashes seen on the previous compile, per path, for
    /// incremental invalidation reporting.
    last_hashes: HashMap<PathBuf, String>,
    /// Second level: compiled programs keyed by the transitive
    /// content hash of the whole graph + overrides. A warm
    /// rebuild with no changes is read + hash + clone.
    programs: VecDeque<(String, Program)>,
}

impl Default for ModuleCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_ENTRIES, DEFAULT_CACHE_BYTES)
    }
}

impl ModuleCache {
    pub fn new(capacity_entries: usize, capacity_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            capacity_entries: capacity_entries.max(1),
            capacity_bytes: capacity_bytes.max(1),
            stats: CacheStats::default(),
            last_hashes: HashMap::new(),
            programs: VecDeque::new(),
        }
    }

    pub fn clear(&mut self) {
        self.programs.clear();
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
        self.last_hashes.clear();
        self.stats.entries = 0;
        self.stats.bytes = 0;
    }

    pub fn stats(&self) -> CacheStats {
        let mut stats = self.stats.clone();
        stats.entries = self.entries.len();
        stats.bytes = self.bytes;
        stats
    }

    fn get(&mut self, key: &CacheKey) -> Option<CachedModule> {
        let cached = self.entries.get(key)?.clone();
        self.stats.hits += 1;
        // LRU touch.
        if let Some(position) = self.order.iter().position(|item| item == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.clone());
        Some(cached)
    }

    fn get_program(&mut self, key: &str) -> Option<Program> {
        let position = self.programs.iter().position(|(item, _)| item == key)?;
        let (key, program) = self.programs.remove(position).expect("position checked");
        let cloned = program.clone();
        self.programs.push_back((key, program));
        Some(cloned)
    }

    fn insert_program(&mut self, key: String, program: Program) {
        self.programs.retain(|(item, _)| item != &key);
        self.programs.push_back((key, program));
        while self.programs.len() > 16 {
            self.programs.pop_front();
            self.stats.evictions += 1;
        }
    }

    fn insert(&mut self, key: CacheKey, cached: CachedModule) {
        self.stats.misses += 1;
        if let Some(old) = self.entries.insert(key.clone(), cached) {
            self.bytes -= old.bytes;
            if let Some(position) = self.order.iter().position(|item| item == &key) {
                self.order.remove(position);
            }
        }
        let bytes = self.entries[&key].bytes;
        self.bytes += bytes;
        self.order.push_back(key);
        while self.entries.len() > self.capacity_entries || self.bytes > self.capacity_bytes {
            let Some(evict) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.entries.remove(&evict) {
                self.bytes -= old.bytes;
                self.stats.evictions += 1;
            }
        }
    }
}

/// What one compile did, for incremental-build reporting/tests.
#[derive(Clone, Debug, Default)]
pub struct ModuleRunStats {
    /// Modules in the graph (entry first, DFS order).
    pub modules: Vec<String>,
    /// Modules served from the parse cache.
    pub cache_hits: Vec<String>,
    /// Modules parsed fresh (cache misses).
    pub cache_misses: Vec<String>,
    /// Modules whose content changed since the previous compile
    /// with this cache, plus their transitive dependents — the
    /// set that had to be recompiled. Unrelated modules are not
    /// in this set.
    pub recompiled: Vec<String>,
}

// ---------------------------------------------------------------------------
// Graph loading
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Export {
    name: String,
    public: bool,
}

struct Module {
    path: PathBuf,
    source: String,
    ast: std::sync::Arc<ProgramAst>,
    /// Resolved imports, parallel to `ast.imports`.
    imports: Vec<ResolvedImport>,
    exports: Vec<Export>,
    has_pub: bool,
}

#[derive(Clone, Debug)]
enum ResolvedImport {
    File(usize),
    Stdlib(&'static str),
}

struct Loader<'a> {
    modules: Vec<Module>,
    by_path: HashMap<PathBuf, usize>,
    cache: Option<&'a mut ModuleCache>,
    hits: Vec<String>,
    misses: Vec<String>,
    hashes: HashMap<PathBuf, String>,
}

impl Loader<'_> {
    fn load(
        &mut self,
        path: &Path,
        source_override: Option<String>,
        stack: &mut Vec<PathBuf>,
        depth: usize,
    ) -> Result<usize> {
        if depth > MAX_IMPORT_DEPTH {
            bail!(
                "error[E1001]: import depth exceeds {MAX_IMPORT_DEPTH} at {}",
                path.display()
            );
        }
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if stack.contains(&canonical) {
            let mut chain: Vec<String> = stack
                .iter()
                .map(|item| item.display().to_string())
                .collect();
            chain.push(canonical.display().to_string());
            bail!("error[E1001]: cyclic import: {}", chain.join(" -> "));
        }
        if let Some(id) = self.by_path.get(&canonical) {
            return Ok(*id);
        }
        let source = match source_override {
            Some(source) => source,
            None => std::fs::read_to_string(path).map_err(|error| {
                anyhow::anyhow!("cannot read module {}: {error}", path.display())
            })?,
        };
        let content_hash = blake3::hash(source.as_bytes()).to_hex().to_string();
        self.hashes.insert(canonical.clone(), content_hash.clone());
        let key = CacheKey {
            path: canonical.clone(),
            content_hash,
            compiler_version: COMPILER_VERSION,
        };
        let ast = match self.cache.as_deref_mut().and_then(|cache| cache.get(&key)) {
            Some(cached) => {
                self.hits.push(canonical.display().to_string());
                cached.ast
            }
            _ => {
                self.misses.push(canonical.display().to_string());
                let ast =
                    std::sync::Arc::new(crate::script::parse_module(&source).map_err(|error| {
                        anyhow::anyhow!("{}", remap_parse_error(&canonical, &error.to_string()))
                    })?);
                if let Some(cache) = self.cache.as_deref_mut() {
                    cache.insert(
                        key,
                        CachedModule {
                            bytes: source.len(),
                            ast: ast.clone(),
                        },
                    );
                }
                ast
            }
        };
        let exports = module_exports(&ast, &canonical)?;
        let has_pub = exports.iter().any(|export| export.public)
            || ast.imports.iter().any(|import| import.public);
        let id = self.modules.len();
        self.by_path.insert(canonical.clone(), id);
        self.modules.push(Module {
            path: canonical.clone(),
            source,
            ast,
            imports: Vec::new(),
            exports,
            has_pub,
        });
        stack.push(canonical.clone());
        let import_decls = self.modules[id].ast.imports.clone();
        let mut resolved = Vec::new();
        for import in &import_decls {
            resolved.push(self.resolve_import(id, import, stack, depth)?);
        }
        stack.pop();
        self.modules[id].imports = resolved;
        Ok(id)
    }

    fn resolve_import(
        &mut self,
        importer: usize,
        import: &ImportDecl,
        stack: &mut Vec<PathBuf>,
        depth: usize,
    ) -> Result<ResolvedImport> {
        let importer_path = self.modules[importer].path.clone();
        let importer_source = self.modules[importer].source.clone();
        let (line, _) = line_col(&importer_source, import.span.start);
        let whereabouts = format!("{}:{line}", importer_path.display());
        match &import.path {
            ImportPath::Dotted(segments) => {
                if let Some(namespace) = types::stdlib_module_namespace(segments) {
                    return Ok(ResolvedImport::Stdlib(namespace));
                }
                let mut relative = PathBuf::new();
                for segment in segments {
                    relative.push(segment);
                }
                relative.set_extension("pf");
                let target = importer_path
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join(&relative);
                if !target.exists() {
                    bail!(
                        "error[E1001]: cannot find module '{}' (looked for {}) imported from {whereabouts}",
                        import.display_path(),
                        target.display()
                    );
                }
                Ok(ResolvedImport::File(self.load(
                    &target,
                    None,
                    stack,
                    depth + 1,
                )?))
            }
            ImportPath::File(relative) => {
                let target = importer_path
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join(relative);
                if !target.exists() {
                    bail!(
                        "error[E1001]: cannot find module '{relative}' imported from {whereabouts}"
                    );
                }
                Ok(ResolvedImport::File(
                    self.load(&target, None, stack, depth + 1)
                        .map_err(|error| {
                            let message = error.to_string();
                            if message.contains("cyclic import") {
                                error
                            } else {
                                anyhow::anyhow!("{message}\n  imported from {whereabouts}")
                            }
                        })?,
                ))
            }
        }
    }
}

fn line_col(source: &str, offset: usize) -> (usize, usize) {
    crate::script::SourceMap::new(source).line_col(source, offset)
}

fn remap_parse_error(path: &Path, rendered: &str) -> String {
    rendered.replace("--> ", &format!("--> {}:", path.display()))
}

fn module_exports(ast: &ProgramAst, path: &Path) -> Result<Vec<Export>> {
    let mut exports = Vec::new();
    let mut seen: HashMap<String, &'static str> = HashMap::new();
    let mut add = |exports: &mut Vec<Export>,
                   name: &str,
                   kind_name: &'static str,
                   public: bool|
     -> Result<()> {
        if let Some(previous) = seen.insert(name.to_string(), kind_name) {
            bail!(
                "error[E1001]: duplicate export '{name}' in {} ({previous} and {kind_name} with the same name)",
                path.display()
            );
        }
        exports.push(Export {
            name: name.to_string(),
            public,
        });
        Ok(())
    };
    for function in &ast.functions {
        add(&mut exports, &function.name, "function", function.public)?;
    }
    for def in &ast.structs {
        add(&mut exports, &def.name, "struct", def.public)?;
    }
    for (name, _, public, _) in &ast.consts {
        add(&mut exports, name, "const", *public)?;
    }
    for (info, _) in &ast.params {
        add(&mut exports, &info.name, "param", info.public)?;
    }
    if let Some(scene3d) = &ast.scene.scene3d {
        for material in &scene3d.materials {
            add(&mut exports, &material.name, "material", material.public)?;
        }
    }
    Ok(exports)
}

impl Module {
    fn is_exported(&self, export: &Export) -> bool {
        export.public || !self.has_pub
    }

    fn exported_names(&self) -> Vec<&Export> {
        self.exports
            .iter()
            .filter(|export| self.is_exported(export))
            .collect()
    }

    fn find_export(&self, name: &str) -> Option<&Export> {
        self.exports.iter().find(|export| export.name == name)
    }
}

// ---------------------------------------------------------------------------
// Merge + rename
// ---------------------------------------------------------------------------

fn mangle(module: usize, name: &str) -> String {
    format!("__pfmod{module}_{name}")
}

/// Names visible unqualified inside one module: own declarations
/// (renamed unless entry) plus unqualified imports' exports.
struct Scope {
    /// name -> replacement identifier
    unqualified: HashMap<String, String>,
    /// alias -> target
    aliases: HashMap<String, ResolvedImport>,
}

fn build_scopes(modules: &[Module]) -> Result<Vec<Scope>> {
    let mut scopes = Vec::new();
    for (id, module) in modules.iter().enumerate() {
        let mut unqualified: HashMap<String, String> = HashMap::new();
        // Own declarations shadow imports.
        for export in &module.exports {
            let replacement = if id == 0 {
                export.name.clone()
            } else {
                mangle(id, &export.name)
            };
            unqualified.insert(export.name.clone(), replacement);
        }
        let mut aliases: HashMap<String, ResolvedImport> = HashMap::new();
        let mut import_sources: HashMap<String, String> = HashMap::new();
        for (import, resolved) in module.ast.imports.iter().zip(module.imports.iter()) {
            match (&import.alias, resolved) {
                (Some(alias), _) => {
                    if aliases.insert(alias.clone(), resolved.clone()).is_some() {
                        bail!(
                            "error[E1001]: duplicate import alias '{alias}' in {}",
                            module.path.display()
                        );
                    }
                }
                (None, ResolvedImport::Stdlib(namespace)) => {
                    // `import noise;` — namespace available as-is.
                    aliases
                        .entry(namespace.to_string())
                        .or_insert_with(|| resolved.clone());
                }
                (None, ResolvedImport::File(target)) => {
                    for export in modules[*target].exported_names() {
                        if module.find_export(&export.name).is_some() {
                            continue; // own declaration shadows
                        }
                        let source_desc = modules[*target].path.display().to_string();
                        if let Some(previous) =
                            import_sources.insert(export.name.clone(), source_desc.clone())
                        {
                            bail!(
                                "error[E1001]: ambiguous import of '{}' in {} (exported by both {previous} and {source_desc}); import one with an alias",
                                export.name,
                                module.path.display()
                            );
                        }
                        unqualified.insert(export.name.clone(), mangle(*target, &export.name));
                    }
                    // Re-exports of the target (pub import chains).
                    for (name, replacement) in reexports(modules, *target, 0)? {
                        if module.find_export(&name).is_some() || unqualified.contains_key(&name) {
                            continue;
                        }
                        unqualified.insert(name, replacement);
                    }
                }
            }
        }
        scopes.push(Scope {
            unqualified,
            aliases,
        });
    }
    Ok(scopes)
}

/// Names a module re-exports via `pub import` (unqualified).
fn reexports(modules: &[Module], module_id: usize, depth: usize) -> Result<Vec<(String, String)>> {
    if depth > MAX_IMPORT_DEPTH {
        return Ok(Vec::new());
    }
    let module = &modules[module_id];
    let mut out = Vec::new();
    for (import, resolved) in module.ast.imports.iter().zip(module.imports.iter()) {
        if !import.public {
            continue;
        }
        if let ResolvedImport::File(target) = resolved {
            for export in modules[*target].exported_names() {
                out.push((export.name.clone(), mangle(*target, &export.name)));
            }
            out.extend(reexports(modules, *target, depth + 1)?);
        }
    }
    Ok(out)
}

struct Rewriter<'a> {
    modules: &'a [Module],
    scopes: &'a [Scope],
    module_id: usize,
}

impl Rewriter<'_> {
    fn error(&self, span: Span, message: String) -> anyhow::Error {
        self.error_code(span, "E1001", message)
    }

    fn error_code(&self, span: Span, code: &str, message: String) -> anyhow::Error {
        let module = &self.modules[self.module_id];
        let (line, col) = line_col(&module.source, span.start);
        anyhow::anyhow!(
            "error[{code}]: {message}\n  --> {}:{line}:{col}",
            module.path.display()
        )
    }

    /// Resolve `alias.name` to the replacement identifier.
    fn qualified(&self, span: Span, alias: &str, name: &str) -> Result<Option<String>> {
        let scope = &self.scopes[self.module_id];
        let Some(resolved) = scope.aliases.get(alias) else {
            return Ok(None);
        };
        match resolved {
            ResolvedImport::Stdlib(namespace) => {
                let members = types::stdlib_namespace_members(namespace).unwrap_or(&[]);
                if members.contains(&name) {
                    Ok(Some(name.to_string()))
                } else {
                    Err(self.error_code(
                        span,
                        "E0302",
                        format!(
                            "unknown member '{name}' in stdlib namespace \
                             '{namespace}' (members: {})",
                            members.join(", ")
                        ),
                    ))
                }
            }
            ResolvedImport::File(target) => {
                let target_module = &self.modules[*target];
                match target_module.find_export(name) {
                    Some(export) if target_module.is_exported(export) => {
                        Ok(Some(mangle(*target, name)))
                    }
                    Some(_) => Err(self.error(
                        span,
                        format!(
                            "'{name}' is private in {} (mark it `pub` to export it)",
                            target_module.path.display()
                        ),
                    )),
                    None => {
                        // Maybe a re-export.
                        for (re_name, replacement) in reexports(self.modules, *target, 0)? {
                            if re_name == name {
                                return Ok(Some(replacement));
                            }
                        }
                        Err(self.error(
                            span,
                            format!(
                                "module '{}' has no export '{name}'",
                                target_module.path.display()
                            ),
                        ))
                    }
                }
            }
        }
    }

    /// Rewrite a written type name: struct names follow the
    /// same unqualified/qualified rules as values; array element
    /// types recurse.
    fn type_name(&self, span: Span, name: &str) -> Result<String> {
        if let Some(inner) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some((elem, count)) = inner.rsplit_once(';') {
                let elem = self.type_name(span, elem.trim())?;
                return Ok(format!("[{elem}; {}]", count.trim()));
            }
            return Ok(name.to_string());
        }
        if let Some((alias, member)) = name.split_once('.') {
            if let Some(replacement) = self.qualified(span, alias, member)? {
                return Ok(replacement);
            }
            return Ok(name.to_string());
        }
        if let Some(replacement) = self.scopes[self.module_id].unqualified.get(name) {
            return Ok(replacement.clone());
        }
        Ok(name.to_string())
    }

    fn expr(&self, expr: &mut Expr, bound: &HashSet<String>) -> Result<()> {
        match &mut expr.kind {
            ExprKind::Ident(name) => {
                if !bound.contains(name)
                    && let Some(replacement) = self.scopes[self.module_id].unqualified.get(name)
                {
                    *name = replacement.clone();
                }
            }
            ExprKind::Member(object, member) => {
                // `alias.CONST` value access.
                if let ExprKind::Ident(alias) = &object.kind
                    && !bound.contains(alias)
                    && let Some(replacement) = self.qualified(expr.span, alias, member)?
                {
                    expr.kind = ExprKind::Ident(replacement);
                    return Ok(());
                }
                self.expr(object, bound)?;
            }
            ExprKind::Call(name, args) => {
                if let Some((alias, member)) = name.split_once('.') {
                    let (alias, member) = (alias.to_string(), member.to_string());
                    // Imported alias first; then bare stdlib
                    // namespace access (`noise.fbm`, `math.sin`,
                    // `math.noise.fbm`) which needs no import.
                    let resolved = match self.qualified(expr.span, &alias, &member)? {
                        Some(replacement) => Some(replacement),
                        None => match types::resolve_qualified_builtin(name) {
                            Some(Ok(flat)) => Some(flat.to_string()),
                            Some(Err(message))
                                if types::STDLIB_NAMESPACES.contains(&alias.as_str()) =>
                            {
                                return Err(self.error_code(expr.span, "E0302", message));
                            }
                            _ => None,
                        },
                    };
                    match resolved {
                        Some(replacement) => *name = replacement,
                        None => {
                            return Err(self.error(
                                expr.span,
                                format!(
                                    "unknown module alias '{alias}' (import it first: \
                                     import \"...\" as {alias}; stdlib namespaces \
                                     need no import: {})",
                                    types::STDLIB_NAMESPACES.join(", ")
                                ),
                            ));
                        }
                    }
                } else if !bound.contains(name)
                    && let Some(replacement) = self.scopes[self.module_id].unqualified.get(name)
                {
                    *name = replacement.clone();
                }
                for (_, arg) in args.iter_mut() {
                    self.expr(arg, bound)?;
                }
            }
            ExprKind::Unary(_, inner) => self.expr(inner, bound)?,
            ExprKind::Binary(left, _, right) => {
                self.expr(left, bound)?;
                self.expr(right, bound)?;
            }
            ExprKind::ArrayLit(elems) => {
                for elem in elems {
                    self.expr(elem, bound)?;
                }
            }
            ExprKind::StructLit(name, fields) => {
                *name = self.type_name(expr.span, name)?;
                for (_, value) in fields {
                    self.expr(value, bound)?;
                }
            }
            ExprKind::Index(object, index) => {
                self.expr(object, bound)?;
                self.expr(index, bound)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn stmts(&self, stmts: &mut [Stmt], bound: &HashSet<String>) -> Result<()> {
        let mut bound = bound.clone();
        for stmt in stmts.iter_mut() {
            match stmt {
                Stmt::Let(name, _, annotation, init, span) => {
                    if let Some(annotation) = annotation {
                        *annotation = self.type_name(*span, annotation)?;
                    }
                    self.expr(init, &bound)?;
                    bound.insert(name.clone());
                }
                Stmt::AssignPath(_, path, _, expr, _) => {
                    for seg in path {
                        if let crate::script::PathSeg::Index(index) = seg {
                            self.expr(index, &bound)?;
                        }
                    }
                    self.expr(expr, &bound)?;
                }
                Stmt::Assign(_, _, expr, _)
                | Stmt::AssignColor(expr)
                | Stmt::AssignAlpha(expr)
                | Stmt::AssignOutput(_, expr)
                | Stmt::Return(expr) => self.expr(expr, &bound)?,
                Stmt::If(cond, then, otherwise) => {
                    self.expr(cond, &bound)?;
                    self.stmts(then, &bound)?;
                    self.stmts(otherwise, &bound)?;
                }
                Stmt::For(name, start, end, body, _) => {
                    self.expr(start, &bound)?;
                    self.expr(end, &bound)?;
                    let mut inner = bound.clone();
                    inner.insert(name.clone());
                    self.stmts(body, &inner)?;
                }
                Stmt::While(cond, _, body, _) => {
                    self.expr(cond, &bound)?;
                    self.stmts(body, &bound)?;
                }
                Stmt::Match(scrutinee, arms, default, _) => {
                    self.expr(scrutinee, &bound)?;
                    for (_, body) in arms {
                        self.stmts(body, &bound)?;
                    }
                    self.stmts(default, &bound)?;
                }
                Stmt::Emit(args, _) => {
                    for arg in args {
                        self.expr(arg, &bound)?;
                    }
                }
                Stmt::Break(_) | Stmt::Continue(_) => {}
            }
        }
        Ok(())
    }
}

fn adjust_span(span: &mut Span, offset: usize) {
    span.start += offset;
    span.end += offset;
}

fn adjust_expr(expr: &mut Expr, offset: usize) {
    adjust_span(&mut expr.span, offset);
    match &mut expr.kind {
        ExprKind::Unary(_, inner) => adjust_expr(inner, offset),
        ExprKind::Binary(left, _, right) => {
            adjust_expr(left, offset);
            adjust_expr(right, offset);
        }
        ExprKind::Call(_, args) => {
            for (_, arg) in args {
                adjust_expr(arg, offset);
            }
        }
        ExprKind::Member(object, _) => adjust_expr(object, offset),
        ExprKind::ArrayLit(elems) => {
            for elem in elems {
                adjust_expr(elem, offset);
            }
        }
        ExprKind::StructLit(_, fields) => {
            for (_, value) in fields {
                adjust_expr(value, offset);
            }
        }
        ExprKind::Index(object, index) => {
            adjust_expr(object, offset);
            adjust_expr(index, offset);
        }
        _ => {}
    }
}

fn adjust_stmts(stmts: &mut [Stmt], offset: usize) {
    for stmt in stmts {
        match stmt {
            Stmt::Let(_, _, _, init, span) => {
                adjust_span(span, offset);
                adjust_expr(init, offset);
            }
            Stmt::Assign(_, _, expr, span) => {
                adjust_span(span, offset);
                adjust_expr(expr, offset);
            }
            Stmt::AssignPath(_, path, _, expr, span) => {
                adjust_span(span, offset);
                for seg in path {
                    if let crate::script::PathSeg::Index(index) = seg {
                        adjust_expr(index, offset);
                    }
                }
                adjust_expr(expr, offset);
            }
            Stmt::AssignColor(expr)
            | Stmt::AssignAlpha(expr)
            | Stmt::AssignOutput(_, expr)
            | Stmt::Return(expr) => adjust_expr(expr, offset),
            Stmt::If(cond, then, otherwise) => {
                adjust_expr(cond, offset);
                adjust_stmts(then, offset);
                adjust_stmts(otherwise, offset);
            }
            Stmt::For(_, start, end, body, span) => {
                adjust_span(span, offset);
                adjust_expr(start, offset);
                adjust_expr(end, offset);
                adjust_stmts(body, offset);
            }
            Stmt::While(cond, _, body, span) => {
                adjust_span(span, offset);
                adjust_expr(cond, offset);
                adjust_stmts(body, offset);
            }
            Stmt::Match(scrutinee, arms, default, span) => {
                adjust_span(span, offset);
                adjust_expr(scrutinee, offset);
                for (_, body) in arms {
                    adjust_stmts(body, offset);
                }
                adjust_stmts(default, offset);
            }
            Stmt::Emit(args, span) => {
                adjust_span(span, offset);
                for arg in args {
                    adjust_expr(arg, offset);
                }
            }
            Stmt::Break(span) | Stmt::Continue(span) => adjust_span(span, offset),
        }
    }
}

/// Remap a rendered diagnostic from merged-source line numbers to
/// original `file:line:col`.
fn remap_diagnostic(rendered: &str, segments: &[(PathBuf, usize, usize)]) -> String {
    // segments: (path, first merged line (1-based), line count)
    let mut out = Vec::new();
    for line in rendered.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("-->") {
            if let Some((line_no, col)) = rest.trim().split_once(':')
                && let Ok(line_no) = line_no.trim().parse::<usize>()
            {
                for (path, first, count) in segments {
                    if line_no >= *first && line_no < first + count {
                        out.push(format!(
                            "  --> {}:{}:{}",
                            path.display(),
                            line_no - first + 1,
                            col.trim()
                        ));
                        break;
                    }
                }
                continue;
            }
            out.push(line.to_string());
            continue;
        }
        // Snippet gutter ` 12 | text` -> original line number.
        let gutter = trimmed.split_once('|');
        if let Some((number, text)) = gutter
            && let Ok(line_no) = number.trim().parse::<usize>()
            && number.trim().chars().all(|c| c.is_ascii_digit())
        {
            let mut replaced = false;
            for (_, first, count) in segments {
                if line_no >= *first && line_no < first + count {
                    out.push(format!("{:>3} |{}", line_no - first + 1, text));
                    replaced = true;
                    break;
                }
            }
            if replaced {
                continue;
            }
        }
        out.push(line.to_string());
    }
    out.join("\n")
}

// ---------------------------------------------------------------------------
// Public compile entry points
// ---------------------------------------------------------------------------

/// Compile a `.pf` file with its full module graph.
pub fn compile_file(
    entry: &Path,
    overrides: &HashMap<String, String>,
    cache: Option<&mut ModuleCache>,
) -> Result<Program> {
    Ok(compile_file_with_stats(entry, overrides, cache)?.0)
}

/// Compile with an in-memory entry source (LSP unsaved documents);
/// imports resolve relative to `entry` on disk.
pub fn compile_source(
    entry: &Path,
    source: &str,
    overrides: &HashMap<String, String>,
    cache: Option<&mut ModuleCache>,
) -> Result<Program> {
    Ok(compile_inner(entry, Some(source.to_string()), overrides, cache)?.0)
}

pub fn compile_file_with_stats(
    entry: &Path,
    overrides: &HashMap<String, String>,
    cache: Option<&mut ModuleCache>,
) -> Result<(Program, ModuleRunStats)> {
    compile_inner(entry, None, overrides, cache)
}

fn compile_inner(
    entry: &Path,
    source_override: Option<String>,
    overrides: &HashMap<String, String>,
    cache: Option<&mut ModuleCache>,
) -> Result<(Program, ModuleRunStats)> {
    let mut loader = Loader {
        modules: Vec::new(),
        by_path: HashMap::new(),
        cache,
        hits: Vec::new(),
        misses: Vec::new(),
        hashes: HashMap::new(),
    };
    if source_override.is_none() && !entry.exists() {
        bail!("cannot read module {}: no such file", entry.display());
    }
    loader.load(entry, source_override, &mut Vec::new(), 0)?;
    let modules = loader.modules;
    if !modules[0].ast.scene.has_scene {
        bail!(
            "error[E0901]: {} has no scene (the entry module must declare one)",
            modules[0].path.display()
        );
    }
    let scopes = build_scopes(&modules)?;

    // Whole-program cache: keyed by every module's content hash
    // plus overrides, so a hit is provably the same program.
    let program_key = {
        let mut hasher = blake3::Hasher::new();
        hasher.update(COMPILER_VERSION.as_bytes());
        let mut paths: Vec<&PathBuf> = loader.hashes.keys().collect();
        paths.sort();
        for path in paths {
            hasher.update(path.display().to_string().as_bytes());
            hasher.update(loader.hashes[path].as_bytes());
        }
        let mut override_pairs: Vec<(&String, &String)> = overrides.iter().collect();
        override_pairs.sort();
        for (name, value) in override_pairs {
            hasher.update(name.as_bytes());
            hasher.update(value.as_bytes());
        }
        hasher.finalize().to_hex().to_string()
    };
    // Path textures are host assets outside the module hashes;
    // bypass the whole-program cache so asset edits are seen.
    let has_path_textures = modules[0]
        .ast
        .scene
        .textures
        .iter()
        .any(|texture| texture.path.is_some());
    if !has_path_textures
        && let Some(cache) = loader.cache.as_deref_mut()
        && let Some(program) = cache.get_program(&program_key)
    {
        cache.last_hashes = loader.hashes.clone();
        let stats = ModuleRunStats {
            modules: modules
                .iter()
                .map(|module| module.path.display().to_string())
                .collect(),
            cache_hits: loader.hits,
            cache_misses: loader.misses,
            recompiled: Vec::new(),
        };
        return Ok((program, stats));
    }

    // Parameter override translation: original names (unqualified
    // imports) and `alias.name` map to mangled internal names;
    // Program.params are renamed back after compilation.
    let mut translated_overrides: HashMap<String, String> = HashMap::new();
    let mut param_display_names: HashMap<String, String> = HashMap::new();
    for (name, value) in overrides {
        let internal = if let Some((alias, member)) = name.split_once('.') {
            match scopes[0].aliases.get(alias) {
                Some(ResolvedImport::File(target)) => mangle(*target, member),
                _ => name.clone(),
            }
        } else if let Some(replacement) = scopes[0].unqualified.get(name) {
            replacement.clone()
        } else {
            name.clone()
        };
        translated_overrides.insert(internal, value.clone());
    }
    for (id, module) in modules.iter().enumerate().skip(1) {
        for (info, _) in &module.ast.params {
            if module.is_exported(&Export {
                name: info.name.clone(),
                public: info.public,
            }) {
                param_display_names.insert(mangle(id, &info.name), info.name.clone());
            }
        }
    }

    // Merge: dependencies first (reverse DFS), entry last. Sources
    // concatenate verbatim so diagnostic snippets stay truthful;
    // spans shift by each module's offset.
    // Topological order: dependencies before dependents, entry
    // last (postorder DFS over the import graph).
    let mut order: Vec<usize> = Vec::new();
    fn visit(modules: &[Module], id: usize, seen: &mut HashSet<usize>, order: &mut Vec<usize>) {
        if !seen.insert(id) {
            return;
        }
        for resolved in &modules[id].imports {
            if let ResolvedImport::File(target) = resolved {
                visit(modules, *target, seen, order);
            }
        }
        order.push(id);
    }
    visit(&modules, 0, &mut HashSet::new(), &mut order);
    let mut merged = ProgramAst::default();
    let mut merged_source = String::new();
    let mut segments: Vec<(PathBuf, usize, usize)> = Vec::new();
    let mut offsets: HashMap<usize, usize> = HashMap::new();
    for id in &order {
        offsets.insert(*id, merged_source.len());
        let first_line = merged_source.matches('\n').count() + 1;
        let line_count = modules[*id].source.matches('\n').count() + 1;
        segments.push((modules[*id].path.clone(), first_line, line_count));
        merged_source.push_str(&modules[*id].source);
        if !merged_source.ends_with('\n') {
            merged_source.push('\n');
        }
    }

    for id in &order {
        let module = &modules[*id];
        let offset = offsets[id];
        let rewriter = Rewriter {
            modules: &modules,
            scopes: &scopes,
            module_id: *id,
        };
        let mut ast = (*module.ast).clone();
        for def in &mut ast.structs {
            for (_, ty) in &mut def.fields {
                *ty = rewriter.type_name(def.span, ty)?;
            }
            if *id != 0 {
                def.name = mangle(*id, &def.name);
            }
        }
        merged.structs.extend(ast.structs);
        for function in &mut ast.functions {
            for (_, ty) in &mut function.params {
                *ty = rewriter.type_name(Span::default(), ty)?;
            }
            function.return_type = rewriter.type_name(Span::default(), &function.return_type)?;
            let bound: HashSet<String> = function
                .params
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            rewriter.stmts(&mut function.body, &bound)?;
            adjust_stmts(&mut function.body, offset);
            if *id != 0 {
                function.name = mangle(*id, &function.name);
            }
        }
        for (name, expr, _, annotation) in &mut ast.consts {
            if let Some(annotation) = annotation {
                *annotation = rewriter.type_name(Span::default(), annotation)?;
            }
            rewriter.expr(expr, &HashSet::new())?;
            adjust_expr(expr, offset);
            if *id != 0 {
                *name = mangle(*id, name);
            }
        }
        for (info, default) in &mut ast.params {
            rewriter.expr(default, &HashSet::new())?;
            adjust_expr(default, offset);
            if *id != 0 {
                info.name = mangle(*id, &info.name);
            }
        }
        merged.functions.extend(ast.functions);
        merged.consts.extend(ast.consts);
        merged.params.extend(ast.params);
        // Materials from every module; scene only from the entry.
        if let Some(scene3d) = &mut ast.scene.scene3d {
            for material in &mut scene3d.materials {
                rewriter.stmts(&mut material.texture_stmts, &HashSet::new())?;
                adjust_stmts(&mut material.texture_stmts, offset);
                if *id != 0 {
                    material.name = mangle(*id, &material.name);
                }
            }
            let target = merged.scene.scene3d.get_or_insert_with(Default::default);
            target.materials.append(&mut scene3d.materials);
        }
        if *id == 0 {
            let mut scene = ast.scene;
            // Entry scene keeps its own 3D settings; materials
            // merged above (entry materials included) win.
            let merged_materials = merged
                .scene
                .scene3d
                .take()
                .map(|scene3d| scene3d.materials)
                .unwrap_or_default();
            if !merged_materials.is_empty() || scene.scene3d.is_some() {
                let target = scene.scene3d.get_or_insert_with(Default::default);
                target.materials = merged_materials;
                // Rewrite material references in objects.
                for object in &mut target.objects {
                    if let Some((alias, member)) = object.material.split_once('.') {
                        let (alias, member) = (alias.to_string(), member.to_string());
                        if let Some(replacement) =
                            rewriter.qualified(Span::default(), &alias, &member)?
                        {
                            object.material = replacement;
                        }
                    } else if let Some(replacement) = scopes[0].unqualified.get(&object.material) {
                        object.material = replacement.clone();
                    }
                }
            }
            for layer in &mut scene.layers {
                rewriter.stmts(&mut layer.statements, &HashSet::new())?;
                adjust_stmts(&mut layer.statements, offset);
            }
            for field in &mut scene.fields {
                rewriter.stmts(&mut field.statements, &HashSet::new())?;
                adjust_stmts(&mut field.statements, offset);
            }
            merged.scene = scene;
        }
    }

    let mut program = crate::script::compile_ast(&merged_source, &merged, &translated_overrides)
        .map_err(|error| anyhow::anyhow!("{}", remap_diagnostic(&error.to_string(), &segments)))?;
    // Host-mediated texture assets, relative to the entry file.
    let base_dir = entry.parent().unwrap_or_else(|| std::path::Path::new("."));
    crate::script::load_texture_assets(&mut program, base_dir)?;
    // Restore display names for exported imported params; hide
    // private imported params from reflection.
    program.params.retain(|info| {
        !info.name.starts_with("__pfmod") || param_display_names.contains_key(&info.name)
    });
    for info in &mut program.params {
        if let Some(display) = param_display_names.get(&info.name) {
            info.name = display.clone();
        }
    }

    // Incremental invalidation: changed modules + dependents.
    let mut recompiled: Vec<String> = Vec::new();
    if let Some(cache) = loader.cache.as_deref_mut() {
        let changed: HashSet<PathBuf> = loader
            .hashes
            .iter()
            .filter(|(path, hash)| cache.last_hashes.get(*path) != Some(*hash))
            .map(|(path, _)| path.clone())
            .collect();
        // Reverse dependency closure.
        let mut affected: HashSet<usize> = HashSet::new();
        for (id, module) in modules.iter().enumerate() {
            if changed.contains(&module.path) {
                affected.insert(id);
            }
        }
        loop {
            let mut grew = false;
            for (id, module) in modules.iter().enumerate() {
                if affected.contains(&id) {
                    continue;
                }
                let depends_on_affected = module.imports.iter().any(|resolved| {
                    matches!(resolved, ResolvedImport::File(target) if affected.contains(target))
                });
                if depends_on_affected {
                    affected.insert(id);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        recompiled = affected
            .iter()
            .map(|id| modules[*id].path.display().to_string())
            .collect();
        recompiled.sort();
        cache.last_hashes = loader.hashes.clone();
    }

    if let Some(cache) = loader.cache.as_deref_mut() {
        cache.insert_program(program_key, program.clone());
    }
    let stats = ModuleRunStats {
        modules: modules
            .iter()
            .map(|module| module.path.display().to_string())
            .collect(),
        cache_hits: loader.hits,
        cache_misses: loader.misses,
        recompiled,
    };
    Ok((program, stats))
}

/// Flatten a module graph to one source text (legacy loader for
/// bench/tooling): imports stripped, declarations concatenated in
/// dependency order. Qualified/alias references do not survive
/// flattening; use [`compile_file`] for real compilation.
pub fn flatten_source(entry: &Path) -> Result<String> {
    fn load(
        path: &Path,
        seen: &mut HashSet<PathBuf>,
        depth: usize,
        out: &mut String,
    ) -> Result<()> {
        if depth > MAX_IMPORT_DEPTH {
            bail!("error[E1001]: import depth exceeds {MAX_IMPORT_DEPTH}");
        }
        let canonical = path.canonicalize()?;
        if !seen.insert(canonical) {
            bail!("error[E1001]: cyclic import of {}", path.display());
        }
        let source = std::fs::read_to_string(path)?;
        let ast = crate::script::parse_module(&source)?;
        for import in &ast.imports {
            if let ImportPath::File(relative) = &import.path {
                let target = path.parent().unwrap_or(Path::new(".")).join(relative);
                load(&target, seen, depth + 1, out)?;
            }
        }
        for line in source.lines() {
            if line.trim_start().starts_with("import ") {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        Ok(())
    }
    let mut out = String::new();
    load(entry, &mut HashSet::new(), 0, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, contents) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        dir
    }

    fn compile(dir: &Path, entry: &str) -> Result<Program> {
        compile_file(&dir.join(entry), &HashMap::new(), None)
    }

    const SCENE: &str = r#"
scene "M" {
    resolution 64 x 36;
    layer main {
        color = mix(#000000, #FFFFFF, VALUE);
    }
}
"#;

    #[test]
    fn nested_alias_and_unqualified_imports() {
        let dir = project(&[
            (
                "lib/base.pf",
                "pub const GAIN = 0.5;\npub fn base(p: vec2) -> float { return fbm(p) * GAIN; }\nfn secret() -> float { return 1.0; }\n",
            ),
            (
                "lib/mid.pf",
                "import \"base.pf\" as base;\npub fn mid(p: vec2) -> float { return base.base(p) + base.GAIN; }\n",
            ),
            (
                "main.pf",
                &format!(
                    "import \"lib/mid.pf\" as mid;\nimport math.noise as noise;\n{}",
                    SCENE.replace("VALUE", "mid.mid(uv) + noise.fbm(uv)")
                ),
            ),
        ]);
        let program = compile(dir.path(), "main.pf").unwrap();
        let fb = crate::script::render(&program);
        assert!(fb.pixels.iter().any(|pixel| pixel.r > 0.01));
    }

    #[test]
    fn bare_stdlib_namespaces_need_no_import() {
        // V3 P1 slice 5: qualified stdlib access in a file-based
        // compile resolves without any import; unknown members
        // are E0302 with the member list.
        let dir = project(&[(
            "main.pf",
            &SCENE.replace(
                "VALUE",
                "noise.fbm(uv) + math.sin(uv.x) + math.noise.fbm(uv)",
            ),
        )]);
        assert!(compile(dir.path(), "main.pf").is_ok());
        let dir = project(&[("main.pf", &SCENE.replace("VALUE", "noise.fbmm(uv)"))]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("E0302"), "{error}");
        assert!(error.contains("unknown member 'fbmm'"), "{error}");
        assert!(error.contains("main.pf"), "{error}");
    }

    #[test]
    fn legacy_module_without_pub_exports_everything() {
        let dir = project(&[
            (
                "helpers.pf",
                "fn glow_band(p: vec2) -> float { return fbm(p); }\n",
            ),
            (
                "main.pf",
                &format!(
                    "import \"helpers.pf\";\n{}",
                    SCENE.replace("VALUE", "glow_band(uv)")
                ),
            ),
        ]);
        assert!(compile(dir.path(), "main.pf").is_ok());
    }

    #[test]
    fn private_access_is_an_error_with_location() {
        let dir = project(&[
            (
                "lib.pf",
                "pub fn shown(p: vec2) -> float { return fbm(p); }\nfn hidden(p: vec2) -> float { return fbm(p); }\n",
            ),
            (
                "main.pf",
                &format!(
                    "import \"lib.pf\" as lib;\n{}",
                    SCENE.replace("VALUE", "lib.hidden(uv)")
                ),
            ),
        ]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("E1001"), "{error}");
        assert!(error.contains("private"), "{error}");
        assert!(error.contains("main.pf"), "{error}");
    }

    #[test]
    fn cycles_missing_and_duplicates_are_diagnosed() {
        let dir = project(&[
            (
                "a.pf",
                "import \"b.pf\";\npub fn a() -> float { return 1.0; }\n",
            ),
            (
                "b.pf",
                "import \"a.pf\";\npub fn b() -> float { return 1.0; }\n",
            ),
            (
                "main.pf",
                &format!("import \"a.pf\";\n{}", SCENE.replace("VALUE", "a()")),
            ),
        ]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("cyclic import"), "{error}");

        let dir = project(&[(
            "main.pf",
            &format!(
                "import \"nope/missing.pf\";\n{}",
                SCENE.replace("VALUE", "0.5")
            ),
        )]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("cannot find module"), "{error}");
        assert!(error.contains("main.pf:1"), "{error}");

        let dir = project(&[
            ("x.pf", "pub fn same() -> float { return 1.0; }\n"),
            ("y.pf", "pub fn same() -> float { return 2.0; }\n"),
            (
                "main.pf",
                &format!(
                    "import \"x.pf\";\nimport \"y.pf\";\n{}",
                    SCENE.replace("VALUE", "same()")
                ),
            ),
        ]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("ambiguous import"), "{error}");

        let dir = project(&[
            (
                "dup.pf",
                "pub fn same() -> float { return 1.0; }\npub const same = 2.0;\n",
            ),
            (
                "main.pf",
                &format!("import \"dup.pf\";\n{}", SCENE.replace("VALUE", "same()")),
            ),
        ]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("duplicate export"), "{error}");
    }

    #[test]
    fn imported_diagnostic_names_original_file_and_line() {
        let dir = project(&[
            (
                "lib.pf",
                "// helpers\npub fn broken(p: vec2) -> float {\n    return nosuchfn(p);\n}\n",
            ),
            (
                "main.pf",
                &format!(
                    "import \"lib.pf\";\n{}",
                    SCENE.replace("VALUE", "broken(uv)")
                ),
            ),
        ]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("lib.pf:3"), "{error}");
    }

    #[test]
    fn cache_hit_is_byte_identical_and_invalidates_dependents() {
        let dir = project(&[
            (
                "leaf.pf",
                "pub fn leaf(p: vec2) -> float { return fbm(p); }\n",
            ),
            (
                "mid.pf",
                "import \"leaf.pf\";\npub fn mid(p: vec2) -> float { return leaf(p); }\n",
            ),
            (
                "other.pf",
                "pub fn other(p: vec2) -> float { return noise(p); }\n",
            ),
            (
                "main.pf",
                &format!(
                    "import \"mid.pf\";\nimport \"other.pf\";\n{}",
                    SCENE.replace("VALUE", "mid(uv) + other(uv)")
                ),
            ),
        ]);
        let entry = dir.path().join("main.pf");
        let mut cache = ModuleCache::default();
        let (cold, cold_stats) =
            compile_file_with_stats(&entry, &HashMap::new(), Some(&mut cache)).unwrap();
        assert_eq!(cold_stats.cache_misses.len(), 4);
        let (warm, warm_stats) =
            compile_file_with_stats(&entry, &HashMap::new(), Some(&mut cache)).unwrap();
        assert_eq!(warm_stats.cache_hits.len(), 4);
        assert!(warm_stats.recompiled.is_empty(), "{warm_stats:?}");
        assert_eq!(
            crate::script::encode(&cold),
            crate::script::encode(&warm),
            "cache hit must be byte-identical"
        );
        assert_eq!(
            crate::script::framebuffer_hash(&crate::script::render(&cold)),
            crate::script::framebuffer_hash(&crate::script::render(&warm))
        );
        // Leaf change: leaf + dependents (mid, main) recompile;
        // unrelated `other` stays cached.
        std::fs::write(
            dir.path().join("leaf.pf"),
            "pub fn leaf(p: vec2) -> float { return fbm(p * 2.0); }\n",
        )
        .unwrap();
        let (_, stats) =
            compile_file_with_stats(&entry, &HashMap::new(), Some(&mut cache)).unwrap();
        let recompiled = stats.recompiled.join(" ");
        assert!(recompiled.contains("leaf.pf"), "{recompiled}");
        assert!(recompiled.contains("mid.pf"), "{recompiled}");
        assert!(recompiled.contains("main.pf"), "{recompiled}");
        assert!(!recompiled.contains("other.pf"), "{recompiled}");
        assert_eq!(stats.cache_misses.len(), 1, "only the leaf re-parses");
        // Bounded + clearable.
        let mut small = ModuleCache::new(2, 1024);
        compile_file_with_stats(&entry, &HashMap::new(), Some(&mut small)).unwrap();
        assert!(small.stats().entries <= 2);
        assert!(small.stats().evictions > 0);
        small.clear();
        assert_eq!(small.stats().entries, 0);
    }

    #[test]
    fn reexport_and_param_override_through_import() {
        let dir = project(&[
            (
                "lib.pf",
                "pub param gain: float = 0.5 range(0.0, 1.0);\npub fn scaled(p: vec2) -> float { return fbm(p) * gain; }\n",
            ),
            ("mid.pf", "pub import \"lib.pf\";\n"),
            (
                "main.pf",
                &format!(
                    "import \"mid.pf\";\n{}",
                    SCENE.replace("VALUE", "scaled(uv)")
                ),
            ),
        ]);
        let entry = dir.path().join("main.pf");
        let program = compile_file(&entry, &HashMap::new(), None).unwrap();
        assert!(program.params.iter().any(|param| param.name == "gain"));
        let overrides = HashMap::from([("gain".to_string(), "0.25".to_string())]);
        assert!(compile_file(&entry, &overrides, None).is_ok());
        let bad = HashMap::from([("gain".to_string(), "2.0".to_string())]);
        assert!(compile_file(&entry, &bad, None).is_err());
    }

    #[test]
    fn structs_cross_module_boundaries() {
        let dir = project(&[
            (
                "geom.pf",
                "pub struct Transform2D { position: vec2, rotation: float }\n\
                 pub fn identity() -> Transform2D { \
                   return Transform2D { position: vec2(0.0, 0.0), rotation: 0.0 }; }\n",
            ),
            (
                "main.pf",
                "import \"geom.pf\" as geom;\n\
                 scene \"t\" { resolution 8 x 8; layer m { \
                   var t: geom.Transform2D = geom.identity(); \
                   t.rotation = 0.5; \
                   let pts: [vec2; 2] = [t.position, vec2(1.0, 1.0)]; \
                   color = rgb(t.rotation, pts[1].x, pts.len * 0.25); } }\n",
            ),
        ]);
        assert!(compile(dir.path(), "main.pf").is_ok());
        // Private struct access is an error.
        let dir = project(&[
            (
                "geom.pf",
                "pub fn one() -> float { return 1.0; }\n\
                 struct Hidden { x: float }\n",
            ),
            (
                "main.pf",
                "import \"geom.pf\" as geom;\n\
                 scene \"t\" { layer m { let t = geom.Hidden { x: 1.0 }; color = #FF0000; } }\n",
            ),
        ]);
        let error = compile(dir.path(), "main.pf").unwrap_err().to_string();
        assert!(error.contains("private"), "{error}");
    }
}
