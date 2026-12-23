//! Rune view tree for the PrismForge IDE: top bar, activity rail,
//! explorer/examples sidebar, script workspace (tabs + code editor +
//! bottom panels + preview inspector), generator browser, command
//! palette and settings overlays. All state lives in `super`; this
//! module only lays out and wires handlers.

use rune::{
    Color, Cursor, Cx, El, FileDialogOptions, Icon, Phase, ScrollSpec, TextDecoration, TextEdit,
    Tx, col, el, icon, row, text, text_input,
};
use rune_kit::{CodeEditor, Slider};

use super::theme::{self, Accent};
use super::{Backend, BottomTab, IdeState, Sidebar, Workspace, highlight_spans};
use crate::color::PALETTES;
use crate::engine::Quality;
use crate::export::ImageFormat;

const TOP_H: f32 = 50.0;
const STATUS_H: f32 = 28.0;
const RAIL_W: f32 = 54.0;
const SIDEBAR_W: f32 = 262.0;
const INSPECTOR_W: f32 = 452.0;
const BOTTOM_H: f32 = 212.0;

fn txt(content: impl Into<String>, style: rune::TextStyle, color: Color) -> El {
    text(content.into()).font(style).color(color)
}

fn caption(content: &str) -> El {
    txt(content.to_uppercase(), theme::caption(), theme::faint())
}

fn chip(label: String, active: bool, accent: Accent) -> El {
    let (fill, ink) = if active {
        (accent.color().alpha(0.18), accent.color())
    } else {
        (theme::panel2(), theme::muted())
    };
    el().padding(5.0)
        .px(9.0)
        .radius(999.0)
        .fill(fill)
        .border(
            1.0,
            if active {
                accent.color().alpha(0.55)
            } else {
                theme::line()
            },
        )
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .child(txt(label, theme::small(), ink))
}

fn icon_button(icon_ref: &'static Icon, label: &str, active: bool, accent: Accent) -> El {
    el().size(34.0, 34.0)
        .center()
        .radius(9.0)
        .fill(if active {
            accent.color().alpha(0.16)
        } else {
            Color::TRANSPARENT
        })
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .help(label.to_string())
        .child(icon(icon_ref, 17.0).color(if active {
            accent.color()
        } else {
            theme::muted()
        }))
}

fn primary_button(icon_ref: &'static Icon, label: &str, accent: Accent) -> El {
    row()
        .items_center()
        .gap(7.0)
        .padding(7.0)
        .px(14.0)
        .radius(9.0)
        .fill(accent.color())
        .hover(Color::WHITE.alpha(0.12))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .child(icon(icon_ref, 15.0).color(accent.ink()))
        .child(txt(label.to_string(), theme::label(), accent.ink()))
}

fn ghost_button(icon_ref: &'static Icon, label: &str) -> El {
    row()
        .items_center()
        .gap(7.0)
        .padding(7.0)
        .px(12.0)
        .radius(9.0)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .hover(Color::WHITE.alpha(0.06))
        .cursor(Cursor::Pointer)
        .label(label.to_string())
        .child(icon(icon_ref, 15.0).color(theme::muted()))
        .child(txt(label.to_string(), theme::label(), theme::text()))
}

fn section(title: &str, children: Vec<El>) -> El {
    col()
        .gap(8.0)
        .padding(12.0)
        .radius(12.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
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
        .fill(theme::panel2())
        .radius(8.0)
        .border(1.0, theme::line())
        .padding(7.0)
        .px(10.0)
        .grow(1.0)
        .on_edit(bind)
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
    let mut root = col()
        .size(win_w, win_h)
        .fill(theme::bg())
        .child(top_bar(state))
        .child(
            row()
                .grow(1.0)
                .min_h(0.0)
                .child(rail(state))
                .children(if state.sidebar_open {
                    vec![sidebar(state)]
                } else {
                    Vec::new()
                })
                .child(match state.workspace {
                    Workspace::Script => script_workspace(state, win_w, win_h),
                    Workspace::Generators => generator_workspace(state, win_h),
                }),
        )
        .child(status_bar(state));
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

fn top_bar(state: &IdeState) -> El {
    let accent = state.accent;
    let active_title = state
        .active_tab()
        .map(|t| {
            if t.dirty() {
                format!("{} •", t.title)
            } else {
                t.title.clone()
            }
        })
        .unwrap_or_default();
    let mut backends = row()
        .gap(4.0)
        .padding(3.0)
        .radius(10.0)
        .fill(theme::panel2())
        .border(1.0, theme::line());
    for backend in [Backend::Cpu, Backend::Gpu, Backend::Jit, Backend::Auto] {
        let active = state.backend == backend;
        backends = backends.child(
            el().padding(4.0)
                .px(10.0)
                .radius(7.0)
                .fill(if active {
                    accent.color().alpha(0.18)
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
                        accent.color()
                    } else {
                        theme::muted()
                    },
                )),
        );
    }
    col()
        .h(TOP_H)
        .child(
            row()
                .grow(1.0)
                .items_center()
                .gap(14.0)
                .px(14.0)
                .fill(theme::panel())
                .child(
                    el().size(32.0, 32.0)
                        .center()
                        .radius(9.0)
                        .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops())
                        .child(icon(&theme::PRISM, 18.0).color(Color::srgb(0x14102a))),
                )
                .child(
                    col()
                        .gap(1.0)
                        .child(txt(
                            "PrismForge IDE".to_string(),
                            theme::title(),
                            theme::text(),
                        ))
                        .child(txt(
                            match state.workspace {
                                Workspace::Script => active_title,
                                Workspace::Generators => {
                                    format!(
                                        "{} designs · 50 palettes",
                                        state.generators.catalog.entries.len()
                                    )
                                }
                            },
                            theme::small(),
                            theme::faint(),
                        )),
                )
                .child(el().grow(1.0))
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .w(340.0)
                        .padding(7.0)
                        .px(12.0)
                        .radius(9.0)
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
                                "Search commands, examples, actions…".to_string(),
                                theme::body(),
                                theme::faint(),
                            )
                            .grow(1.0),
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
                .child(backends)
                .child(
                    primary_button(&theme::RENDER, "Render", accent)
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
                ),
        )
        .child(
            el().h(2.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops()),
        )
}

fn rail(state: &IdeState) -> El {
    let accent = state.accent;
    col()
        .w(RAIL_W)
        .items_center()
        .gap(6.0)
        .py(12.0)
        .fill(theme::panel())
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::line())
        .child(
            icon_button(
                &theme::FOLDER,
                "Explorer",
                state.sidebar_open
                    && state.sidebar == Sidebar::Explorer
                    && state.workspace == Workspace::Script,
                accent,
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
            icon_button(
                &theme::CODE,
                "Script workspace",
                state.workspace == Workspace::Script,
                accent,
            )
            .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                state.workspace = Workspace::Script;
            }),
        )
        .child(
            icon_button(
                &theme::GRID,
                "Generator browser",
                state.workspace == Workspace::Generators,
                accent,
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
            icon_button(
                &theme::WAND,
                "Examples",
                state.sidebar_open && state.sidebar == Sidebar::Examples,
                accent,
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
            icon_button(&theme::GEAR, "Settings", state.settings_open, accent)
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.settings_open = true),
        )
}

fn sidebar_row(
    icon_ref: &'static Icon,
    label: String,
    detail: String,
    active: bool,
    accent: Accent,
) -> El {
    row()
        .items_center()
        .gap(8.0)
        .padding(6.0)
        .px(9.0)
        .radius(8.0)
        .fill(if active {
            accent.color().alpha(0.14)
        } else {
            Color::TRANSPARENT
        })
        .hover(Color::WHITE.alpha(0.05))
        .cursor(Cursor::Pointer)
        .child(icon(icon_ref, 14.0).color(if active {
            accent.color()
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

fn sidebar(state: &IdeState) -> El {
    let accent = state.accent;
    let mut body = col().gap(3.0).padding(10.0);
    match state.sidebar {
        Sidebar::Explorer => {
            body = body.child(caption(match &state.project_name {
                Some(name) => name.as_str(),
                None => "Project",
            }));
            if state.project_files.is_empty() {
                body = body.child(txt(
                    "No .pf files under the working directory. Open a file or pick an example."
                        .to_string(),
                    theme::small(),
                    theme::faint(),
                ));
            }
            for path in state.project_files.iter().take(60) {
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let active = state
                    .active_tab()
                    .is_some_and(|t| t.path.as_ref() == Some(path));
                let path = path.clone();
                body = body.child(
                    sidebar_row(&theme::FILE, label, String::new(), active, accent).on_press(
                        move |state: &mut IdeState, _tx: &mut Tx| {
                            state.open_path(path.clone());
                        },
                    ),
                );
            }
            body = body.child(el().h(10.0)).child(caption("Recent"));
            if state.recent.is_empty() {
                body = body.child(txt(
                    "Files you open or save appear here.".to_string(),
                    theme::small(),
                    theme::faint(),
                ));
            }
            for path in state.recent.iter().take(10) {
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let path = path.clone();
                body = body.child(
                    sidebar_row(&theme::FILE, label, String::new(), false, accent)
                        .help(path.display().to_string())
                        .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                            state.open_path(path.clone());
                        }),
                );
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
    col()
        .w(SIDEBAR_W)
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
        strip = strip.child(
            row()
                .items_center()
                .gap(7.0)
                .padding(6.0)
                .px(11.0)
                .radius(8.0)
                .fill(if active {
                    theme::panel3()
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if active {
                        accent.color().alpha(0.45)
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(Color::WHITE.alpha(0.05))
                .cursor(Cursor::Pointer)
                .key(format!("tab-{}", tab.id))
                .label(format!("Tab {}", tab.title))
                .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.select_tab(index))
                .child(icon(&theme::FILE, 13.0).color(if active {
                    accent.color()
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
                    vec![el().size(7.0, 7.0).radius(999.0).fill(accent.color())]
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
                        .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.close_tab(index))
                        .child(icon(&theme::CLOSE, 10.0).color(theme::faint())),
                ),
        );
    }
    strip.child(
        icon_button(&theme::PLUS, "New scene", false, accent)
            .on_press(|state: &mut IdeState, _tx: &mut Tx| state.new_scene()),
    )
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

fn script_workspace(state: &IdeState, _win_w: f32, win_h: f32) -> El {
    let accent = state.accent;
    let kit = theme::kit(accent);
    let tab = state.active_tab();
    let bottom_h = if state.bottom_open { BOTTOM_H } else { 36.0 };
    let find_h = if state.find_open { 48.0 } else { 0.0 };
    let sig_h = if state.signature_text.is_some() {
        28.0
    } else {
        0.0
    };
    let editor_h = (win_h - TOP_H - STATUS_H - 46.0 - find_h - sig_h - bottom_h).max(180.0);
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
            .caret_color(accent.color())
            .placeholder("Write PrismScript…  Ctrl+Space for completion")
            .key(format!("editor-{}", tab.id))
            .label("PrismScript editor")
            .build(&kit);
        center = center.child(el().fill(theme::editor_bg()).child(editor));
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
                .child(icon(&theme::CODE, 13.0).color(accent.color()))
                .child(txt(signature.clone(), theme::mono_small(), theme::text()).truncate()),
        );
    }
    center = center.child(bottom_panel(state));
    row()
        .grow(1.0)
        .min_w(0.0)
        .child(center)
        .child(script_inspector(state, win_h))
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
        (BottomTab::Problems, format!("Problems ({errors})")),
        (BottomTab::Ir, "IR & Bytecode".to_string()),
        (BottomTab::Profile, "Profile".to_string()),
        (BottomTab::Export, "Export".to_string()),
    ] {
        let active = state.bottom_tab == tab && state.bottom_open;
        header = header.child(
            el().padding(5.0)
                .px(11.0)
                .radius(7.0)
                .fill(if active {
                    accent.color().alpha(0.16)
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
                .child(txt(
                    label,
                    theme::small(),
                    if active {
                        accent.color()
                    } else {
                        theme::muted()
                    },
                )),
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
                .h(BOTTOM_H - 42.0)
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

fn preview_canvas(
    pixels: &rune::Pixels,
    size: (u32, u32),
    zoom: f32,
    pan: [f32; 2],
    label: &str,
) -> El {
    let width = INSPECTOR_W - 24.0;
    let height = width * 9.0 / 16.0;
    let image_w = width * zoom;
    let image_h = height * zoom;
    let left = (width - image_w) / 2.0 + pan[0];
    let top = (height - image_h) / 2.0 + pan[1];
    let mut canvas = el()
        .size(width, height)
        .radius(12.0)
        .fill(Color::srgb(0x05050d))
        .border(1.0, theme::line())
        .clip_rounded(12.0)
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
    canvas
}

fn timeline(state: &IdeState) -> Option<El> {
    let info = state.active_tab()?.info.as_ref()?;
    let (fps, frames) = info.animation?;
    let fraction = if frames > 1 {
        state.frame as f32 / (frames - 1) as f32
    } else {
        0.0
    };
    let width = INSPECTOR_W - 24.0;
    let track_w = width - 150.0;
    Some(
        row()
            .items_center()
            .gap(10.0)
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
                el().w(track_w)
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
                        el().w(track_w)
                            .h(5.0)
                            .radius(999.0)
                            .fill(theme::panel3())
                            .child(
                                el().w((track_w * fraction).max(5.0))
                                    .h(5.0)
                                    .radius(999.0)
                                    .linear_gradient(
                                        std::f32::consts::FRAC_PI_2,
                                        theme::prism_stops(),
                                    ),
                            ),
                    ),
            )
            .child(txt(
                format!(
                    "{}/{} · {:.2}s · {:.0}fps",
                    state.frame,
                    frames,
                    state.frame as f32 / fps.max(1.0),
                    fps
                ),
                theme::mono_small(),
                theme::muted(),
            )),
    )
}

fn param_controls(state: &IdeState) -> Vec<El> {
    let kit = theme::kit(state.accent);
    let Some(tab) = state.active_tab() else {
        return Vec::new();
    };
    if tab.params.is_empty() {
        return vec![txt(
            "Declare `param strength: float = 1.6 range(0.0, 4.0);` to get live sliders."
                .to_string(),
            theme::small(),
            theme::faint(),
        )];
    }
    let mut rows = Vec::new();
    for (index, param) in tab.params.iter().enumerate() {
        if param.is_slider() {
            rows.push(
                col()
                    .gap(2.0)
                    .child(
                        row()
                            .justify_between()
                            .child(txt(
                                format!("{}  ({})", param.name, param.ty),
                                theme::label(),
                                theme::text(),
                            ))
                            .child(txt(
                                format!("{:.3}", param.value),
                                theme::mono_small(),
                                state.accent.color(),
                            )),
                    )
                    .child(
                        Slider::new(format!("param-{index}"), param.value)
                            .range(param.min..=param.max)
                            .hide_label()
                            .fill()
                            .on_change(move |state: &mut IdeState, value, _done| {
                                if let Some(tab) = state.tabs.get_mut(state.active) {
                                    if let Some(param) = tab.params.get_mut(index) {
                                        param.value = value;
                                    }
                                }
                                state.request_render();
                            })
                            .build(&kit),
                    ),
            );
        } else if param.ty == "bool" {
            let on = param.value > 0.5;
            rows.push(
                row()
                    .justify_between()
                    .items_center()
                    .child(txt(param.name.clone(), theme::label(), theme::text()))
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

fn script_inspector(state: &IdeState, _win_h: f32) -> El {
    let accent = state.accent;
    let kit = theme::kit(accent);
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
    sections.push(section("Parameters", param_controls(state)));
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
                        .child(txt(name.clone(), theme::body(), theme::text()))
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
    col()
        .w(INSPECTOR_W)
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
                ))
                .children(timeline(state).into_iter().collect::<Vec<_>>())
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(resolutions)
                        .child(el().grow(1.0))
                        .child(caption("Zoom"))
                        .child(
                            Slider::new("preview-zoom", state.zoom)
                                .range(0.5..=4.0)
                                .hide_label()
                                .width(110.0)
                                .on_change(|state: &mut IdeState, value, _done| {
                                    state.zoom = value;
                                })
                                .build(&kit),
                        )
                        .child(chip("Fit".to_string(), false, accent).on_press(
                            |state: &mut IdeState, _tx: &mut Tx| {
                                state.zoom = 1.0;
                                state.pan = [0.0, 0.0];
                            },
                        )),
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

fn generator_card(state: &IdeState, info: &super::CatalogEntry) -> El {
    let accent = state.accent;
    let selected = state.generators.selected == info.id;
    let id = info.id.to_string();
    let mut card = col()
        .w(246.0)
        .radius(13.0)
        .fill(theme::panel())
        .border(
            1.0,
            if selected {
                accent.color()
            } else {
                theme::line()
            },
        )
        .clip_rounded(13.0)
        .hover(Color::WHITE.alpha(0.04))
        .cursor(Cursor::Pointer)
        .key(format!("gen-{id}"))
        .label(format!("Generator {}", info.name))
        .help(info.description.to_string())
        .on_press(move |state: &mut IdeState, _tx: &mut Tx| state.select_generator(&id));
    if let Some(thumb) = state.generators.thumbs.get(&info.id) {
        card = card.child(el().size(246.0, 138.0).pixels(thumb));
    } else {
        card = card.child(
            el().size(246.0, 138.0)
                .center()
                .fill(theme::panel2())
                .child(icon(&theme::PRISM, 26.0).color(theme::faint())),
        );
    }
    card.child(
        col()
            .gap(2.0)
            .padding(10.0)
            .child(
                row()
                    .justify_between()
                    .child(txt(info.name.to_string(), theme::label(), theme::text()).truncate())
                    .child(txt(
                        info.category.to_string(),
                        theme::small(),
                        accent.color(),
                    )),
            )
            .child(txt(info.description.to_string(), theme::small(), theme::faint()).truncate()),
    )
}

fn generator_workspace(state: &IdeState, _win_h: f32) -> El {
    let accent = state.accent;
    let kit = theme::kit(accent);
    let gens = &state.generators;
    // Category column
    let mut categories = col().gap(3.0).padding(10.0);
    categories = categories.child(caption("Catalog source"));
    for source in [
        super::CatalogSource::GeneratorExamples,
        super::CatalogSource::ExampleFiles,
    ] {
        let active = gens.catalog.source == source;
        categories = categories.child(
            sidebar_row(
                &theme::PRISM,
                source.label().to_string(),
                String::new(),
                active,
                accent,
            )
            .key(format!("catalog-{}", source.label()))
            .on_press(move |state: &mut IdeState, _tx: &mut Tx| {
                state.set_catalog_source(source);
            }),
        );
    }
    categories = categories.child(el().h(8.0)).child(caption("Categories"));
    let all_active = gens.category == "All";
    categories = categories.child(
        sidebar_row(
            &theme::GRID,
            "All designs".to_string(),
            gens.catalog.entries.len().to_string(),
            all_active,
            accent,
        )
        .on_press(|state: &mut IdeState, _tx: &mut Tx| state.set_generator_category("All")),
    );
    for (category, count) in gens.categories() {
        let active = gens.category == category;
        let category_clone = category.clone();
        categories = categories.child(
            sidebar_row(&theme::PALETTE, category, count.to_string(), active, accent).on_press(
                move |state: &mut IdeState, _tx: &mut Tx| {
                    state.set_generator_category(&category_clone);
                },
            ),
        );
    }
    // Grid
    let visible = gens.visible();
    let mut grid = col().gap(12.0).padding(14.0);
    grid = grid.child(
        row()
            .items_center()
            .gap(10.0)
            .child(txt(
                format!("{} designs", visible.len()),
                theme::heading(),
                theme::text(),
            ))
            .child(txt(
                format!(
                    "{} thumbnails cached · rendered by the engine",
                    gens.thumbs.len()
                ),
                theme::small(),
                theme::faint(),
            ))
            .child(el().grow(1.0))
            .child(
                row()
                    .items_center()
                    .gap(7.0)
                    .w(260.0)
                    .child(icon(&theme::SEARCH, 14.0).color(theme::faint()))
                    .child(field(
                        &gens.search,
                        "generator-search",
                        "Search generators",
                        "Search name or keyword",
                        |state: &mut IdeState| &mut state.generators.search,
                    )),
            ),
    );
    let mut current_row = row().gap(12.0).flex_wrap();
    for info in &visible {
        current_row = current_row.child(generator_card(state, info));
    }
    grid = grid.child(current_row);
    // Detail inspector
    let mut detail_sections: Vec<El> = Vec::new();
    if let Some(info) = gens.selected_info() {
        detail_sections.push(section(
            "Design",
            vec![
                kv("id", info.id.to_string()),
                kv("category", info.category.to_string()),
                kv("title", info.title.to_string()),
                txt(info.description.clone(), theme::small(), theme::muted()).wrap(),
                kv("keywords", info.keywords.join(", ")),
            ],
        ));
    }
    let mut palette_grid = row().gap(5.0).flex_wrap();
    for palette in PALETTES {
        let active = gens.palette == palette.id;
        let stops: Vec<(f32, Color)> = palette
            .hex
            .iter()
            .enumerate()
            .map(|(i, hex)| {
                let value =
                    u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x888888);
                (
                    i as f32 / (palette.hex.len().max(2) - 1) as f32,
                    Color::srgb(value),
                )
            })
            .collect();
        let palette_id = palette.id.to_string();
        palette_grid = palette_grid.child(
            el().w(76.0)
                .h(26.0)
                .radius(7.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, &stops)
                .border(
                    if active { 2.0 } else { 1.0 },
                    if active {
                        accent.color()
                    } else {
                        theme::line()
                    },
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
    detail_sections.push(section(
        &format!("Palette · {}", gens.palette),
        vec![palette_grid],
    ));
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
    let sliders: Vec<El> = [
        ("exposure", gens.exposure, -2.0, 2.0),
        ("contrast", gens.contrast, 0.4, 1.8),
        ("saturation", gens.saturation, 0.0, 2.0),
        ("vignette", gens.vignette, 0.0, 0.8),
        ("bloom", gens.bloom, 0.0, 0.8),
    ]
    .into_iter()
    .map(|(name, value, min, max)| {
        col()
            .gap(2.0)
            .child(
                row()
                    .justify_between()
                    .child(txt(name.to_string(), theme::label(), theme::text()))
                    .child(txt(
                        format!("{value:.2}"),
                        theme::mono_small(),
                        accent.color(),
                    )),
            )
            .child(
                Slider::new(format!("gen-{name}"), value)
                    .range(min..=max)
                    .hide_label()
                    .fill()
                    .on_change(move |state: &mut IdeState, value, done| {
                        match name {
                            "exposure" => state.generators.exposure = value,
                            "contrast" => state.generators.contrast = value,
                            "saturation" => state.generators.saturation = value,
                            "vignette" => state.generators.vignette = value,
                            _ => state.generators.bloom = value,
                        }
                        if done {
                            state.render_generator_now();
                        }
                    })
                    .build(&kit),
            )
    })
    .collect();
    detail_sections.push(section("Grade", sliders));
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

    row()
        .grow(1.0)
        .min_w(0.0)
        .child(
            col()
                .w(216.0)
                .fill(theme::panel())
                .border_sides([0.0, 1.0, 0.0, 0.0], theme::line())
                .child(
                    col()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec::default())
                        .child(categories),
                ),
        )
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
                .w(INSPECTOR_W)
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
                                .child(caption("Design preview"))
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
                                )
                                .child(chip(format!("seed {}", gens.seed), false, accent)),
                        )
                        .child(preview_canvas(
                            &gens.preview,
                            gens.preview_size,
                            state.zoom,
                            state.pan,
                            "Generator preview. Drag to pan, scroll to zoom.",
                        ))
                        .child(
                            row()
                                .items_center()
                                .gap(8.0)
                                .child(
                                    txt(gens.status.clone(), theme::small(), theme::faint())
                                        .grow(1.0)
                                        .truncate(),
                                )
                                .child(
                                    primary_button(&theme::EXPORT, "Export 1920x1080", accent)
                                        .on_press(|state: &mut IdeState, _tx: &mut Tx| {
                                            state.export_generator_now()
                                        }),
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

fn status_bar(state: &IdeState) -> El {
    let accent = state.accent;
    let errors = state
        .active_tab()
        .map(|t| t.diagnostics.iter().filter(|d| d.severity == 1).count())
        .unwrap_or(0);
    let caret = state
        .active_tab()
        .map(|t| {
            let offset = t.edit.range().1;
            let line = t.edit.line_of_byte(offset);
            format!("Ln {}", line + 1)
        })
        .unwrap_or_default();
    row()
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
                        "no errors".to_string()
                    },
                    theme::small(),
                    theme::muted(),
                )),
        )
        .child(
            txt(state.status.clone(), theme::small(), theme::muted())
                .grow(1.0)
                .truncate(),
        )
        .child(txt(caret, theme::mono_small(), theme::faint()))
        .child(
            txt(state.mcp_label.clone(), theme::mono_small(), theme::muted())
                .on_press(|state: &mut IdeState, _tx: &mut Tx| state.mcp_status_click()),
        )
        .child(txt(
            format!("{} backend", state.backend.label()),
            theme::small(),
            accent.color(),
        ))
        .child(txt(
            "PrismScript · .pfc v4".to_string(),
            theme::small(),
            theme::faint(),
        ))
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

fn command_palette(state: &IdeState, win_w: f32, win_h: f32) -> El {
    let accent = state.accent;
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
        list = list.child(
            row()
                .items_center()
                .gap(10.0)
                .padding(9.0)
                .px(12.0)
                .radius(9.0)
                .fill(if active {
                    accent.color().alpha(0.16)
                } else {
                    Color::TRANSPARENT
                })
                .hover(Color::WHITE.alpha(0.05))
                .cursor(Cursor::Pointer)
                .key(format!("command-{id}"))
                .label(command.title.to_string())
                .on_press(move |state: &mut IdeState, tx: &mut Tx| state.run_command(id, tx))
                .child(icon(&theme::WAND, 14.0).color(if active {
                    accent.color()
                } else {
                    theme::faint()
                }))
                .child(txt(command.title.to_string(), theme::body(), theme::text()).grow(1.0))
                .child(txt(
                    command.hint.to_string(),
                    theme::mono_small(),
                    theme::faint(),
                )),
        );
    }
    let card = col()
        .radius(16.0)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.6))
        .clip_rounded(16.0)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .padding(12.0)
                .child(icon(&theme::SEARCH, 16.0).color(accent.color()))
                .child(
                    text_input(&state.palette_query, theme::heading())
                        .key("command-palette-input")
                        .label("Command palette")
                        .single_line()
                        .placeholder("Type a command…".to_string(), theme::faint())
                        .color(theme::text())
                        .grow(1.0)
                        .on_edit(|state: &mut IdeState| &mut state.palette_query),
                ),
        )
        .child(
            el().h(2.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, theme::prism_stops()),
        )
        .child(list);
    overlay_shell(win_w, win_h, 620.0, 96.0, card, |state: &mut IdeState| {
        state.palette_open = false;
    })
}

fn settings_overlay(state: &IdeState, win_w: f32, win_h: f32) -> El {
    let accent = state.accent;
    let mut accents = row().gap(6.0);
    for choice in [Accent::Gold, Accent::Cyan, Accent::Pink] {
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
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.6))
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
    overlay_shell(win_w, win_h, 520.0, 140.0, card, |state: &mut IdeState| {
        state.settings_open = false;
    })
}

fn completion_popup(state: &IdeState, completion: &super::Completion, win_w: f32) -> El {
    let accent = state.accent;
    let mut list = col().gap(1.0).padding(6.0);
    for (index, item) in completion.items.iter().enumerate() {
        let active = index == completion.selected;
        list = list.child(
            row()
                .items_center()
                .gap(10.0)
                .padding(6.0)
                .px(10.0)
                .radius(7.0)
                .fill(if active {
                    accent.color().alpha(0.18)
                } else {
                    Color::TRANSPARENT
                })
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
                .child(txt(item.kind.to_string(), theme::small(), accent.color())),
        );
    }
    let left = RAIL_W + if state.sidebar_open { SIDEBAR_W } else { 0.0 } + 70.0;
    let _ = win_w;
    el().absolute(left, TOP_H + 120.0)
        .w(460.0)
        .radius(12.0)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .shadow(14.0, 40.0, Color::BLACK.alpha(0.55))
        .child(
            col()
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .padding(8.0)
                        .px(12.0)
                        .child(icon(&theme::WAND, 13.0).color(accent.color()))
                        .child(txt(
                            "Completion — Tab to accept, Esc to dismiss".to_string(),
                            theme::small(),
                            theme::muted(),
                        )),
                )
                .child(list),
        )
}
