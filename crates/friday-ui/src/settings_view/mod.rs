//! Settings window: translucent Acrylic / opaque shell (per `settings.surface_material`, with
//! `.release_gpu_when_closed()` keeping VRAM at 0 B when closed), a flat tonal sidebar and the
//! detail pane, whose 48px draggable titlebar carries Back / Forward history and where the page
//! sits; pages are data-driven from [`catalog`].

pub mod catalog;
pub mod controls;
mod definitions;
pub mod pages;
mod select;

use friday_core::models::FridayWindowKind;
use rune::{
    Color, Cx, El, Key, KeyEvent, ScrollSpec, Transition, Tx, col, el, row, spacer, text,
    text_input,
};

use crate::glyphs;
use crate::palette::overlays::{confirm_dialog_overlay, hud_toast_on};
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, accent_ink, dim, recessed_fill, sidebar_veil, typo};
use crate::widgets::{badge, glyph, text_button, vline, window_surface};
use catalog::{SearchHit, info};

pub fn view(s: &FridayUiState, t: &FridayTheme, cx: &mut Cx<FridayUiState>) -> El {
    // As everywhere on Windows, Enter presses the focused button or switch (Space already does).
    cx.press_on_return();
    // Full-height split pane: a tonal sidebar spanning the whole window height, then the detail
    // pane with its own 48px titlebar above the content.
    let detail = col()
        .key("settings-detail")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .transition(Transition::none())
        .instant_changes()
        .child(titlebar(s, t))
        .child(pages::page(s, t));
    let mut root = row().key("settings-root");
    if s.recording_hotkey {
        // A press on empty space anywhere (page or sidebar) ends recording; controls keep
        // their own presses.
        root = root.on_background_press(|s: &mut FridayUiState| s.cancel_hotkey_recording());
    }
    let mut root = window_surface(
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
    .child(sidebar(s, t))
    .child(vline(t))
    .child(detail);
    for layer in select::select_overlay(s, t) {
        root = root.child(layer);
    }
    if let Some(hud) = &s.hud {
        root = root.child(hud_toast_on(hud, false, true, t));
    }
    if let Some(dialog) = &s.confirm_dialog {
        root = root.child(
            confirm_dialog_overlay(dialog, t)
                .modal(false, |s: &mut FridayUiState| s.confirm_dialog = None),
        );
    }
    root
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

/// Where the page sits: 「グループ / ページ」, or the page alone when both share a name.
fn crumb(cat: SettingsCategory, t: &FridayTheme) -> El {
    let (group, page) = (catalog::group_of(cat), info(cat).title);
    let mut trail = row().key("settings-crumb").ml(8.0).gap(6.0).center_y();
    if group != page {
        trail = trail
            .child(text(group).font(typo::subtitle()).color(t.text_tertiary))
            .child(text("/").font(typo::subtitle()).color(t.text_tertiary));
    }
    trail.child(text(page).font(typo::subtitle()).color(t.text_secondary))
}

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let can_back = s.settings_history_pos > 0;
    let can_fwd = s.settings_history_pos + 1 < s.settings_history.len();
    row()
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
        .child(crumb(s.settings_tab, t))
        .child(spacer())
        .child(text_button(
            "settings-to-palette",
            "パレットへ戻る",
            t,
            |s: &mut FridayUiState| s.open_window(FridayWindowKind::Palette),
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
        .radius(dim::RADIUS_CONTROL_FIELD)
        .continuous_corners()
        .fill(recessed_fill(t))
        .border(
            1.0,
            if s.settings_search.focused {
                accent_ink(t)
            } else {
                t.card_stroke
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
                .placeholder("設定を検索", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.settings_search)
                // Moving into the search field ends a recording (typing must reach the field).
                .on_focus_change(|s: &mut FridayUiState, focused: bool, _tx: &mut Tx| {
                    if focused && s.recording_hotkey {
                        s.cancel_hotkey_recording();
                    }
                })
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    if ev.key == Key::Enter && !s.settings_search.is_composing() {
                        if let Some(hit) = catalog::search(s.settings_search.text.trim())
                            .into_iter()
                            .next()
                        {
                            open_hit(s, &hit, tx);
                        }
                        return true;
                    }
                    s.handle_key(ev, tx)
                }),
        );
    if has_query {
        search = search.child(
            el().key("settings-search-clear")
                .role("button")
                .label("検索をクリア")
                .size(20.0, 20.0)
                .radius(dim::RADIUS_ROW)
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
                    .pt(if gi == 0 { 6.0 } else { 18.0 })
                    .pb(4.0)
                    .font(typo::preview_info())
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

    col()
        .key("settings-sidebar")
        .role("navigation")
        .w(dim::SETTINGS_SIDEBAR_WIDTH)
        .h_full()
        .fill(sidebar_veil(t))
        .child(
            // Draggable top band, vertically aligned with the detail pane's titlebar.
            row()
                .key("settings-sidebar-top")
                .w_full()
                .h(dim::SETTINGS_TITLEBAR_HEIGHT)
                .px(10.0)
                .center_y()
                .window_drag()
                .child(search),
        )
        .child(list)
}

/// Category glyph in the sidebar: one ink, brighter on the page being shown.
fn cat_glyph(cat: SettingsCategory, selected: bool, t: &FridayTheme) -> El {
    el().size(18.0, 18.0).center().child(glyph(
        info(cat).glyph,
        16.0,
        if selected {
            t.text_primary
        } else {
            t.text_secondary
        },
    ))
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
        .h(30.0)
        .pl(8.0)
        .pr(8.0)
        .gap(9.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .continuous_corners()
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| s.navigate_settings(cat))
        .child(cat_glyph(cat, selected, t))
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

/// Goes to a search result: its page and, for a row, the row itself, marked once.
fn open_hit(s: &mut FridayUiState, hit: &SearchHit, tx: &mut Tx) {
    match *hit {
        SearchHit::Category(cat) => s.navigate_settings(cat),
        SearchHit::Row { cat, title, .. } => {
            s.navigate_settings(cat);
            s.settings_pulse = Some(title);
            if let Some(index) = catalog::rows(cat).iter().position(|r| r.title == title) {
                tx.scroll_into_view(format!("setting-{cat:?}-{index}"));
            }
        }
    }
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
    row()
        .key(format!("settings-result-{i}"))
        .role("treeitem")
        .label(format!("{title}（{crumb}）"))
        .focusable(true)
        .w_full()
        .py(6.0)
        .pl(8.0)
        .pr(8.0)
        .gap(9.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .continuous_corners()
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| open_hit(s, &hit, tx))
        .child(cat_glyph(cat, selected, t))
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
