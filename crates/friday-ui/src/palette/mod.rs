//! Main Palette (DESIGN §6): 64px header band + hairline, list/split body, hairline + 40px footer band,
//! Compact 64px bar (ADR-0105) with a damped-spring expansion (period 0.4 s, ζ 0.8 — ADR-0190),
//! and every overlay (Ctrl+K popover, left menu, type filter, Quick Look, dialog, HUD).

pub mod modes;
pub mod overlays;
pub mod rows;
pub mod split;

use friday_core::models::{ClipboardTypeFilter, FileTypeFilter, PaletteMode, SearchStatus};
use friday_core::navigation::argument_field_width;
use rune::{
    Color, Cx, El, KeyEvent, TextStyle, Transition, Tx, col, el, row, spacer, text, text_input,
};

use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, typo};
use crate::widgets::{glyph, hairline};

pub fn view(s: &FridayUiState, t: &FridayTheme, cx: &mut Cx<FridayUiState>) -> El {
    // Interface size (標準 / 1.1× / 1.2×) zooms the whole palette like Friday's `ScaleTransform`.
    cx.zoom(s.interface_scale());
    let compact = s.is_compact();

    // Tactile damped expansion spring stepped from `FridayUiState::step_animations` so typed
    // (instant) commits still animate with real overshoot past 475px (no hard ceiling clip).
    let raw_h = s.current_palette_height();
    let max_h = dim::PANEL_HEIGHT + dim::SPRING_OVERSHOOT_HEADROOM;
    let height = raw_h.clamp(60.0, max_h);
    s.last_drawn_height.set(Some(height));
    // Body and footer stay mounted (clipped by the root) while the spring moves through them,
    // so collapsing plays out instead of vanishing on the first frame.
    let show_body = height > dim::PANEL_COMPACT_HEIGHT + 4.0;
    let span = dim::PANEL_HEIGHT - dim::PANEL_COMPACT_HEIGHT;
    let progress = ((raw_h - dim::PANEL_COMPACT_HEIGHT) / span).max(0.0);

    let mut shell = col()
        .key("palette-shell")
        .w_full()
        .h_full()
        .child(header_bar(s, t));
    if show_body {
        shell = shell
            .child(hairline(t))
            .child(body_reveal(s, t, progress))
            .child(hairline(t))
            .child(footer_bar(s, t));
    }

    // Windows 11 Acrylic (or opaque matte) surface on the animated root, so the material follows
    // the 64 ↔ 475 spring; the 1px border and continuous corners ride on the same rect.
    let mut root = crate::widgets::window_surface(
        el().key("palette-root")
            .role("dialog")
            .label("Friday パレット")
            .w_full()
            .h(height)
            .radius(dim::RADIUS_WINDOW)
            .clip_rounded(dim::RADIUS_WINDOW)
            .border(1.0, t.panel_border)
            .transition(Transition::none())
            .instant_changes(),
        s,
        t,
    )
    .child(shell);

    if !compact {
        if s.quick_look_open {
            root = root.child(overlays::quick_look(s, t));
        }
        let has_menu = s.left_menu_open || s.filter_menu_open || s.popover_open;
        if has_menu {
            root = root.child(
                el().key("menu-layer-backdrop")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState| {
                        s.popover_open = false;
                        s.left_menu_open = false;
                        s.filter_menu_open = false;
                    }),
            );
        }
        if s.left_menu_open {
            root = root.child(overlays::left_menu(s, t));
        }
        if s.filter_menu_open {
            root = root.child(overlays::filter_dropdown(s, t));
        }
        if let Some(i) = s.focused_arg
            && s.arg_choices_open(i)
        {
            root = root.child(overlays::arg_choices(s, i, t));
        }
        if s.popover_open {
            root = root.child(overlays::action_popover(s, t));
        }
    }
    if let Some(dlg) = &s.confirm_dialog {
        root = root.child(overlays::confirm_dialog_overlay(dlg, t));
    }
    if let Some(hud) = &s.hud {
        root = root.child(overlays::hud_toast(hud, !show_body, t));
    }
    // The window root is stretched to the surface, so the animated 64 ↔ 475 height lives one level down.
    col().key("palette-frame").w_full().h_full().child(root)
}

/// Body during the expansion spring: laid out at its full expanded height and clipped by a
/// wrapper that grows with the root, so rows never reflow mid-flight. The content travels a few
/// points with the spring (including its slight overshoot) and a veil in the surface colour
/// lifts as it opens — a fade without an isolated layer, so glass cards inside keep sampling the
/// real palette behind them.
fn body_reveal(s: &FridayUiState, t: &FridayTheme, progress: f32) -> El {
    const TRAVEL: f32 = 16.0;
    let body_h = dim::PANEL_HEIGHT - dim::HEADER_HEIGHT - dim::FOOTER_HEIGHT - 2.0;
    let travel = if progress <= 1.0 {
        -(1.0 - progress) * TRAVEL
    } else {
        // Gentle physical momentum follow-through when the spring overshoots past 475px.
        (progress - 1.0) * 12.0
    };
    let mut inner = col()
        .key("palette-body-travel")
        .w_full()
        .h(body_h)
        .min_h(body_h)
        .child(body_area(s, t));
    if travel.abs() > 0.05 {
        inner = inner.offset(0.0, travel);
    }
    let mut wrap = col()
        .key("palette-body-clip")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .child(inner);
    let veil = (1.0 - progress.min(1.0)).clamp(0.0, 1.0);
    if veil > 0.004 {
        let ease = veil * veil * (3.0 - 2.0 * veil);
        wrap = wrap.child(
            el().key("palette-body-veil")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(crate::widgets::surface_color(s, t).alpha(ease)),
        );
    }
    wrap
}

/// Header metrics. The leading glyph is centred on the 24 px row icons below it (8 list + 8 row +
/// 12) and the query starts on their titles (8 + 8 + 24 + 10 = 50).
pub(crate) const HEADER_PAD: f32 = 14.0;
pub(crate) const HEADER_LEAD: f32 = 28.0;
pub(crate) const HEADER_GAP: f32 = 8.0;
/// Extra width of an argument chip that offers choices (its chevron).
pub(crate) const ARG_CHEVRON: f32 = 18.0;

/// Glyph naming a palette screen (header, footer).
fn mode_glyph(mode: PaletteMode) -> &'static str {
    match mode {
        PaletteMode::Launcher => glyphs::SEARCH,
        PaletteMode::FileSearch => glyphs::FILE_SEARCH,
        PaletteMode::Clipboard => glyphs::CLIPBOARD,
        PaletteMode::Snippets => glyphs::SNIPPET,
        PaletteMode::Tasks => glyphs::CHECKBOX_ON,
        PaletteMode::Ai => glyphs::AI,
    }
}

/// Glyph of a file type, on the filter button and in its menu.
pub(crate) fn file_filter_glyph(filter: FileTypeFilter) -> &'static str {
    match filter {
        FileTypeFilter::All => glyphs::ALL_TYPES,
        FileTypeFilter::Folder => glyphs::FOLDER,
        FileTypeFilter::Document => glyphs::DOCUMENT,
        FileTypeFilter::Image => glyphs::IMAGE,
        FileTypeFilter::Audio => glyphs::AUDIO,
        FileTypeFilter::Video => glyphs::VIDEO,
        FileTypeFilter::Archive => glyphs::FILE,
    }
}

/// Glyph of a clip type, on the filter button and in its menu.
pub(crate) fn clipboard_filter_glyph(filter: ClipboardTypeFilter) -> &'static str {
    match filter {
        ClipboardTypeFilter::All => glyphs::ALL_TYPES,
        ClipboardTypeFilter::Text => glyphs::TEXT,
        ClipboardTypeFilter::Link => glyphs::QUICKLINK,
        ClipboardTypeFilter::Image => glyphs::IMAGE,
        ClipboardTypeFilter::Color => glyphs::COLOR,
        ClipboardTypeFilter::File => glyphs::FILE,
        ClipboardTypeFilter::Email => glyphs::EMAIL,
    }
}

/// Leading slot of the header: a back button wherever Esc would climb out of a folder or a pushed
/// screen, else the search (or AI) glyph.
fn header_lead(s: &FridayUiState, t: &FridayTheme) -> El {
    if !s.can_go_back() {
        let g = if s.mode == PaletteMode::Ai {
            glyphs::AI
        } else {
            glyphs::SEARCH
        };
        return el().size(HEADER_LEAD, HEADER_LEAD).center().child(glyph(
            g,
            20.0,
            t.text_secondary,
        ));
    }
    el().key("header-back")
        .role("button")
        .label("戻る")
        .help("戻る")
        .focusable(true)
        .size(HEADER_LEAD, HEADER_LEAD)
        .radius(dim::RADIUS_ROW)
        .center()
        .hover(t.row_hover)
        .press_scale(0.95)
        .no_window_drag()
        .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
            s.go_back();
            crate::keys::reveal_selection(s, tx);
            tx.focus("search-input", false);
        })
        .child(glyph(glyphs::BACK, 20.0, t.text_secondary))
}

/// Approximate rendered width of `s` at the 20px search font (CJK ≈ 1em, ASCII ≈ 0.55em).
pub(crate) fn text_width(s: &str, px: f32) -> f32 {
    s.chars()
        .map(|c| if c.is_ascii() { px * 0.56 } else { px })
        .sum()
}

/// Header / footer drag the native window only with Settings › 「パレットをドラッグで移動」 on
/// (`palette_draggable`); otherwise the palette stays where Friday places it.
fn draggable(e: El, s: &FridayUiState) -> El {
    if s.backend.settings().palette_draggable {
        e.window_drag()
    } else {
        e
    }
}

fn header_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    let has_args = !s.active_args.is_empty();
    let placeholder = match (&s.folder_drilldown, s.mode) {
        // The field shrinks to the typed text beside the argument chips: a placeholder would show
        // its first letters only.
        _ if has_args => String::new(),
        (Some(folder), PaletteMode::FileSearch) => {
            friday_core::file_search::folder_placeholder(folder)
        }
        _ => s
            .ai_action_placeholder()
            .unwrap_or_else(|| s.mode.placeholder())
            .to_owned(),
    };
    let mut field = text_input(&s.query, typo::search())
        .key("search-input")
        .label("検索")
        .single_line()
        .color(t.text_primary)
        .placeholder(placeholder, t.text_tertiary)
        .read_only(s.ai_action_query_read_only())
        .on_edit(|s: &mut FridayUiState| &mut s.query)
        .on_input_change(|s: &mut FridayUiState, tx: &mut Tx| {
            #[cfg(feature = "bench")]
            friday_core::bench::record(
                "input_changed",
                friday_core::bench::Detail::Input {
                    generation: s.generation + 1,
                    query_length: s.query.text.chars().count(),
                },
            );
            s.selected = 0;
            s.popover_open = false;
            s.refresh_results();
            // New results start at their first row: show the list from its top.
            crate::keys::reveal_selection(s, tx);
        })
        .on_focus_change(|s: &mut FridayUiState, focused: bool, _: &mut Tx| {
            if focused {
                s.focused_arg = None;
            }
        })
        .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| s.handle_key(ev, tx))
        .on_submit(|s: &mut FridayUiState, tx: &mut Tx| s.activate_selected_tx(tx));
    // With arguments the field shrinks to the typed text so the chips sit right after it.
    field = if has_args {
        let w = text_width(&s.query.text, 20.0).max(24.0) + 6.0;
        field.w(w)
    } else {
        field.grow(1.0).min_w(0.0)
    };

    let mut bar = row()
        .key("palette-header")
        .w_full()
        .h(dim::HEADER_HEIGHT)
        .pl(HEADER_PAD)
        .pr(16.0)
        .gap(HEADER_GAP)
        .center_y()
        .child(header_lead(s, t));
    bar = draggable(bar, s);
    bar = bar.child(field);

    if has_args {
        if let Some((_, icon)) = s.selected_title() {
            bar = bar.child(match s.selected_icon_target() {
                Some((kind, path)) => rows::render_item_icon(s, kind, path, &icon, 26.0, t),
                None => rows::render_icon_sized(&icon, 26.0, t),
            });
        }
        for (i, (name, edit)) in s.active_args.iter().enumerate() {
            bar = bar.child(arg_field(s, i, name, edit.text.is_empty(), t));
        }
        bar = bar.child(draggable(spacer(), s));
    }

    match s.mode {
        // Not in C#: user-approved Quick AI affordance (DEC-0005, MAIN_PANEL_PARITY K7). Hands the
        // typed text to AI (Tab does the same). A `content:` search is a file search: never AI.
        // Opt-in (Settings › AI › `ai_quick_ask_tab`, off by default).
        PaletteMode::Launcher
            if !has_args && !s.is_content_search() && s.quick_ai_tab_enabled() =>
        {
            bar = bar.child(
                row()
                    .key("quick-ai")
                    .role("button")
                    .label("AI に聞く")
                    .focusable(true)
                    .h(28.0)
                    .pl(8.0)
                    .pr(6.0)
                    .gap(6.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState| s.ask_ai_from_launcher())
                    .child(crate::glass::glass_layer(
                        "quick-ai-glass",
                        crate::glass::Glass::Regular,
                        dim::RADIUS_ROW,
                        t,
                        0.0,
                    ))
                    .child(glyph(glyphs::AI, 16.0, t.text_secondary))
                    .child(
                        text("AI に聞く")
                            .font(typo::row_subtitle())
                            .color(t.text_secondary),
                    )
                    .child(keycap("Tab", KeycapKind::Standard, t)),
            );
        }
        PaletteMode::FileSearch | PaletteMode::Clipboard => {
            let (filter_glyph, label) = if s.mode == PaletteMode::FileSearch {
                (file_filter_glyph(s.file_filter), s.file_filter.label())
            } else {
                (
                    clipboard_filter_glyph(s.clipboard_filter),
                    s.clipboard_filter.label(),
                )
            };
            bar = bar.child(crate::glass::glass_surface(
                el().key("filter-button")
                    .role("button")
                    .label(format!("種類: {label}"))
                    .focusable(true)
                    .h(28.0)
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState| s.toggle_filter_menu()),
                "filter-button-glass",
                crate::glass::Glass::Regular,
                dim::RADIUS_ROW,
                t,
                if s.filter_menu_open { 0.04 } else { 0.0 },
                row()
                    .h_full()
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .fill(if s.filter_menu_open {
                        t.selection
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(t.row_hover)
                    .child(glyph(filter_glyph, 16.0, t.text_secondary))
                    .child(text(label).font(typo::row_subtitle()).color(t.text_primary))
                    .child(glyph(
                        if s.filter_menu_open {
                            glyphs::CHEVRON_UP
                        } else {
                            glyphs::CHEVRON_DOWN
                        },
                        12.0,
                        t.text_secondary,
                    )),
            ));
        }
        _ => {}
    }
    bar
}

fn arg_field(s: &FridayUiState, i: usize, name: &str, empty: bool, t: &FridayTheme) -> El {
    let focused = s.focused_arg == Some(i);
    let has_choices = s.active_arg_choices.get(i).is_some_and(|c| !c.is_empty());
    let invalid = s.args_attempted && (empty || s.arg_choice_invalid(i));
    let border = if focused {
        t.neutral_accent
    } else if invalid {
        fixed::DESTRUCTIVE.alpha(0.55)
    } else {
        t.card_stroke
    };
    let w = argument_field_width(name) + if has_choices { ARG_CHEVRON } else { 0.0 };
    let edit = s
        .active_args
        .get(i)
        .map(|(_, e)| e)
        .unwrap_or(&s.scratch_edit);
    let input = text_input(edit, TextStyle::new(14.0, 400.0).lh(18.0))
        .key(format!("arg-input-{i}"))
        .label(format!("引数: {name}"))
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(t.text_primary)
        .placeholder(name, t.text_tertiary)
        .on_edit(
            move |s: &mut FridayUiState| match s.active_args.get_mut(i) {
                Some(a) => &mut a.1,
                None => &mut s.scratch_edit,
            },
        )
        .on_focus_change(move |s: &mut FridayUiState, f: bool, _: &mut Tx| {
            if f {
                s.focused_arg = Some(i);
            }
        })
        .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| s.handle_key(ev, tx))
        .on_submit(|s: &mut FridayUiState, tx: &mut Tx| s.activate_selected_tx(tx));
    let mut chip = row()
        .key(format!("arg-chip-{i}"))
        .w(w)
        .h(26.0)
        .px(10.0)
        .gap(4.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL_FIELD)
        .fill(if focused { t.selection } else { t.card_fill })
        .border(1.0, border)
        .hover(t.row_hover)
        .no_window_drag()
        .child(input);
    if has_choices {
        chip = chip.child(glyph(glyphs::CHEVRON_DOWN, 12.0, t.text_secondary));
    }
    chip
}

fn body_area(s: &FridayUiState, t: &FridayTheme) -> El {
    let body = match s.mode {
        // `content:` in the Launcher lists files with the File Search split and preview
        // (C# `HasFilePreview`), without leaving the Launcher.
        PaletteMode::Launcher if s.is_content_search() => split::split_body(s, t),
        PaletteMode::Launcher => rows::launcher_list(s, t),
        PaletteMode::FileSearch | PaletteMode::Clipboard | PaletteMode::Snippets => {
            split::split_body(s, t)
        }
        PaletteMode::Tasks => modes::tasks_list(s, t),
        PaletteMode::Ai => modes::ai_pane(s, t),
    };
    let mut wrap = col().key("palette-body").w_full().grow(1.0).min_h(0.0);
    if s.mode == PaletteMode::Launcher
        && s.search_page.status == SearchStatus::ShareDisconnected
        && let Some(notice) = &s.search_page.status_notice
    {
        wrap = wrap.child(
            el().w_full()
                .px(8.0)
                .pt(8.0)
                .child(crate::widgets::warning_strip("share-warning", notice, t)),
        );
    }
    wrap.child(body)
}

fn footer_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut bar = row()
        .key("palette-footer")
        .w_full()
        .h(dim::FOOTER_HEIGHT)
        // The menu glyph sits under the row icons; the last keycap ends with the row metadata.
        .pl(HEADER_PAD)
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .child(
            // Friday 2-line menu on the bottom-left (`MenuCircle`).
            col()
                .key("footer-menu-btn")
                .role("button")
                .label("メニュー")
                .focusable(true)
                .size(28.0, 28.0)
                .radius(dim::RADIUS_ROW)
                .justify_center()
                .items_start()
                .pl(7.5)
                .gap(3.0)
                .fill(if s.left_menu_open {
                    t.selection
                } else {
                    Color::TRANSPARENT
                })
                .hover(t.row_hover)
                .no_window_drag()
                .on_press(|s: &mut FridayUiState| s.toggle_left_menu())
                .child(el().size(13.0, 1.6).radius(1.0).fill(t.text_secondary))
                .child(el().size(8.0, 1.6).radius(1.0).fill(t.text_secondary)),
        );
    // Names the screen: the query field alone (or its placeholder, once typed over) does not.
    if s.mode != PaletteMode::Launcher {
        bar = bar.child(
            row()
                .key("footer-mode")
                .role("status")
                .label(s.mode.title())
                .gap(6.0)
                .center_y()
                .child(glyph(mode_glyph(s.mode), 16.0, t.text_tertiary))
                .child(
                    text(s.mode.title())
                        .font(typo::list_meta())
                        .color(t.text_secondary),
                ),
        );
    }
    // C# MainWindow.Drag.cs: only the header drags the palette; the footer is never a drag handle.
    bar = bar.child(spacer());

    let primary = s.primary_action_label();
    let show_action_group = primary.is_some() || s.mode == PaletteMode::Ai;
    if !show_action_group {
        return bar;
    }

    if let Some(primary) = primary {
        bar = bar
            .child(
                row()
                    .key("footer-primary")
                    .role("button")
                    .label(&primary)
                    .focusable(true)
                    .h(28.0)
                    .px(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState, tx: &mut Tx| s.activate_selected_tx(tx))
                    .child(
                        text(primary)
                            .font(TextStyle::new(13.0, 600.0).lh(17.0))
                            .color(t.text_primary),
                    )
                    .child(keycap("↵", KeycapKind::Standard, t)),
            )
            .child(el().w(1.0).h(16.0).mx(4.0).fill(t.outline));
    }

    bar.child(
        row()
            .key("footer-actions")
            .role("button")
            .label("アクション")
            .focusable(true)
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(dim::RADIUS_ROW)
            .fill(if s.popover_open {
                t.selection
            } else {
                Color::TRANSPARENT
            })
            .hover(t.row_hover)
            .no_window_drag()
            .on_press(|s: &mut FridayUiState| {
                if s.popover_open {
                    s.popover_open = false;
                } else {
                    s.open_popover();
                }
            })
            .child(
                text("アクション")
                    .font(typo::row_subtitle())
                    .color(t.text_secondary)
                    .mr(2.0),
            )
            .child(keycap("Ctrl", KeycapKind::Standard, t))
            .child(keycap("K", KeycapKind::Standard, t)),
    )
}
