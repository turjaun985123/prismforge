//! Linear-RGB color, sRGB conversion, gradients and the palette library.
//!
//! Rendering and lighting happen in linear RGB; conversion to sRGB happens
//! once, at export, with ordered dithering to avoid banding.

use crate::noise::{clamp01, lerp, smoothstep};
use anyhow::{Result, bail};
use serde::Serialize;
use std::ops::{Add, Mul};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LinearRgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl LinearRgb {
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0);

    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    pub fn from_hex(hex: &str) -> Result<Self> {
        let h = hex.trim().trim_start_matches('#');
        if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("invalid hex color '{hex}' (expected #RRGGBB)");
        }
        let v = u32::from_str_radix(h, 16)?;
        let srgb = [
            ((v >> 16) & 0xFF) as f32 / 255.0,
            ((v >> 8) & 0xFF) as f32 / 255.0,
            (v & 0xFF) as f32 / 255.0,
        ];
        Ok(Self::new(
            srgb_to_linear(srgb[0]),
            srgb_to_linear(srgb[1]),
            srgb_to_linear(srgb[2]),
        ))
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self::new(
            lerp(self.r, other.r, t),
            lerp(self.g, other.g, t),
            lerp(self.b, other.b, t),
        )
    }

    pub fn luminance(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }

    /// Replace NaN/inf with black and clamp negatives; HDR highlights pass.
    pub fn sanitized(self) -> Self {
        let fix = |x: f32| if x.is_finite() { x.max(0.0) } else { 0.0 };
        Self::new(fix(self.r), fix(self.g), fix(self.b))
    }

    pub fn to_srgb_u8(self, dither: f32) -> [u8; 3] {
        let conv = |x: f32| {
            let s = linear_to_srgb(x.max(0.0));
            ((s * 255.0) + dither).round().clamp(0.0, 255.0) as u8
        };
        [conv(self.r), conv(self.g), conv(self.b)]
    }
}

impl Add for LinearRgb {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.r + rhs.r, self.g + rhs.g, self.b + rhs.b)
    }
}

impl Mul<f32> for LinearRgb {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self::new(self.r * s, self.g * s, self.b * s)
    }
}

pub fn srgb_to_linear(x: f32) -> f32 {
    let x = clamp01(x);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(x: f32) -> f32 {
    let x = x.max(0.0);
    if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Sample a multi-stop gradient with smooth (non-muddy) interpolation.
pub fn sample_gradient(stops: &[LinearRgb], t: f32) -> LinearRgb {
    if stops.is_empty() {
        return LinearRgb::BLACK;
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let scaled = clamp01(t) * (stops.len() - 1) as f32;
    let i = (scaled.floor() as usize).min(stops.len() - 2);
    let f = smoothstep(0.0, 1.0, scaled - i as f32);
    stops[i].lerp(stops[i + 1], f)
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub hex: &'static [&'static str],
}

impl Palette {
    pub fn gradient(&self) -> Vec<LinearRgb> {
        self.hex
            .iter()
            .map(|h| LinearRgb::from_hex(h).unwrap_or(LinearRgb::BLACK))
            .collect()
    }
}

macro_rules! palette {
    ($id:expr, $name:expr, $($hex:expr),+) => {
        Palette { id: $id, name: $name, hex: &[$($hex),+] }
    };
}

/// The professional palette library (50 schemes).
#[rustfmt::skip]
pub static PALETTES: &[Palette] = &[
    palette!("obsidian-gold", "Obsidian Gold", "#050505", "#171717", "#503A16", "#B88A36", "#EDCC78", "#FFF1C6"),
    palette!("emerald-luxury", "Emerald Luxury", "#001713", "#003D33", "#00785F", "#10B794", "#8DE4C0", "#ECFFF7"),
    palette!("royal-amethyst", "Royal Amethyst", "#100622", "#33105A", "#6928A8", "#A768DC", "#EDCFFF"),
    palette!("midnight-ocean", "Midnight Ocean", "#020B18", "#052C49", "#096481", "#12A6B4", "#8EE4DC"),
    palette!("cyberpunk-neon", "Cyberpunk Neon", "#050018", "#25005B", "#8107C4", "#FF24C7", "#00EFFF"),
    palette!("champagne-beige", "Champagne Beige", "#5E4332", "#AF8966", "#DBC19D", "#F5E2C7", "#FFF8ED"),
    palette!("rose-gold", "Rose Gold", "#472027", "#91535D", "#CB8C90", "#ECB8B0", "#FFE3D7"),
    palette!("volcanic-magma", "Volcanic Magma", "#080302", "#380904", "#AD2208", "#FA5B0E", "#FFD35A"),
    palette!("arctic-crystal", "Arctic Crystal", "#08203B", "#1D527C", "#569DC6", "#B8E3F6", "#F9FFFF"),
    palette!("cosmic-violet", "Cosmic Violet", "#040417", "#230B52", "#661AAB", "#BD55EC", "#F2CBFF"),
    palette!("terracotta-earth", "Terracotta Earth", "#2B140D", "#6E2F1B", "#B45A32", "#D98E5F", "#F2D5B8"),
    palette!("sage-ivory", "Sage and Ivory", "#232B23", "#4A5D4A", "#8FA58B", "#C9D4BE", "#F6F3E7"),
    palette!("graphite-silver", "Graphite Silver", "#0B0C0E", "#23262B", "#565D66", "#A7B0BA", "#EEF2F5"),
    palette!("sapphire-gold", "Sapphire Gold", "#030B24", "#0A2A6B", "#1450B4", "#C9962E", "#FFE9A8"),
    palette!("lavender-dream", "Lavender Dream", "#241433", "#5B3A8E", "#9B7ED9", "#CDBBF2", "#F7F0FF"),
    palette!("tropical-paradise", "Tropical Paradise", "#023B3B", "#007A78", "#00B4A2", "#7FE0C3", "#FFF3B0"),
    palette!("aurora-borealis", "Aurora Borealis", "#010A14", "#063B3A", "#0FA47A", "#5CF2B8", "#C9B8FF"),
    palette!("sunset-coral", "Sunset Coral", "#1D1033", "#5C2150", "#B83A5E", "#F2764A", "#FFC46B", "#FFF0C9"),
    palette!("warm-sandstone", "Warm Sandstone", "#3A2417", "#7A4E2D", "#B98A5A", "#E0C39A", "#FAF0DC"),
    palette!("pearl-white", "Pearl White", "#8B93A1", "#C3CAD4", "#E4E9EF", "#F7F9FB", "#FFFFFF"),
    palette!("copper-bronze", "Copper Bronze", "#1F0F08", "#5A2D16", "#A55A2A", "#D98E4A", "#F6D7A8"),
    palette!("forest-mist", "Forest Mist", "#0A1A12", "#1E3D2A", "#3E6B4F", "#8FB996", "#E3EFE2"),
    palette!("electric-cyan", "Electric Cyan", "#000A1A", "#003B5C", "#0077B6", "#00C2FF", "#BFF3FF"),
    palette!("dark-burgundy", "Dark Burgundy", "#14030A", "#3D0A1E", "#701233", "#A6264F", "#E8B4C4"),
    palette!("pastel-rainbow", "Pastel Rainbow", "#8EC9E8", "#A8E6CF", "#FDFD96", "#FFD3B6", "#FFAAA5", "#D5AAFF"),
    palette!("midnight-navy", "Midnight Navy", "#02061A", "#0A1B3D", "#173A73", "#3D6FB4", "#B9D2F2"),
    palette!("mint-cream", "Mint Cream", "#17352B", "#2E7D64", "#7FC8A9", "#CDEEDD", "#F7FFF9"),
    palette!("ocean-turquoise", "Ocean Turquoise", "#012A36", "#065A73", "#0E9BB5", "#4FD8D2", "#D8FFF6"),
    palette!("deep-space-blue", "Deep Space Blue", "#01030F", "#071233", "#122A6B", "#2E5AAC", "#A9C6FF"),
    palette!("monochrome-minimalist", "Monochrome Minimalist", "#000000", "#2B2B2B", "#6E6E6E", "#BDBDBD", "#FFFFFF"),
    palette!("japanese-indigo", "Japanese Indigo", "#0B1026", "#1B2A52", "#2E4A7A", "#6E8FB8", "#E8E4D8"),
    palette!("desert-sunset", "Desert Sunset", "#2A120B", "#7A2E1D", "#C65D2E", "#ED9B4A", "#F9DFB2"),
    palette!("olive-green", "Olive Green", "#141A0A", "#33401C", "#5C7038", "#9AA86B", "#ECEFD8"),
    palette!("frozen-lake", "Frozen Lake", "#0A2438", "#1D4E6B", "#4E8FB0", "#A9D6E8", "#F2FBFF"),
    palette!("orchid-bloom", "Orchid Bloom", "#2A0A2E", "#6B1E6E", "#B84FA8", "#F0A6D8", "#FFF0F8"),
    palette!("industrial-steel", "Industrial Steel", "#101216", "#2A2E35", "#4E565F", "#8B95A1", "#DDE3E8"),
    palette!("neon-tangerine", "Neon Tangerine", "#1A0500", "#5C1400", "#C23A00", "#FF7A1A", "#FFD23F"),
    palette!("pink-champagne", "Pink Champagne", "#4A2430", "#96566B", "#D99AAB", "#F5CBD3", "#FFF5F2"),
    palette!("black-ivory", "Black and Ivory", "#050505", "#26221C", "#6B6252", "#CFC4AC", "#FFFFF0"),
    palette!("royal-crimson", "Royal Crimson", "#120208", "#3D0714", "#7A0E2A", "#C2183F", "#F2B8C6"),
    palette!("amber-glass", "Amber Glass", "#1F0E02", "#5C3006", "#A86414", "#E8A33D", "#FFE3A3"),
    palette!("peacock-blue", "Peacock Blue", "#001A1F", "#00424D", "#007A87", "#00B4A2", "#8FE8D8"),
    palette!("mediterranean-coast", "Mediterranean Coast", "#0B2A4A", "#14608F", "#3FA7C4", "#F2E3C6", "#FFF9EC"),
    palette!("soft-peach", "Soft Peach", "#6B3A2E", "#B87355", "#EDB08C", "#FADDC4", "#FFF7EE"),
    palette!("coffee-cream", "Coffee and Cream", "#170B06", "#3B2114", "#6F4527", "#B98A5F", "#F3E5D3"),
    palette!("teal-orange", "Teal and Orange", "#02262B", "#065A66", "#0E9BB5", "#F2762E", "#FFD9A0"),
    palette!("holographic-pearl", "Holographic Pearl", "#2A2E4A", "#6E7FB8", "#B8C9F2", "#F2C9E8", "#FFFDF5"),
    palette!("golden-hour", "Golden Hour", "#24102E", "#6B2A4A", "#C65D3A", "#F2A541", "#FFE8B0"),
    palette!("cosmic-dust", "Cosmic Dust", "#07030F", "#1E1233", "#4A2E6B", "#9B7EB8", "#E8DCC9"),
    palette!("botanical-green", "Botanical Green", "#0A1F14", "#1E4D33", "#2E8B57", "#7FC88F", "#EEF7E6"),
];

pub fn find_palette(id: &str) -> Option<&'static Palette> {
    PALETTES.iter().find(|p| p.id == id)
}

/// Resolve a palette id or a custom "#111111,#222222,..." list.
pub fn resolve_palette(spec: &str) -> Result<(String, Vec<LinearRgb>)> {
    if spec.contains('#') || spec.contains(',') {
        let colors: Result<Vec<LinearRgb>> = spec
            .split(',')
            .map(|h| LinearRgb::from_hex(h.trim()))
            .collect();
        let colors = colors?;
        if colors.len() < 2 {
            bail!("custom palette needs at least two colors");
        }
        return Ok(("custom".to_string(), colors));
    }
    match find_palette(spec) {
        Some(p) => Ok((p.id.to_string(), p.gradient())),
        None => bail!("unknown palette '{spec}' (run `prismforge palettes`)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_round_trip() {
        for i in 0..=20 {
            let x = i as f32 / 20.0;
            assert!((linear_to_srgb(srgb_to_linear(x)) - x).abs() < 0.002);
        }
    }

    #[test]
    fn palette_library_is_complete_and_valid() {
        assert_eq!(PALETTES.len(), 50);
        for p in PALETTES {
            assert!(p.hex.len() >= 5, "{}", p.id);
            for h in p.hex {
                assert!(LinearRgb::from_hex(h).is_ok(), "{} {h}", p.id);
            }
        }
    }

    #[test]
    fn custom_palette_parses() {
        let (id, colors) = resolve_palette("#080808,#C89540,#FFE1A1").unwrap();
        assert_eq!(id, "custom");
        assert_eq!(colors.len(), 3);
        assert!(resolve_palette("nope").is_err());
    }
}
