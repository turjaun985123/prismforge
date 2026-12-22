//! Shared type/keyword vocabulary (V3 P1): keywords, type names,
//! builtin variables and the centralized builtin signature table
//! (owned by `script`, re-exported here) for compiler + LSP.

pub const KEYWORDS: &[&str] = &[
    "scene",
    "layer",
    "fn",
    "pub",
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
    "as",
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

pub const TYPE_NAMES: &[&str] = &["float", "int", "bool", "vec2", "vec3", "color"];

/// Builtin variables available inside layers and functions.
pub const BUILTIN_VARIABLES: &[(&str, &str)] = &[
    ("uv", "vec2 — 0..1, origin top-left"),
    ("centered_uv", "vec2 — aspect-correct, origin center, +y up"),
    ("seed", "float — scene seed"),
    ("pi", "float — π"),
    ("color", "color — assign the layer output color"),
    ("alpha", "float — assign the layer output alpha"),
    ("surface_uv", "vec2 — material texture / surface UV"),
    ("surface_pos", "vec3 — shaded surface position (3D)"),
    ("surface_normal", "vec3 — shaded surface normal (3D)"),
];

pub fn is_keyword(name: &str) -> bool {
    KEYWORDS.contains(&name)
}

pub fn is_type_name(name: &str) -> bool {
    TYPE_NAMES.contains(&name)
}

/// Centralized builtin signatures from the typechecker table:
/// (name, min_args, max_args) in bytecode-table order.
pub fn builtin_signatures() -> Vec<(&'static str, usize, usize)> {
    crate::script::builtin_signatures()
}

pub fn builtin_param_labels(name: &str) -> Vec<String> {
    crate::script::builtin_param_labels(name)
}

pub fn builtin_signature(name: &str) -> String {
    format!("{name}({})", builtin_param_labels(name).join(", "))
}

pub fn builtin_lookup(name: &str) -> Option<(&'static str, usize, usize)> {
    builtin_signatures()
        .into_iter()
        .find(|(builtin, _, _)| *builtin == name)
}
