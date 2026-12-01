//! Tasks mode (checkbox rows) and AI / AI Actions mode (full-width Q&A, Markdown 18/16/14, ADR-0080/0081).

use friday_core::models::{AiTurnStatus, HudNotice, PaletteMode};
use rune::{Color, El, GrowthSpec, ScrollFade, ScrollSpec, Span, col, el, rich, row, spacer, text};

use super::rows::{empty_row, list_container, section_header};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, typo};
use crate::widgets::{badge, glyph, hairline, tinted_badge};

pub fn tasks_list(s: &FridayUiState, t: &FridayTheme) -> El {
    let open = s.task_items.iter().filter(|x| !x.completed).count();
    let list = list_container("tasks-list").child(section_header(
        &format!("ノートのタスク ・ 未完了 {open} 件"),
        true,
        t,
    ));
    if s.task_items.is_empty() {
        let q = s.query.text.trim();
        let msg = if q.is_empty() {
            "タスクはありません".to_owned()
        } else {
            format!("「{q}」に一致するタスクはありません")
        };
        return list.child(empty_row(if q.is_empty() { ":/" } else { ":?" }, &msg, t));
    }
    // Only mounted rows are built (Rune `virtual_rows`), keyed as `selected_row_key` scrolls.
    let theme = *t;
    let selected_key = s.selected_row_key().map(|(_, k)| k);
    let list = list.child(
        col()
            .key("task-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                s.task_items.len(),
                dim::ROW_HEIGHT,
                |_s: &FridayUiState, i| format!("task-row-{i}").into(),
                move |s: &FridayUiState, i| task_row(s, i, &theme),
            )
            .virtual_rows_version(s.task_items.len())
            .virtual_overscan(0.5, 0.25)
            .virtual_selected_row(selected_key.as_deref()),
    );
    list.child(
        row()
            .key("tasks-hint")
            .w_full()
            .h(32.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .child(
                text("Space で完了を切り替え")
                    .font(typo::subtitle())
                    .color(t.text_tertiary),
            )
            .child(spacer())
            .child(
                text(if s.show_completed_tasks {
                    "完了を隠す"
                } else {
                    "完了を表示"
                })
                .font(typo::subtitle())
                .color(t.text_tertiary),
            )
            .child(keycap("Ctrl", KeycapKind::Standard, t))
            .child(keycap("D", KeycapKind::Standard, t)),
    )
}

/// One task row (checkbox, text, due badge, source note), built only while mounted.
fn task_row(s: &FridayUiState, idx: usize, t: &FridayTheme) -> El {
    let Some(task) = s.task_items.get(idx) else {
        return el();
    };
    let selected = idx == s.selected;
    let check = el()
        .key(format!("task-check-{idx}"))
        .role("checkbox")
        .label(format!("{} を完了にする", task.text))
        .checked(task.completed)
        .size(24.0, 24.0)
        .radius(dim::RADIUS_THUMB)
        .hover(t.row_hover)
        .center()
        .on_press(move |s: &mut FridayUiState| s.toggle_task_at(idx))
        .child(glyph(
            if task.completed {
                glyphs::CHECKBOX_ON
            } else {
                glyphs::CHECKBOX_OFF
            },
            20.0,
            if task.completed {
                t.neutral_accent
            } else {
                t.text_secondary
            },
        ));
    let title = text(task.text.as_str())
        .grow(1.0)
        .min_w(0.0)
        .truncate()
        .font(typo::row_title())
        .color(if task.completed {
            t.text_tertiary
        } else {
            t.text_primary
        });
    let mut trailing = row().gap(8.0).center_y();
    if let Some(due) = &task.due_label {
        trailing = trailing.child(badge(due, t));
    }
    trailing = trailing.child(
        text(task.note_title.as_str())
            .max_w(160.0)
            .truncate()
            .font(typo::row_trailing())
            .color(t.text_tertiary),
    );
    row()
        .key(format!("task-row-{idx}"))
        .role("option")
        .label(task.text.as_str())
        .checked(selected)
        .w_full()
        .h(dim::ROW_HEIGHT)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| s.select(idx))
        .on_double_press(move |s: &mut FridayUiState| s.toggle_task_at(idx))
        .child(check)
        .child(title)
        .child(trailing)
}

/// Inline `code` spans inside a Markdown line.
fn inline_md(line: &str, style: rune::TextStyle, color: Color, t: &FridayTheme) -> El {
    if !line.contains('`') && !line.contains("**") {
        return text(line).w_full().font(style).color(color);
    }
    // Strip `**` markers and mark `code` spans (byte ranges in the cleaned string).
    let mut out = String::new();
    let mut spans = Vec::new();
    let mut in_code = false;
    let mut in_bold = false;
    let mut seg_start = 0usize;
    let mut chars = line.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        if c == '`' {
            if in_code {
                spans.push(
                    Span::new(seg_start, out.len())
                        .mono()
                        .bg(t.control_surface, 2.0),
                );
            }
            in_code = !in_code;
            seg_start = out.len();
        } else if c == '*' && chars.peek().map(|(_, n)| *n) == Some('*') {
            chars.next();
            if in_bold {
                spans.push(Span::new(seg_start, out.len()).weight(700.0));
            }
            in_bold = !in_bold;
            seg_start = out.len();
        } else {
            out.push(c);
        }
    }
    rich(out, spans).w_full().font(style).color(color)
}

/// Renders the subset of Markdown Friday styles: headings (18/16/14 bold), bullets (secondary
/// marker), fenced code (mono 13), inline code and bold. No cards or frames (DESIGN §6).
fn markdown(md: &str, key: &str, t: &FridayTheme) -> El {
    let mut out = col().key(key.to_owned()).w_full().gap(6.0);
    let mut in_code = false;
    let mut code = String::new();
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            if in_code {
                out = out.child(
                    text(code.trim_end().to_owned())
                        .w_full()
                        .padding(10.0)
                        .radius(dim::RADIUS_ROW)
                        .fill(t.card_fill)
                        .font(typo::mono13())
                        .color(t.text_primary),
                );
                code.clear();
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            code.push_str(line);
            code.push('\n');
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=3).contains(&level) && trimmed[level..].starts_with(' ') {
            out = out.child(
                text(trimmed[level + 1..].to_owned())
                    .w_full()
                    .mt(4.0)
                    .font(typo::md_heading(level))
                    .color(t.text_primary),
            );
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            out = out.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_start()
                    .child(text("•").font(typo::ai_answer()).color(t.text_secondary))
                    .child(el().grow(1.0).min_w(0.0).child(inline_md(
                        item,
                        typo::ai_answer(),
                        t.text_primary,
                        t,
                    ))),
            );
        } else {
            out = out.child(inline_md(trimmed, typo::ai_answer(), t.text_primary, t));
        }
    }
    out
}

fn status_label(st: AiTurnStatus) -> &'static str {
    match st {
        AiTurnStatus::Sending => "送っています…",
        AiTurnStatus::Streaming => "答えています…",
        AiTurnStatus::Done => "",
        AiTurnStatus::Stopped => "途中で止めました",
        AiTurnStatus::Error => "送れませんでした",
    }
}

pub fn ai_pane(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut pane = col()
        .key("ai-pane")
        .role("log")
        .label("AI の会話")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .py(14.0)
        .gap(22.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(16.0));

    if s.backend.ai_turns().is_empty() {
        pane = pane.child(empty_row(
            ":/",
            "まだ質問はありません。入力して Enter で送信します",
            t,
        ));
    }
    let n_turns = s.backend.ai_turns().len();
    for (i, turn) in s.backend.ai_turns().iter().enumerate() {
        let mut status = row().gap(8.0).center_y().child(
            text(turn.provider.as_str())
                .font(typo::ai_question())
                .color(t.text_tertiary),
        );
        let label = status_label(turn.status);
        if !label.is_empty() {
            status = status.child(text(label).font(typo::ai_question()).color(
                if turn.status == AiTurnStatus::Error {
                    fixed::DESTRUCTIVE
                } else {
                    t.text_tertiary
                },
            ));
        }
        if turn.provider.contains("モック") {
            status = status.child(badge("モック", t));
        }
        if i + 1 == n_turns
            && matches!(turn.status, AiTurnStatus::Sending | AiTurnStatus::Streaming)
        {
            status = status.child(
                row()
                    .key("ai-stop")
                    .role("button")
                    .label("停止")
                    .focusable(true)
                    .h(24.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .no_window_drag()
                    .on_press(|s: &mut FridayUiState| s.stop_ai())
                    .child(
                        text("停止")
                            .font(typo::row_subtitle())
                            .color(t.text_primary),
                    )
                    .child(keycap("Esc", KeycapKind::Standard, t)),
            );
        }
        let mut turn_col = col()
            .key(format!("ai-turn-{i}"))
            .role("article")
            .w_full()
            .gap(10.0)
            .child(
                text(turn.question.as_str())
                    .w_full()
                    .wrap()
                    .font(typo::ai_question())
                    .color(t.text_secondary),
            )
            .child(
                if matches!(turn.status, AiTurnStatus::Sending | AiTurnStatus::Streaming)
                    && turn.answer_markdown.trim().is_empty()
                {
                    ai_answer_skeleton(i, t)
                } else {
                    markdown(&turn.answer_markdown, &format!("ai-answer-{i}"), t)
                },
            )
            .child(status);
        if turn.status == AiTurnStatus::Error {
            turn_col = turn_col.child(
                text("設定の AI を開く")
                    .key(format!("ai-open-settings-{i}"))
                    .role("link")
                    .font(typo::ai_question())
                    .color(t.text_primary)
                    .on_press(|s: &mut FridayUiState| {
                        s.open_window(friday_core::models::FridayWindowKind::Settings);
                        s.navigate_settings(crate::state::SettingsCategory::Ai);
                    }),
            );
        }
        pane = pane.child(turn_col);
    }

    let prompt = s.query.text.trim();
    if !prompt.is_empty() {
        pane = pane.child(ai_send_confirmation(s, prompt, t));
    }
    pane
}

/// Realistic paragraph skeleton shown while waiting for the first AI streaming token.
fn ai_answer_skeleton(turn_idx: usize, t: &FridayTheme) -> El {
    let mut block = col()
        .key(format!("ai-answer-skel-{turn_idx}"))
        .role("status")
        .label("応答を生成しています…")
        .w_full()
        .gap(8.0)
        .py(4.0);
    for (i, &w) in [0.92f32, 0.86, 0.74, 0.44].iter().enumerate() {
        let y = 80.0 + i as f32 * 22.0;
        block = block.child(
            el().key(format!("ai-skel-{turn_idx}-{i}"))
                .w_frac(w)
                .h(11.0)
                .radius(4.0)
                .fill(t.skeleton_bar)
                .looping(crate::palette::split::skeleton_wave(40.0, y)),
        );
    }
    block
}

/// AI Actions send confirmation (送り先・操作名・送る文・文字数) in the same text hierarchy — no card.
fn ai_send_confirmation(s: &FridayUiState, prompt: &str, t: &FridayTheme) -> El {
    let provider = s
        .backend
        .ai_turns()
        .last()
        .map(|x| x.provider.split(' ').next().unwrap_or("Ollama").to_owned())
        .unwrap_or_else(|| "Ollama".to_owned());
    let n = prompt.chars().count();
    let shown = if n > 120 {
        let head: String = prompt.chars().take(60).collect();
        let tail: String = prompt.chars().skip(n - 40).collect();
        format!("{head} … {tail}")
    } else {
        prompt.to_owned()
    };
    let kv = |k: &str, v: El| {
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(
                text(k)
                    .w(64.0)
                    .font(typo::ai_question())
                    .color(t.text_tertiary),
            )
            .child(v)
    };
    col()
        .key("ai-confirm")
        .role("group")
        .label("送信前の確認")
        .w_full()
        .gap(8.0)
        .child(hairline(t))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(glyph(glyphs::AI, 16.0, t.text_secondary))
                .child(
                    text("送信前の確認")
                        .font(typo::row_title_bold())
                        .color(t.text_primary),
                )
                .child(spacer())
                .child(tinted_badge(&provider, t.text_secondary)),
        )
        .child(kv(
            "送り先",
            text(provider.clone())
                .font(typo::ai_question())
                .color(t.text_primary),
        ))
        .child(kv(
            "操作",
            text(if s.mode == PaletteMode::Ai {
                "追加の質問を送る"
            } else {
                "質問を送る"
            })
            .font(typo::ai_question())
            .color(t.text_primary),
        ))
        .child(kv(
            "送る文",
            el().grow(1.0).min_w(0.0).child(
                text(shown)
                    .w_full()
                    .font(typo::ai_question())
                    .color(t.text_primary),
            ),
        ))
        .child(kv(
            "文字数",
            text(format!("{n} 文字"))
                .font(typo::ai_question())
                .color(t.text_primary),
        ))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(spacer())
                .child(
                    row()
                        .key("ai-send")
                        .role("button")
                        .label("送信")
                        .h(28.0)
                        .px(8.0)
                        .gap(6.0)
                        .center_y()
                        .radius(dim::RADIUS_ROW)
                        .hover(t.row_hover)
                        .on_press(|s: &mut FridayUiState| s.activate_selected())
                        .child(
                            text("送信")
                                .font(typo::row_subtitle())
                                .color(t.text_primary),
                        )
                        .child(keycap("↵", KeycapKind::Standard, t)),
                )
                .child(
                    row()
                        .key("ai-cancel")
                        .role("button")
                        .label("やめる")
                        .h(28.0)
                        .px(8.0)
                        .gap(6.0)
                        .center_y()
                        .radius(dim::RADIUS_ROW)
                        .hover(t.row_hover)
                        .on_press(|s: &mut FridayUiState| {
                            s.query.clear();
                            s.hud = Some(HudNotice {
                                message: "送信をやめました".into(),
                                is_error: false,
                            });
                        })
                        .child(
                            text("やめる")
                                .font(typo::row_subtitle())
                                .color(t.text_secondary),
                        )
                        .child(keycap("Esc", KeycapKind::Standard, t)),
                ),
        )
}
