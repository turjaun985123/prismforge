//! Rune view tree for the PrismForge IDE, laid out to the
//! user-approved concept (round 2): charcoal-navy glass panels,
//! violet-to-cyan and violet-to-amber gradients, explorer with
//! outline and libraries, editor with a real minimap, live
//! preview with real badges, gradient parameter sliders with
//! value chips, palette swatches with hex, gallery pills and
//! cards and details, animation timeline tracks from real
//! layers, and a rich status bar with MCP state.
//!
//! All state lives in `super`; this module only lays out and
//! wires handlers. Nothing shown is invented: outline, minimap,
//! badges, seeds, palettes and timeline all read live state.

use rune::{
    Color, Cursor, Cx, El, FileDialogOptions, Icon, Phase, ScrollSpec, TextDecoration, TextEdit,
    Tx, col, el, icon, row, text, text_input,
};
use rune_kit::{CodeEditor, Slider};

use super::theme::{self, Accent};
use super::{Backend, BottomTab, IdeState, Sidebar, Workspace, highlight_spans, outline_symbols};
use crate::color::{PALETTES, find_palette};
use crate::compiler::types::STDLIB_NAMESPACES;
use crate::engine::Quality;
use crate::export::ImageFormat;

const TOP_H: f32 = 56.0;
const STATUS_H: f32 = 30.0;
const RAIL_W: f32 = 52.0;
const BOTTOM_H: f32 = 176.0;

fn sidebar_w(win_w: f32) -> f32 {
    if win_w >= 1450.0 { 252.0 } else { 226.0 }
}

fn inspector_w(win_w: f32) -> f32 {
    (win_w * 0.285).clamp(348.0, 452.0)
}

fn txt(content: impl Into<String>, style: rune::TextStyle, color: Color) -> El {
    text(content.into()).font(style).color(color)
}

fn caption(content: &str) -> El {
    txt(content.to_uppercase(), theme::caption(), theme::faint())
}

fn dot(color: Color, size: f32) -> El {
    el().size(size, size).radius(999.0).fill(color)
}

/// Small glass badge (resolution / backend / ms over previews).
fn badge(label: String, dot_color: Option<Color>) -> El {
    let mut b = row()
        .items_center()
        .gap(6.0)
        .padding(4.0)
        .px(9.0)
        .radius(999.0)
        .fill(Color::srgb(0x0a0d1a).alpha(0.78))
        .border(1.0, theme::line().alpha(0.8));
    if let Some(c) = dot_color {
        b = b.child(dot(c, 7.0));
    }
    b.child(txt(label, theme::mono_small(), theme::text()))
}

fn value_chip(label: String) -> El {
    el().w(56.0)
        .center()
        .padding(4.0)
        .radius(theme::R_CHIP)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(txt(label, theme::mono_small(), theme::text()))
}

fn chip(label: String, active: bool, accent: Accent) -> El {
    let (fill, ink) = if active {
        (theme::violet().alpha(0.22), theme::text())
    } else {
        (theme::panel2(), theme::muted())
    };
    let _ = accent;
    el().padding(5.0)
        .px(11.0)
        .radius(999.0)
        .fill(fill)
        .border(
            1.0,
            if active {
                theme::violet().alpha(0.65)
            } else {
                theme::line()
            },
        )
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .child(txt(label, theme::small(), ink))
}

fn icon_button(icon_ref: &'static Icon, label: &str, active: bool, accent: Accent) -> El {
    let _ = accent;
    el().size(34.0, 34.0)
        .center()
        .radius(10.0)
        .fill(if active {
            theme::violet().alpha(0.2)
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if active {
                theme::violet().alpha(0.5)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .help(label.to_string())
        .child(icon(icon_ref, 17.0).color(if active {
            theme::cyan()
        } else {
            theme::muted()
        }))
}

/// Gradient primary action (violet -> blue -> cyan), white ink.
fn primary_button(icon_ref: &'static Icon, label: &str, accent: Accent) -> El {
    let _ = accent;
    row()
        .items_center()
        .gap(7.0)
        .padding(8.0)
        .px(16.0)
        .radius(10.0)
        .linear_gradient(std::f32::consts::FRAC_PI_2, theme::primary_stops())
        .shadow(0.0, 10.0, theme::violet().alpha(0.35))
        .hover(Color::WHITE.alpha(0.14))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .child(icon(icon_ref, 15.0).color(Color::WHITE))
        .child(txt(label.to_string(), theme::label(), Color::WHITE))
}

fn ghost_button(icon_ref: &'static Icon, label: &str) -> El {
    row()
        .items_center()
        .gap(7.0)
        .padding(8.0)
        .px(13.0)
        .radius(10.0)
        .fill(theme::glass())
        .border(1.0, theme::line())
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .child(icon(icon_ref, 15.0).color(theme::muted()))
        .child(txt(label.to_string(), theme::label(), theme::text()))
}

fn section(title: &str, children: Vec<El>) -> El {
    col()
        .gap(9.0)
        .padding(13.0)
        .radius(theme::R_CARD)
        .fill(theme::glass())
        .border(1.0, theme::line())
        .shadow(0.0, 12.0, Color::BLACK.alpha(0.28))
        .child(caption(title))
        .children(children)
}

fn kv(key: &str, value: String) -> El {
    row()
        .justify_between()
        .gap(12.0)
        .child(txt(key.to_string(), theme::small(), theme::faint()))
        .child(txt(value, theme::mono_small(), theme::text()).truncate())
}

fn field(
    edit: &TextEdit,
    key: &'static str,
    label: &str,
    placeholder: &str,
    bind: impl for<'a> Fn(&'a mut IdeState) -> &'a mut TextEdit + 'static,
) -> El {
    text_input(edit, theme::body())
        .key(key)
        .label(label.to_string())
        .single_line()
        .placeholder(placeholder.to_string(), theme::faint())
        .color(theme::text())
        .fill(theme::panel())
        .radius(9.0)
        .border(1.0, theme::line())
        .padding(7.0)
        .px(10.0)
        .grow(1.0)
        .on_edit(bind)
}

/// Gradient slider row from the concept: label, violet -> cyan
/// (or violet -> amber) fill track with white knob, value chip.
/// Drag reports (fraction, settled); settled is false mid-drag.
fn gradient_slider(
    label: String,
    value_text: String,
    fraction: f32,
    warm: bool,
    track_w: f32,
    on_drag: impl Fn(&mut IdeState, f32, bool) + 'static,
) -> El {
    let fraction = fraction.clamp(0.0, 1.0);
    let fill_w = (track_w * fraction).max(6.0);
    row()
        .items_center()
        .gap(10.0)
        .child(
            txt(label, theme::label(), theme::muted())
                .w(88.0)
                .truncate(),
        )
        .child(
            el().w(track_w)
                .h(22.0)
                .center_y()
                .cursor(Cursor::Pointer)
                .label("slider")
                .on_drag(move |state: &mut IdeState, drag, _tx: &mut Tx| {
                    if drag.w > 0.0 {
                        on_drag(
                            state,
                            (drag.x / drag.w).clamp(0.0, 1.0),
                            drag.phase != Phase::Move,
                        );
                    }
                })
                .child(
                    el().w(track_w)
                        .h(5.0)
                        .radius(999.0)
                        .fill(theme::panel3())
                        .child(el().w(fill_w).h(5.0).radius(999.0).linear_gradient(
                            std::f32::consts::FRAC_PI_2,
                            theme::slider_stops(warm),
                        ))
                        .child(
                            el().size(15.0, 15.0)
                                .absolute(
                                    (track_w * fraction - 7.5).clamp(0.0, track_w - 15.0),
                                    -5.0,
                                )
                                .radius(999.0)
                                .fill(Color::WHITE)
                                .shadow(0.0, 6.0, Color::BLACK.alpha(0.45)),
                        ),
                ),
        )
        .child(value_chip(value_text))
}

fn is_warm(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "warm", "contrast", "glow", "exposure", "amber", "heat", "gold",
    ]
    .iter()
    .any(|k| n.contains(k))
}

fn pretty_name(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => spaced,
    }
}

pub fn open_file_dialog(state: &mut IdeState, tx: &mut Tx) {
    let _ = state;
    let options = FileDialogOptions {
        title: "Open PrismScript".into(),
        ..Default::default()
    }
    .filter("PrismScript", &["pf"]);
    tx.open_files(options, |state: &mut IdeState, result, _tx| match result {
        Ok(Some(paths)) => {
            for path in paths {
                state.open_path(path);
            }
        }
        Ok(None) => state.status = "open cancelled".to_string(),
        Err(error) => state.status = format!("open dialog failed: {error}"),
    });
}

pub fn save_file_dialog(state: &mut IdeState, tx: &mut Tx) {
    let name = state
        .active_tab()
        .map(|t| t.title.clone())
        .unwrap_or_else(|| "untitled.pf".to_string());
    let options = FileDialogOptions {
        title: "Save PrismScript".into(),
        file_name: Some(name),
        ..Default::default()
    }
    .filter("PrismScript", &["pf"]);
    tx.save_file(options, |state: &mut IdeState, result, _tx| match result {
        Ok(Some(path)) => state.save_active_to(path),
        Ok(None) => state.status = "save cancelled".to_string(),
        Err(error) => state.status = format!("save dialog failed: {error}"),
    });
}

pub fn view(state: &IdeState, cx: &mut Cx<IdeState>) -> El {
    let (win_w, win_h) = cx.window_size();
    let show_sidebar = state.sidebar_open && state.workspace == Workspace::Script;
    let mut root = col()
        .size(win_w, win_h)
        .fill(theme::bg())
        .child(top_bar(state, win_w))
        .child(
            row()
                .grow(1.0)
                .min_h(0.0)
                .child(rail(state))
                .children(if show_sidebar {
                    vec![sidebar(state, win_w)]
                } else {
                    Vec::new()
                })
                .child(match state.workspace {
                    Workspace::Script => script_workspace(state, win_w, win_h),
                    Workspace::Generators => generator_workspace(state, win_w, win_h),
                }),
        )
        .child(status_bar(state, win_w));
    if state.palette_open {
        root = root.child(command_palette(state, win_w, win_h));
    }
    if state.settings_open {
        root = root.child(settings_overlay(state, win_w, win_h));
    }
    if let Some(completion) = &state.completion {
        if state.workspace == Workspace::Script && !state.palette_open {
            root = root.child(completion_popup(state, completion, win_w));
        }
    }
    root
}

fn menu_item(label: &'static str) -> El {
    el().padding(5.0)
        .px(8.0)
        .radius(7.0)
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .child(txt(label.to_string(), theme::body(), theme::muted()))
}

fn top_bar(state: &IdeState, win_w: f32) -> El {
    let accent = state.accent;
    let wide = win_w >= 1420.0;
    let mut bar = row()
        .grow(1.0)
        .items_center()
        .gap(12.0)
        .px(14.0)
        .fill(theme::panel())
        .child(
            el().size(34.0, 34.0)
                .center()
                .radius(10.0)
                .linear_gradient(0.8, theme::prism_stops())
                .shadow(0.0, 10.0, theme::violet().alpha(0.4))
                .child(icon(&theme::PRISM, 19.0).color(Color::WHITE)),
        )
        .child(txt("PrismForge".to_string(), theme::title(), theme::text()))
        .child(
            txt("v2.0.0".to_string(), theme::mono_small(), theme::faint())
                .padding(2.0)
                .px(6.0)
                .radius(6.0)
                .fill(theme::panel2())
                .border(1.0, theme::line()),
        );
    if wide {
        bar = bar
            .child(
                menu_item("File")
                    .help("Open a .pf file (Ctrl+O)")
                    .on_press(|state: &mut IdeState, tx: &mut Tx| open_file_dialog(state, tx)),
            )
            .child(menu_item("Edit").help("Find & replace (Ctrl+F)").on_press(
                |state: &mut IdeState, tx: &mut Tx| {
                    state.workspace = Workspace::Script;
                    state.find_open = true;
                    tx.focus("find-input", false);
                },
            ))
            .child(menu_item("View").help("Toggle explorer sidebar").on_press(
                |state: &mut IdeState, _tx: &mut Tx| {
                    state.workspace = Workspace::Script;
                    state.sidebar_open = !state.sidebar_open;
                },
            ))
            .child(
                menu_item("Run")
                    .help("Compile & render (F5)")
                    .on_press(|state: &mut IdeState, _tx: &mut Tx| state.render_now()),
            )
            .child(
                menu_item("Library")
                    .help("Generator browser (Ctrl+2)")
                    .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                        state.workspace = Workspace::Generators;
                        state.queue_thumbs();
                        if state.generators.preview_size.0 == 0 {
                            state.render_generator_now();
                        }
                    }),
            )
            .child(
                menu_item("Help")
                    .help("Settings & shortcuts")
                    .on_press(|state: &mut IdeState, _tx: &mut Tx| state.settings_open = true),
            );
    }
    bar = bar
        .child(el().grow(1.0))
        .child(
            row()
                .items_center()
                .gap(8.0)
                .w(if wide { 360.0 } else { 280.0 })
                .padding(8.0)
                .px(12.0)
                .radius(10.0)
                .fill(theme::panel2())
                .border(1.0, theme::line())
                .hover(Color::WHITE.alpha(0.05))
                .cursor(Cursor::Pointer)
                .key("command-palette-button")
                .label("Command palette")
                .help("Command palette (Ctrl+P)")
                .on_press(|state: &mut IdeState, tx: &mut Tx| {
                    state.palette_open = true;
                    state.palette_index = 0;
                    state.palette_query.replace_text("");
                    tx.focus("command-palette-input", false);
                })
                .child(icon(&theme::SEARCH, 14.0).color(theme::faint()))
                .child(
                    txt(
                        "Search files, commands…".to_string(),
                        theme::body(),
                        theme::faint(),
                    )
                    .grow(1.0)
                    .truncate(),
                )
                .child(
                    txt("Ctrl P".to_string(), theme::mono_small(), theme::muted())
                        .padding(2.0)
                        .px(6.0)
                        .radius(5.0)
                        .fill(theme::panel3())
                        .border(1.0, theme::line()),
                ),
        )
        .child(el().grow(1.0))
        .child(
            icon_button(&theme::CLOCK, "History (recent files)", false, accent).on_press(
                |state: &mut IdeState, _tx: &mut Tx| {
                    state.workspace = Workspace::Script;
                    state.sidebar = Sidebar::Explorer;
                    state.sidebar_open = true;
                },
            ),
        )
        .child(
            icon_button(&theme::GEAR, "Settings", state.settings_open, accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.settings_open = true),
        )
        .child(
            primary_button(&theme::PLAY, "Render", accent)
                .key("render-button")
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.render_now()),
        )
        .child(
            ghost_button(&theme::EXPORT, "Export")
                .key("export-button")
                .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                    state.bottom_open = true;
                    state.bottom_tab = BottomTab::Export;
                    state.workspace = Workspace::Script;
                }),
        );
    col().h(TOP_H).child(bar).child(
        el().h(2.0)
            .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops()),
    )
}

fn rail(state: &IdeState) -> El {
    let accent = state.accent;
    let item = |icon_ref: &'static Icon, label: &str, active: bool| -> El {
        row()
            .items_center()
            .gap(0.0)
            .child(el().w(3.0).h(26.0).radius(999.0).fill(if active {
                theme::cyan()
            } else {
                Color::TRANSPARENT
            }))
            .child(icon_button(icon_ref, label, active, accent))
    };
    col()
        .w(RAIL_W)
        .items_center()
        .gap(6.0)
        .py(12.0)
        .fill(theme::panel())
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line())
        .child(
            item(
                &theme::FOLDER,
                "Explorer",
                state.sidebar_open
                    && state.sidebar == Sidebar::Explorer
                    && state.workspace == Workspace::Script,
            )
            .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                state.workspace = Workspace::Script;
                if state.sidebar == Sidebar::Explorer {
                    state.sidebar_open = !state.sidebar_open;
                } else {
                    state.sidebar = Sidebar::Explorer;
                    state.sidebar_open = true;
                }
            }),
        )
        .child(
            item(
                &theme::CODE,
                "Script workspace",
                state.workspace == Workspace::Script,
            )
            .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                state.workspace = Workspace::Script;
            }),
        )
        .child(
            item(
                &theme::GRID,
                "Generator browser",
                state.workspace == Workspace::Generators,
            )
            .key("rail-generators")
            .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                state.workspace = Workspace::Generators;
                state.queue_thumbs();
                if state.generators.preview_size.0 == 0 {
                    state.render_generator_now();
                }
            }),
        )
        .child(
            item(
                &theme::WAND,
                "Examples",
                state.sidebar_open && state.sidebar == Sidebar::Examples,
            )
            .key("rail-examples")
            .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                state.workspace = Workspace::Script;
                if state.sidebar == Sidebar::Examples {
                    state.sidebar_open = !state.sidebar_open;
                } else {
                    state.sidebar = Sidebar::Examples;
                    state.sidebar_open = true;
                }
            }),
        )
        .child(el().grow(1.0))
        .child(
            item(&theme::GEAR, "Settings", state.settings_open)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.settings_open = true),
        )
        .child(icon(&theme::PRISM, 20.0).color(theme::violet()))
}

fn sidebar_row(
    icon_ref: &'static Icon,
    label: String,
    detail: String,
    active: bool,
    accent: Accent,
) -> El {
    let _ = accent;
    row()
        .items_center()
        .gap(8.0)
        .padding(6.0)
        .px(9.0)
        .radius(8.0)
        .fill(if active {
            theme::violet().alpha(0.24)
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.0,
            if active {
                theme::violet().alpha(0.45)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(Color::WHITE.alpha(0.05))
        .cursor(Cursor::Pointer)
        .child(icon(icon_ref, 14.0).color(if active {
            theme::cyan()
        } else {
            theme::faint()
        }))
        .child(
            txt(
                label,
                theme::body(),
                if active {
                    theme::text()
                } else {
                    theme::muted()
                },
            )
            .grow(1.0)
            .truncate(),
        )
        .child(txt(detail, theme::small(), theme::faint()))
}

fn outline_and_libraries(state: &IdeState) -> Vec<El> {
    let accent = state.accent;
    let mut out: Vec<El> = Vec::new();
    out.push(el().h(6.0));
    out.push(
        row()
            .items_center()
            .gap(6.0)
            .child(icon(&theme::CHEV, 12.0).color(theme::faint()))
            .child(caption("Outline")),
    );
    let symbols = state
        .active_tab()
        .map(|t| outline_symbols(&t.edit.text))
        .unwrap_or_default();
    if symbols.is_empty() {
        out.push(txt(
            "No declarations yet.".to_string(),
            theme::small(),
            theme::faint(),
        ));
    }
    for symbol in symbols.into_iter().take(7) {
        let (icon_ref, color): (&'static Icon, Color) = match symbol.kind {
            "fn" => (&theme::FN, theme::cyan()),
            "scene" => (&theme::PRISM, theme::violet()),
            "layer" => (&theme::LAYERS, theme::amber()),
            "palette" => (&theme::PALETTE, theme::pink()),
            _ => (&theme::SLIDERS, theme::green()),
        };
        let offset = symbol.offset;
        out.push(
            row()
                .items_center()
                .gap(8.0)
                .padding(5.0)
                .px(9.0)
                .radius(8.0)
                .hover(Color::WHITE.alpha(0.05))
                .cursor(Cursor::Pointer)
                .label(format!("Outline {}", symbol.name))
                .help(format!("{} — jump to declaration", symbol.kind))
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.goto_offset(offset))
                .child(icon(icon_ref, 14.0).color(color))
                .child(
                    txt(symbol.name, theme::body(), theme::muted())
                        .grow(1.0)
                        .truncate(),
                )
                .child(txt(symbol.kind.to_string(), theme::small(), theme::faint())),
        );
    }
    out.push(el().h(6.0));
    out.push(
        row()
            .items_center()
            .child(caption("Libraries").grow(1.0))
            .child(txt("stdlib".to_string(), theme::small(), theme::faint())),
    );
    // Real stdlib namespaces, two compact columns.
    let mut grid = col().gap(3.0);
    for pair in STDLIB_NAMESPACES.chunks(2) {
        let mut r = row().gap(3.0);
        for ns in pair {
            let ns_name = *ns;
            r = r.child(
                row()
                    .items_center()
                    .gap(6.0)
                    .grow(1.0)
                    .padding(5.0)
                    .px(8.0)
                    .radius(8.0)
                    .fill(theme::panel2().alpha(0.6))
                    .hover(Color::WHITE.alpha(0.05))
                    .cursor(Cursor::Pointer)
                    .help(format!(
                        "{ns_name}.* — qualified builtin access, no import needed"
                    ))
                    .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                        state.status = format!(
                            "stdlib namespace {ns_name}: call {ns_name}.<builtin>(...) or import it"
                        );
                    })
                    .child(icon(&theme::CUBE, 13.0).color(theme::violet()))
                    .child(txt(ns_name.to_string(), theme::small(), theme::muted()).truncate()),
            );
        }
        grid = grid.child(r);
    }
    let _ = accent;
    out.push(grid);
    out
}

fn sidebar(state: &IdeState, win_w: f32) -> El {
    let accent = state.accent;
    let mut body = col().gap(3.0).padding(10.0);
    match state.sidebar {
        Sidebar::Explorer => {
            body = body.child(
                row()
                    .items_center()
                    .gap(9.0)
                    .padding(9.0)
                    .radius(theme::R_PANEL)
                    .fill(theme::glass())
                    .border(1.0, theme::line())
                    .child(icon(&theme::PRISM, 18.0).color(theme::violet()))
                    .child(
                        col()
                            .gap(1.0)
                            .child(txt(
                                state
                                    .project_name
                                    .clone()
                                    .unwrap_or_else(|| "PrismForge".to_string())
                                    .to_uppercase(),
                                theme::label(),
                                theme::text(),
                            ))
                            .child(txt(
                                state
                                    .active_tab()
                                    .map(|t| t.title.clone())
                                    .unwrap_or_default(),
                                theme::small(),
                                theme::faint(),
                            )),
                    ),
            );
            body = body.child(el().h(4.0)).child(
                row()
                    .items_center()
                    .gap(6.0)
                    .child(icon(&theme::CHEV, 12.0).color(theme::faint()))
                    .child(caption("examples")),
            );
            if state.project_files.is_empty() {
                body = body.child(txt(
                    "No .pf files under the working directory. Open a file or pick an example."
                        .to_string(),
                    theme::small(),
                    theme::faint(),
                ));
            }
            let mut display_files: Vec<&std::path::PathBuf> = state.project_files.iter().collect();
            if let Some(tab) = state.active_tab() {
                display_files.sort_by_key(|path| {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if name == tab.title { 0 } else { 1 }
                });
            }
            for path in display_files.iter().take(11) {
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let active = state
                    .active_tab()
                    .is_some_and(|t| t.path.as_ref() == Some(*path) || t.title == label);
                let path = path.clone();
                body = body.child(
                    sidebar_row(&theme::FILE, label, String::new(), active, accent).on_press(
                        move |state: &mut IdeState, _tx: &mut Tx| {
                            state.open_path(path.clone());
                        },
                    ),
                );
            }
            if state.project_files.len() > 11 {
                body = body.child(txt(
                    format!("+ {} more .pf files", state.project_files.len() - 11),
                    theme::small(),
                    theme::faint(),
                ));
            }
            if !state.recent.is_empty() {
                body = body.child(el().h(4.0)).child(caption("Recent"));
                for path in state.recent.iter().take(3) {
                    let label = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let path = path.clone();
                    body = body.child(
                        sidebar_row(&theme::CLOCK, label, String::new(), false, accent)
                            .help(path.display().to_string())
                            .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                                state.open_path(path.clone());
                            }),
                    );
                }
            }
        }
        Sidebar::Examples => {
            body = body.child(caption("Examples"));
            for (name, _) in super::EMBEDDED_EXAMPLES {
                let active = state
                    .active_tab()
                    .is_some_and(|t| t.title == format!("{name}.pf") && t.path.is_none());
                let name = *name;
                body = body.child(
                    sidebar_row(
                        &theme::WAND,
                        format!("{name}.pf"),
                        String::new(),
                        active,
                        accent,
                    )
                    .key(format!("example-{name}"))
                    .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                        state.open_example(name);
                    }),
                );
            }
        }
    }
    for extra in outline_and_libraries(state) {
        body = body.child(extra);
    }
    col()
        .w(sidebar_w(win_w))
        .fill(theme::panel())
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line())
        .child(
            row()
                .items_center()
                .gap(6.0)
                .padding(10.0)
                .child(
                    txt(
                        match state.sidebar {
                            Sidebar::Explorer => "EXPLORER".to_string(),
                            Sidebar::Examples => "EXAMPLES".to_string(),
                        },
                        theme::caption(),
                        theme::muted(),
                    )
                    .grow(1.0),
                )
                .child(
                    icon_button(&theme::PLUS, "New scene", false, accent)
                        .on_press(|state: &mut IdeState, _tx: &mut Tx| state.new_scene()),
                )
                .child(
                    icon_button(&theme::FOLDER, "Open file", false, accent)
                        .on_press(|state: &mut IdeState, tx: &mut Tx| open_file_dialog(state, tx)),
                )
                .child(icon_button(&theme::SAVE, "Save", false, accent).on_press(
                    |state: &mut IdeState, tx: &mut Tx| {
                        if !state.save_active() {
                            save_file_dialog(state, tx);
                        }
                    },
                )),
        )
        .child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
}

fn breadcrumb(state: &IdeState) -> String {
    match state.active_tab() {
        Some(tab) => match &tab.path {
            Some(path) => {
                let parent = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "project".to_string());
                format!("{parent}  /  {}", tab.title)
            }
            None => format!("examples  /  {}", tab.title),
        },
        None => String::new(),
    }
}

fn tab_strip(state: &IdeState) -> El {
    let accent = state.accent;
    let mut strip = row()
        .items_center()
        .gap(4.0)
        .padding(6.0)
        .px(10.0)
        .fill(theme::panel())
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line());
    for (index, tab) in state.tabs.iter().enumerate() {
        let active = index == state.active;
        let errors = tab.diagnostics.iter().filter(|d| d.severity == 1).count();
        let mut tab_el = col()
            .radius(9.0)
            .fill(if active {
                theme::panel3()
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.0,
                if active {
                    theme::violet().alpha(0.5)
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover(Color::WHITE.alpha(0.05))
            .cursor(Cursor::Pointer)
            .key(format!("tab-{}", tab.id))
            .label(format!("Tab {}", tab.title))
            .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.select_tab(index))
            .child(
                row()
                    .items_center()
                    .gap(7.0)
                    .padding(6.0)
                    .px(11.0)
                    .child(icon(&theme::PRISM, 13.0).color(if active {
                        theme::cyan()
                    } else {
                        theme::faint()
                    }))
                    .child(txt(
                        tab.title.clone(),
                        theme::label(),
                        if active {
                            theme::text()
                        } else {
                            theme::muted()
                        },
                    ))
                    .children(if errors > 0 {
                        vec![
                            txt(errors.to_string(), theme::small(), Color::WHITE)
                                .padding(1.0)
                                .px(6.0)
                                .radius(999.0)
                                .fill(theme::red()),
                        ]
                    } else if tab.dirty() {
                        vec![dot(theme::amber(), 7.0)]
                    } else {
                        Vec::new()
                    })
                    .child(
                        el().size(18.0, 18.0)
                            .center()
                            .radius(5.0)
                            .hover(Color::WHITE.alpha(0.1))
                            .cursor(Cursor::Pointer)
                            .label(format!("Close {}", tab.title))
                            .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                                state.close_tab(index)
                            })
                            .child(icon(&theme::CLOSE, 10.0).color(theme::faint())),
                    ),
            );
        if active {
            tab_el = tab_el.child(
                el().h(2.0)
                    .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops()),
            );
        }
        strip = strip.child(tab_el);
    }
    strip
        .child(
            icon_button(&theme::PLUS, "New scene", false, accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.new_scene()),
        )
        .child(el().grow(1.0))
        .child(txt(breadcrumb(state), theme::small(), theme::faint()).truncate())
}

fn find_bar(state: &IdeState) -> El {
    let matches = state.find_matches().len();
    row()
        .items_center()
        .gap(8.0)
        .padding(7.0)
        .px(10.0)
        .fill(theme::panel())
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(icon(&theme::SEARCH, 14.0).color(theme::faint()))
        .child(field(
            &state.find,
            "find-input",
            "Find",
            "Find in file",
            |state: &mut IdeState| &mut state.find,
        ))
        .child(txt(
            format!("{matches} match(es)"),
            theme::small(),
            theme::faint(),
        ))
        .child(
            chip("Prev".to_string(), false, state.accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.goto_match(-1)),
        )
        .child(
            chip("Next".to_string(), false, state.accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.goto_match(1)),
        )
        .child(field(
            &state.replace,
            "replace-input",
            "Replace",
            "Replace with",
            |state: &mut IdeState| &mut state.replace,
        ))
        .child(
            chip("Replace".to_string(), false, state.accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.replace_current()),
        )
        .child(
            chip("All".to_string(), false, state.accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.replace_all()),
        )
        .child(
            icon_button(&theme::CLOSE, "Close find", false, state.accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.find_open = false),
        )
}

/// Real minimap: one bar per source line, width from line length,
/// colour from line kind (comment / keyword / hex / code), caret
/// viewport box, click/drag jumps the caret.
fn minimap(state: &IdeState, height: f32) -> El {
    let Some(tab) = state.active_tab() else {
        return el().w(84.0);
    };
    let source = &tab.edit.text;
    let lines: Vec<&str> = source.lines().collect();
    let total = lines.len().max(1);
    let line_h = (height / total as f32).clamp(2.0, 4.0);
    let shown = ((height / line_h) as usize).min(total);
    let caret_line = tab.edit.line_of_byte(tab.edit.range().1);
    let mut map = col()
        .w(84.0)
        .h(height)
        .padding(8.0)
        .gap(1.0)
        .fill(theme::panel().alpha(0.65))
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::line())
        .cursor(Cursor::Pointer)
        .label("Minimap")
        .help("Minimap — click to jump")
        .on_drag(move |state: &mut IdeState, drag, _tx: &mut Tx| {
            if drag.h > 0.0 {
                if let Some(tab) = state.active_tab() {
                    let total_lines = tab.edit.text.lines().count().max(1);
                    let target = ((drag.y / drag.h).clamp(0.0, 1.0) * total_lines as f32) as usize;
                    let offset = tab
                        .edit
                        .text
                        .lines()
                        .take(target)
                        .map(|l| l.len() + 1)
                        .sum::<usize>();
                    state.goto_offset(offset);
                }
            }
        });
    for (index, line) in lines.iter().take(shown).enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            map = map.child(el().h(line_h));
            continue;
        }
        let indent = (line.len() - trimmed.len()) as f32 * 1.6;
        let width = (trimmed.len() as f32 * 1.5).clamp(6.0, 64.0);
        let color = if trimmed.starts_with("//") {
            theme::faint().alpha(0.55)
        } else if trimmed.starts_with("scene")
            || trimmed.starts_with("fn ")
            || trimmed.starts_with("param")
            || trimmed.starts_with("layer")
        {
            theme::violet().alpha(0.9)
        } else if trimmed.contains('#') {
            theme::amber().alpha(0.85)
        } else if trimmed.contains('"') {
            theme::gold().alpha(0.8)
        } else {
            theme::muted().alpha(0.5)
        };
        let bar = el()
            .h((line_h - 1.0).max(1.5))
            .radius(2.0)
            .fill(if index == caret_line {
                theme::cyan()
            } else {
                color
            })
            .w(width);
        map = map.child(row().child(el().w(indent.min(24.0))).child(bar));
    }
    let viewport_y = 8.0 + caret_line as f32 * (line_h + 1.0);
    map.child(
        el().absolute(4.0, viewport_y.min(height - 48.0).max(4.0))
            .size(76.0, 44.0)
            .radius(6.0)
            .border(1.0, theme::cyan().alpha(0.4))
            .fill(theme::cyan().alpha(0.05)),
    )
}

fn script_workspace(state: &IdeState, win_w: f32, win_h: f32) -> El {
    let accent = state.accent;
    let kit = theme::kit(accent);
    let tab = state.active_tab();
    let bottom_h = if state.bottom_open { BOTTOM_H } else { 38.0 };
    let find_h = if state.find_open { 48.0 } else { 0.0 };
    let sig_h = if state.signature_text.is_some() {
        28.0
    } else {
        0.0
    };
    let timeline_h = if tab
        .and_then(|t| t.info.as_ref())
        .and_then(|i| i.animation)
        .is_some()
    {
        118.0
    } else {
        0.0
    };
    let editor_h =
        (win_h - TOP_H - STATUS_H - 48.0 - find_h - sig_h - bottom_h - timeline_h).max(170.0);
    let mut center = col().grow(1.0).min_w(0.0).fill(theme::editor_bg());
    center = center.child(tab_strip(state));
    if state.find_open {
        center = center.child(find_bar(state));
    }
    if let Some(tab) = tab {
        let decorations: Vec<TextDecoration> = tab
            .diagnostics
            .iter()
            .filter(|d| d.end > d.start)
            .map(|d| {
                TextDecoration::underline(d.start..d.end)
                    .wavy()
                    .color(if d.severity == 1 {
                        theme::red()
                    } else {
                        theme::amber()
                    })
                    .thickness(1.4)
            })
            .collect();
        let editor = CodeEditor::new(&tab.edit)
            .on_edit(|state: &mut IdeState| {
                let index = state.active.min(state.tabs.len().saturating_sub(1));
                &mut state.tabs[index].edit
            })
            .on_change(|state: &mut IdeState, _tx: &mut Tx| state.on_editor_edit())
            .on_hover_offset(|state: &mut IdeState, offset, _tx: &mut Tx| {
                state.on_hover_offset(offset)
            })
            .highlight_spans(|source: &str| highlight_spans(source))
            .text_decorations(decorations)
            .line_numbers(true)
            .style(theme::mono(state.editor_font))
            .height(editor_h)
            .tab_width(4)
            .caret_color(theme::cyan())
            .placeholder("Write PrismScript…  Ctrl+Space for completion")
            .key(format!("editor-{}", tab.id))
            .label("PrismScript editor")
            .build(&kit);
        center = center.child(
            row()
                .h(editor_h)
                .fill(theme::editor_bg())
                .child(el().grow(1.0).min_w(0.0).child(editor))
                .child(minimap(state, editor_h)),
        );
    }
    if let Some(signature) = &state.signature_text {
        center = center.child(
            row()
                .items_center()
                .gap(8.0)
                .h(28.0)
                .px(12.0)
                .fill(theme::panel2())
                .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
                .child(icon(&theme::CODE, 13.0).color(theme::cyan()))
                .child(txt(signature.clone(), theme::mono_small(), theme::text()).truncate()),
        );
    }
    if timeline_h > 0.0 {
        if let Some(tl) = timeline_panel(state) {
            center = center.child(tl);
        }
    }
    center = center.child(bottom_panel(state));
    row()
        .grow(1.0)
        .min_w(0.0)
        .child(center)
        .child(script_inspector(state, win_w))
}

/// Animation timeline from real data: one track per scene layer,
/// gradient bars, playhead at the current frame, transport.
fn timeline_panel(state: &IdeState) -> Option<El> {
    let info = state.active_tab()?.info.as_ref()?;
    let (fps, frames) = info.animation?;
    let fraction = if frames > 1 {
        state.frame as f32 / (frames - 1) as f32
    } else {
        0.0
    };
    let track_colors: [Color; 4] = [
        theme::violet(),
        theme::cyan(),
        theme::pink(),
        theme::amber(),
    ];
    let mut tracks = col().gap(5.0).grow(1.0).min_w(0.0);
    let layers: Vec<(String, String, f32)> = if info.layers.is_empty() {
        vec![(info.name.clone(), "normal".to_string(), 1.0)]
    } else {
        info.layers.clone()
    };
    for (index, (name, blend, opacity)) in layers.iter().take(3).enumerate() {
        let color = track_colors[index % track_colors.len()];
        tracks = tracks.child(
            row()
                .items_center()
                .gap(10.0)
                .child(
                    row()
                        .items_center()
                        .gap(6.0)
                        .w(128.0)
                        .child(icon(&theme::LAYERS, 13.0).color(color))
                        .child(txt(name.clone(), theme::small(), theme::muted()).truncate()),
                )
                .child(
                    el().grow(1.0)
                        .h(18.0)
                        .radius(6.0)
                        .fill(color.alpha(0.16))
                        .border(1.0, color.alpha(0.45))
                        .clip_rounded(6.0)
                        .cursor(Cursor::Pointer)
                        .label(format!("Track {name}"))
                        .help(format!("{blend} · opacity {opacity:.2} — drag to scrub"))
                        .on_drag(move |state: &mut IdeState, drag, _tx: &mut Tx| {
                            if drag.w > 0.0 {
                                state.scrub_to(drag.x / drag.w);
                            }
                        })
                        .child(
                            el().h(18.0)
                                .radius(6.0)
                                .linear_gradient(
                                    std::f32::consts::FRAC_PI_2,
                                    [
                                        (0.0, color.alpha(0.85 * opacity.clamp(0.3, 1.0))),
                                        (1.0, color.alpha(0.3 * opacity.clamp(0.3, 1.0))),
                                    ],
                                )
                                .w(460.0),
                        ),
                ),
        );
    }
    Some(
        col()
            .h(118.0)
            .gap(8.0)
            .padding(10.0)
            .px(14.0)
            .fill(theme::panel())
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
            .child(
                row()
                    .items_center()
                    .gap(10.0)
                    .child(caption("Timeline"))
                    .child(
                        icon_button(
                            if state.playing {
                                &theme::PAUSE
                            } else {
                                &theme::PLAY
                            },
                            if state.playing { "Pause" } else { "Play" },
                            state.playing,
                            state.accent,
                        )
                        .key("timeline-play")
                        .on_press(|state: &mut IdeState, tx: &mut Tx| {
                            let clock = tx.clock();
                            state.toggle_play(clock);
                        }),
                    )
                    .child(
                        el().grow(1.0)
                            .h(22.0)
                            .center_y()
                            .cursor(Cursor::Pointer)
                            .label("Animation scrub bar")
                            .on_drag(move |state: &mut IdeState, drag, _tx: &mut Tx| {
                                if drag.w > 0.0 {
                                    state.scrub_to(drag.x / drag.w);
                                }
                            })
                            .child(
                                el().w(300.0).h(5.0).radius(999.0).fill(theme::panel3()).child(
                                    el().w((300.0 * fraction).max(6.0))
                                        .h(5.0)
                                        .radius(999.0)
                                        .linear_gradient(
                                            std::f32::consts::FRAC_PI_2,
                                            theme::prism_stops(),
                                        ),
                                ),
                            ),
                    )
                    .child(badge(
                        format!(
                            "Frame {:03} / {} · {:.2}s · {:.0} fps",
                            state.frame,
                            frames,
                            state.frame as f32 / fps.max(1.0),
                            fps
                        ),
                        Some(theme::cyan()),
                    )),
            )
            .child(tracks),
    )
}

fn bottom_panel(state: &IdeState) -> El {
    let accent = state.accent;
    let errors = state
        .active_tab()
        .map(|t| t.diagnostics.iter().filter(|d| d.severity == 1).count())
        .unwrap_or(0);
    let mut header = row()
        .items_center()
        .gap(4.0)
        .padding(5.0)
        .px(10.0)
        .fill(theme::panel())
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line());
    for (tab, label) in [
        (BottomTab::Problems, format!("OUTPUT · Problems ({errors})")),
        (BottomTab::Ir, "IR & Bytecode".to_string()),
        (BottomTab::Profile, "Profile".to_string()),
        (BottomTab::Export, "Export".to_string()),
    ] {
        let active = state.bottom_tab == tab && state.bottom_open;
        header = header.child(
            col()
                .radius(7.0)
                .fill(if active {
                    theme::violet().alpha(0.18)
                } else {
                    Color::TRANSPARENT
                })
                .hover(Color::WHITE.alpha(0.05))
                .cursor(Cursor::Pointer)
                .label(label.clone())
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                    if state.bottom_tab == tab {
                        state.bottom_open = !state.bottom_open;
                    } else {
                        state.bottom_tab = tab;
                        state.bottom_open = true;
                    }
                })
                .child(
                    txt(
                        label,
                        theme::small(),
                        if active {
                            theme::text()
                        } else {
                            theme::muted()
                        },
                    )
                    .padding(5.0)
                    .px(11.0),
                )
                .children(if active {
                    vec![
                        el().h(2.0)
                            .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops()),
                    ]
                } else {
                    Vec::new()
                }),
        );
    }
    header = header
        .child(el().grow(1.0))
        .child(
            chip("Format".to_string(), false, accent)
                .help("Format document (Shift+Alt+F)")
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.format_active()),
        )
        .child(
            chip(
                if state.bottom_open {
                    "Hide".to_string()
                } else {
                    "Show".to_string()
                },
                false,
                accent,
            )
            .on_press(|state: &mut IdeState, _tx: &mut Tx| state.bottom_open = !state.bottom_open),
        );
    let mut panel = col().fill(theme::panel()).child(header);
    if state.bottom_open {
        panel = panel.child(
            col()
                .h(BOTTOM_H - 44.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(match state.bottom_tab {
                    BottomTab::Problems => problems_body(state),
                    BottomTab::Ir => ir_body(state),
                    BottomTab::Profile => profile_body(state),
                    BottomTab::Export => export_body(state),
                }),
        );
    }
    panel
}

fn problems_body(state: &IdeState) -> El {
    let accent = state.accent;
    let mut body = col().gap(4.0).padding(10.0);
    let Some(tab) = state.active_tab() else {
        return body;
    };
    if tab.diagnostics.is_empty() && tab.lint.is_empty() {
        if let Some(info) = &tab.info {
            body = body.child(
                row()
                    .items_center()
                    .gap(8.0)
                    .child(icon(&theme::CHECK, 15.0).color(theme::green()))
                    .child(txt(
                        format!(
                            "Compiled in {:.1} ms — 0 errors, 0 warnings",
                            info.compile_ms
                        ),
                        theme::body(),
                        theme::muted(),
                    )),
            );
            body = body.child(txt(
                format!(
                    "{} pass · preview {}x{} · scene {}x{} · seed {} · render {:.1} ms",
                    info.backend_used,
                    info.preview_w,
                    info.preview_h,
                    info.width,
                    info.height,
                    info.seed,
                    info.render_ms
                ),
                theme::small(),
                theme::faint(),
            ));
            return body;
        }
        return body.child(
            row()
                .items_center()
                .gap(8.0)
                .child(icon(&theme::CHECK, 15.0).color(theme::green()))
                .child(txt(
                    "No problems. The scene compiles clean.".to_string(),
                    theme::body(),
                    theme::muted(),
                )),
        );
    }
    for (index, diag) in tab.diagnostics.iter().enumerate() {
        let color = if diag.severity == 1 {
            theme::red()
        } else {
            theme::amber()
        };
        let mut row_el = row()
            .items_center()
            .gap(9.0)
            .padding(7.0)
            .px(10.0)
            .radius(8.0)
            .fill(theme::panel2())
            .border(1.0, color.alpha(0.35))
            .hover(Color::WHITE.alpha(0.04))
            .cursor(Cursor::Pointer)
            .label(format!("Problem {}", diag.message))
            .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.goto_diagnostic(index))
            .child(icon(&theme::WARN, 14.0).color(color))
            .child(
                txt(
                    format!("{}:{}  {}", diag.line + 1, diag.col + 1, diag.message),
                    theme::body(),
                    theme::text(),
                )
                .grow(1.0)
                .truncate(),
            );
        if let Some(code) = &diag.code {
            row_el = row_el.child(txt(code.clone(), theme::mono_small(), theme::faint()));
        }
        if let Some((title, _)) = &diag.fix {
            row_el =
                row_el.child(chip(title.clone(), true, accent).on_press(
                    move |state: &mut IdeState, _tx: &mut Tx| state.apply_quick_fix(index),
                ));
        }
        body = body.child(row_el);
    }
    for lint in &tab.lint {
        body = body.child(
            row()
                .items_center()
                .gap(9.0)
                .padding(7.0)
                .px(10.0)
                .child(icon(&theme::WARN, 14.0).color(theme::amber()))
                .child(txt(lint.clone(), theme::body(), theme::muted()).truncate()),
        );
    }
    body
}

fn mono_block(content: String) -> El {
    txt(content, theme::mono(11.5), theme::muted())
        .selectable(true)
        .padding(12.0)
}

fn ir_body(state: &IdeState) -> El {
    let Some(info) = state.active_tab().and_then(|t| t.info.as_ref()) else {
        return mono_block("Compile the scene to inspect its IR.".to_string());
    };
    col()
        .gap(6.0)
        .padding(10.0)
        .child(
            row()
                .gap(18.0)
                .child(kv("instructions", info.instructions.to_string()))
                .child(kv("registers", info.registers.to_string()))
                .child(kv(
                    "bytecode",
                    format!("{} B (.pfc v4)", info.bytecode_bytes),
                ))
                .child(kv(
                    "frame hash",
                    info.frame_hash[..info.frame_hash.len().min(16)].to_string(),
                )),
        )
        .child(mono_block(info.ir_text.clone()))
}

fn profile_body(state: &IdeState) -> El {
    let Some(info) = state.active_tab().and_then(|t| t.info.as_ref()) else {
        return mono_block("Compile the scene to see timings.".to_string());
    };
    let mut rows = vec![
        kv("backend", info.backend_used.clone()),
        kv("compile", format!("{:.2} ms", info.compile_ms)),
        kv("preview render", format!("{:.2} ms", info.render_ms)),
        kv(
            "preview size",
            format!("{}x{}", info.preview_w, info.preview_h),
        ),
        kv("scene size", format!("{}x{}", info.width, info.height)),
    ];
    for (feature, vm, gpu, jit) in crate::script::backend_capabilities() {
        rows.push(kv(feature, format!("VM {vm} · GPU {gpu} · JIT {jit}")));
    }
    col()
        .gap(10.0)
        .padding(10.0)
        .child(section("Timings & backends", rows))
        .child(section(
            "Optimizer (O2)",
            vec![mono_block(info.optimize_text.clone())],
        ))
        .child(section(
            "Program",
            vec![mono_block(info.inspect_text.clone())],
        ))
}

fn format_chips(state: &IdeState) -> El {
    let mut row_el = row().gap(5.0).flex_wrap();
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Tiff,
        ImageFormat::Bmp,
    ] {
        let active = state.export_format == format;
        row_el = row_el.child(
            chip(format.extension().to_uppercase(), active, state.accent)
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.export_format = format),
        );
    }
    row_el
}

fn export_body(state: &IdeState) -> El {
    let accent = state.accent;
    let kit = theme::kit(accent);
    col()
        .gap(10.0)
        .padding(10.0)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(caption("Format"))
                .child(format_chips(state))
                .child(caption("JPEG quality"))
                .child(
                    Slider::new("export-quality", state.export_quality)
                        .range(1.0..=100.0)
                        .hide_label()
                        .value_text(format!("{:.0}", state.export_quality))
                        .width(150.0)
                        .on_change(|state: &mut IdeState, value, _done| {
                            state.export_quality = value;
                        })
                        .build(&kit),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(caption("Image"))
                .child(field(
                    &state.export_path,
                    "export-path",
                    "Export path",
                    "output/prismforge.png",
                    |state: &mut IdeState| &mut state.export_path,
                ))
                .child(
                    primary_button(&theme::EXPORT, "Export image", accent).on_press(
                        |state: &mut IdeState, _tx: &mut Tx| {
                            if state.workspace == Workspace::Generators {
                                state.export_generator_now();
                            } else {
                                state.export_script_now();
                            }
                        },
                    ),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(caption("Sequence"))
                .child(field(
                    &state.sequence_pattern,
                    "sequence-pattern",
                    "Sequence pattern",
                    "frames/frame-{frame:04}.png",
                    |state: &mut IdeState| &mut state.sequence_pattern,
                ))
                .child(
                    ghost_button(&theme::PLAY, "Export sequence").on_press(
                        |state: &mut IdeState, _tx: &mut Tx| state.export_sequence_now(),
                    ),
                ),
        )
        .child(txt(
            "Generator exports also write a .manifest.json sidecar (seed, palette, settings, blake3). Script exports render at scene resolution."
                .to_string(),
            theme::small(),
            theme::faint(),
        ))
}

fn hex_color(hex: &str) -> Color {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x888888);
    Color::srgb(value)
}

/// Palette swatch chips with hex labels (concept PALETTE row).
fn palette_swatches(hexes: &[String]) -> El {
    let mut row_el = row().gap(6.0).flex_wrap();
    for hex in hexes.iter().take(6) {
        let color = hex_color(hex);
        let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x888888);
        let luminance = ((value >> 16) & 0xff) * 3 + ((value >> 8) & 0xff) * 6 + (value & 0xff);
        let ink = if luminance > 1400 {
            Color::srgb(0x14102a)
        } else {
            Color::WHITE.alpha(0.92)
        };
        row_el = row_el.child(
            el().w(58.0)
                .h(40.0)
                .radius(9.0)
                .fill(color)
                .border(1.0, theme::line())
                .center()
                .label(format!("Palette colour {hex}"))
                .help(hex.clone())
                .child(txt(hex.to_uppercase(), theme::mono_small(), ink)),
        );
    }
    row_el
}

/// Hex colours declared in the source palette block, else the
/// named library palette the scene references.
fn scene_palette_hexes(state: &IdeState) -> (String, Vec<String>) {
    if let Some(tab) = state.active_tab() {
        let mut hexes: Vec<String> = Vec::new();
        for token in tab
            .edit
            .text
            .split(|c: char| !(c.is_ascii_hexdigit() || c == '#'))
        {
            if token.len() == 7 && token.starts_with('#') && !hexes.contains(&token.to_string()) {
                hexes.push(token.to_string());
            }
        }
        if hexes.len() >= 2 {
            let name = tab
                .info
                .as_ref()
                .and_then(|i| i.palettes.first().cloned())
                .unwrap_or_else(|| "scene".to_string());
            return (name, hexes);
        }
        if let Some(name) = tab.info.as_ref().and_then(|i| i.palettes.first()) {
            if let Some(palette) = find_palette(name) {
                return (
                    palette.name.to_string(),
                    palette.hex.iter().map(|h| h.to_string()).collect(),
                );
            }
        }
    }
    (String::new(), Vec::new())
}

fn preview_canvas(
    pixels: &rune::Pixels,
    size: (u32, u32),
    zoom: f32,
    pan: [f32; 2],
    label: &str,
    width: f32,
    badges: Vec<(String, Option<Color>, bool)>,
) -> El {
    let height = width * 9.0 / 16.0;
    let image_w = width * zoom;
    let image_h = height * zoom;
    let left = (width - image_w) / 2.0 + pan[0];
    let top = (height - image_h) / 2.0 + pan[1];
    // Gradient shell approximates the concept's prism edge glow.
    let mut canvas = el()
        .size(width, height)
        .radius(14.0)
        .fill(Color::srgb(0x05050d))
        .border(1.0, theme::violet().alpha(0.45))
        .shadow(0.0, 18.0, theme::violet().alpha(0.22))
        .clip_rounded(14.0)
        .cursor(Cursor::Grab)
        .label(label.to_string())
        .on_drag(|state: &mut IdeState, drag, _tx: &mut Tx| {
            if drag.phase == Phase::Move {
                state.pan[0] += drag.dx;
                state.pan[1] += drag.dy;
            }
        })
        .on_wheel(|state: &mut IdeState, event, _tx: &mut Tx| {
            state.zoom = (state.zoom * (1.0 - event.dy * 0.001)).clamp(0.5, 6.0);
            true
        });
    if size.0 > 0 {
        canvas = canvas.child(
            el().size(image_w, image_h)
                .absolute(left, top)
                .pixels(pixels),
        );
    } else {
        canvas = canvas.child(el().size(width, height).center().child(txt(
            "No preview yet — press Render".to_string(),
            theme::body(),
            theme::faint(),
        )));
    }
    for (text_label, dot_color, right) in badges {
        let badge_w = 26.0 + text_label.len() as f32 * 6.4;
        let x = if right {
            (width - badge_w - 10.0).max(10.0)
        } else {
            10.0
        };
        canvas = canvas.child(el().absolute(x, 10.0).child(badge(text_label, dot_color)));
    }
    canvas
}

fn param_controls(state: &IdeState, track_w: f32) -> Vec<El> {
    let Some(tab) = state.active_tab() else {
        return Vec::new();
    };
    if tab.params.is_empty() {
        return vec![txt(
            "Declare a param with a range to get live sliders here."
                .to_string(),
            theme::small(),
            theme::faint(),
        )];
    }
    let mut rows = Vec::new();
    for (index, param) in tab.params.iter().enumerate() {
        if param.is_slider() {
            let (min, max, value) = (param.min, param.max, param.value);
            let fraction = if max > min {
                (value - min) / (max - min)
            } else {
                0.0
            };
            let value_text = if param.ty == "int" {
                format!("{:.0}", value)
            } else {
                format!("{value:.2}")
            };
            rows.push(gradient_slider(
                pretty_name(&param.name),
                value_text,
                fraction,
                is_warm(&param.name),
                track_w,
                move |state: &mut IdeState, fraction, _settled| {
                    if let Some(tab) = state.tabs.get_mut(state.active) {
                        if let Some(param) = tab.params.get_mut(index) {
                            param.value = min + fraction * (max - min);
                        }
                    }
                    state.request_render();
                },
            ));
        } else if param.ty == "bool" {
            let on = param.value > 0.5;
            rows.push(
                row()
                    .justify_between()
                    .items_center()
                    .child(txt(
                        pretty_name(&param.name),
                        theme::label(),
                        theme::muted(),
                    ))
                    .child(
                        chip(
                            if on { "true".into() } else { "false".into() },
                            on,
                            state.accent,
                        )
                        .on_press(
                            move |state: &mut IdeState, _tx: &mut Tx| {
                                if let Some(tab) = state.tabs.get_mut(state.active) {
                                    if let Some(param) = tab.params.get_mut(index) {
                                        param.value = if param.value > 0.5 { 0.0 } else { 1.0 };
                                    }
                                }
                                state.render_now();
                            },
                        ),
                    ),
            );
        } else {
            rows.push(kv(&param.name, format!("{} = {}", param.ty, param.default)));
        }
    }
    rows
}

fn backend_segment(state: &IdeState) -> El {
    let mut backends = row()
        .gap(4.0)
        .padding(3.0)
        .radius(10.0)
        .fill(theme::panel())
        .border(1.0, theme::line());
    for backend in [Backend::Cpu, Backend::Gpu, Backend::Jit, Backend::Auto] {
        let active = state.backend == backend;
        backends = backends.child(
            el().padding(4.0)
                .px(10.0)
                .radius(7.0)
                .fill(if active {
                    theme::violet().alpha(0.28)
                } else {
                    Color::TRANSPARENT
                })
                .hover(Color::WHITE.alpha(0.06))
                .cursor(Cursor::Pointer)
                .label(format!("Backend {}", backend.label()))
                .help(format!("{} — {}", backend.label(), backend.availability()))
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                    state.backend = backend;
                    state.status =
                        format!("backend {} ({})", backend.label(), backend.availability());
                    state.render_now();
                })
                .child(txt(
                    backend.label().to_string(),
                    theme::small(),
                    if active {
                        theme::text()
                    } else {
                        theme::muted()
                    },
                )),
        );
    }
    backends
}

fn script_inspector(state: &IdeState, win_w: f32) -> El {
    let accent = state.accent;
    let width = inspector_w(win_w);
    let inner = width - 24.0;
    let track_w = (inner - 26.0 - 88.0 - 56.0 - 20.0).max(90.0);
    let info = state.active_tab().and_then(|t| t.info.as_ref());
    let mut resolutions = row().gap(5.0);
    for (w, h) in [(480u32, 270u32), (640, 360), (960, 540)] {
        let active = state.preview_res == (w, h);
        resolutions = resolutions.child(chip(format!("{w}x{h}"), active, accent).on_press(
            move |state: &mut IdeState, _tx: &mut Tx| {
                state.preview_res = (w, h);
                state.render_now();
            },
        ));
    }
    let mut sections: Vec<El> = Vec::new();
    let mut param_rows = param_controls(state, track_w);
    if let Some(info) = info {
        param_rows.push(
            row()
                .items_center()
                .gap(10.0)
                .child(txt("Seed".to_string(), theme::label(), theme::muted()).w(88.0))
                .child(
                    el().grow(1.0)
                        .padding(7.0)
                        .px(11.0)
                        .radius(9.0)
                        .fill(theme::panel())
                        .border(1.0, theme::line())
                        .child(txt(
                            info.seed.to_string(),
                            theme::mono_small(),
                            theme::text(),
                        )),
                )
                .child(badge(format!("{}x{}", info.width, info.height), None)),
        );
    }
    sections.push(section("Parameters", param_rows));
    let (palette_name, palette_hexes) = scene_palette_hexes(state);
    if !palette_hexes.is_empty() {
        sections.push(section(
            &format!("Palette · {palette_name}"),
            vec![palette_swatches(&palette_hexes)],
        ));
    }
    sections.push(
        row()
            .gap(8.0)
            .child(
                primary_button(&theme::EXPORT, "Export PNG", accent)
                    .grow(1.0)
                    .on_press(|state: &mut IdeState, _tx: &mut Tx| state.export_script_now()),
            )
            .child(ghost_button(&theme::COPY, "Save .pf").on_press(
                |state: &mut IdeState, tx: &mut Tx| {
                    if !state.save_active() {
                        save_file_dialog(state, tx);
                    }
                },
            )),
    );
    if let Some(hover) = &state.hover_text {
        sections.push(section(
            "Hover",
            vec![txt(hover.clone(), theme::mono_small(), theme::text())],
        ));
    }
    if let Some(info) = info {
        let mut scene_rows = vec![
            kv("scene", info.name.clone()),
            kv("resolution", format!("{}x{}", info.width, info.height)),
            kv("seed", info.seed.to_string()),
            kv("backend", info.backend_used.clone()),
            kv("compile", format!("{:.1} ms", info.compile_ms)),
            kv("render", format!("{:.1} ms", info.render_ms)),
        ];
        if let Some(export) = &info.export {
            scene_rows.push(kv("export", export.clone()));
        }
        if let Some(sequence) = &info.export_sequence {
            scene_rows.push(kv("sequence", sequence.clone()));
        }
        for palette in &info.palettes {
            scene_rows.push(kv("palette", palette.clone()));
        }
        sections.push(section("Scene", scene_rows));
        if !info.layers.is_empty() {
            let layers = info
                .layers
                .iter()
                .map(|(name, blend, opacity)| {
                    row()
                        .justify_between()
                        .child(
                            row()
                                .items_center()
                                .gap(7.0)
                                .child(icon(&theme::LAYERS, 13.0).color(theme::violet()))
                                .child(txt(name.clone(), theme::body(), theme::text())),
                        )
                        .child(txt(
                            format!("{blend} · {opacity:.2}"),
                            theme::mono_small(),
                            theme::muted(),
                        ))
                })
                .collect();
            sections.push(section("Layers", layers));
        }
        if !info.effects.is_empty() || !info.metadata.is_empty() {
            let mut rows: Vec<El> = info
                .effects
                .iter()
                .map(|(name, value)| kv(name, format!("{value:.3}")))
                .collect();
            for (key, value) in &info.metadata {
                rows.push(kv(key, value.clone()));
            }
            sections.push(section("Effects & metadata", rows));
        }
    }
    let badges: Vec<(String, Option<Color>, bool)> = match info {
        Some(info) => vec![
            (format!("{} x {}", info.width, info.height), None, false),
            (
                format!("{}  {:.0}ms", info.backend_used, info.render_ms),
                Some(theme::green()),
                true,
            ),
        ],
        None => Vec::new(),
    };
    col()
        .w(width)
        .fill(theme::panel())
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::line())
        .child(
            col()
                .gap(9.0)
                .padding(12.0)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(dot(theme::green(), 8.0))
                        .child(caption("Live preview"))
                        .child(el().grow(1.0))
                        .child(txt(
                            if state.rendering {
                                "rendering…".to_string()
                            } else {
                                format!("{}x{}", state.preview_size.0, state.preview_size.1)
                            },
                            theme::mono_small(),
                            theme::faint(),
                        )),
                )
                .child(preview_canvas(
                    &state.preview,
                    state.preview_size,
                    state.zoom,
                    state.pan,
                    "Scene preview. Drag to pan, scroll to zoom.",
                    inner,
                    badges,
                ))
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(resolutions)
                        .child(el().grow(1.0))
                        .child(chip("Fit".to_string(), false, accent).on_press(
                            |state: &mut IdeState, _tx: &mut Tx| {
                                state.zoom = 1.0;
                                state.pan = [0.0, 0.0];
                            },
                        )),
                )
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(caption("Backend"))
                        .child(backend_segment(state)),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(col().gap(10.0).padding(12.0).pt(0.0).children(sections)),
        )
}

fn palette_dots(palette_id: &str) -> El {
    let mut row_el = row().gap(4.0);
    if let Some(palette) = find_palette(palette_id) {
        for hex in palette.hex.iter().take(5) {
            row_el = row_el.child(
                el().size(13.0, 13.0)
                    .radius(999.0)
                    .fill(hex_color(hex))
                    .border(1.0, theme::line()),
            );
        }
    }
    row_el
}

fn generator_card(state: &IdeState, info: &super::CatalogEntry) -> El {
    let selected = state.generators.selected == info.id;
    let id = info.id.to_string();
    let card_w = 252.0;
    let mut card = col()
        .w(card_w)
        .radius(14.0)
        .fill(theme::panel())
        .clip_rounded(14.0)
        .hover(Color::WHITE.alpha(0.04))
        .cursor(Cursor::Pointer)
        .key(format!("gen-{id}"))
        .label(format!("Generator {}", info.name))
        .help(info.description.to_string())
        .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.select_generator(&id));
    if let Some(thumb) = state.generators.thumbs.get(&info.id) {
        let mut thumb_el = el().size(card_w, 148.0).pixels(thumb);
        if selected {
            thumb_el = thumb_el.child(
                el().absolute(10.0, 10.0)
                    .child(badge("Selected".to_string(), Some(theme::cyan()))),
            );
        }
        card = card.child(thumb_el);
    } else {
        card = card.child(
            el().size(card_w, 148.0)
                .center()
                .fill(theme::panel2())
                .child(icon(&theme::PRISM, 26.0).color(theme::faint())),
        );
    }
    card = card.child(
        col()
            .gap(3.0)
            .padding(11.0)
            .child(
                row()
                    .justify_between()
                    .gap(8.0)
                    .child(txt(info.name.to_string(), theme::label(), theme::text()).truncate())
                    .child(txt(
                        find_palette(&info.default_palette)
                            .map(|p| p.name.to_string())
                            .unwrap_or_default(),
                        theme::small(),
                        theme::faint(),
                    )),
            )
            .child(
                row()
                    .items_center()
                    .gap(8.0)
                    .child(
                        txt(
                            format!("{} · {}", pretty_name(&info.category), info.id),
                            theme::small(),
                            theme::faint(),
                        )
                        .grow(1.0)
                        .truncate(),
                    )
                    .child(palette_dots(&info.default_palette)),
            )
            .child(
                txt(info.description.to_string(), theme::small(), theme::muted())
                    .wrap()
                    .h(30.0),
            ),
    );
    if selected {
        // Gradient border approximation: gradient shell, 2px inset.
        el().padding(2.0)
            .radius(16.0)
            .linear_gradient(0.8, theme::prism_stops())
            .shadow(0.0, 16.0, theme::violet().alpha(0.35))
            .child(card)
    } else {
        el().padding(2.0)
            .radius(16.0)
            .fill(theme::line().alpha(0.55))
            .child(card)
    }
}

fn generator_workspace(state: &IdeState, win_w: f32, _win_h: f32) -> El {
    let accent = state.accent;
    let gens = &state.generators;
    let width = inspector_w(win_w);
    let inner = width - 24.0;
    let track_w = (inner - 26.0 - 88.0 - 56.0 - 20.0).max(90.0);
    // Header + category pills (concept gallery layout).
    let visible = gens.visible();
    let mut pills = row().gap(6.0).flex_wrap();
    pills = pills.child(
        chip(
            format!("All · {}", gens.catalog.entries.len()),
            gens.category == "All",
            accent,
        )
        .on_press(|state: &mut IdeState, _tx: &mut Tx| state.set_generator_category("All")),
    );
    for (category, count) in gens.categories() {
        let active = gens.category == category;
        let category_clone = category.clone();
        pills = pills.child(
            chip(
                format!("{} · {count}", pretty_name(&category)),
                active,
                accent,
            )
            .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                state.set_generator_category(&category_clone);
            }),
        );
    }
    let mut sources = row().gap(5.0);
    for source in [
        super::CatalogSource::GeneratorExamples,
        super::CatalogSource::ExampleFiles,
    ] {
        let active = gens.catalog.source == source;
        sources = sources.child(
            chip(source.label().to_string(), active, accent)
                .key(format!("catalog-{}", source.label()))
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                    state.set_catalog_source(source);
                }),
        );
    }
    let mut grid = col().gap(12.0).padding(16.0);
    grid = grid
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(
                    col()
                        .gap(2.0)
                        .child(txt("Gallery".to_string(), theme::title(), theme::text()))
                        .child(txt(
                            format!(
                                "Procedural generations · {} designs · {} palettes · rendered by the engine",
                                gens.catalog.entries.len(),
                                PALETTES.len()
                            ),
                            theme::small(),
                            theme::faint(),
                        )),
                )
                .child(el().grow(1.0))
                .child(
                    row()
                        .items_center()
                        .gap(7.0)
                        .w(240.0)
                        .child(icon(&theme::SEARCH, 14.0).color(theme::faint()))
                        .child(field(
                            &gens.search,
                            "generator-search",
                            "Search generators",
                            "Search name or keyword",
                            |state: &mut IdeState| &mut state.generators.search,
                        )),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(caption("Catalog"))
                .child(sources),
        )
        .child(pills)
        .child(txt(
            format!(
                "{} designs · {} thumbnails cached",
                visible.len(),
                gens.thumbs.len()
            ),
            theme::small(),
            theme::faint(),
        ));
    let mut cards = row().gap(14.0).flex_wrap();
    for info in &visible {
        cards = cards.child(generator_card(state, info));
    }
    grid = grid.child(cards);
    // DETAILS inspector.
    let mut detail_sections: Vec<El> = Vec::new();
    if let Some(info) = gens.selected_info() {
        detail_sections.push(
            col()
                .gap(3.0)
                .child(txt(info.name.to_string(), theme::heading(), theme::text()))
                .child(txt(
                    format!("{} · {}", pretty_name(&info.category), info.title),
                    theme::small(),
                    theme::faint(),
                ))
                .child(txt(info.description.clone(), theme::small(), theme::muted()).wrap())
                .child(kv("id", info.id.to_string()))
                .child(kv("keywords", info.keywords.join(", "))),
        );
    }
    let active_palette = if gens.palette.is_empty() {
        gens.selected_info()
            .map(|i| i.default_palette.clone())
            .unwrap_or_default()
    } else {
        gens.palette.clone()
    };
    if let Some(palette) = find_palette(&active_palette) {
        detail_sections.push(section(
            &format!("Palette · {}", palette.name),
            vec![palette_swatches(
                &palette
                    .hex
                    .iter()
                    .map(|h| h.to_string())
                    .collect::<Vec<_>>(),
            )],
        ));
    }
    let mut palette_grid = row().gap(4.0).flex_wrap();
    for palette in PALETTES {
        let active = gens.palette == palette.id;
        let stops: Vec<(f32, Color)> = palette
            .hex
            .iter()
            .enumerate()
            .map(|(i, hex)| {
                (
                    i as f32 / (palette.hex.len().max(2) - 1) as f32,
                    hex_color(hex),
                )
            })
            .collect();
        let palette_id = palette.id.to_string();
        palette_grid = palette_grid.child(
            el().w(36.0)
                .h(18.0)
                .radius(7.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, &stops)
                .border(
                    if active { 2.0 } else { 1.0 },
                    if active { theme::cyan() } else { theme::line() },
                )
                .cursor(Cursor::Pointer)
                .label(format!("Palette {}", palette.name))
                .help(palette.name.to_string())
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                    state.generators.palette = palette_id.clone();
                    state.render_generator_now();
                }),
        );
    }
    detail_sections.push(section("All palettes", vec![palette_grid]));
    let grade: Vec<El> = [
        ("exposure", gens.exposure, -2.0, 2.0),
        ("contrast", gens.contrast, 0.4, 1.8),
        ("saturation", gens.saturation, 0.0, 2.0),
        ("vignette", gens.vignette, 0.0, 0.8),
        ("bloom", gens.bloom, 0.0, 0.8),
    ]
    .into_iter()
    .map(|(name, value, min, max)| {
        gradient_slider(
            pretty_name(name),
            format!("{value:.2}"),
            (value - min) / (max - min),
            is_warm(name),
            track_w,
            move |state: &mut IdeState, fraction, settled| {
                let value = min + fraction * (max - min);
                match name {
                    "exposure" => state.generators.exposure = value,
                    "contrast" => state.generators.contrast = value,
                    "saturation" => state.generators.saturation = value,
                    "vignette" => state.generators.vignette = value,
                    _ => state.generators.bloom = value,
                }
                if settled {
                    state.render_generator_now();
                }
            },
        )
    })
    .collect();
    detail_sections.push(section("Parameters", grade));
    let profiles = [
        "luxury",
        "cinematic",
        "minimalist",
        "corporate",
        "futuristic",
        "nature",
        "editorial",
        "elegant",
        "pastel",
        "vibrant",
        "dark-premium",
        "high-key",
        "low-key",
        "scientific",
        "abstract-math",
        "product-display",
        "organic",
        "experimental",
    ];
    let mut profile_chips = row().gap(5.0).flex_wrap();
    profile_chips = profile_chips.child(
        chip("none".to_string(), gens.profile.is_none(), accent).on_press(
            |state: &mut IdeState, _tx: &mut Tx| {
                state.generators.profile = None;
                state.render_generator_now();
            },
        ),
    );
    for profile in profiles {
        let active = gens.profile.as_deref() == Some(profile);
        profile_chips = profile_chips.child(chip(profile.to_string(), active, accent).on_press(
            move |state: &mut IdeState, _tx: &mut Tx| {
                state.generators.profile = Some(profile.to_string());
                state.render_generator_now();
            },
        ));
    }
    detail_sections.push(section("Profile", vec![profile_chips]));
    let mut quality_chips = row().gap(5.0).flex_wrap();
    for quality in [
        Quality::Preview,
        Quality::Standard,
        Quality::High,
        Quality::Ultra,
    ] {
        let active = gens.quality == quality;
        quality_chips = quality_chips.child(chip(format!("{quality:?}"), active, accent).on_press(
            move |state: &mut IdeState, _tx: &mut Tx| {
                state.generators.quality = quality;
                state.render_generator_now();
            },
        ));
    }
    detail_sections.push(section("Quality", vec![quality_chips]));
    detail_sections.push(
        row()
            .gap(8.0)
            .child(
                primary_button(&theme::EXPORT, "Export PNG", accent)
                    .grow(1.0)
                    .on_press(|state: &mut IdeState, _tx: &mut Tx| state.export_generator_now()),
            )
            .child(ghost_button(&theme::WAND, "Variation").on_press(
                |state: &mut IdeState, _tx: &mut Tx| {
                    state.generators.seed = state
                        .generators
                        .seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407)
                        % 1_000_000;
                    state.render_generator_now();
                },
            )),
    );

    let selected_category = gens
        .selected_info()
        .map(|i| pretty_name(&i.category))
        .unwrap_or_default();
    row()
        .grow(1.0)
        .min_w(0.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(grid),
        )
        .child(
            col()
                .w(width)
                .fill(theme::panel())
                .border_sides([0.0, 0.0, 0.0, 1.0], theme::line())
                .child(
                    col()
                        .gap(9.0)
                        .padding(12.0)
                        .child(
                            row()
                                .items_center()
                                .gap(8.0)
                                .child(caption("Details"))
                                .child(el().grow(1.0))
                                .child(
                                    icon_button(&theme::DICE, "Random seed", false, accent)
                                        .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                                            state.generators.seed = state
                                                .generators
                                                .seed
                                                .wrapping_mul(6364136223846793005)
                                                .wrapping_add(1442695040888963407)
                                                % 1_000_000;
                                            state.render_generator_now();
                                        }),
                                ),
                        )
                        .child(preview_canvas(
                            &gens.preview,
                            gens.preview_size,
                            state.zoom,
                            state.pan,
                            "Generator preview. Drag to pan, scroll to zoom.",
                            inner,
                            vec![
                                (selected_category, None, false),
                                (
                                    format!(
                                        "{}x{} · {:.0}ms",
                                        gens.preview_size.0, gens.preview_size.1, gens.render_ms
                                    ),
                                    Some(theme::green()),
                                    true,
                                ),
                            ],
                        ))
                        .child(
                            row()
                                .items_center()
                                .gap(10.0)
                                .child(
                                    txt("Seed".to_string(), theme::label(), theme::muted()).w(44.0),
                                )
                                .child(
                                    el().grow(1.0)
                                        .padding(7.0)
                                        .px(11.0)
                                        .radius(9.0)
                                        .fill(theme::panel())
                                        .border(1.0, theme::line())
                                        .child(txt(
                                            gens.seed.to_string(),
                                            theme::mono_small(),
                                            theme::text(),
                                        )),
                                )
                                .child(
                                    txt(gens.status.clone(), theme::small(), theme::faint())
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec::default())
                        .child(
                            col()
                                .gap(10.0)
                                .padding(12.0)
                                .pt(0.0)
                                .children(detail_sections),
                        ),
                ),
        )
}

fn status_bar(state: &IdeState, win_w: f32) -> El {
    let errors = state
        .active_tab()
        .map(|t| t.diagnostics.iter().filter(|d| d.severity == 1).count())
        .unwrap_or(0);
    let caret = state
        .active_tab()
        .map(|t| {
            let offset = t.edit.range().1.min(t.edit.text.len());
            let line = t.edit.line_of_byte(offset);
            let line_start = t.edit.text[..offset]
                .rfind('\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            format!("Ln {}, Col {}", line + 1, offset - line_start + 1)
        })
        .unwrap_or_default();
    let info = state.active_tab().and_then(|t| t.info.as_ref());
    let mcp_on = state.mcp_label.contains("127.0.0.1");
    let wide = win_w >= 1400.0;
    let mut bar = row()
        .h(STATUS_H)
        .items_center()
        .gap(14.0)
        .px(12.0)
        .fill(theme::panel())
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
        .child(
            row()
                .items_center()
                .gap(6.0)
                .child(
                    icon(
                        if errors > 0 {
                            &theme::WARN
                        } else {
                            &theme::CHECK
                        },
                        13.0,
                    )
                    .color(if errors > 0 {
                        theme::red()
                    } else {
                        theme::green()
                    }),
                )
                .child(txt(
                    if errors > 0 {
                        format!("{errors} error(s)")
                    } else {
                        "Ready".to_string()
                    },
                    theme::small(),
                    theme::muted(),
                )),
        )
        .child(
            txt(state.status.clone(), theme::small(), theme::muted())
                .grow(1.0)
                .truncate(),
        );
    if wide {
        if let Some(info) = info {
            bar = bar
                .child(txt(
                    format!("Seed {}", info.seed),
                    theme::mono_small(),
                    theme::faint(),
                ))
                .child(txt(
                    format!("{} x {}", info.width, info.height),
                    theme::mono_small(),
                    theme::faint(),
                ))
                .child(txt(
                    format!("{:.0} ms", info.render_ms),
                    theme::mono_small(),
                    theme::faint(),
                ));
        }
    }
    bar.child(txt(caret, theme::mono_small(), theme::faint()))
        .child(
            row()
                .items_center()
                .gap(6.0)
                .padding(3.0)
                .px(9.0)
                .radius(999.0)
                .fill(if mcp_on {
                    theme::green().alpha(0.14)
                } else {
                    theme::panel2()
                })
                .border(
                    1.0,
                    if mcp_on {
                        theme::green().alpha(0.5)
                    } else {
                        theme::line()
                    },
                )
                .cursor(Cursor::Pointer)
                .label("MCP status")
                .help("Live MCP control — click for endpoint")
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.mcp_status_click())
                .child(dot(
                    if mcp_on {
                        theme::green()
                    } else {
                        theme::faint()
                    },
                    7.0,
                ))
                .child(txt(
                    state.mcp_label.clone(),
                    theme::mono_small(),
                    if mcp_on {
                        theme::green()
                    } else {
                        theme::muted()
                    },
                )),
        )
        .child(txt(
            format!("{} backend", state.backend.label()),
            theme::small(),
            theme::cyan(),
        ))
        .child(
            row()
                .items_center()
                .gap(5.0)
                .child(icon(&theme::PRISM, 13.0).color(theme::violet()))
                .child(txt(
                    "PrismForge".to_string(),
                    theme::small(),
                    theme::faint(),
                )),
        )
}

fn overlay_shell(
    win_w: f32,
    win_h: f32,
    width: f32,
    top: f32,
    card: El,
    dismiss: fn(&mut IdeState),
) -> El {
    el().absolute(0.0, 0.0)
        .size(win_w, win_h)
        .fill(Color::BLACK.alpha(0.55))
        .modal(true, dismiss)
        .child(
            el().absolute((win_w - width) / 2.0, top)
                .w(width)
                .child(card),
        )
}

fn gradient_shell(card: El) -> El {
    el().padding(1.5)
        .radius(17.0)
        .linear_gradient(0.8, theme::prism_stops())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.6))
        .child(card)
}

fn command_palette(state: &IdeState, win_w: f32, win_h: f32) -> El {
    let commands = state.filtered_commands();
    let mut list = col().gap(2.0).padding(8.0);
    if commands.is_empty() {
        list = list.child(txt(
            "No matching commands.".to_string(),
            theme::body(),
            theme::faint(),
        ));
    }
    for (index, command) in commands.iter().enumerate() {
        let active = index == state.palette_index;
        let id = command.id;
        let mut row_el = row()
            .items_center()
            .gap(10.0)
            .padding(9.0)
            .px(12.0)
            .radius(9.0)
            .hover(Color::WHITE.alpha(0.05))
            .cursor(Cursor::Pointer)
            .key(format!("command-{id}"))
            .label(command.title.to_string())
            .on_press(move |state: &mut IdeState, tx: &mut Tx| state.run_command(id, tx))
            .child(icon(&theme::WAND, 14.0).color(if active {
                Color::WHITE
            } else {
                theme::faint()
            }))
            .child(txt(command.title.to_string(), theme::body(), theme::text()).grow(1.0));
        if !command.hint.is_empty() {
            row_el = row_el.child(
                txt(
                    command.hint.to_string(),
                    theme::mono_small(),
                    theme::muted(),
                )
                .padding(2.0)
                .px(7.0)
                .radius(6.0)
                .fill(theme::panel().alpha(0.7))
                .border(1.0, theme::line()),
            );
        }
        if active {
            row_el = row_el.linear_gradient(std::f32::consts::FRAC_PI_2, theme::primary_stops());
        }
        list = list.child(row_el);
    }
    let card = col()
        .radius(16.0)
        .fill(theme::glass_strong())
        .clip_rounded(16.0)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .padding(13.0)
                .child(icon(&theme::SEARCH, 16.0).color(theme::cyan()))
                .child(
                    text_input(&state.palette_query, theme::heading())
                        .key("command-palette-input")
                        .label("Command palette")
                        .single_line()
                        .placeholder("Type a command…".to_string(), theme::faint())
                        .color(theme::text())
                        .grow(1.0)
                        .on_edit(|state: &mut IdeState| &mut state.palette_query),
                )
                .child(
                    txt("Ctrl P".to_string(), theme::mono_small(), theme::muted())
                        .padding(2.0)
                        .px(7.0)
                        .radius(6.0)
                        .fill(theme::panel())
                        .border(1.0, theme::line()),
                ),
        )
        .child(
            el().h(2.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops()),
        )
        .child(list)
        .child(
            txt(
                "↑↓ navigate · Enter run · Esc close".to_string(),
                theme::small(),
                theme::faint(),
            )
            .padding(9.0)
            .px(14.0),
        );
    overlay_shell(
        win_w,
        win_h,
        640.0,
        92.0,
        gradient_shell(card),
        |state: &mut IdeState| {
            state.palette_open = false;
        },
    )
}

fn settings_overlay(state: &IdeState, win_w: f32, win_h: f32) -> El {
    let accent = state.accent;
    let mut accents = row().gap(6.0);
    for choice in [Accent::Violet, Accent::Gold, Accent::Cyan, Accent::Pink] {
        accents = accents.child(
            chip(choice.label().to_string(), accent == choice, accent)
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.accent = choice),
        );
    }
    let mut fonts = row().gap(6.0);
    for size in [12.0f32, 13.0, 14.0, 15.0] {
        fonts = fonts.child(
            chip(format!("{size:.0}pt"), state.editor_font == size, accent)
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.editor_font = size),
        );
    }
    let card = col()
        .gap(14.0)
        .padding(20.0)
        .radius(16.0)
        .fill(theme::glass_strong())
        .child(
            row()
                .items_center()
                .child(txt("Settings".to_string(), theme::title(), theme::text()).grow(1.0))
                .child(
                    icon_button(&theme::CLOSE, "Close settings", false, accent).on_press(
                        |state: &mut IdeState, _tx: &mut Tx| state.settings_open = false,
                    ),
                ),
        )
        .child(caption("Accent"))
        .child(accents)
        .child(caption("Editor font size"))
        .child(fonts)
        .child(caption("Backends in this build"))
        .child(kv("CPU", Backend::Cpu.availability().to_string()))
        .child(kv("GPU", Backend::Gpu.availability().to_string()))
        .child(kv("JIT", Backend::Jit.availability().to_string()))
        .child(txt(
            "Shortcuts: Ctrl+P commands · Ctrl+S save · Ctrl+O open · Ctrl+N new · Ctrl+F find · Ctrl+E export · Ctrl+1/2 workspaces · Ctrl+Space completion · F5 render."
                .to_string(),
            theme::small(),
            theme::faint(),
        ));
    overlay_shell(
        win_w,
        win_h,
        540.0,
        140.0,
        gradient_shell(card),
        |state: &mut IdeState| {
            state.settings_open = false;
        },
    )
}

fn completion_popup(state: &IdeState, completion: &super::Completion, win_w: f32) -> El {
    let mut list = col().gap(1.0).padding(6.0);
    for (index, item) in completion.items.iter().enumerate() {
        let active = index == completion.selected;
        let mut row_el = row()
            .items_center()
            .gap(10.0)
            .padding(6.0)
            .px(10.0)
            .radius(7.0)
            .cursor(Cursor::Pointer)
            .label(format!("Complete {}", item.label))
            .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                if let Some(completion) = &mut state.completion {
                    completion.selected = index;
                }
                state.accept_completion();
            })
            .child(txt(item.label.clone(), theme::mono_small(), theme::text()))
            .child(
                txt(item.detail.clone(), theme::small(), theme::faint())
                    .grow(1.0)
                    .truncate(),
            )
            .child(txt(item.kind.to_string(), theme::small(), theme::cyan()));
        if active {
            row_el = row_el.fill(theme::violet().alpha(0.24));
        }
        list = list.child(row_el);
    }
    let left = RAIL_W
        + if state.sidebar_open {
            sidebar_w(win_w)
        } else {
            0.0
        }
        + 70.0;
    el().absolute(left, TOP_H + 120.0)
        .w(460.0)
        .radius(12.0)
        .fill(theme::glass_strong())
        .border(1.0, theme::violet().alpha(0.45))
        .shadow(14.0, 40.0, Color::BLACK.alpha(0.55))
        .child(
            col()
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .padding(8.0)
                        .px(12.0)
                        .child(icon(&theme::WAND, 13.0).color(theme::cyan()))
                        .child(txt(
                            "Completion — Tab to accept, Esc to dismiss".to_string(),
                            theme::small(),
                            theme::muted(),
                        )),
                )
                .child(list),
        )
}
