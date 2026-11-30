//! Palette overlays: Ctrl+K action popover, left 2-line menu, type filter dropdown, argument
//! choices, Quick Look (Ctrl+Y), confirmation dialog, and HUD toast. Elevated surfaces use
//! `MARK_POPOVER_GLASS` so rows behind never distract (ADR-0143).

use friday_core::models::{
    ClipboardTypeFilter, ConfirmDialog, FileTypeFilter, FridayWindowKind, HudNotice, PaletteMode,
};
use friday_core::settings::{ThemeMode, WindowMode};
use friday_glass::MARK_POPOVER_GLASS;
use rune::{Color, El, ScrollSpec, TextStyle, col, effect, el, row, spacer, text};

use super::rows::render_icon;
use super::split::preview_pane;
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap, keycap_row};
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, typo};
use crate::widgets::{glyph, hairline, popover_glass};

/// Left menu entries (ids). Labels that show current state are computed in [`left_menu`].
pub const LEFT_MENU_ITEMS: [&str; 7] = [
    "settings",
    "notes",
    "tiles",
    "switcher",
    "theme",
    "window-mode",
    "glass",
];

pub fn run_left_menu_item(s: &mut FridayUiState, idx: usize) {
    s.left_menu_open = false;
    match LEFT_MENU_ITEMS.get(idx).copied() {
        Some("settings") => s.open_window(FridayWindowKind::Settings),
        Some("notes") => s.open_window(FridayWindowKind::Notes),
        Some("tiles") => s.open_window(FridayWindowKind::TileLauncher),
        Some("switcher") => s.open_window(FridayWindowKind::WindowSwitcher),
        Some("theme") => s.toggle_theme(),
        Some("window-mode") => s.toggle_window_mode(),
        Some("glass") => {
            let st = &mut s.backend.settings;
            st.liquid_glass_enabled = !st.liquid_glass_enabled;
            s.hud = Some(HudNotice {
                message: if st.liquid_glass_enabled {
                    "Liquid Glass をオンにしました"
                } else {
                    "Liquid Glass をオフにしました"
                }
                .into(),
                is_error: false,
            });
        }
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
        .radius(dim::RADIUS_ROW)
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
                .font(typo::row_title())
                .color(fg),
        )
        .child(r.trailing)
}

fn status_text(label: &str, t: &FridayTheme) -> El {
    text(label)
        .font(typo::row_trailing())
        .color(t.text_tertiary)
}

pub fn left_menu(s: &FridayUiState, t: &FridayTheme) -> El {
    let st = &s.backend.settings;
    let theme_now = match st.theme {
        ThemeMode::Dark => "ダーク",
        ThemeMode::Light => "ライト",
        ThemeMode::System => "システム",
    };
    let window_now = match st.window_mode {
        WindowMode::Expanded => "拡張",
        WindowMode::Compact => "コンパクト",
    };
    let entries: [(&str, &str, El); 7] = [
        (
            glyphs::SETTINGS,
            "設定",
            keycap_row(&["Ctrl".into(), ",".into()], KeycapKind::Standard, t),
        ),
        (glyphs::NOTE, "Notes", el()),
        (glyphs::APPLICATION, "タイルランチャー", el()),
        (glyphs::WINDOW_MGMT, "ウィンドウスイッチャー", el()),
        (glyphs::COLOR, "テーマ切替", status_text(theme_now, t)),
        (
            glyphs::OPTIONS,
            "ウィンドウモード切替",
            status_text(window_now, t),
        ),
        (
            glyphs::FORMATTING,
            "Liquid Glass",
            status_text(
                if st.liquid_glass_enabled {
                    "オン"
                } else {
                    "オフ"
                },
                t,
            ),
        ),
    ];
    let mut items = col().w_full().padding(6.0).gap(1.0);
    for (i, (g, label, trailing)) in entries.into_iter().enumerate() {
        if i == 4 {
            items = items.child(el().w_full().h(1.0).my(4.0).fill(t.separator));
        }
        items = items.child(menu_row(
            MenuRow {
                key: format!("left-menu-{}", LEFT_MENU_ITEMS[i]),
                glyph: g,
                label: label.to_owned(),
                trailing,
                selected: i == s.left_menu_selected,
                danger: false,
            },
            t,
            move |s: &mut FridayUiState| run_left_menu_item(s, i),
        ));
    }
    popover_glass("left-menu", 280.0, t, items).pin(
        Some(8.0),
        None,
        None,
        Some(dim::FOOTER_HEIGHT + 1.0 + 4.0),
    )
}

pub fn filter_dropdown(s: &FridayUiState, t: &FridayTheme) -> El {
    let (width, options): (f32, Vec<(&str, bool)>) = match s.mode {
        PaletteMode::FileSearch => (
            200.0,
            FileTypeFilter::ALL
                .iter()
                .map(|f| (f.label(), *f == s.file_filter))
                .collect(),
        ),
        _ => (
            220.0,
            ClipboardTypeFilter::ALL
                .iter()
                .map(|f| (f.label(), *f == s.clipboard_filter))
                .collect(),
        ),
    };
    let glyph_for = |i: usize| match (s.mode, i) {
        (_, 0) => glyphs::ALL_TYPES,
        (PaletteMode::FileSearch, 1) => glyphs::DOCUMENT,
        (PaletteMode::FileSearch, 2) => glyphs::IMAGE,
        (PaletteMode::FileSearch, 3) => glyphs::AUDIO,
        (PaletteMode::FileSearch, 4) => glyphs::VIDEO,
        (PaletteMode::FileSearch, _) => glyphs::FOLDER,
        (_, 1) => glyphs::TEXT,
        (_, 2) => glyphs::QUICKLINK,
        (_, 3) => glyphs::IMAGE,
        (_, 4) => glyphs::COLOR,
        _ => glyphs::FILE,
    };
    let mut items = col().w_full().padding(6.0).gap(1.0);
    for (i, (label, current)) in options.into_iter().enumerate() {
        let trailing = if current {
            glyph(glyphs::SUCCESS, 16.0, t.text_secondary)
        } else {
            el()
        };
        items = items.child(menu_row(
            MenuRow {
                key: format!("filter-opt-{i}"),
                glyph: glyph_for(i),
                label: label.to_owned(),
                trailing,
                selected: i == s.filter_menu_selected,
                danger: false,
            },
            t,
            move |s: &mut FridayUiState| s.apply_filter_index(i),
        ));
    }
    popover_glass("filter-dropdown", width, t, items).pin(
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
    let mut left = 18.0
        + 24.0
        + 12.0
        + super::text_width(&s.query.text, 20.0).max(24.0)
        + 6.0
        + 12.0
        + 26.0
        + 12.0;
    for (n, _) in s.active_args.iter().take(i) {
        left += super::arg_field_width(n) + 12.0;
    }
    let width = super::arg_field_width(&name) + 18.0;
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
                .on_press(move |s: &mut FridayUiState| {
                    if let Some((_, e)) = s.active_args.get_mut(i) {
                        e.replace_text(value.clone());
                    }
                })
                .child(
                    text(c.as_str())
                        .truncate()
                        .font(typo::row_trailing())
                        .color(t.text_primary),
                ),
        );
    }
    el().pin(Some(left), Some(dim::HEADER_HEIGHT - 12.0), None, None)
        .radius(dim::RADIUS_CARD)
        .clip_rounded(dim::RADIUS_CARD)
        .fill(t.menu_surface)
        .border(1.0, t.card_stroke)
        .shadow(8.0, 20.0, Color::BLACK.alpha(0.3))
        .max_h(180.0)
        .scroll(ScrollSpec::default())
        .child(list)
}

pub fn action_popover(s: &FridayUiState, t: &FridayTheme) -> El {
    let actions = s.filtered_popover_actions();
    let width = if s.mode == PaletteMode::Clipboard {
        400.0
    } else {
        dim::MENU_WIDTH
    };

    let (title, icon) = s.selected_title().unwrap_or_else(|| {
        (
            "アクション".to_owned(),
            friday_core::models::IconHint::Glyph {
                codepoint: '\u{EE6F}',
                tone: None,
            },
        )
    });
    let header = row()
        .key("popover-header")
        .w_full()
        .h(44.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .child(render_icon(&icon, t))
        .child(
            text(title)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::row_title_bold())
                .color(t.text_primary),
        );

    let mut items = col()
        .key("popover-actions")
        .w_full()
        .padding(6.0)
        .gap(1.0)
        .max_h(260.0)
        .scroll(ScrollSpec::default());
    if actions.is_empty() {
        items = items.child(
            row()
                .w_full()
                .h(dim::MENU_ROW_HEIGHT)
                .px(10.0)
                .center_y()
                .child(
                    text("一致するアクションはありません")
                        .font(typo::row_trailing())
                        .color(t.text_tertiary),
                ),
        );
    }
    let filtering = !s.popover_filter.text.is_empty();
    for (idx, act) in actions.iter().enumerate() {
        if act.separator_before && idx > 0 && !filtering {
            items = items.child(el().w_full().h(1.0).my(3.0).fill(t.separator));
        }
        let act_id = act.id.clone();
        let label = if idx == 0 && s.mode == PaletteMode::Clipboard && act.id == "paste" {
            "エクスプローラー に貼り付け".to_owned()
        } else {
            act.label.clone()
        };
        items = items.child(menu_row(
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

    let has_filter = !s.popover_filter.text.is_empty();
    let filter = row()
        .key("popover-filter")
        .role("searchbox")
        .label("アクションを検索")
        .w_full()
        .h(40.0)
        .px(14.0)
        .gap(8.0)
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
            .font(typo::row_title())
            .color(if has_filter {
                t.text_primary
            } else {
                t.text_tertiary
            }),
        )
        .child(el().w(2.0).h(16.0).fill(t.text_secondary));

    let content = col()
        .w_full()
        .child(header)
        .child(hairline(t))
        .child(items)
        .child(hairline(t))
        .child(filter);
    popover_glass("action-popover", width, t, content).pin(
        None,
        None,
        Some(8.0),
        Some(dim::FOOTER_HEIGHT + 1.0 + 4.0),
    )
}

pub fn quick_look(s: &FridayUiState, t: &FridayTheme) -> El {
    let title = s.preview.title.clone();
    el().key("quick-look")
        .role("dialog")
        .label(format!("大きく表示: {title}"))
        .pin(
            Some(8.0),
            Some(dim::HEADER_HEIGHT + 1.0 + 8.0),
            Some(8.0),
            Some(dim::FOOTER_HEIGHT + 1.0 + 8.0),
        )
        .radius(dim::RADIUS_MENU)
        .clip_rounded(dim::RADIUS_MENU)
        .border(1.0, t.card_stroke)
        .shadow(12.0, 30.0, Color::BLACK.alpha(0.36))
        .child(
            effect(MARK_POPOVER_GLASS)
                .key("quick-look-glass")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_MENU),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .fill(t.menu_surface.alpha(0.82))
                .child(preview_pane(&s.preview, s, t, true))
                .child(hairline(t))
                .child(
                    row()
                        .w_full()
                        .h(40.0)
                        .px(14.0)
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(title)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate()
                                .font(typo::row_title_bold())
                                .color(t.text_primary),
                        )
                        .child(
                            row()
                                .key("quick-look-close")
                                .role("button")
                                .label("閉じる")
                                .h(28.0)
                                .px(8.0)
                                .gap(6.0)
                                .center_y()
                                .radius(dim::RADIUS_ROW)
                                .hover(t.row_hover)
                                .on_press(|s: &mut FridayUiState| s.quick_look_open = false)
                                .child(
                                    text("閉じる")
                                        .font(typo::row_subtitle())
                                        .color(t.text_secondary),
                                )
                                .child(keycap("Esc", KeycapKind::Standard, t)),
                        ),
                ),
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
    el().key("confirm-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(dim::RADIUS_WINDOW)
        .fill(t.dialog_dimming)
        .center()
        .child(
            el().key("confirm-dialog")
                .role("alertdialog")
                .label(&dlg.title)
                .w(340.0)
                .radius(dim::RADIUS_DIALOG)
                .clip_rounded(dim::RADIUS_DIALOG)
                .border(1.0, t.card_stroke)
                .shadow(10.0, 28.0, Color::BLACK.alpha(0.42))
                .child(
                    effect(MARK_POPOVER_GLASS)
                        .key("confirm-glass")
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .radius(dim::RADIUS_DIALOG),
                )
                .child(
                    col()
                        .w_full()
                        .padding(20.0)
                        .gap(14.0)
                        .fill(t.dialog_surface.alpha(0.9))
                        .child(
                            row()
                                .gap(10.0)
                                .center_y()
                                .child(glyph(
                                    if dlg.destructive {
                                        glyphs::DANGER
                                    } else {
                                        glyphs::INFO
                                    },
                                    24.0,
                                    if dlg.destructive {
                                        fixed::DESTRUCTIVE
                                    } else {
                                        t.text_secondary
                                    },
                                ))
                                .child(
                                    text(dlg.title.as_str())
                                        .grow(1.0)
                                        .min_w(0.0)
                                        .font(typo::row_title_bold())
                                        .color(t.text_primary),
                                ),
                        )
                        .child(
                            text(dlg.message.as_str())
                                .w_full()
                                .font(typo::row_subtitle())
                                .color(t.text_secondary),
                        )
                        .child(
                            row()
                                .w_full()
                                .gap(8.0)
                                .child(
                                    // Cancel is the default button for destructive confirmations (ADR-0071).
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
                                    .on_press(
                                        move |s: &mut FridayUiState| {
                                            s.run_action(&act_id, &target_id, true)
                                        },
                                    ),
                                ),
                        )
                        .child(
                            row()
                                .w_full()
                                .gap(6.0)
                                .center_y()
                                .child(spacer())
                                .child(keycap("Esc", KeycapKind::Hint, t))
                                .child(
                                    text("キャンセル")
                                        .font(typo::preview_info())
                                        .color(t.text_tertiary),
                                )
                                .child(keycap("↵", KeycapKind::Hint, t))
                                .child(
                                    text(dlg.confirm_label.as_str())
                                        .font(typo::preview_info())
                                        .color(t.text_tertiary),
                                ),
                        ),
                ),
        )
}

/// HUD (`文言 + 成功のグリフ 16`, padding 14×8) bottom-center above the footer.
pub fn hud_toast(hud: &HudNotice, compact: bool, t: &FridayTheme) -> El {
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
    el().key("hud-wrap")
        .pin(Some(0.0), None, Some(0.0), Some(bottom))
        .center()
        .child(
            row()
                .key("hud-toast")
                .role("status")
                .label(hud.message.as_str())
                .px(14.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .radius(dim::RADIUS_HUD)
                .fill(t.menu_surface)
                .border(1.0, t.card_stroke)
                .shadow(8.0, 20.0, Color::BLACK.alpha(0.32))
                .on_press(|s: &mut FridayUiState| s.hud = None)
                .child(glyph(icon, 16.0, color))
                .child(
                    text(hud.message.as_str())
                        .font(typo::row_title())
                        .color(t.text_primary),
                ),
        )
}
