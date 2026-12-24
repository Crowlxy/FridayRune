//! Palette overlays: Ctrl+K action popover, left 2-line menu, type filter dropdown, argument
//! choices, Quick Look (Ctrl+Y), confirmation dialog, and HUD toast. Elevated surfaces are THICK
//! Liquid Glass (`friday-ui-glass`) refracting the live palette rows behind them; the HUD toast is
//! a REGULAR glass pill.

use friday_core::models::{
    ClipboardTypeFilter, ConfirmDialog, FileTypeFilter, FridayWindowKind, HudNotice, PaletteMode,
};
use rune::{Color, El, ScrollFade, ScrollSpec, TextStyle, col, el, row, text};

use super::split::preview_pane;
use crate::glass::{Glass, glass_surface};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap, keycap_row};
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, typo};
use crate::widgets::{glyph, hairline, popover_shell};

/// Left app menu entries matching C# `MainWindow.Palette.ToggleAppMenu` (`MainWindow.Palette.cs:1072-1077`).
pub const LEFT_MENU_ITEMS: [&str; 3] = ["settings", "log", "exit"];

pub fn run_left_menu_item(s: &mut FridayUiState, idx: usize) {
    s.left_menu_open = false;
    match LEFT_MENU_ITEMS.get(idx).copied() {
        Some("settings") => s.open_window(FridayWindowKind::Settings),
        Some("log") => s.open_log_file(),
        Some("exit") => s.exit_requested = true,
        _ => {}
    }
}

struct MenuRow<'a> {
    key: String,
    glyph: &'a str,
    label: String,
    trailing: El,
    selected: bool,
    danger: bool,
}

fn menu_row(
    r: MenuRow<'_>,
    t: &FridayTheme,
    on_press: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let fg = if r.danger {
        fixed::DESTRUCTIVE
    } else {
        t.text_primary
    };
    row()
        .key(r.key)
        .role("menuitem")
        .label(r.label.as_str())
        .checked(r.selected)
        .w_full()
        .h(dim::MENU_ROW_HEIGHT)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(dim::RADIUS_POPOVER_ROW)
        .fill(if r.selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(on_press)
        .child(glyph(
            r.glyph,
            16.0,
            if r.danger {
                fixed::DESTRUCTIVE
            } else {
                t.text_secondary
            },
        ))
        .child(
            text(r.label)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::list_title())
                .color(fg),
        )
        .child(r.trailing)
}

/// Rule between menu groups, inset to the row labels' edges on both sides (a full-width element
/// with margins would run past the right one).
fn menu_separator(t: &FridayTheme) -> El {
    el().w_full().px(10.0).py(4.0).child(hairline(t))
}

pub fn left_menu(s: &FridayUiState, t: &FridayTheme) -> El {
    let header = format!("Friday v{}", s.display_version());
    let entries: [(&str, &str, El, bool, bool); 3] = [
        (
            glyphs::SETTINGS,
            "設定を開く",
            keycap_row(&["Ctrl".into(), ",".into()], KeycapKind::Standard, t),
            false,
            false,
        ),
        (glyphs::LOG, "ログを開く", el(), false, false),
        (glyphs::EXIT, "Friday を終了", el(), true, true),
    ];
    let mut items = col().w_full().padding(dim::POPOVER_INSET).gap(1.0).child(
        text(header)
            .key("left-menu-header")
            .h(16.0)
            .mx(10.0)
            .mt(6.0)
            .mb(5.0)
            .truncate()
            .font(typo::list_section())
            .color(t.text_tertiary),
    );
    for (i, (g, label, trailing, sep, danger)) in entries.into_iter().enumerate() {
        if sep {
            items = items.child(menu_separator(t));
        }
        items = items.child(menu_row(
            MenuRow {
                key: format!("left-menu-{}", LEFT_MENU_ITEMS[i]),
                glyph: g,
                label: label.to_owned(),
                trailing,
                selected: i == s.left_menu_selected,
                danger,
            },
            t,
            move |s: &mut FridayUiState| run_left_menu_item(s, i),
        ));
    }
    popover_shell("left-menu", dim::MENU_WIDTH, t, items).pin(
        Some(8.0),
        None,
        None,
        Some(dim::FOOTER_HEIGHT + 1.0 + 4.0),
    )
}

pub fn filter_dropdown(s: &FridayUiState, t: &FridayTheme) -> El {
    let (width, options): (f32, Vec<(&str, &str, bool)>) = match s.mode {
        PaletteMode::FileSearch => (
            200.0,
            FileTypeFilter::ALL
                .iter()
                .map(|f| (super::file_filter_glyph(*f), f.label(), *f == s.file_filter))
                .collect(),
        ),
        _ => (
            220.0,
            ClipboardTypeFilter::ALL
                .iter()
                .map(|f| {
                    (
                        super::clipboard_filter_glyph(*f),
                        f.label(),
                        *f == s.clipboard_filter,
                    )
                })
                .collect(),
        ),
    };
    let mut items = col().w_full().padding(dim::POPOVER_INSET).gap(1.0);
    for (i, (icon, label, current)) in options.into_iter().enumerate() {
        let trailing = if current {
            glyph(glyphs::SUCCESS, 16.0, t.text_secondary)
        } else {
            el()
        };
        items = items.child(menu_row(
            MenuRow {
                key: format!("filter-opt-{i}"),
                glyph: icon,
                label: label.to_owned(),
                trailing,
                selected: i == s.filter_menu_selected,
                danger: false,
            },
            t,
            move |s: &mut FridayUiState| s.apply_filter_index(i),
        ));
    }
    popover_shell("filter-dropdown", width, t, items).pin(
        None,
        Some(dim::HEADER_HEIGHT - 6.0),
        Some(12.0),
        None,
    )
}

pub fn arg_choices(s: &FridayUiState, i: usize, t: &FridayTheme) -> El {
    let choices = s.active_arg_choices.get(i).cloned().unwrap_or_default();
    let current = s
        .active_args
        .get(i)
        .map(|(_, e)| e.text.clone())
        .unwrap_or_default();
    let name = s
        .active_args
        .get(i)
        .map(|(n, _)| n.clone())
        .unwrap_or_default();
    // x of the chip: header padding + glyph + gap + field + gap + icon + gap + earlier chips.
    let mut left = super::HEADER_PAD
        + super::HEADER_LEAD
        + super::HEADER_GAP
        + super::text_width(&s.query.text, 20.0).max(24.0)
        + 6.0
        + super::HEADER_GAP
        + 26.0
        + super::HEADER_GAP;
    for (j, (n, _)) in s.active_args.iter().take(i).enumerate() {
        left += friday_core::navigation::argument_field_width(n) + super::HEADER_GAP;
        if s.active_arg_choices.get(j).is_some_and(|c| !c.is_empty()) {
            left += super::ARG_CHEVRON;
        }
    }
    let width = friday_core::navigation::argument_field_width(&name) + super::ARG_CHEVRON;
    let mut list = col()
        .key("arg-choices")
        .role("listbox")
        .label(format!("{name} の候補"))
        .w(width.max(150.0))
        .padding(4.0)
        .gap(1.0);
    for (ci, c) in choices.iter().enumerate() {
        let value = c.clone();
        let on = *c == current;
        list = list.child(
            row()
                .key(format!("arg-choice-{ci}"))
                .role("option")
                .label(c.as_str())
                .checked(on)
                .w_full()
                .h(28.0)
                .px(8.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .fill(if on { t.selection } else { Color::TRANSPARENT })
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| s.pick_arg_choice(i, value.clone()))
                .child(
                    text(c.as_str())
                        .truncate()
                        .font(typo::row_trailing())
                        .color(t.text_primary),
                ),
        );
    }
    glass_surface(
        el().key("arg-choices-shell")
            .pin(Some(left), Some(dim::HEADER_HEIGHT - 12.0), None, None)
            .no_window_drag(),
        "arg-choices-glass",
        Glass::Menu,
        dim::RADIUS_CARD,
        t,
        0.0,
        col().max_h(180.0).scroll(ScrollSpec::default()).child(list),
    )
}

/// Tallest action list before it scrolls. With its heading (37), rule and filter (37) the popover
/// still opens below the 64 px header.
const POPOVER_LIST_HEIGHT: f32 = 284.0;

pub fn action_popover(s: &FridayUiState, t: &FridayTheme) -> El {
    let actions = s.filtered_popover_actions();
    let width = if s.mode == PaletteMode::Clipboard {
        400.0
    } else {
        dim::MENU_WIDTH
    };

    let (title, _) = s.selected_title().unwrap_or_else(|| {
        (
            "アクション".to_owned(),
            friday_core::models::IconHint::Glyph {
                codepoint: '\u{EE6F}',
                tone: None,
            },
        )
    });

    let header = text(title)
        .key("popover-header")
        .h(16.0)
        .mx(10.0)
        .mt(6.0)
        .mb(5.0)
        .truncate()
        .font(typo::list_section())
        .color(t.text_tertiary);

    let mut list = col()
        .key("popover-actions")
        .w_full()
        .gap(1.0)
        .max_h(POPOVER_LIST_HEIGHT)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(12.0));
    if actions.is_empty() {
        list = list.child(
            el().w_full().h(36.0).center().child(
                text("該当なし")
                    .font(typo::list_title())
                    .color(t.text_tertiary),
            ),
        );
    } else {
        // Preserve section separators across filtered subsets (C# PopoverMenu.ApplyFilter).
        let q = s.popover_filter.text.trim().to_lowercase();
        let mut pending_sep = false;
        let mut visible_idx = 0usize;
        for act in &s.popover_actions {
            if act.separator_before {
                pending_sep = true;
            }
            let matches = q.is_empty() || act.label.to_lowercase().contains(&q);
            if !matches {
                continue;
            }
            if pending_sep && visible_idx > 0 {
                list = list.child(menu_separator(t));
            }
            pending_sep = false;
            let idx = visible_idx;
            visible_idx += 1;
            let act_id = act.id.clone();
            // Only the first row names the paste target (Friday `OpenClipActions`).
            let label = if idx == 0
                && matches!(s.mode, PaletteMode::Clipboard | PaletteMode::Snippets)
                && matches!(act.id.as_str(), "paste" | "paste_snippet")
            {
                s.paste_action_label()
            } else {
                act.label.clone()
            };
            list = list.child(menu_row(
                MenuRow {
                    key: format!("pop-act-{idx}"),
                    glyph: &act.glyph.to_string(),
                    label,
                    trailing: keycap_row(&act.shortcut, KeycapKind::Standard, t),
                    selected: idx == s.popover_selected,
                    danger: act.destructive,
                },
                t,
                move |s: &mut FridayUiState| {
                    if let Some(id) = s.selected_item_id() {
                        s.run_action(&act_id, &id, false);
                    }
                },
            ));
        }
    }

    let rows_panel = col()
        .w_full()
        .padding(dim::POPOVER_INSET)
        .child(header)
        .child(list);

    let has_filter = !s.popover_filter.text.is_empty();
    let filter = row()
        .key("popover-filter")
        .role("searchbox")
        .label("アクションを検索")
        .w_full()
        .h(36.0)
        // The glyph and text line up with the rows' icons and labels (inset + row padding).
        .px(dim::POPOVER_INSET + 10.0)
        .gap(10.0)
        .center_y()
        .child(glyph(glyphs::SEARCH, 16.0, t.text_tertiary))
        .child(
            text(if has_filter {
                s.popover_filter.text.clone()
            } else {
                "アクションを検索…".to_owned()
            })
            .grow(1.0)
            .min_w(0.0)
            .truncate()
            .font(typo::list_title())
            .color(if has_filter {
                t.text_primary
            } else {
                t.text_tertiary
            }),
        );

    let content = col()
        .w_full()
        .child(rows_panel)
        .child(hairline(t))
        .child(filter);
    popover_shell("action-popover", width, t, content).pin(
        None,
        None,
        Some(8.0),
        Some(dim::FOOTER_HEIGHT + 1.0 + 4.0),
    )
}

pub fn quick_look(s: &FridayUiState, t: &FridayTheme) -> El {
    // C# `QuickLookTitle.Text = $"{name} · {status}"` during a `content:` search.
    let title = match crate::palette::split::content_match_status(s, &s.preview.content) {
        Some(status) => format!("{} · {status}", s.preview.title),
        None => s.preview.title.clone(),
    };
    let close = row()
        .key("quick-look-close")
        .role("button")
        .label("閉じる")
        .h(28.0)
        .pl(10.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .hover(t.row_hover)
        .on_press(|s: &mut FridayUiState| s.quick_look_open = false)
        .child(crate::glass::glass_layer(
            "quick-look-close-glass",
            Glass::Clear,
            dim::RADIUS_ROW,
            t,
            0.0,
        ))
        .child(
            text("閉じる")
                .font(typo::row_subtitle())
                .color(t.text_secondary),
        )
        .child(keycap("Esc", KeycapKind::Standard, t));
    let content = col()
        .w_full()
        .min_w(0.0)
        .h_full()
        .clip_rounded(dim::RADIUS_POPOVER)
        // Reading surface: the list behind must not show through a document or picture.
        .fill(crate::widgets::surface_color(s, t).alpha(0.97))
        .border(1.0, t.popover_border)
        .child(preview_pane(&s.preview, s, t, true))
        .child(hairline(t))
        .child(
            row()
                .w_full()
                .h(44.0)
                .pl(16.0)
                .pr(8.0)
                .gap(8.0)
                .center_y()
                .child(
                    text(title.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(typo::row_title_bold())
                        .color(t.text_primary),
                )
                .child(close),
        );
    glass_surface(
        el().key("quick-look")
            .role("dialog")
            .label(format!("大きく表示: {title}"))
            .pin(
                Some(10.0),
                Some(dim::HEADER_HEIGHT + 1.0 + 10.0),
                Some(10.0),
                Some(dim::FOOTER_HEIGHT + 1.0 + 10.0),
            )
            .no_window_drag(),
        "quick-look-glass",
        Glass::Thick,
        dim::RADIUS_POPOVER,
        t,
        0.0,
        content,
    )
}

pub fn confirm_dialog_overlay(dlg: &ConfirmDialog, t: &FridayTheme) -> El {
    let act_id = dlg.pending_action_id.clone();
    let target_id = dlg.pending_target_id.clone();
    let primary_fill = if dlg.destructive {
        fixed::DESTRUCTIVE
    } else {
        t.neutral_accent
    };
    let primary_fg = if dlg.destructive {
        Color::WHITE
    } else {
        t.on_neutral_accent
    };
    let button = |key: &str, label: &str, fill: Color, fg: Color, border: Color| {
        el().key(key.to_owned())
            .role("button")
            .label(label)
            .focusable(true)
            .grow(1.0)
            .h(32.0)
            .radius(dim::RADIUS_CONTROL)
            .fill(fill)
            .border(1.0, border)
            .center()
            .child(
                text(label)
                    .font(TextStyle::new(13.0, 600.0).lh(17.0))
                    .color(fg),
            )
    };
    let symbol_bg = if dlg.destructive {
        fixed::DESTRUCTIVE.alpha(0.16)
    } else {
        t.control_surface
    };
    let symbol_fg = if dlg.destructive {
        fixed::DESTRUCTIVE
    } else {
        t.text_secondary
    };
    // C# DialogView.xaml: width 290 (DialogCompactWidth), padding 18, 52×52 rounded-16 tinted tile.
    el().key("confirm-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(dim::RADIUS_WINDOW)
        .continuous_corners()
        .fill(t.dialog_dimming)
        .center()
        .child(glass_surface(
            el().key("confirm-dialog")
                .role("alertdialog")
                .label(&dlg.title)
                .w(290.0)
                .no_window_drag(),
            "confirm-dialog-glass",
            Glass::Menu,
            dim::RADIUS_POPOVER,
            t,
            0.0,
            col()
                .w_full()
                .padding(18.0)
                .gap(20.0)
                .child(
                    col()
                        .w_full()
                        .px(4.0)
                        .pt(4.0)
                        .gap(20.0)
                        .child(
                            el().size(52.0, 52.0)
                                .radius(16.0)
                                .continuous_corners()
                                .fill(symbol_bg)
                                .center()
                                .child(glyph(
                                    if dlg.destructive {
                                        glyphs::DANGER
                                    } else {
                                        glyphs::INFO
                                    },
                                    24.0,
                                    symbol_fg,
                                )),
                        )
                        .child(
                            col()
                                .w_full()
                                .gap(6.0)
                                .child(
                                    text(dlg.title.as_str())
                                        .w_full()
                                        .wrap()
                                        .font(TextStyle::new(15.0, 600.0).lh(20.0))
                                        .color(t.text_primary),
                                )
                                .child(
                                    text(dlg.message.as_str())
                                        .w_full()
                                        .wrap()
                                        .font(typo::ai_question())
                                        .color(t.text_secondary),
                                ),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            button(
                                "dlg-cancel",
                                &dlg.cancel_label,
                                t.control_surface,
                                t.text_primary,
                                t.outline,
                            )
                            .hover(t.row_hover)
                            .on_press(|s: &mut FridayUiState| s.confirm_dialog = None),
                        )
                        .child(
                            button(
                                "dlg-confirm",
                                &dlg.confirm_label,
                                primary_fill,
                                primary_fg,
                                Color::TRANSPARENT,
                            )
                            .on_press(move |s: &mut FridayUiState| {
                                s.run_action(&act_id, &target_id, true);
                            }),
                        ),
                ),
        ))
}

/// HUD (`文言 + 成功のグリフ 16`, padding 14×8, max width 420) bottom-center above the footer (ADR-0192).
pub fn hud_toast(hud: &HudNotice, compact: bool, t: &FridayTheme) -> El {
    hud_toast_on(hud, compact, true, t)
}

/// The HUD toast; `glass = false` draws it on the opaque menu surface for windows without a
/// glass compositor (Notes renders on the CPU, where a glass slot paints nothing).
pub fn hud_toast_on(hud: &HudNotice, compact: bool, glass: bool, t: &FridayTheme) -> El {
    let icon = if hud.is_error {
        glyphs::DANGER
    } else {
        glyphs::SUCCESS
    };
    let color = if hud.is_error {
        fixed::DESTRUCTIVE
    } else {
        fixed::SUCCESS
    };
    let bottom = if compact {
        6.0
    } else {
        dim::FOOTER_HEIGHT + 12.0
    };
    let pill = row()
        .key("hud-toast")
        .role("status")
        .label(hud.message.as_str())
        .max_w(420.0)
        .no_window_drag()
        .on_press(|s: &mut FridayUiState| s.clear_hud());
    let content = row()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(
            text(hud.message.as_str())
                .shrink()
                .min_w(0.0)
                .truncate()
                .font(typo::row_title())
                .color(t.text_primary),
        )
        .child(glyph(icon, 16.0, color));
    let surface = if glass {
        glass_surface(
            pill,
            "hud-toast-glass",
            Glass::Regular,
            dim::RADIUS_HUD,
            t,
            0.0,
            content,
        )
    } else {
        pill.radius(dim::RADIUS_HUD)
            .continuous_corners()
            .fill(t.menu_surface.alpha(1.0))
            .border(1.0, t.card_stroke)
            .child(content)
    };
    el().key("hud-wrap")
        .pin(Some(0.0), None, Some(0.0), Some(bottom))
        .center()
        .child(surface)
}
