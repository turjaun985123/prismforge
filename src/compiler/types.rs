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
    "struct",
    "palette",
    "let",
    "var",
    "if",
    "else",
    "for",
    "in",
    "return",
    "match",
    "while",
    "budget",
    "break",
    "continue",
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
    "animation",
    "export_sequence",
    "camera",
    "environment",
    "texture",
    "render_target",
    "pass",
    "pass_template",
    "depends",
    "mask",
    "procedural",
    "path",
    "color_space",
    "filter",
    "wrap",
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
    "vec4",
    "color",
    "mat3",
    "mat4",
];

pub const TYPE_NAMES: &[&str] = &[
    "float", "int", "bool", "vec2", "vec3", "vec4", "color", "mat3", "mat4",
];

/// Builtin variables available inside layers and functions.
pub const BUILTIN_VARIABLES: &[(&str, &str)] = &[
    ("uv", "vec2 — 0..1, origin top-left"),
    ("centered_uv", "vec2 — aspect-correct, origin center, +y up"),
    ("seed", "float — scene seed"),
    ("time", "float — animation time in seconds (frame / fps)"),
    ("frame", "int — animation frame index"),
    ("fps", "float — animation frames per second"),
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

// ---------------------------------------------------------------------------
// Standard library namespaces (V3 P1): every builtin belongs to a
// documented namespace. Flat names keep working; qualified access
// (`noise.fbm(...)`) and namespace imports
// (`import math.noise as noise;`) resolve through this table.
// ---------------------------------------------------------------------------

pub const STDLIB_NAMESPACES: &[&str] = &[
    "math",
    "vector",
    "color",
    "noise",
    "sdf",
    "geometry",
    "sampling",
    "animation",
];

const MATH: &[&str] = &[
    "sin",
    "cos",
    "tan",
    "atan2",
    "abs",
    "exp",
    "log",
    "sqrt",
    "pow",
    "min",
    "max",
    "clamp",
    "saturate",
    "fract",
    "floor",
    "ceil",
    "round",
    "sign",
    "step",
    "smoothstep",
    "mix",
    "lerp",
    "remap",
    "float",
    "int",
    "trunc",
];
const VECTOR: &[&str] = &[
    "vec2",
    "vec3",
    "vec4",
    "length",
    "dot",
    "distance",
    "normalize",
    "rotate",
    "mat3",
    "mat4",
    "mat3_translate",
    "mat3_rotate",
    "mat3_scale",
    "mat4_translate",
    "mat4_rotate_x",
    "mat4_rotate_y",
    "mat4_rotate_z",
    "mat4_scale",
    "transpose",
    "cross",
];
const COLOR: &[&str] = &["rgb", "hsv", "luminance", "gradient", "palette"];
const NOISE: &[&str] = &[
    "noise",
    "fbm",
    "worley",
    "ridged",
    "curl",
    "domain_warp",
    "hash2",
    "voronoi",
];
const SDF: &[&str] = &[
    "sd_circle",
    "sd_box",
    "sd_ring",
    "sd_segment",
    "sdf_union",
    "sdf_smooth_union",
    "sdf_intersection",
    "sdf_difference",
    "sd_bezier",
    "sd_triangle",
    "sd_rounded_box",
];
const GEOMETRY: &[&str] = &[
    "rotate",
    "glow",
    "domain_warp",
    "sd_bezier",
    "bezier_point",
    "stroke",
    "fill",
    "linear_gradient",
    "radial_gradient",
    "repeat_uv",
    "repeat_id",
    "sd_triangle",
    "sd_rounded_box",
];
const SAMPLING: &[&str] = &["random", "sample_field", "field_sample"];
/// Easing/timing helpers for deterministic animation
/// (time/frame/fps inputs, V3 P2 slice 6).
const ANIMATION: &[&str] = &[
    "ease_in",
    "ease_out",
    "ease_in_out",
    "ease_out_back",
    "keyframe",
    "pulse",
    "loop_time",
    "pingpong",
    "step",
    "smoothstep",
    "mix",
    "lerp",
];

pub fn stdlib_namespace_members(namespace: &str) -> Option<&'static [&'static str]> {
    Some(match namespace {
        "math" => MATH,
        "vector" => VECTOR,
        "color" => COLOR,
        "noise" => NOISE,
        "sdf" => SDF,
        "geometry" => GEOMETRY,
        "sampling" => SAMPLING,
        "animation" => ANIMATION,
        _ => return None,
    })
}

/// Primary namespace of a builtin (first table containing it).
pub fn builtin_namespace(name: &str) -> Option<&'static str> {
    STDLIB_NAMESPACES.iter().copied().find(|namespace| {
        stdlib_namespace_members(namespace).is_some_and(|members| members.contains(&name))
    })
}

/// Resolve a dotted import path to a stdlib namespace:
/// `noise`, `math.noise` and `sdf` are stdlib modules.
pub fn stdlib_module_namespace(segments: &[String]) -> Option<&'static str> {
    let last = segments.last()?;
    let namespace = STDLIB_NAMESPACES
        .iter()
        .copied()
        .find(|candidate| candidate == last)?;
    if segments[..segments.len() - 1]
        .iter()
        .all(|segment| STDLIB_NAMESPACES.contains(&segment.as_str()))
    {
        Some(namespace)
    } else {
        None
    }
}

/// Resolve a namespace-qualified builtin call name to its flat
/// builtin name: `noise.fbm` -> `fbm`, `math.noise.fbm` -> `fbm`.
/// Returns `None` for flat names (no dot). Unknown namespaces and
/// unknown members are diagnostics (E0302 at the call site) whose
/// messages name the valid namespaces/members; the first quoted
/// name is the bad one, so LSP quick fixes can suggest a typo fix.
/// Qualified access needs no import; `import math.noise as noise;`
/// remains available and means the same thing.
pub fn resolve_qualified_builtin(name: &str) -> Option<Result<&'static str, String>> {
    if !name.contains('.') {
        return None;
    }
    let parts: Vec<&str> = name.split('.').collect();
    let (namespace, member) = match parts.as_slice() {
        [namespace, member] => match STDLIB_NAMESPACES.iter().copied().find(|ns| ns == namespace) {
            Some(namespace) => (namespace, *member),
            None => {
                return Some(Err(format!(
                    "unknown stdlib namespace '{namespace}' in '{name}' \
                         (namespaces: {})",
                    STDLIB_NAMESPACES.join(", ")
                )));
            }
        },
        [first, second, member] => {
            let segments = vec![first.to_string(), second.to_string()];
            match stdlib_module_namespace(&segments) {
                Some(namespace) => (namespace, *member),
                None => {
                    return Some(Err(format!(
                        "unknown stdlib namespace '{first}.{second}' in '{name}' \
                         (namespaces: {})",
                        STDLIB_NAMESPACES.join(", ")
                    )));
                }
            }
        }
        _ => {
            return Some(Err(format!(
                "unknown stdlib namespace in '{name}' (use namespace.member, \
                 e.g. noise.fbm; namespaces: {})",
                STDLIB_NAMESPACES.join(", ")
            )));
        }
    };
    let members = stdlib_namespace_members(namespace).unwrap_or(&[]);
    Some(
        match members
            .iter()
            .copied()
            .find(|candidate| *candidate == member)
        {
            Some(flat) => Ok(flat),
            None => Err(format!(
                "unknown member '{member}' in stdlib namespace '{namespace}' \
             (members: {})",
                members.join(", ")
            )),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_has_a_namespace() {
        for (name, _, _) in builtin_signatures() {
            assert!(
                builtin_namespace(name).is_some(),
                "builtin {name} has no stdlib namespace"
            );
        }
        for namespace in STDLIB_NAMESPACES {
            let members = stdlib_namespace_members(namespace).unwrap();
            assert!(!members.is_empty(), "namespace {namespace} is empty");
            for member in members {
                assert!(
                    builtin_lookup(member).is_some(),
                    "{namespace}.{member} is not a builtin"
                );
            }
        }
    }

    #[test]
    fn stdlib_module_paths_resolve() {
        let dotted = |parts: &[&str]| {
            stdlib_module_namespace(
                &parts
                    .iter()
                    .map(|part| part.to_string())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(dotted(&["noise"]), Some("noise"));
        assert_eq!(dotted(&["math", "noise"]), Some("noise"));
        assert_eq!(dotted(&["lib", "helpers"]), None);
        assert_eq!(dotted(&["math", "helpers"]), None);
    }

    #[test]
    fn qualified_builtin_resolution() {
        assert_eq!(resolve_qualified_builtin("fbm"), None);
        assert_eq!(resolve_qualified_builtin("noise.fbm"), Some(Ok("fbm")));
        assert_eq!(resolve_qualified_builtin("math.sin"), Some(Ok("sin")));
        assert_eq!(resolve_qualified_builtin("color.hsv"), Some(Ok("hsv")));
        assert_eq!(
            resolve_qualified_builtin("sdf.sd_circle"),
            Some(Ok("sd_circle"))
        );
        assert_eq!(resolve_qualified_builtin("math.noise.fbm"), Some(Ok("fbm")));
        // Every builtin resolves through its primary namespace.
        for (name, _, _) in builtin_signatures() {
            let namespace = builtin_namespace(name).unwrap();
            let qualified = format!("{namespace}.{name}");
            assert_eq!(
                resolve_qualified_builtin(&qualified),
                Some(Ok(name)),
                "{qualified}"
            );
        }
        let unknown_ns = resolve_qualified_builtin("noize.fbm").unwrap().unwrap_err();
        assert!(
            unknown_ns.contains("unknown stdlib namespace 'noize'"),
            "{unknown_ns}"
        );
        assert!(unknown_ns.contains("noise"), "{unknown_ns}");
        let unknown_member = resolve_qualified_builtin("noise.fbmm")
            .unwrap()
            .unwrap_err();
        assert!(
            unknown_member.contains("unknown member 'fbmm'"),
            "{unknown_member}"
        );
        assert!(unknown_member.contains("fbm"), "{unknown_member}");
        // A real builtin in the wrong namespace is still unknown.
        assert!(resolve_qualified_builtin("math.fbm").unwrap().is_err());
        assert!(resolve_qualified_builtin("a.b.c.d").unwrap().is_err());
    }
}
