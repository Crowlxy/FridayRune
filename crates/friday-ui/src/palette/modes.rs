//! Tasks mode (checkbox rows) and AI / AI Actions mode (full-width Q&A, Markdown 18/16/14, ADR-0080/0081).

use friday_core::models::AiTurnStatus;
use rune::{Color, El, GrowthSpec, ScrollFade, ScrollSpec, Span, col, el, rich, row, text};

use super::rows::{empty_row, list_container, section_header};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, typo};
use crate::widgets::{badge, glyph};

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
    list.child(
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
        .font(typo::list_title())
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
            .font(typo::list_meta())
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
        .on_secondary_press(move |s: &mut FridayUiState, _p, _tx: &mut rune::Tx| {
            s.select(idx);
            s.open_popover();
        })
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
        .px(16.0)
        .py(14.0)
        .gap(22.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(16.0));

    if let Some(action) = s.ai_action.as_ref().filter(|_| s.ai_action_pending()) {
        return ai_action_pane(pane, action, t);
    }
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
                // An AI Actions prompt runs up to 32,000 characters: lay out its edges only.
                text(friday_core::ai_actions::confirmation_preview(
                    &turn.question,
                    friday_core::ai_actions::PREVIEW_EDGE,
                ))
                .w_full()
                .wrap()
                .px(12.0)
                .py(9.0)
                .radius(dim::RADIUS_CONTROL)
                .fill(t.card_fill)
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
                        s.open_settings_tab(crate::state::SettingsCategory::Ai);
                    }),
            );
        }
        pane = pane.child(turn_col);
    }

    pane
}

/// `12345` → `12,345` (C# `N0`).
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// AI Actions before sending (C# `RenderAiActions`): the operation list, the Ask hint, or the
/// exact text that Enter sends.
fn ai_action_pane(mut pane: El, action: &crate::state::AiActionState, t: &FridayTheme) -> El {
    use friday_core::ai_actions::{self, AiActionKind};

    let status = |label: String| {
        text(label)
            .w_full()
            .wrap()
            .font(typo::ai_question())
            .color(t.text_tertiary)
    };
    if action.text.is_empty() && action.prompt.is_none() {
        return pane.child(status("選択中の文字を読めませんでした".to_owned()));
    }
    if let Some((prompt, provider)) = &action.prompt {
        let kind = action.kind.map_or("", ai_actions::name);
        let keys = row()
            .gap(6.0)
            .center_y()
            .child(keycap("↵", KeycapKind::Standard, t))
            .child(
                text("送る")
                    .font(typo::ai_question())
                    .color(t.text_tertiary),
            )
            .child(keycap("Esc", KeycapKind::Standard, t))
            .child(
                text("やめる")
                    .font(typo::ai_question())
                    .color(t.text_tertiary),
            );
        return pane
            .gap(10.0)
            .child(status(format!(
                "{} · {kind}",
                friday_core::palette::ai_provider_name(Some(provider))
            )))
            .child(status(format!(
                "送る文（{} 文字）",
                thousands(ai_actions::utf16_len(prompt))
            )))
            .child(
                text(ai_actions::confirmation_preview(
                    prompt,
                    ai_actions::PREVIEW_EDGE,
                ))
                .key("ai-action-preview")
                .w_full()
                .wrap()
                .font(typo::ai_question())
                .color(t.text_primary),
            )
            .child(keys);
    }
    // The operation list shares the launcher rows' insets and rhythm.
    pane = pane.px(8.0).py(0.0).gap(0.0).child(section_header(
        &format!(
            "AI Actions · {} 文字",
            thousands(ai_actions::utf16_len(&action.text))
        ),
        true,
        t,
    ));
    if action.kind == Some(AiActionKind::Ask) {
        return pane.child(
            status("入力欄に質問を入れ、Enter で送る文を確認してください".to_owned())
                .px(8.0)
                .pt(4.0),
        );
    }
    for (i, (kind, name)) in ai_actions::ALL.iter().copied().enumerate() {
        let selected = i == action.index;
        pane = pane.child(
            row()
                .key(format!("ai-action-{i}"))
                .role("option")
                .label(name)
                .checked(selected)
                .w_full()
                .h(dim::ROW_HEIGHT)
                .px(8.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .fill(if selected {
                    t.selection
                } else {
                    Color::TRANSPARENT
                })
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| s.confirm_ai_action(kind))
                .child(text(name).font(typo::list_title()).color(t.text_primary)),
        );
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
