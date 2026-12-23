//! PrismForge IDE visual identity (round 2, user-approved concept):
//! deep charcoal-navy glass panels, violet -> cyan and violet ->
//! amber gradients for primary actions and sliders, 12-16px radii,
//! uppercase micro-labels and value chips. Rune has no backdrop
//! blur or gradient borders, so glass is approximated with layered
//! translucent fills, hairline borders and soft shadows, and
//! gradient borders with a gradient-filled outer shell.

use rune::{Color, Icon, TextStyle};
use rune_kit::Kit;

/// Accent choices offered in Settings. Gold is the website primary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Violet,
    Gold,
    Cyan,
    Pink,
}

impl Accent {
    pub fn label(self) -> &'static str {
        match self {
            Accent::Violet => "Violet",
            Accent::Gold => "Gold",
            Accent::Cyan => "Cyan",
            Accent::Pink => "Pink",
        }
    }

    pub fn color(self) -> Color {
        match self {
            Accent::Violet => violet(),
            Accent::Gold => gold(),
            Accent::Cyan => cyan(),
            Accent::Pink => pink(),
        }
    }

    /// Ink that stays readable on a filled accent surface.
    pub fn ink(self) -> Color {
        match self {
            Accent::Violet => Color::WHITE,
            Accent::Gold => Color::srgb(0x1a1002),
            Accent::Cyan => Color::srgb(0x02141c),
            Accent::Pink => Color::srgb(0x1c0212),
        }
    }
}

pub const BG: u32 = 0x070912;
pub const PANEL: u32 = 0x0c0f1e;
pub const PANEL_2: u32 = 0x11162a;
pub const PANEL_3: u32 = 0x1a2038;
pub const EDITOR_BG: u32 = 0x090c1a;
pub const LINE: u32 = 0x232a4a;
pub const TEXT: u32 = 0xf4f6ff;
pub const MUTED: u32 = 0xa8b0cc;
pub const FAINT: u32 = 0x6d7598;

/// Corner radii from the approved concept.
pub const R_CARD: f32 = 14.0;
pub const R_PANEL: f32 = 12.0;
pub const R_CHIP: f32 = 8.0;

pub fn bg() -> Color {
    Color::srgb(BG)
}
pub fn panel() -> Color {
    Color::srgb(PANEL)
}
pub fn panel2() -> Color {
    Color::srgb(PANEL_2)
}
pub fn panel3() -> Color {
    Color::srgb(PANEL_3)
}
pub fn editor_bg() -> Color {
    Color::srgb(EDITOR_BG)
}
pub fn line() -> Color {
    Color::srgb(LINE)
}
pub fn text() -> Color {
    Color::srgb(TEXT)
}
pub fn muted() -> Color {
    Color::srgb(MUTED)
}
pub fn faint() -> Color {
    Color::srgb(FAINT)
}

pub fn gold() -> Color {
    Color::srgb(0xffce62)
}
pub fn pink() -> Color {
    Color::srgb(0xff77cc)
}
pub fn cyan() -> Color {
    Color::srgb(0x38e1ff)
}
pub fn violet() -> Color {
    Color::srgb(0x8b5cf6)
}
pub fn green() -> Color {
    Color::srgb(0x2ee6a8)
}
pub fn red() -> Color {
    Color::srgb(0xff6b81)
}
pub fn amber() -> Color {
    Color::srgb(0xffb86b)
}

pub fn violet_deep() -> Color {
    Color::srgb(0x6d28d9)
}
pub fn blue() -> Color {
    Color::srgb(0x3b82f6)
}

/// Prism edge gradient (violet -> magenta -> cyan), left to right.
pub fn prism_stops() -> [(f32, Color); 3] {
    [
        (0.0, violet_deep()),
        (0.55, Color::srgb(0xc026d3)),
        (1.0, cyan()),
    ]
}

/// Primary-action gradient (violet -> blue -> cyan).
pub fn primary_stops() -> [(f32, Color); 3] {
    [(0.0, violet_deep()), (0.55, blue()), (1.0, cyan())]
}

/// Slider fill gradient; warm parameters run violet -> amber.
pub fn slider_stops(warm: bool) -> [(f32, Color); 2] {
    if warm {
        [(0.0, violet()), (1.0, amber())]
    } else {
        [(0.0, violet()), (1.0, cyan())]
    }
}

/// Glass panel fill: translucent lift over the charcoal-navy base.
pub fn glass() -> Color {
    panel2().alpha(0.82)
}
pub fn glass_strong() -> Color {
    panel3().alpha(0.9)
}

/// Type scale. Inter via Rune's embedded fonts; mono for code/data.
pub fn title() -> TextStyle {
    TextStyle::new(16.0, 700.0).tracking(-0.2)
}
pub fn heading() -> TextStyle {
    TextStyle::new(14.0, 650.0)
}
pub fn body() -> TextStyle {
    TextStyle::new(12.5, 400.0)
}
pub fn label() -> TextStyle {
    TextStyle::new(12.0, 550.0)
}
pub fn small() -> TextStyle {
    TextStyle::new(11.0, 500.0)
}
pub fn caption() -> TextStyle {
    TextStyle::new(10.0, 650.0).tracking(1.2)
}
pub fn mono(size: f32) -> TextStyle {
    TextStyle::new(size, 450.0).mono().lh(size * 1.45)
}
pub fn mono_small() -> TextStyle {
    TextStyle::new(11.0, 500.0).mono()
}

/// A `rune-kit` theme recolored to the PrismForge identity, so the
/// kit `CodeEditor` and `Slider` sit inside the same surfaces as the
/// hand-built chrome instead of looking pasted in.
pub fn kit(accent: Accent) -> Kit {
    let mut k = Kit::neutral(true);
    let a = accent.color();
    k.c.page = bg();
    k.c.bg_base = panel();
    k.c.bg_deep = editor_bg();
    k.c.layer_01 = panel();
    k.c.layer_02 = panel2();
    k.c.layer_03 = panel3();
    k.c.layer_04 = Color::srgb(0x232a4a);
    k.c.bg_accent = a;
    k.c.text_base = text();
    k.c.text_muted = muted();
    k.c.text_faint = faint();
    k.c.text_accent = a;
    k.c.icon_base = text();
    k.c.icon_muted = muted();
    k.c.icon_faint = faint();
    k.c.icon_accent = a;
    k.c.border_muted = line().alpha(0.6);
    k.c.border_base = line();
    k.c.border_strong = Color::srgb(0x39406e);
    k.c.border_focus = a;
    k.c.hover = Color::WHITE.alpha(0.05);
    k.c.pressed = Color::WHITE.alpha(0.09);
    k.c.knob = Color::WHITE;
    k.c.knob_on = Color::WHITE;
    k.c.surface_base = panel();
    k.c.surface_weak = panel2();
    k.c.surface_hover = panel3();
    k.c.surface_raised = panel2();
    k.c.surface_raised_base = panel2();
    k.c.surface_raised_hover = panel3();
    k.c.surface_float = panel2();
    k.c.border_weak = line().alpha(0.6);
    k.c.border_hover = Color::srgb(0x39406e);
    k.c.border_active = a;
    k.c.text_strong = text();
    k.c.text_weak = muted();
    k.c.std_border = line();
    k.c.std_icon = muted();
    k.c.std_text = text();
    k
}

// ---------------------------------------------------------------------------
// Icons: hand-drawn 16pt SVG strokes (no emoji anywhere in the IDE).
// ---------------------------------------------------------------------------

pub static PRISM: Icon = Icon {
    name: "pf-prism",
    view: 16.0,
    body: r#"<path d="M8 1.8 L14.2 13.4 H1.8 Z M8 1.8 V13.4 M4.9 7.6 H11.1" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#,
};
pub static PLAY: Icon = Icon {
    name: "pf-play",
    view: 16.0,
    body: r#"<path d="M5 3.2 L12.4 8 L5 12.8 Z" fill="currentColor"/>"#,
};
pub static PAUSE: Icon = Icon {
    name: "pf-pause",
    view: 16.0,
    body: r#"<path d="M4.6 3.4 h2.6 v9.2 H4.6 Z M8.8 3.4 h2.6 v9.2 H8.8 Z" fill="currentColor"/>"#,
};
pub static RENDER: Icon = Icon {
    name: "pf-render",
    view: 16.0,
    body: r#"<path d="M13.2 8 A5.2 5.2 0 1 1 11.6 4.1 M13.4 1.9 V4.6 H10.7" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub static EXPORT: Icon = Icon {
    name: "pf-export",
    view: 16.0,
    body: r#"<path d="M8 2.2 V10 M5.2 7.2 L8 10 L10.8 7.2 M3 12.2 V13.8 H13 V12.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub static GRID: Icon = Icon {
    name: "pf-grid",
    view: 16.0,
    body: r#"<path d="M2.6 2.6 h4.6 v4.6 H2.6 Z M8.8 2.6 h4.6 v4.6 H8.8 Z M2.6 8.8 h4.6 v4.6 H2.6 Z M8.8 8.8 h4.6 v4.6 H8.8 Z" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};
pub static CODE: Icon = Icon {
    name: "pf-code",
    view: 16.0,
    body: r#"<path d="M5.6 4.4 L2.4 8 L5.6 11.6 M10.4 4.4 L13.6 8 L10.4 11.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub static SLIDERS: Icon = Icon {
    name: "pf-sliders",
    view: 16.0,
    body: r#"<path d="M2.4 5 H13.6 M2.4 11 H13.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="10.4" cy="5" r="2" fill="currentColor"/><circle cx="5.6" cy="11" r="2" fill="currentColor"/>"#,
};
pub static PALETTE: Icon = Icon {
    name: "pf-palette",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.6" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="5.6" cy="6.2" r="1.15" fill="currentColor"/><circle cx="10.2" cy="5.4" r="1.15" fill="currentColor"/><circle cx="11" cy="9.6" r="1.15" fill="currentColor"/>"#,
};
pub static FOLDER: Icon = Icon {
    name: "pf-folder",
    view: 16.0,
    body: r#"<path d="M2 4.2 a1 1 0 0 1 1-1 h3.2 l1.6 1.8 H13 a1 1 0 0 1 1 1 V12 a1 1 0 0 1-1 1 H3 a1 1 0 0 1-1-1 Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#,
};
pub static FILE: Icon = Icon {
    name: "pf-file",
    view: 16.0,
    body: r#"<path d="M4 1.8 h5.2 L12 4.6 V14.2 H4 Z M9.2 1.8 V4.6 H12" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#,
};
pub static PLUS: Icon = Icon {
    name: "pf-plus",
    view: 16.0,
    body: r#"<path d="M8 3 V13 M3 8 H13" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};
pub static CLOSE: Icon = Icon {
    name: "pf-close",
    view: 16.0,
    body: r#"<path d="M4.4 4.4 L11.6 11.6 M11.6 4.4 L4.4 11.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};
pub static SEARCH: Icon = Icon {
    name: "pf-search",
    view: 16.0,
    body: r#"<circle cx="7" cy="7" r="4.4" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M10.4 10.4 L13.8 13.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};
pub static GEAR: Icon = Icon {
    name: "pf-gear",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M8 1.8 V4 M8 12 V14.2 M1.8 8 H4 M12 8 H14.2 M3.6 3.6 L5.2 5.2 M10.8 10.8 L12.4 12.4 M12.4 3.6 L10.8 5.2 M5.2 10.8 L3.6 12.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};
pub static WARN: Icon = Icon {
    name: "pf-warn",
    view: 16.0,
    body: r#"<path d="M8 2.4 L14.2 13.2 H1.8 Z M8 6.4 V9.6 M8 11.4 v.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub static CHECK: Icon = Icon {
    name: "pf-check",
    view: 16.0,
    body: r#"<path d="M3 8.6 L6.4 12 L13 4.2" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub static DICE: Icon = Icon {
    name: "pf-dice",
    view: 16.0,
    body: r#"<rect x="2.4" y="2.4" width="11.2" height="11.2" rx="2.4" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="5.6" cy="5.6" r="1.2" fill="currentColor"/><circle cx="10.4" cy="10.4" r="1.2" fill="currentColor"/><circle cx="10.4" cy="5.6" r="1.2" fill="currentColor"/><circle cx="5.6" cy="10.4" r="1.2" fill="currentColor"/>"#,
};
pub static SAVE: Icon = Icon {
    name: "pf-save",
    view: 16.0,
    body: r#"<path d="M3 2.4 h8 L13.4 4.8 V13.6 H3 Z M5 2.4 V6 h6 V2.4 M5 13.6 V9.6 h6 v4" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#,
};
pub static WAND: Icon = Icon {
    name: "pf-wand",
    view: 16.0,
    body: r#"<path d="M3 13 L10.6 5.4 M11.8 2.2 l.7 1.8 1.8.7-1.8.7-.7 1.8-.7-1.8-1.8-.7 1.8-.7 Z M13.6 9.4 l.4 1 1 .4-1 .4-.4 1-.4-1-1-.4 1-.4 Z" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CLOCK: Icon = Icon {
    name: "pf-clock",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.8" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M8 5 V8.2 L10.4 9.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};
pub static CUBE: Icon = Icon {
    name: "pf-cube",
    view: 16.0,
    body: r#"<path d="M8 1.8 L13.8 5 V11 L8 14.2 L2.2 11 V5 Z M2.2 5 L8 8.2 L13.8 5 M8 8.2 V14.2" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/>"#,
};
pub static LAYERS: Icon = Icon {
    name: "pf-layers",
    view: 16.0,
    body: r#"<path d="M8 2 L14 5.2 L8 8.4 L2 5.2 Z M2.4 8.4 L8 11.4 L13.6 8.4 M2.4 11.2 L8 14.2 L13.6 11.2" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/>"#,
};
pub static COPY: Icon = Icon {
    name: "pf-copy",
    view: 16.0,
    body: r#"<rect x="5.4" y="5.4" width="8.2" height="8.2" rx="1.6" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M10.6 5.4 V4 a1.6 1.6 0 0 0-1.6-1.6 H4 A1.6 1.6 0 0 0 2.4 4 v5 a1.6 1.6 0 0 0 1.6 1.6 h1.4" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};
pub static CHEV: Icon = Icon {
    name: "pf-chev",
    view: 16.0,
    body: r#"<path d="M4 6 L8 10 L12 6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
pub static FN: Icon = Icon {
    name: "pf-fn",
    view: 16.0,
    body: r#"<path d="M10.8 2.6 C9 2.2 7.6 3.4 7.4 5.6 L6.8 12.6 M4.4 7.6 H10.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};
