//! Settings window: translucent Acrylic / opaque shell (per `settings.surface_material`, with
//! `.release_gpu_when_closed()` keeping VRAM at 0 B when closed) and a floating Liquid Glass
//! sidebar (`sidebars.md`) beside the detail pane, whose 48px draggable titlebar carries Back /
//! Forward history; pages are data-driven from [`catalog`].

pub mod catalog;
pub mod controls;
pub mod pages;

use friday_core::models::FridayWindowKind;
use rune::{
    Color, Cx, El, KeyEvent, ScrollSpec, Transition, Tx, col, el, row, spacer, text, text_input,
};

use crate::glass::{Glass, glass_surface};
use crate::glyphs;
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, dim, fixed, recessed_fill, tile_tone_color, typo};
use crate::widgets::{badge, glyph, hairline, window_surface};
use catalog::{SearchHit, info};

pub fn view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    // Full-height split pane (System Settings / Tinycast): a recessed tonal sidebar spanning the
    // whole window height, then the detail pane with its own 48px titlebar above the content.
    let detail = col()
        .key("settings-detail")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .transition(Transition::none())
        .instant_changes()
        .child(titlebar(s, t))
        .child(hairline(t))
        .child(pages::page(s, t));
    let mut root = row().key("settings-root");
    if s.recording_hotkey {
        // A press on empty space anywhere (page or sidebar) ends recording; controls keep
        // their own presses.
        root = root.on_background_press(|s: &mut FridayUiState| s.cancel_hotkey_recording());
    }
    window_surface(
        root.role("dialog")
            .label("Friday 設定")
            .w_full()
            .h_full()
            .radius(dim::RADIUS_WINDOW)
            .clip_rounded(dim::RADIUS_WINDOW)
            .border(1.0, t.panel_border)
            .transition(Transition::none())
            .instant_changes(),
        s,
        t,
    )
    .child(
        // Floating Liquid Glass sidebar (`sidebars.md › Best practices` & `liquid-glass.md`):
        // 4 px inset inside the 10 px window radius -> concentric 6 px sidebar radius.
        el().h_full().padding(4.0).child(sidebar(s, t)),
    )
    .child(detail)
}

/// Floating Liquid Glass status pill in the Settings titlebar.
fn settings_hud(hud: &friday_core::models::HudNotice, t: &FridayTheme) -> El {
    let (icon, color) = if hud.is_error {
        (glyphs::DANGER, fixed::DESTRUCTIVE)
    } else {
        (glyphs::SUCCESS, fixed::SUCCESS)
    };
    glass_surface(
        el().key("settings-hud-toast")
            .role("status")
            .label(hud.message.as_str())
            .h(26.0)
            .max_w(320.0)
            .mr(6.0)
            .no_window_drag()
            .on_press(|s: &mut FridayUiState| s.hud = None),
        "settings-hud-glass",
        Glass::Regular,
        dim::RADIUS_HUD,
        t,
        0.0,
        row()
            .h_full()
            .px(10.0)
            .gap(6.0)
            .center_y()
            .child(glyph(icon, 14.0, color))
            .child(
                text(hud.message.as_str())
                    .truncate()
                    .font(typo::subtitle())
                    .color(t.text_primary),
            ),
    )
}

fn nav_button(
    key: &str,
    g: &str,
    label: &str,
    enabled: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let mut b = el()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .focusable(enabled)
        .size(28.0, 28.0)
        .radius(dim::RADIUS_ROW)
        .center()
        .no_window_drag()
        .child(glyph(g, 16.0, t.text_secondary))
        .opacity(if enabled { 1.0 } else { 0.35 });
    if enabled {
        b = b.hover(t.row_hover).on_press(action);
    }
    b
}

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let can_back = s.settings_history_pos > 0;
    let can_fwd = s.settings_history_pos + 1 < s.settings_history.len();
    let mut bar = row()
        .key("settings-titlebar")
        .w_full()
        .h(dim::SETTINGS_TITLEBAR_HEIGHT)
        .px(12.0)
        .gap(2.0)
        .center_y()
        .window_drag()
        .child(nav_button(
            "settings-back",
            glyphs::BACK,
            "戻る",
            can_back,
            t,
            |s: &mut FridayUiState| s.settings_back(),
        ))
        .child(nav_button(
            "settings-forward",
            glyphs::FORWARD,
            "進む",
            can_fwd,
            t,
            |s: &mut FridayUiState| s.settings_forward(),
        ))
        .child(
            text(info(s.settings_tab).title)
                .ml(10.0)
                .font(typo::settings_title())
                .color(t.text_primary),
        )
        .child(spacer());
    if let Some(hud) = &s.hud {
        bar = bar.child(settings_hud(hud, t));
    }
    bar.child(glass_surface(
        el().key("settings-to-palette")
            .role("button")
            .label("パレットへ戻る")
            .focusable(true)
            .h(28.0)
            .no_window_drag()
            .on_press(|s: &mut FridayUiState| s.open_window(FridayWindowKind::Palette)),
        "settings-to-palette-glass",
        Glass::Regular,
        8.0,
        t,
        0.0,
        row()
            .h_full()
            .pl(8.0)
            .pr(11.0)
            .gap(5.0)
            .center_y()
            .hover(t.row_hover)
            .child(glyph(glyphs::BACK, 12.0, t.text_secondary))
            .child(
                text("パレットへ戻る")
                    .font(typo::row_subtitle())
                    .color(t.text_primary),
            ),
    ))
}

/// Rounded-square category tile: 20 (sidebar, 12px glyph), 32/34 (page headers, 16px glyph).
pub fn sidebar_tile(cat: SettingsCategory, size: f32) -> El {
    let i = info(cat);
    let r = (size * 0.26).round();
    el().size(size, size)
        .radius(r)
        .continuous_corners()
        .clip_rounded(r)
        .fill(tile_tone_color(i.tone))
        .center()
        // Subtle top sheen so the tile reads as a crisp lit surface, not a flat sticker.
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::PI,
                    [
                        (0.0, Color::WHITE.alpha(0.20)),
                        (0.55, Color::WHITE.alpha(0.0)),
                    ],
                ),
        )
        .child(glyph(
            i.glyph,
            if size > 24.0 { 16.0 } else { 12.0 },
            fixed::TILE_GLYPH,
        ))
}

fn sidebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let has_query = !s.settings_search.text.is_empty();
    let mut search = row()
        .key("settings-search-box")
        .w_full()
        .h(30.0)
        .pl(9.0)
        .pr(5.0)
        .gap(7.0)
        .center_y()
        .radius(9.0)
        .continuous_corners()
        .fill(recessed_fill(t))
        .border(
            1.0,
            if s.settings_search.focused {
                t.neutral_accent
            } else {
                t.card_stroke.alpha(t.card_stroke.a * 0.6)
            },
        )
        .no_window_drag()
        .child(glyph(glyphs::SEARCH, 12.0, t.text_tertiary))
        .child(
            text_input(&s.settings_search, typo::row_subtitle())
                .key("settings-search")
                .label("設定を検索")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder("検索", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.settings_search)
                // Moving into the search field ends a recording (typing must reach the field).
                .on_focus_change(|s: &mut FridayUiState, focused: bool, _tx: &mut Tx| {
                    if focused && s.recording_hotkey {
                        s.cancel_hotkey_recording();
                    }
                })
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        );
    if has_query {
        search = search.child(
            el().key("settings-search-clear")
                .role("button")
                .label("検索をクリア")
                .size(20.0, 20.0)
                .radius(10.0)
                .center()
                .hover(t.row_hover)
                .on_press(|s: &mut FridayUiState| s.settings_search.replace_text(""))
                .child(glyph(glyphs::DISMISS, 12.0, t.text_tertiary)),
        );
    }

    let mut list = col()
        .key("settings-sidebar-list")
        .role("tree")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(10.0)
        .pb(10.0)
        .gap(1.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(18.0);
    let q = s.settings_search.text.trim();
    if q.is_empty() {
        for (gi, (group, cats)) in catalog::GROUPS.iter().enumerate() {
            list = list.child(
                text(*group)
                    .key(format!("settings-group-{gi}"))
                    .role("heading")
                    .px(8.0)
                    .pt(if gi == 0 { 4.0 } else { 16.0 })
                    .pb(5.0)
                    .font(typo::settings_section())
                    .color(t.text_tertiary),
            );
            for &cat in *cats {
                list = list.child(cat_item(s, cat, t));
            }
        }
    } else {
        let hits = catalog::search(q);
        list = list.child(
            text("結果")
                .px(8.0)
                .pt(4.0)
                .pb(5.0)
                .font(typo::settings_section())
                .color(t.text_tertiary),
        );
        if hits.is_empty() {
            list = list.child(
                text(format!("「{q}」に一致する設定はありません"))
                    .key("settings-search-empty")
                    .w_full()
                    .px(8.0)
                    .py(12.0)
                    .font(typo::subtitle())
                    .color(t.text_secondary),
            );
        }
        for (i, hit) in hits.into_iter().enumerate() {
            list = list.child(search_result(i, hit, s, t));
        }
    }

    glass_surface(
        el().key("settings-sidebar")
            .role("navigation")
            .w(dim::SETTINGS_SIDEBAR_WIDTH - 8.0)
            .h_full(),
        "settings-sidebar-glass",
        Glass::Regular,
        dim::RADIUS_WINDOW - 4.0,
        t,
        0.0,
        col()
            .w_full()
            .h_full()
            .child(
                // Draggable top band, vertically aligned with the detail pane's titlebar.
                row()
                    .key("settings-sidebar-top")
                    .w_full()
                    .h(dim::SETTINGS_TITLEBAR_HEIGHT - 4.0)
                    .px(10.0)
                    .center_y()
                    .window_drag()
                    .child(search),
            )
            .child(list),
    )
}

fn cat_item(s: &FridayUiState, cat: SettingsCategory, t: &FridayTheme) -> El {
    let selected = s.settings_tab == cat;
    let i = info(cat);
    let mut r = row()
        .key(format!("set-cat-{cat:?}"))
        .role("treeitem")
        .label(i.title)
        .checked(selected)
        .focusable(true)
        .w_full()
        .h(32.0)
        .pl(6.0)
        .pr(8.0)
        .gap(9.0)
        .center_y()
        .radius(8.0)
        .continuous_corners()
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| s.navigate_settings(cat))
        .child(sidebar_tile(cat, 20.0))
        .child(
            text(i.title)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(if selected {
                    typo::sidebar_item_selected()
                } else {
                    typo::sidebar_item()
                })
                .color(t.text_primary),
        );
    if !i.available {
        r = r.child(badge("準備中", t));
    }
    r
}

fn search_result(i: usize, hit: SearchHit, s: &FridayUiState, t: &FridayTheme) -> El {
    let (cat, title, crumb) = match &hit {
        SearchHit::Category(cat) => (
            *cat,
            info(*cat).title.to_owned(),
            catalog::group_of(*cat).to_owned(),
        ),
        SearchHit::Row {
            cat,
            title,
            section,
        } => {
            let c = info(*cat).title;
            let crumb = if section.is_empty() {
                c.to_owned()
            } else {
                format!("{c} › {section}")
            };
            ((*cat), (*title).to_owned(), crumb)
        }
    };
    let selected = s.settings_tab == cat && matches!(hit, SearchHit::Category(_));
    let pulse = match hit {
        SearchHit::Row { title, .. } => Some(title),
        SearchHit::Category(_) => None,
    };
    row()
        .key(format!("settings-result-{i}"))
        .role("treeitem")
        .label(format!("{title}（{crumb}）"))
        .focusable(true)
        .w_full()
        .py(6.0)
        .pl(6.0)
        .pr(8.0)
        .gap(9.0)
        .center_y()
        .radius(8.0)
        .continuous_corners()
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| {
            s.navigate_settings(cat);
            s.settings_pulse = pulse;
        })
        .child(sidebar_tile(cat, 20.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(title)
                        .w_full()
                        .truncate()
                        .font(typo::sidebar_item())
                        .color(t.text_primary),
                )
                .child(
                    text(crumb)
                        .w_full()
                        .truncate()
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                ),
        )
}
