//! Main Palette UI (Phase 1 PoC baseline — will be expanded with full visual polish in Phase 2).

use friday_core::models::{IconHint, PaletteMode, PreviewContent, SearchItem, SearchStatus};
use friday_glass::{MARK_DESKTOP_GLASS, MARK_POPOVER_GLASS};
use rune::tok::motion;
use rune::{Color, Cx, El, KeyEvent, ScrollSpec, Span, Tx, col, effect, el, rich, row, spacer, text, text_input};

use crate::glyphs;
use crate::keycap::{KeycapKind, keycap, keycap_row};
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};

pub fn view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let compact = s.is_compact();
    let header = header_bar(s, t);

    let mut content = col()
        .key("palette-shell")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .border(1.0, t.window_border)
        .child(header);

    if !compact {
        content = content
            .child(el().w_full().h(1.0).fill(t.separator))
            .child(body_area(s, t))
            .child(el().w_full().h(1.0).fill(t.separator))
            .child(footer_bar(s, t));
    }

    let mut root = el()
        .key("palette-root")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .child(
            effect(MARK_DESKTOP_GLASS)
                .key("liquid-glass-surface")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_WINDOW),
        )
        .child(content);

    if s.popover_open {
        root = root.child(action_popover(s, t));
    }
    if let Some(dlg) = &s.confirm_dialog {
        root = root.child(confirm_dialog_overlay(dlg, t));
    }
    if let Some(hud) = &s.hud {
        root = root.child(hud_toast(hud, t));
    }
    root
}

fn header_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    let icon_glyph = match s.mode {
        PaletteMode::Ai => glyphs::AI,
        _ => glyphs::SEARCH,
    };
    let field = text_input(&s.query, typo::search())
        .key("search-input")
        .label("検索入力")
        .single_line()
        .grow(1.0)
        .color(t.text_primary)
        .placeholder(s.mode.placeholder(), t.text_tertiary)
        .on_edit(|s: &mut FridayUiState| &mut s.query)
        .on_input_change(|s: &mut FridayUiState, _| {
            s.selected = 0;
            s.refresh_results();
        })
        .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| s.handle_key(ev, tx))
        .on_submit(|s: &mut FridayUiState, _| s.activate_selected());

    let mut bar = row()
        .key("palette-header")
        .w_full()
        .h(dim::HEADER_HEIGHT)
        .px(18.0)
        .gap(12.0)
        .center_y()
        .window_drag()
        .child(text(icon_glyph).font(typo::glyph(24.0)).color(t.text_secondary))
        .child(field);

    // Inline Quicklink/Snippet arguments
    for (i, (placeholder, _edit)) in s.active_args.iter().enumerate() {
        bar = bar.child(
            el().key(format!("arg-chip-{i}"))
                .h(26.0)
                .px(10.0)
                .radius(10.0)
                .center_y()
                .fill(t.card_fill)
                .border(1.0, t.card_stroke)
                .child(text(placeholder.as_str()).font(typo::row_subtitle()).color(t.text_tertiary)),
        );
    }

    // Mode filter button for FileSearch & Clipboard
    if matches!(s.mode, PaletteMode::FileSearch | PaletteMode::Clipboard) {
        let label = match s.mode {
            PaletteMode::FileSearch => s.file_filter.label(),
            PaletteMode::Clipboard => s.clipboard_filter.label(),
            _ => "",
        };
        bar = bar.child(
            row()
                .key("filter-button")
                .role("button")
                .label(label)
                .h(28.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(14.0)
                .hover(t.row_hover)
                .on_press(|s: &mut FridayUiState| s.filter_menu_open = !s.filter_menu_open)
                .child(text(glyphs::ALL_TYPES).font(typo::glyph(16.0)).color(t.text_secondary))
                .child(text(label).font(typo::row_subtitle()).color(t.text_primary))
                .child(text(glyphs::CHEVRON_DOWN).font(typo::glyph(12.0)).color(t.text_secondary)),
        );
    }
    bar
}

fn body_area(s: &FridayUiState, t: &FridayTheme) -> El {
    match s.mode {
        PaletteMode::Launcher => launcher_list(s, t),
        PaletteMode::FileSearch | PaletteMode::Clipboard | PaletteMode::Snippets => split_pane_view(s, t),
        PaletteMode::Tasks => tasks_list(s, t),
        PaletteMode::Ai => ai_pane(s, t),
    }
}

fn launcher_list(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = col()
        .key("launcher-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .py(4.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());

    if let Some(notice) = &s.search_page.status_notice {
        list = list.child(
            row()
                .w_full()
                .px(10.0)
                .py(6.0)
                .radius(dim::RADIUS_ROW)
                .fill(fixed::WARNING.alpha(0.14))
                .child(text(notice.as_str()).font(typo::subtitle()).color(fixed::WARNING)),
        );
    }

    if s.search_page.status == SearchStatus::EmptyGettingStarted {
        list = list
            .child(section_header("はじめに", t))
            .child(hint_row(glyphs::SEARCH, "名前を打って、アプリやファイルを検索", &[], t))
            .child(hint_row(glyphs::CALCULATOR, "式を打って計算  例: 1980*1.1", &[], t))
            .child(hint_row(glyphs::COMMAND, "選んだ項目のアクションを開く", &["Ctrl".into(), "K".into()], t));
        return list;
    }

    let mut row_idx = 0usize;
    if let Some(calc) = &s.calc_card {
        let on = s.selected == row_idx;
        list = list.child(calc_card_el(calc, on, t));
        row_idx += 1;
    }
    if let Some(color) = &s.color_card {
        let on = s.selected == row_idx;
        list = list.child(color_card_el(color, on, t));
        row_idx += 1;
    }

    if s.search_page.status == SearchStatus::EmptyNoResults {
        list = list.child(
            row()
                .key("empty-notice")
                .w_full()
                .px(8.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .child(text(":?").font(typo::row_title_bold()).color(t.text_tertiary))
                .child(
                    text(format!("「{}」に一致する項目はありません", s.query.text.trim()))
                        .font(typo::row_subtitle())
                        .color(t.text_secondary),
                ),
        );
    }

    let mut last_section = String::new();
    for item in &s.search_page.items {
        if item.section != last_section {
            list = list.child(section_header(&item.section, t));
            last_section = item.section.clone();
        }
        let idx = row_idx;
        list = list.child(item_row(item, idx == s.selected, idx, t));
        row_idx += 1;
    }

    if !s.search_page.fallbacks.is_empty() {
        let title = s.search_page.fallbacks[0].section.clone();
        list = list.child(section_header(&title, t));
        for fb in &s.search_page.fallbacks {
            let idx = row_idx;
            list = list.child(item_row(fb, idx == s.selected, idx, t));
            row_idx += 1;
        }
    }
    list
}

fn split_pane_view(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut left = col()
        .key("split-left")
        .w(dim::FILE_LIST_WIDTH)
        .h_full()
        .min_h(0.0)
        .px(8.0)
        .py(4.0)
        .gap(2.0)
        .scroll(ScrollSpec::default());

    match s.mode {
        PaletteMode::FileSearch => {
            if s.search_page.status == SearchStatus::LoadingContent {
                left = left.child(section_header("本文を検索しています…", t));
                for i in 0..9 {
                    let frac = 0.45 + ((i * 19) % 45) as f32 / 100.0;
                    left = left.child(
                        row()
                            .key(format!("skel-{i}"))
                            .w_full()
                            .h(dim::ROW_HEIGHT)
                            .px(8.0)
                            .gap(10.0)
                            .center_y()
                            .child(el().size(24.0, 24.0).radius(6.0).fill(t.skeleton_bar))
                            .child(el().w_frac(frac).h(12.0).radius(4.0).fill(t.skeleton_bar)),
                    );
                }
            } else {
                for (idx, item) in s.search_page.items.iter().enumerate() {
                    left = left.child(compact_list_row(&item.title, None, &item.icon, idx == s.selected, idx, t));
                }
            }
        }
        PaletteMode::Clipboard => {
            let mut last_group = String::new();
            for (idx, entry) in s.clipboard_items.iter().enumerate() {
                if entry.date_group != last_group {
                    left = left.child(section_header(&entry.date_group, t));
                    last_group = entry.date_group.clone();
                }
                let icon = match entry.color_rgba {
                    Some([r, g, b, a]) => IconHint::ColorSwatch(u32::from_be_bytes([r, g, b, a])),
                    None if entry.kind == friday_core::models::ClipboardTypeFilter::Image => IconHint::ImageThumb,
                    None => IconHint::Glyph { codepoint: '\u{F7E5}', tone: None },
                };
                left = left.child(compact_list_row(&entry.title, None, &icon, idx == s.selected, idx, t));
            }
        }
        PaletteMode::Snippets => {
            for (idx, snip) in s.snippet_items.iter().enumerate() {
                let trailing = if snip.shared {
                    Some("共有")
                } else {
                    snip.keyword.as_deref()
                };
                let icon = IconHint::Glyph { codepoint: '\u{F2F0}', tone: None };
                left = left.child(compact_list_row(&snip.name, trailing, &icon, idx == s.selected, idx, t));
            }
        }
        _ => {}
    }

    let right = preview_pane(s, t);
    row()
        .key("split-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(left)
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(right)
}

fn preview_pane(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut pane = col()
        .key("preview-pane")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .padding(14.0)
        .gap(12.0)
        .scroll(ScrollSpec::default());

    if s.mode == PaletteMode::FileSearch && s.search_page.status == SearchStatus::LoadingContent {
        pane = pane
            .child(el().w_full().h(180.0).radius(dim::RADIUS_CARD).fill(t.skeleton_stage))
            .child(section_header("情報", t));
        for i in 0..4 {
            pane = pane.child(
                row()
                    .w_full()
                    .justify_between()
                    .child(el().w(64.0).h(9.0).radius(4.0).fill(t.skeleton_bar))
                    .child(el().w(120.0 + (i as f32 * 18.0)).h(9.0).radius(4.0).fill(t.skeleton_bar)),
            );
        }
        return pane;
    }

    match &s.preview.content {
        PreviewContent::Text { content, .. } => {
            pane = pane.child(
                el().w_full()
                    .min_h(160.0)
                    .padding(12.0)
                    .radius(dim::RADIUS_CARD)
                    .fill(t.card_fill)
                    .border(1.0, t.card_stroke)
                    .child(text(content.as_str()).w_full().wrap().font(typo::mono_preview()).color(t.text_primary)),
            );
        }
        PreviewContent::ImageMock { caption, accent_bars, .. } => {
            let mut chart = row().w_full().h(130.0).gap(12.0).items_end().justify_center().px(20.0).pb(12.0);
            for (i, &h_frac) in accent_bars.iter().enumerate() {
                let bar_color = if i + 1 == accent_bars.len() {
                    crate::tokens::hex(0xED7D31)
                } else {
                    crate::tokens::hex(0x2E75B6)
                };
                chart = chart.child(el().w(24.0).h(100.0 * h_frac).radius(3.0).fill(bar_color));
            }
            pane = pane.child(
                col()
                    .w_full()
                    .h(180.0)
                    .padding(12.0)
                    .radius(dim::RADIUS_CARD)
                    .fill(Color::WHITE)
                    .border(1.0, t.card_stroke)
                    .child(text(caption.as_str()).font(typo::subtitle()).color(crate::tokens::hex(0x1F4E79)))
                    .child(spacer())
                    .child(chart),
            );
        }
        PreviewContent::Color { rgba: [r, g, b, a], hex: hx, rgb, hsl } => {
            pane = pane.child(
                col()
                    .w_full()
                    .gap(8.0)
                    .child(
                        el().w_full()
                            .h(120.0)
                            .radius(dim::RADIUS_CARD)
                            .fill(crate::tokens::rgba(*r, *g, *b, f32::from(*a) / 255.0))
                            .border(1.0, t.card_stroke),
                    )
                    .child(text(format!("{hx}  ·  {rgb}  ·  {hsl}")).font(typo::mono_preview()).color(t.text_secondary)),
            );
        }
        PreviewContent::Folder { items, remaining_count } => {
            let mut box_col = col()
                .w_full()
                .padding(10.0)
                .gap(4.0)
                .radius(dim::RADIUS_CARD)
                .fill(t.card_fill)
                .border(1.0, t.card_stroke);
            for child in items {
                let g = if child.is_dir { glyphs::FOLDER } else { glyphs::FILE };
                let c = if child.is_dir { fixed::FOLDER_YELLOW } else { t.text_secondary };
                box_col = box_col.child(
                    row()
                        .h(22.0)
                        .gap(8.0)
                        .center_y()
                        .child(text(g).font(typo::glyph(16.0)).color(c))
                        .child(text(child.name.as_str()).font(typo::subtitle()).color(t.text_primary)),
                );
            }
            if *remaining_count > 0 {
                box_col = box_col.child(
                    text(format!("ほか {remaining_count} 件 ・ Tab で中を見る"))
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                );
            }
            pane = pane.child(box_col);
        }
        PreviewContent::MissingFile { message } => {
            pane = pane.child(
                el().w_full()
                    .h(120.0)
                    .center()
                    .radius(dim::RADIUS_CARD)
                    .fill(t.card_fill)
                    .child(text(message.as_str()).font(typo::row_subtitle()).color(t.text_tertiary)),
            );
        }
        PreviewContent::None | PreviewContent::Loading => {}
    }

    if !s.preview.info.is_empty() {
        let mut info_col = col().w_full().gap(6.0).child(
            text("情報").font(typo::preview_info()).color(t.text_tertiary),
        );
        for row_info in &s.preview.info {
            info_col = info_col
                .child(el().w_full().h(1.0).fill(t.separator))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(12.0)
                        .child(text(row_info.label.as_str()).font(typo::preview_info()).color(t.text_tertiary))
                        .child(text(row_info.value.as_str()).font(typo::preview_info()).color(t.text_primary).truncate()),
                );
        }
        pane = pane.child(info_col);
    }

    pane
}

fn tasks_list(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = col()
        .key("tasks-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .py(4.0)
        .gap(2.0)
        .scroll(ScrollSpec::default())
        .child(section_header("ノートのタスク", t));

    for (idx, task) in s.task_items.iter().enumerate() {
        let selected = idx == s.selected;
        let check_g = if task.completed { glyphs::CHECKBOX_ON } else { glyphs::CHECKBOX_OFF };
        let trailing = match &task.due_label {
            Some(due) => format!("{due} · {}", task.note_title),
            None => task.note_title.clone(),
        };
        list = list.child(
            row()
                .key(format!("task-row-{idx}"))
                .w_full()
                .h(dim::ROW_HEIGHT)
                .px(8.0)
                .gap(10.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .fill(if selected { t.selection } else { Color::TRANSPARENT })
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| {
                    s.selected = idx;
                    s.activate_selected();
                })
                .child(
                    text(check_g)
                        .font(typo::glyph(20.0))
                        .color(if task.completed { fixed::SUCCESS } else { t.text_secondary }),
                )
                .child(
                    text(task.text.as_str())
                        .grow(1.0)
                        .truncate()
                        .font(typo::row_title())
                        .color(if task.completed { t.text_tertiary } else { t.text_primary }),
                )
                .child(text(trailing).font(typo::row_subtitle()).color(t.text_tertiary)),
        );
    }
    list
}

fn ai_pane(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut pane = col()
        .key("ai-pane")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(16.0)
        .py(12.0)
        .gap(18.0)
        .scroll(ScrollSpec::default());

    for (i, turn) in s.backend.ai_turns.iter().enumerate() {
        pane = pane.child(
            col()
                .key(format!("ai-turn-{i}"))
                .w_full()
                .gap(8.0)
                .child(text(turn.question.as_str()).w_full().wrap().font(typo::row_subtitle()).color(t.text_secondary))
                .child(text(turn.answer_markdown.as_str()).w_full().wrap().font(typo::row_title()).color(t.text_primary))
                .child(text(turn.provider.as_str()).font(typo::row_subtitle()).color(t.text_tertiary)),
        );
    }
    pane
}

fn footer_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut bar = row()
        .key("palette-footer")
        .w_full()
        .h(dim::FOOTER_HEIGHT)
        .px(12.0)
        .center_y()
        .child(
            // Friday 2-line menu icon on bottom-left
            col()
                .key("footer-menu-btn")
                .role("button")
                .label("メニュー")
                .size(28.0, 28.0)
                .radius(dim::RADIUS_ROW)
                .center()
                .gap(3.0)
                .hover(t.row_hover)
                .on_press(|s: &mut FridayUiState| s.open_window(friday_core::models::FridayWindowKind::Settings))
                .child(el().size(12.0, 1.5).radius(1.0).fill(t.text_secondary))
                .child(el().size(8.0, 1.5).radius(1.0).fill(t.text_secondary)),
        )
        .child(spacer());

    if let Some(primary) = s.primary_action_label() {
        bar = bar
            .child(
                row()
                    .key("footer-primary")
                    .role("button")
                    .label(&primary)
                    .h(28.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .on_press(|s: &mut FridayUiState| s.activate_selected())
                    .child(text(primary).font(typo::row_subtitle()).color(t.text_primary))
                    .child(keycap("↵", KeycapKind::Standard, t)),
            )
            .child(el().w(1.0).h(16.0).mx(4.0).fill(t.outline));
    }

    bar.child(
        row()
            .key("footer-actions")
            .role("button")
            .label("アクション")
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(dim::RADIUS_ROW)
            .hover(t.row_hover)
            .on_press(|s: &mut FridayUiState| s.open_popover())
            .child(text("アクション").font(typo::row_subtitle()).color(t.text_secondary))
            .child(keycap("Ctrl", KeycapKind::Standard, t))
            .child(keycap("K", KeycapKind::Standard, t)),
    )
}

fn section_header(title: &str, t: &FridayTheme) -> El {
    row()
        .w_full()
        .h(dim::SECTION_HEADER_HEIGHT)
        .px(8.0)
        .pt(6.0)
        .center_y()
        .child(text(title).font(typo::section_header()).color(t.text_secondary))
}

fn hint_row(glyph: &str, label: &str, keys: &[String], t: &FridayTheme) -> El {
    let mut r = row()
        .w_full()
        .h(dim::ROW_HEIGHT)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .child(
            el().size(24.0, 24.0)
                .radius(dim::RADIUS_THUMB)
                .fill(t.control_surface)
                .center()
                .child(text(glyph).font(typo::glyph(16.0)).color(t.text_secondary)),
        )
        .child(text(label).grow(1.0).font(typo::row_title()).color(t.text_tertiary));
    if !keys.is_empty() {
        r = r.child(keycap_row(keys, KeycapKind::Standard, t));
    }
    r
}

fn item_row(item: &SearchItem, selected: bool, idx: usize, t: &FridayTheme) -> El {
    let title_el = if !item.match_ranges.is_empty() {
        let mut spans = Vec::new();
        let mut cursor = 0usize;
        for r in &item.match_ranges {
            if r.start > cursor && r.start <= item.title.len() {
                spans.push(Span::new(cursor, r.start).color(t.text_match_rest));
            }
            if r.end <= item.title.len() && r.start < r.end {
                spans.push(Span::new(r.start, r.end).color(t.text_match).weight(600.0));
                cursor = r.end;
            }
        }
        if cursor < item.title.len() {
            spans.push(Span::new(cursor, item.title.len()).color(t.text_match_rest));
        }
        rich(item.title.as_str(), spans).font(typo::row_title()).truncate()
    } else {
        text(item.title.as_str()).font(typo::row_title()).color(t.text_primary).truncate()
    };

    let mut main_col = row().grow(1.0).min_w(0.0).gap(8.0).center_y().child(title_el);
    if let Some(loc) = &item.location {
        main_col = main_col.child(
            text(loc.as_str())
                .shrink()
                .truncate()
                .font(typo::row_subtitle())
                .color(t.text_secondary),
        );
    }

    row()
        .key(format!("item-{idx}-{}", item.id.0))
        .w_full()
        .h(dim::ROW_HEIGHT)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .fill(if selected { t.selection } else { Color::TRANSPARENT })
        .hover(t.row_hover)
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut FridayUiState| {
            s.selected = idx;
            s.refresh_preview();
        })
        .on_double_press(move |s: &mut FridayUiState| {
            s.selected = idx;
            s.activate_selected();
        })
        .child(render_icon(&item.icon, t))
        .child(main_col)
        .child(text(item.kind.label()).font(typo::row_subtitle()).color(t.text_secondary))
}

fn compact_list_row(
    title: &str,
    trailing: Option<&str>,
    icon: &IconHint,
    selected: bool,
    idx: usize,
    t: &FridayTheme,
) -> El {
    let mut r = row()
        .key(format!("split-row-{idx}"))
        .w_full()
        .h(dim::ROW_HEIGHT)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .fill(if selected { t.selection } else { Color::TRANSPARENT })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| {
            s.selected = idx;
            s.refresh_preview();
        })
        .on_double_press(move |s: &mut FridayUiState| {
            s.selected = idx;
            s.activate_selected();
        })
        .child(render_icon(icon, t))
        .child(text(title).grow(1.0).truncate().font(typo::row_title()).color(t.text_primary));
    if let Some(tr) = trailing {
        r = r.child(text(tr).font(typo::row_subtitle()).color(t.text_tertiary));
    }
    r
}

fn render_icon(hint: &IconHint, t: &FridayTheme) -> El {
    match hint {
        IconHint::Glyph { codepoint, tone } => {
            let mut s = String::new();
            s.push(*codepoint);
            if let Some(tone) = tone {
                el().size(24.0, 24.0)
                    .radius(dim::RADIUS_THUMB)
                    .fill(tile_tone_color(*tone))
                    .center()
                    .child(text(s).font(typo::glyph(16.0)).color(fixed::TILE_GLYPH))
            } else {
                el().size(24.0, 24.0)
                    .radius(dim::RADIUS_THUMB)
                    .fill(t.control_surface)
                    .center()
                    .child(text(s).font(typo::glyph(12.0)).color(t.text_secondary))
            }
        }
        IconHint::Folder => el()
            .size(24.0, 24.0)
            .center()
            .child(text(glyphs::FOLDER).font(typo::glyph(20.0)).color(fixed::FOLDER_YELLOW)),
        IconHint::FileExt(ext) => {
            let badge_bg = match ext.as_str() {
                "xlsx" => crate::tokens::hex(0x1E7E46),
                "pdf" => crate::tokens::hex(0xD93A3A),
                "png" | "jpg" => crate::tokens::hex(0x2F6FED),
                _ => crate::tokens::hex(0x4A5568),
            };
            el().size(24.0, 24.0)
                .radius(dim::RADIUS_THUMB)
                .fill(badge_bg)
                .center()
                .child(text(ext.to_uppercase()).font(rune::TextStyle::new(8.5, 600.0).lh(10.0)).color(Color::WHITE))
        }
        IconHint::AppBadge { monogram, tone } => el()
            .size(24.0, 24.0)
            .radius(dim::RADIUS_THUMB)
            .fill(tile_tone_color(*tone))
            .center()
            .child(text(monogram.as_str()).font(rune::TextStyle::new(10.0, 600.0).lh(12.0)).color(Color::WHITE)),
        IconHint::Browser => el()
            .size(24.0, 24.0)
            .radius(dim::RADIUS_THUMB)
            .fill(crate::tokens::hex(0x0078D4))
            .center()
            .child(text(glyphs::WEB_SEARCH).font(typo::glyph(16.0)).color(Color::WHITE)),
        IconHint::ColorSwatch(packed) => {
            let [r, g, b, a] = packed.to_be_bytes();
            el().size(24.0, 24.0)
                .radius(dim::RADIUS_THUMB)
                .fill(crate::tokens::rgba(r, g, b, f32::from(a) / 255.0))
                .border(1.0, t.card_stroke)
        }
        IconHint::ImageThumb => el()
            .size(24.0, 24.0)
            .radius(dim::RADIUS_THUMB)
            .fill(crate::tokens::hex(0x2E75B6))
            .center()
            .child(text(glyphs::IMAGE).font(typo::glyph(16.0)).color(Color::WHITE)),
        IconHint::WindowLayout(_) => el()
            .size(24.0, 24.0)
            .radius(dim::RADIUS_THUMB)
            .fill(tile_tone_color(friday_core::models::TileTone::Blue))
            .center()
            .child(text(glyphs::WINDOW_MGMT).font(typo::glyph(16.0)).color(Color::WHITE)),
    }
}

fn calc_card_el(card: &friday_core::calculator::CalcCard, selected: bool, t: &FridayTheme) -> El {
    row()
        .key("calc-card")
        .w_full()
        .py(22.0)
        .px(12.0)
        .radius(dim::RADIUS_CARD)
        .fill(if selected { t.selection } else { t.card_fill })
        .border(1.0, t.card_stroke)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .center()
                .gap(8.0)
                .child(text(card.expression.as_str()).font(typo::calc_value()).color(t.text_primary))
                .child(badge_pill(&card.left_badge, t)),
        )
        .child(text(glyphs::ARROW_RIGHT).font(typo::glyph(16.0)).color(t.text_tertiary))
        .child(
            col()
                .grow(1.0)
                .center()
                .gap(8.0)
                .child(text(card.answer.as_str()).font(typo::calc_value()).color(t.text_primary))
                .child(badge_pill(&card.right_badge, t)),
        )
}

fn color_card_el(card: &friday_core::calculator::ColorCard, selected: bool, t: &FridayTheme) -> El {
    let [r, g, b, a] = card.rgba;
    row()
        .key("color-card")
        .w_full()
        .padding(14.0)
        .gap(14.0)
        .radius(dim::RADIUS_CARD)
        .fill(if selected { t.selection } else { t.card_fill })
        .border(1.0, t.card_stroke)
        .child(
            el().size(64.0, 56.0)
                .radius(dim::RADIUS_THUMB)
                .fill(crate::tokens::rgba(r, g, b, f32::from(a) / 255.0))
                .border(1.0, t.card_stroke),
        )
        .child(
            col()
                .grow(1.0)
                .center()
                .gap(6.0)
                .child(text(card.hex.as_str()).font(typo::calc_value()).color(t.text_primary))
                .child(badge_pill(&card.format_label, t)),
        )
}

fn badge_pill(label: &str, t: &FridayTheme) -> El {
    el().h(18.0)
        .px(6.0)
        .radius(6.0)
        .fill(t.control_surface)
        .center()
        .child(text(label).font(typo::badge()).color(t.text_secondary))
}

fn action_popover(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut items = col().w_full().padding(6.0).gap(2.0);
    for (idx, act) in s.popover_actions.iter().enumerate() {
        if act.separator_before && idx > 0 {
            items = items.child(el().w_full().h(1.0).my(3.0).fill(t.separator));
        }
        let selected = idx == s.popover_selected;
        let fg = if act.destructive { fixed::DESTRUCTIVE } else { t.text_primary };
        let mut g = String::new();
        g.push(act.glyph);
        let act_id = act.id.clone();
        items = items.child(
            row()
                .key(format!("pop-act-{idx}"))
                .w_full()
                .h(dim::MENU_ROW_HEIGHT)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .fill(if selected { t.selection } else { Color::TRANSPARENT })
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| {
                    if let Some(id) = s.selected_item_id() {
                        s.run_action(&act_id, &id, false);
                    }
                })
                .child(text(g).font(typo::glyph(16.0)).color(if act.destructive { fixed::DESTRUCTIVE } else { t.text_secondary }))
                .child(text(act.label.as_str()).grow(1.0).font(typo::row_title()).color(fg))
                .child(keycap_row(&act.shortcut, KeycapKind::Standard, t)),
        );
    }

    el().key("action-popover")
        .pin(None, None, Some(12.0), Some(dim::FOOTER_HEIGHT + 6.0))
        .w(dim::MENU_WIDTH)
        .radius(dim::RADIUS_MENU)
        .clip_rounded(dim::RADIUS_MENU)
        .border(1.0, t.card_stroke)
        .shadow(12.0, 28.0, Color::BLACK.alpha(0.36))
        .child(
            effect(MARK_POPOVER_GLASS)
                .key("popover-glass")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_MENU),
        )
        .child(col().w_full().fill(t.menu_surface.alpha(0.72)).child(items))
}

fn confirm_dialog_overlay(dlg: &friday_core::models::ConfirmDialog, t: &FridayTheme) -> El {
    let act_id = dlg.pending_action_id.clone();
    let target_id = dlg.pending_target_id.clone();
    el().key("confirm-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(t.dialog_dimming)
        .center()
        .child(
            col()
                .key("confirm-dialog")
                .role("dialog")
                .label(&dlg.title)
                .w(320.0)
                .padding(18.0)
                .gap(12.0)
                .radius(dim::RADIUS_DIALOG)
                .fill(t.dialog_surface)
                .border(1.0, t.card_stroke)
                .shadow(10.0, 24.0, Color::BLACK.alpha(0.42))
                .child(text(dlg.title.as_str()).font(typo::row_title_bold()).color(t.text_primary))
                .child(text(dlg.message.as_str()).w_full().wrap().font(typo::row_subtitle()).color(t.text_secondary))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            el().key("dlg-cancel")
                                .role("button")
                                .label(&dlg.cancel_label)
                                .grow(1.0)
                                .h(34.0)
                                .radius(dim::RADIUS_CONTROL)
                                .fill(t.control_surface)
                                .hover(t.row_hover)
                                .center()
                                .on_press(|s: &mut FridayUiState| s.confirm_dialog = None)
                                .child(text(dlg.cancel_label.as_str()).font(typo::row_subtitle()).color(t.text_primary)),
                        )
                        .child(
                            el().key("dlg-confirm")
                                .role("button")
                                .label(&dlg.confirm_label)
                                .grow(1.0)
                                .h(34.0)
                                .radius(dim::RADIUS_CONTROL)
                                .fill(if dlg.destructive { fixed::DESTRUCTIVE } else { t.neutral_accent })
                                .center()
                                .on_press(move |s: &mut FridayUiState| s.run_action(&act_id, &target_id, true))
                                .child(text(dlg.confirm_label.as_str()).font(typo::row_subtitle()).color(Color::WHITE)),
                        ),
                ),
        )
}

fn hud_toast(hud: &friday_core::models::HudNotice, t: &FridayTheme) -> El {
    let icon = if hud.is_error { glyphs::DANGER } else { glyphs::SUCCESS };
    let color = if hud.is_error { fixed::DESTRUCTIVE } else { fixed::SUCCESS };
    el().key("hud-wrap")
        .pin(Some(0.0), None, Some(0.0), Some(52.0))
        .center()
        .child(
            row()
                .key("hud-toast")
                .px(14.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .radius(dim::RADIUS_HUD)
                .fill(t.menu_surface)
                .border(1.0, t.card_stroke)
                .shadow(8.0, 20.0, Color::BLACK.alpha(0.32))
                .on_press(|s: &mut FridayUiState| s.hud = None)
                .child(text(icon).font(typo::glyph(16.0)).color(color))
                .child(text(hud.message.as_str()).font(typo::row_title()).color(t.text_primary)),
        )
}
