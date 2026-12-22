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
];
const VECTOR: &[&str] = &[
    "vec2",
    "vec3",
    "length",
    "dot",
    "distance",
    "normalize",
    "rotate",
];
const COLOR: &[&str] = &["rgb", "hsv", "luminance", "gradient", "palette"];
const NOISE: &[&str] = &["noise", "fbm", "worley", "ridged", "curl", "domain_warp"];
const SDF: &[&str] = &[
    "sd_circle",
    "sd_box",
    "sd_ring",
    "sd_segment",
    "sdf_union",
    "sdf_smooth_union",
    "sdf_intersection",
    "sdf_difference",
];
const GEOMETRY: &[&str] = &["rotate", "glow", "domain_warp"];
const SAMPLING: &[&str] = &["random", "sample_field"];
/// Easing/timing helpers; deterministic time/frame inputs are a
/// later V3 slice, the namespace is reserved and documented now.
const ANIMATION: &[&str] = &["step", "smoothstep", "mix", "lerp"];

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
        stdlib_namespace_members(namespace)
            .is_some_and(|members| members.contains(&name))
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
}
