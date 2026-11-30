//! Secondary Friday windows rendered inside Rune: Notes, Tile Launcher, and Window Switcher.
//! Baseline scaffold ready for Phase 2 polish by Claude Code (`P2-UI-01`).

use friday_core::models::FridayWindowKind;
use friday_glass::MARK_DESKTOP_GLASS;
use rune::{Color, Cx, El, col, effect, el, row, spacer, text, text_input};

use crate::glyphs;
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};

pub fn notes_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let title = s
        .backend
        .notes
        .get(s.active_note_idx)
        .map(|n| n.title.as_str())
        .unwrap_or("ノート");
    let count = s.note_editor.text.chars().count();

    el().key("notes-root")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .child(
            effect(MARK_DESKTOP_GLASS)
                .key("notes-glass")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_WINDOW),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .border(1.0, t.window_border)
                .child(
                    row()
                        .w_full()
                        .h(52.0)
                        .px(16.0)
                        .center_y()
                        .window_drag()
                        .child(
                            el().h(28.0)
                                .px(8.0)
                                .radius(dim::RADIUS_ROW)
                                .hover(t.row_hover)
                                .center()
                                .on_press(|s: &mut FridayUiState| s.open_window(FridayWindowKind::Palette))
                                .child(text("← パレット").font(typo::row_subtitle()).color(t.text_secondary)),
                        )
                        .child(spacer())
                        .child(text(title).font(typo::row_title_bold()).color(t.text_primary))
                        .child(spacer())
                        .child(
                            row()
                                .gap(4.0)
                                .padding(4.0)
                                .radius(18.0)
                                .fill(t.control_surface)
                                .child(text(glyphs::ADD).font(typo::glyph(16.0)).color(t.text_secondary))
                                .child(text(glyphs::NOTES_BROWSE).font(typo::glyph(16.0)).color(t.text_secondary))
                                .child(text(glyphs::FOLDER).font(typo::glyph(16.0)).color(t.text_secondary)),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .w_full()
                        .px(20.0)
                        .py(8.0)
                        .child(
                            text_input(&s.note_editor, typo::note_body())
                                .key("note-editor")
                                .label("ノート本文")
                                .grow(1.0)
                                .w_full()
                                .color(t.text_primary)
                                .on_edit(|s: &mut FridayUiState| &mut s.note_editor),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .h(34.0)
                        .px(16.0)
                        .center_y()
                        .child(text(format!("{count} 文字")).font(typo::subtitle()).color(t.text_tertiary))
                        .child(spacer())
                        .child(text(glyphs::FORMATTING).font(typo::glyph(16.0)).color(t.text_secondary)),
                ),
        )
}

pub fn tiles_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let tab = &s.backend.tile_tabs[s.active_tile_tab.min(s.backend.tile_tabs.len() - 1)];
    let (cw, ch) = tab.size.cell_dims();

    let mut tab_bar = row().w_full().h(34.0).px(12.0).gap(4.0).items_end();
    for (i, tb) in s.backend.tile_tabs.iter().enumerate() {
        let on = i == s.active_tile_tab;
        tab_bar = tab_bar.child(
            el().key(format!("tile-tab-{i}"))
                .h(if on { 30.0 } else { 27.0 })
                .px(16.0)
                .radius(8.0)
                .fill(if on { t.control_surface } else { Color::TRANSPARENT })
                .hover(t.row_hover)
                .center()
                .on_press(move |s: &mut FridayUiState| s.active_tile_tab = i)
                .child(
                    text(tb.name.as_str())
                        .font(typo::row_title_bold())
                        .color(if on { t.text_primary } else { t.text_secondary }),
                ),
        );
    }

    let mut grid_col = col().w_full().grow(1.0).padding(8.0).gap(4.0);
    for r in 0..tab.rows {
        let mut r_el = row().gap(4.0);
        for c in 0..tab.columns {
            let idx = r * tab.columns + c;
            let slot = tab.slots.get(idx).and_then(|o| o.as_ref());
            let selected = idx == s.selected_tile_slot;
            let cell = if let Some(tile) = slot {
                col()
                    .key(format!("tile-cell-{idx}"))
                    .size(cw, ch)
                    .padding(4.0)
                    .radius(dim::RADIUS_CONTROL)
                    .fill(t.control_surface)
                    .border(if selected { 1.5 } else { 0.0 }, if selected { t.text_primary } else { Color::TRANSPARENT })
                    .hover(t.row_hover)
                    .center()
                    .gap(4.0)
                    .on_press(move |s: &mut FridayUiState| s.selected_tile_slot = idx)
                    .child(text(glyphs::FOLDER).font(typo::glyph(24.0)).color(fixed::FOLDER_YELLOW))
                    .child(text(tile.name.as_str()).font(typo::tile_name()).color(t.text_primary).truncate())
            } else {
                el().key(format!("tile-empty-{idx}"))
                    .size(cw, ch)
                    .radius(dim::RADIUS_CONTROL)
                    .fill(t.control_surface.alpha(0.3))
                    .hover(t.row_hover)
            };
            r_el = r_el.child(cell);
        }
        grid_col = grid_col.child(r_el);
    }

    el().key("tiles-root")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .child(
            effect(MARK_DESKTOP_GLASS)
                .key("tiles-glass")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_WINDOW),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .border(1.0, t.window_border)
                .child(
                    row()
                        .w_full()
                        .h(34.0)
                        .px(14.0)
                        .center_y()
                        .window_drag()
                        .child(text(":( Friday").font(typo::row_title_bold()).color(t.text_primary))
                        .child(spacer())
                        .child(
                            el().size(28.0, 28.0)
                                .radius(8.0)
                                .hover(t.row_hover)
                                .center()
                                .on_press(|s: &mut FridayUiState| s.tile_pinned = !s.tile_pinned)
                                .child(
                                    text(glyphs::PIN)
                                        .font(typo::glyph(16.0))
                                        .color(if s.tile_pinned { fixed::PIN_RED } else { t.text_secondary }),
                                ),
                        )
                        .child(
                            el().h(26.0)
                                .px(8.0)
                                .radius(6.0)
                                .hover(t.row_hover)
                                .center()
                                .on_press(|s: &mut FridayUiState| s.open_window(FridayWindowKind::Palette))
                                .child(text("戻る").font(typo::subtitle()).color(t.text_secondary)),
                        ),
                )
                .child(tab_bar)
                .child(grid_col),
        )
}

pub fn switcher_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let mut cards = row().gap(16.0).center();
    for (i, w) in s.backend.switcher_windows.iter().enumerate() {
        let on = i == s.switcher_selected;
        cards = cards.child(
            col()
                .key(format!("sw-{i}"))
                .w(150.0)
                .h(128.0)
                .radius(dim::RADIUS_CONTROL)
                .fill(t.control_surface)
                .border(if on { 2.5 } else { 1.0 }, if on { t.neutral_accent } else { t.card_stroke })
                .on_press(move |s: &mut FridayUiState| s.switcher_selected = i)
                .child(
                    row()
                        .w_full()
                        .h(32.0)
                        .px(8.0)
                        .gap(6.0)
                        .center_y()
                        .child(el().size(14.0, 14.0).radius(4.0).fill(tile_tone_color(w.tone)))
                        .child(text(w.app_name.as_str()).grow(1.0).truncate().font(typo::subtitle()).color(t.text_primary)),
                )
                .child(
                    el().grow(1.0)
                        .w_full()
                        .px(8.0)
                        .pb(8.0)
                        .child(
                            el().w_full()
                                .h_full()
                                .radius(4.0)
                                .fill(t.preview_bg)
                                .center()
                                .child(text(w.title.as_str()).px(6.0).truncate().font(typo::preview_info()).color(t.text_tertiary)),
                        ),
                ),
        );
    }

    el().key("switcher-root")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .child(
            effect(MARK_DESKTOP_GLASS)
                .key("switcher-glass")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_WINDOW),
        )
        .child(
            col()
                .w_full()
                .h_full()
                .padding(24.0)
                .gap(16.0)
                .center()
                .border(1.0, t.window_border)
                .child(text("ウィンドウ切り替え（Alt+1 でパレットへ戻る）").font(typo::row_subtitle()).color(t.text_secondary))
                .child(cards),
        )
}
