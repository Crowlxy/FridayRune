//! Main Palette (DESIGN §6): 64px header band + hairline, list/split body, hairline + 40px footer band,
//! Compact 64px bar (ADR-0105) with a damped-spring expansion (period 0.4 s, ζ 0.8 — ADR-0190),
//! and every overlay (Ctrl+K popover, left menu, type filter, Quick Look, dialog, HUD).

pub mod modes;
pub mod overlays;
pub mod rows;
pub mod split;

use friday_core::models::{PaletteMode, SearchStatus};
use friday_core::navigation::argument_field_width;
use rune::{
    Color, Cx, El, KeyEvent, TextStyle, Transition, Tx, col, el, row, spacer, text, text_input,
};

use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, folder_display_name};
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
        if s.left_menu_open {
            root = root.child(overlays::left_menu(s, t));
        }
        if s.filter_menu_open {
            root = root.child(overlays::filter_dropdown(s, t));
        }
        if let Some(i) = s.focused_arg
            && s.active_arg_choices.get(i).is_some_and(|c| !c.is_empty())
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
    let icon_glyph = match s.mode {
        PaletteMode::Ai => glyphs::AI,
        _ => glyphs::SEARCH,
    };
    let has_args = !s.active_args.is_empty();
    let placeholder = match (&s.folder_drilldown, s.mode) {
        (Some(folder), PaletteMode::FileSearch) => {
            format!("「{}」の中を絞り込む…", folder_display_name(folder))
        }
        _ => s.mode.placeholder().to_owned(),
    };
    let mut field = text_input(&s.query, typo::search())
        .key("search-input")
        .label("検索")
        .single_line()
        .color(t.text_primary)
        .placeholder(placeholder, t.text_tertiary)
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
        .px(18.0)
        .gap(12.0)
        .center_y()
        .child(glyph(icon_glyph, 24.0, t.text_secondary));
    bar = draggable(bar, s);

    if let (Some(folder), PaletteMode::FileSearch) = (&s.folder_drilldown, s.mode) {
        bar = bar.child(folder_breadcrumb_bar(folder, t));
    }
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
        // Understated Quick AI affordance: hands the typed text to AI (Tab does the same).
        PaletteMode::Launcher if !has_args => {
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
            let label = if s.mode == PaletteMode::FileSearch {
                s.file_filter.label()
            } else {
                s.clipboard_filter.label()
            };
            bar = bar.child(
                row()
                    .key("filter-button")
                    .role("button")
                    .label(format!("種類: {label}"))
                    .focusable(true)
                    .h(28.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .fill(if s.filter_menu_open {
                        t.selection
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(t.row_hover)
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState| s.toggle_filter_menu())
                    .child(glyph(glyphs::ALL_TYPES, 16.0, t.text_secondary))
                    .child(text(label).font(typo::row_subtitle()).color(t.text_primary))
                    .child(glyph(glyphs::CHEVRON_DOWN, 12.0, t.text_secondary)),
            );
        }
        PaletteMode::Tasks => {
            let label = if s.show_completed_tasks {
                "完了を隠す"
            } else {
                "完了を表示"
            };
            bar = bar.child(
                row()
                    .key("tasks-completed-toggle")
                    .role("button")
                    .label(label)
                    .h(28.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState| s.toggle_show_completed())
                    .child(
                        text(label)
                            .font(typo::row_subtitle())
                            .color(t.text_secondary),
                    )
                    .child(keycap("Ctrl", KeycapKind::Standard, t))
                    .child(keycap("D", KeycapKind::Standard, t)),
            );
        }
        _ => {}
    }
    bar
}

/// Ancestor segments shown before the active folder; deeper paths collapse the rest into `…`.
const BREADCRUMB_VISIBLE_ANCESTORS: usize = 2;

/// Folder hierarchy breadcrumb for a File Search drill-in: a `←` back button (one level up),
/// clickable ancestor segments (`…` stands for the hidden outer ones) and the active folder
/// as a raised pill. Every segment jumps straight to that level.
fn folder_breadcrumb_bar(folder: &str, t: &FridayTheme) -> El {
    let crumbs = crate::state::folder_breadcrumb(folder);
    let active_name = folder_display_name(folder);
    let mut bar = row()
        .key("folder-breadcrumb-bar")
        .role("navigation")
        .label("フォルダの階層")
        .h(28.0)
        .gap(2.0)
        .center_y()
        .no_window_drag()
        .child(
            el().key("folder-breadcrumb")
                .role("button")
                .label(format!("{active_name} から戻る"))
                .size(26.0, 26.0)
                .radius(dim::RADIUS_ROW)
                .hover(t.row_hover)
                .center()
                .on_press(|s: &mut FridayUiState| s.leave_folder())
                .child(glyph(glyphs::BACK, 12.0, t.text_secondary)),
        );
    let separator = || {
        text("›")
            .font(TextStyle::new(13.0, 500.0).lh(17.0))
            .color(t.text_tertiary)
            .px(1.0)
    };
    let ancestors = crumbs.len().saturating_sub(1);
    let first_shown = ancestors.saturating_sub(BREADCRUMB_VISIBLE_ANCESTORS);
    if first_shown > 0 {
        let hidden = crumbs[first_shown - 1].1.clone();
        bar = bar
            .child(crumb_segment(
                "folder-crumb-more".to_owned(),
                "…",
                format!("{hidden} へ移動"),
                hidden,
                t,
            ))
            .child(separator());
    }
    for (i, (label, path)) in crumbs.iter().enumerate().take(ancestors).skip(first_shown) {
        bar = bar
            .child(crumb_segment(
                format!("folder-crumb-{i}"),
                label,
                format!("{path} へ移動"),
                path.clone(),
                t,
            ))
            .child(separator());
    }
    bar.child(
        row()
            .key("folder-crumb-active")
            .role("group")
            .label(folder.to_owned())
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(dim::RADIUS_ROW)
            .fill(t.control_surface)
            .child(glyph(glyphs::FOLDER, 12.0, fixed::FOLDER_YELLOW))
            .child(
                text(active_name)
                    .truncate()
                    .max_w(132.0)
                    .font(TextStyle::new(13.0, 600.0).lh(17.0))
                    .color(t.text_primary),
            ),
    )
}

/// One clickable ancestor segment of the folder breadcrumb.
fn crumb_segment(key: String, label: &str, a11y: String, path: String, t: &FridayTheme) -> El {
    row()
        .key(key)
        .role("link")
        .label(a11y)
        .h(24.0)
        .px(6.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| s.jump_to_folder(&path))
        .child(
            text(label)
                .truncate()
                .max_w(84.0)
                .font(typo::row_subtitle())
                .color(t.text_secondary),
        )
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
    let w = argument_field_width(name) + if has_choices { 18.0 } else { 0.0 };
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
        .radius(10.0)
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
        .px(12.0)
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
    bar = draggable(bar, s);
    if s.mode != PaletteMode::Launcher {
        bar = bar.child(
            text(s.mode.title())
                .font(typo::subtitle())
                .color(t.text_tertiary)
                .ml(4.0),
        );
    }
    if s.mode == PaletteMode::FileSearch && s.folder_drilldown.is_some() {
        bar = bar.child(
            row()
                .key("folder-back-hint")
                .gap(4.0)
                .ml(8.0)
                .center_y()
                .child(keycap("←", KeycapKind::Standard, t))
                .child(text("/").font(typo::subtitle()).color(t.text_tertiary))
                .child(keycap("Shift", KeycapKind::Standard, t))
                .child(keycap("Tab", KeycapKind::Standard, t))
                .child(text("で戻る").font(typo::subtitle()).color(t.text_tertiary)),
        );
    }
    bar = bar.child(spacer());

    if let Some(primary) = s.primary_action_label() {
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
                    .on_press_tx(|s: &mut FridayUiState, tx: &mut Tx| s.activate_selected_tx(tx))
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
