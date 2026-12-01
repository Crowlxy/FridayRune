//! Notes window (560×400, ADR-0037): draggable 52px header with centered title and a floating
//! toolbar, toggleable Markdown formatting bar, editable body, Ctrl+F find bar, and a footer.

use friday_core::models::{FridayWindowKind, HudNotice};
use rune::{Color, Cx, El, KeyEvent, TextStyle, Tx, col, el, row, spacer, text, text_input};

use super::surface_window;
use crate::glass::{Glass, glass_layer};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, NoteFormat};
use crate::tokens::{FridayTheme, dim, typo};
use crate::widgets::{glyph, glyph_button, hairline, popover_shell};

/// What a formatting-bar button does: a Markdown format on the selection, or a line prefix.
#[derive(Clone, Copy)]
enum FormatAction {
    Format(NoteFormat),
    Prefix(&'static str),
}

/// Formatting bar: id, label, shortcut hint, action.
const FORMATS: [(&str, &str, &str, FormatAction); 9] = [
    (
        "h1",
        "H1",
        "Ctrl+Shift+H",
        FormatAction::Format(NoteFormat::Heading(1)),
    ),
    ("h2", "H2", "", FormatAction::Format(NoteFormat::Heading(2))),
    (
        "bold",
        "B",
        "Ctrl+B",
        FormatAction::Format(NoteFormat::Bold),
    ),
    (
        "italic",
        "I",
        "Ctrl+I",
        FormatAction::Format(NoteFormat::Italic),
    ),
    (
        "strike",
        "S",
        "Ctrl+Shift+X",
        FormatAction::Format(NoteFormat::Strike),
    ),
    (
        "code",
        "コード",
        "Ctrl+E",
        FormatAction::Format(NoteFormat::Code),
    ),
    (
        "link",
        "リンク",
        "Ctrl+K",
        FormatAction::Format(NoteFormat::Link),
    ),
    ("list", "リスト", "", FormatAction::Prefix("- ")),
    ("task", "タスク", "", FormatAction::Prefix("- [ ] ")),
];

pub fn notes_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let title = s.active_note_display_title();
    let chars = s.note_editor.text.chars().count();
    let lines = s.note_editor.text.lines().count().max(1);

    // Floating toolbar (`FloatSurfaceBrush`, NoteToolbarPadding / Radius).
    let toolbar = row()
        .key("notes-toolbar")
        .role("toolbar")
        .label("ノートの操作")
        .gap(2.0)
        .padding(3.0)
        .radius(10.0)
        .no_window_drag()
        .child(glass_layer(
            "notes-toolbar-glass",
            Glass::Regular,
            10.0,
            t,
            0.0,
        ))
        .child(glyph_button(
            "note-new",
            glyphs::ADD,
            "新しいノート (Ctrl+N)",
            false,
            t,
            |s: &mut FridayUiState| s.new_note(),
        ))
        .child(glyph_button(
            "note-browse",
            glyphs::NOTES_BROWSE,
            "ノートを選ぶ (Ctrl+P)",
            s.note_switcher_open,
            t,
            |s: &mut FridayUiState| {
                s.note_switcher_open = !s.note_switcher_open;
            },
        ))
        .child(glyph_button(
            "note-folder",
            glyphs::FOLDER,
            "フォルダを開く",
            false,
            t,
            |s: &mut FridayUiState| s.open_notes_folder(),
        ))
        .child(glyph_button(
            "note-format",
            glyphs::FORMATTING,
            "書式バー",
            s.note_toolbar_open,
            t,
            |s: &mut FridayUiState| {
                s.note_toolbar_open = !s.note_toolbar_open;
            },
        ))
        .child(glyph_button(
            "note-close",
            glyphs::DISMISS,
            "閉じる (Esc)",
            false,
            t,
            |s: &mut FridayUiState| {
                s.commit_note();
                s.open_window(FridayWindowKind::Palette);
            },
        ));

    let header = el()
        .key("notes-header")
        .w_full()
        .h(52.0)
        .window_drag()
        .child(
            row()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .px(170.0)
                .child(
                    text(title.as_str())
                        .key("notes-title")
                        .truncate()
                        .font(typo::row_title_bold())
                        .color(t.text_primary),
                ),
        )
        .child(
            row()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .px(12.0)
                .center_y()
                .child(
                    row()
                        .key("note-back")
                        .role("button")
                        .label("パレットへ戻る")
                        .h(28.0)
                        .px(8.0)
                        .gap(6.0)
                        .center_y()
                        .radius(dim::RADIUS_ROW)
                        .hover(t.row_hover)
                        .no_window_drag()
                        .on_press(|s: &mut FridayUiState| {
                            s.commit_note();
                            s.open_window(FridayWindowKind::Palette);
                        })
                        .child(glyph(glyphs::BACK, 12.0, t.text_secondary))
                        .child(
                            text("パレット")
                                .font(typo::row_subtitle())
                                .color(t.text_secondary),
                        ),
                )
                .child(spacer())
                .child(toolbar),
        );

    let mut content = col().key("notes-content").w_full().h_full().child(header);

    if s.note_toolbar_open {
        let mut bar = row()
            .key("notes-format-bar")
            .role("toolbar")
            .label("書式")
            .gap(2.0)
            .padding(3.0)
            .radius(10.0)
            .child(glass_layer(
                "notes-format-bar-glass",
                Glass::Regular,
                10.0,
                t,
                0.0,
            ));
        for (id, label, hint, action) in FORMATS {
            let style = match id {
                "bold" => TextStyle::new(13.0, 700.0).lh(16.0),
                "italic" => TextStyle::new(13.0, 400.0).italic().lh(16.0),
                _ => TextStyle::new(12.0, 600.0).lh(16.0),
            };
            let tip = if hint.is_empty() {
                label.to_owned()
            } else {
                format!("{label} ({hint})")
            };
            bar = bar.child(
                el().key(format!("fmt-{id}"))
                    .role("button")
                    .label(tip)
                    .h(26.0)
                    .min_w(28.0)
                    .px(6.0)
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .center()
                    // Keep the editor focused so the caret / selection stays where it was.
                    .preserve_focus_on_press(true)
                    .on_press(move |s: &mut FridayUiState| match action {
                        FormatAction::Format(f) => {
                            s.apply_note_format(f);
                        }
                        FormatAction::Prefix(p) => s.insert_markdown(p),
                    })
                    .child(text(label).font(style).color(t.text_primary)),
            );
        }
        content = content.child(row().w_full().px(16.0).pb(6.0).child(bar));
    }

    content = content.child(
        col()
            .key("notes-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(22.0)
            .py(6.0)
            .child(
                text_input(&s.note_editor, typo::note_body())
                    .key("note-editor")
                    .label("ノート本文")
                    .w_full()
                    .grow(1.0)
                    .color(t.text_primary)
                    .placeholder("ここに入力…", t.text_secondary)
                    .on_edit(|s: &mut FridayUiState| &mut s.note_editor)
                    .on_input_change(|s: &mut FridayUiState, _| s.note_dirty = true)
                    .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                        s.handle_key(ev, tx)
                    }),
            ),
    );

    content = content.child(hairline(t)).child(
        row()
            .key("notes-footer")
            .w_full()
            .h(34.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(
                text(format!("{chars} 文字 ・ {lines} 行"))
                    .font(typo::subtitle())
                    .color(t.text_tertiary),
            )
            .child(spacer())
            .child(
                text(if s.note_dirty {
                    "未保存の変更"
                } else {
                    "保存済み"
                })
                .font(typo::subtitle())
                .color(t.text_tertiary),
            )
            .child(
                row()
                    .key("note-save")
                    .role("button")
                    .label("保存")
                    .h(24.0)
                    .px(6.0)
                    .gap(4.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .on_press(|s: &mut FridayUiState| {
                        s.commit_note();
                        s.hud = Some(HudNotice {
                            message: "ノートを保存しました".into(),
                            is_error: false,
                        });
                    })
                    .child(keycap("Ctrl", KeycapKind::Standard, t))
                    .child(keycap("S", KeycapKind::Standard, t)),
            ),
    );

    let mut root = surface_window("notes-root", "Notes", s, t, content);
    if s.note_find_open {
        root = root.child(find_bar(s, t));
    }
    if s.note_switcher_open {
        root = root.child(note_switcher(s, t));
    }
    if let Some(h) = &s.hud {
        root = root.child(crate::palette::overlays::hud_toast(h, false, t));
    }
    root
}

fn find_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    let n = s.note_find_matches();
    let has_q = !s.note_find_query.text.trim().is_empty();
    row()
        .key("note-find-bar")
        .role("search")
        .label("ノート内を検索")
        .pin(None, Some(56.0), Some(14.0), None)
        .w(260.0)
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(10.0)
        .fill(t.menu_surface)
        .border(1.0, t.card_stroke)
        .shadow(6.0, 16.0, Color::BLACK.alpha(0.28))
        .child(glyph(glyphs::SEARCH, 16.0, t.text_tertiary))
        .child(
            text_input(&s.note_find_query, typo::row_subtitle())
                .key("note-find-input")
                .label("検索語")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder("ノート内を検索", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.note_find_query)
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        )
        .child(
            text(if has_q {
                format!("{n} 件")
            } else {
                String::new()
            })
            .font(typo::preview_info())
            .color(t.text_tertiary),
        )
        .child(glyph_button(
            "note-find-close",
            glyphs::DISMISS,
            "検索を閉じる",
            false,
            t,
            |s: &mut FridayUiState| s.note_find_open = false,
        ))
}

fn note_switcher(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = col().w_full().padding(dim::POPOVER_INSET).gap(1.0);
    for (i, n) in s.backend.notes().iter().enumerate() {
        let on = i == s.active_note_idx;
        let title = if on {
            s.active_note_display_title()
        } else {
            n.display_title()
        };
        list = list.child(
            row()
                .key(format!("note-item-{i}"))
                .role("menuitem")
                .label(title.as_str())
                .checked(on)
                .w_full()
                .h(40.0)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(dim::RADIUS_POPOVER_ROW)
                .fill(if on { t.selection } else { Color::TRANSPARENT })
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| s.switch_note(i))
                .child(glyph(glyphs::NOTE, 16.0, t.text_secondary))
                .child(
                    text(title.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(typo::row_title())
                        .color(t.text_primary),
                )
                .child(
                    text(n.updated_label.as_str())
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                ),
        );
    }
    popover_shell("note-switcher", 280.0, t, list).pin(None, Some(52.0), Some(12.0), None)
}
