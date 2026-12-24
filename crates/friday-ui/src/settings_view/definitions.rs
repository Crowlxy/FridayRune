//! Settings › Quicklinks / Commands / スニペット: the list of definitions, and the form that adds
//! one (above the list) or edits one (in place of its row).

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, row, text, text_input};

use super::controls::{empty_state, entry_row, icon_button, inset_divider};
use crate::glyphs;
use crate::state::{FridayUiState, PathPick, SettingsFormKind};
use crate::tokens::{FridayTheme, dim, raised_stroke, recessed_fill, settings_card_fill, typo};
use crate::widgets::{
    badge, form_field, primary_button, settings_button, text_button, toggle_switch,
};

/// One listed definition, whichever kind it is.
struct Definition {
    id: String,
    name: String,
    detail: String,
    enabled: bool,
    /// Comes from a shared definition file: read-only here.
    shared: bool,
}

fn definitions(s: &FridayUiState, kind: SettingsFormKind) -> Vec<Definition> {
    match kind {
        SettingsFormKind::Quicklink => s
            .backend
            .quicklinks()
            .into_iter()
            .map(|q| Definition {
                id: q.id,
                name: q.name,
                detail: q.link,
                enabled: q.enabled,
                shared: false,
            })
            .collect(),
        SettingsFormKind::Command => s
            .backend
            .custom_commands()
            .into_iter()
            .map(|c| Definition {
                detail: format!("{} {}", c.file, c.args).trim_end().to_owned(),
                id: c.id,
                name: c.name,
                enabled: c.enabled,
                shared: false,
            })
            .collect(),
        SettingsFormKind::Snippet => s
            .settings_snippets()
            .into_iter()
            .map(|snippet| {
                let first_line = snippet.template.lines().next().unwrap_or("");
                Definition {
                    detail: match snippet.keyword.as_deref() {
                        Some(k) if !k.is_empty() => format!("{k} ・ {first_line}"),
                        _ => first_line.to_owned(),
                    },
                    id: snippet.id.0,
                    name: snippet.name,
                    enabled: snippet.enabled,
                    shared: snippet.shared,
                }
            })
            .collect(),
    }
}

fn key_prefix(kind: SettingsFormKind) -> &'static str {
    match kind {
        SettingsFormKind::Quicklink => "ql",
        SettingsFormKind::Command => "cmd",
        SettingsFormKind::Snippet => "snip",
    }
}

/// Every definition of `kind` with 「編集」, 「削除」 and its switch; the one being edited shows the
/// form instead, and a form that adds one leads the list.
pub fn definition_rows(s: &FridayUiState, kind: SettingsFormKind, t: &FridayTheme) -> El {
    let prefix = key_prefix(kind);
    let items = definitions(s, kind);
    let open = s.settings_form == Some(kind);
    let edited = s.settings_form_edit.as_ref().filter(|_| open);
    let mut list = col().key(format!("{prefix}-list")).w_full();
    // Also where the form of a definition that has since gone shows, so a draft is never hidden.
    if open && !items.iter().any(|d| edited.is_some_and(|id| id.0 == d.id)) {
        list = list.child(form_panel(s, kind, t));
    }
    if items.is_empty() {
        if open {
            return list;
        }
        let (icon, hint) = match kind {
            SettingsFormKind::Quicklink => (
                glyphs::QUICKLINK,
                "よく開く URL やフォルダに名前を付けると、ランチャーから開けます。",
            ),
            SettingsFormKind::Command => (
                glyphs::COMMAND,
                "アプリを引数や作業フォルダ付きで登録すると、ランチャーから実行できます。",
            ),
            SettingsFormKind::Snippet => (
                glyphs::SNIPPET,
                "定型文を登録すると、どのアプリにも挿入できます。",
            ),
        };
        return list.child(empty_state(
            &format!("{prefix}-empty"),
            icon,
            &format!("登録された{}はありません", spaced(kind.noun())),
            hint,
            t,
        ));
    }
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            list = list.child(inset_divider(t));
        }
        let key = format!("{prefix}-{i}");
        list = list.child(if edited.is_some_and(|id| id.0 == item.id) {
            form_panel(s, kind, t)
        } else {
            definition_row(key, item, kind, t)
        });
    }
    list
}

/// ` Quicklink ` between Japanese words; a Japanese noun needs no spaces.
fn spaced(noun: &str) -> String {
    if noun.is_ascii() {
        format!(" {noun} ")
    } else {
        noun.to_owned()
    }
}

fn definition_row(key: String, item: Definition, kind: SettingsFormKind, t: &FridayTheme) -> El {
    let Definition {
        id,
        name,
        detail,
        enabled,
        shared,
    } = item;
    let mut line = entry_row(key.clone(), &name, &detail, t);
    if shared {
        line = line.child(badge("共有", t));
    } else {
        let edit_id = id.clone();
        let (delete_id, delete_name) = (id.clone(), name.clone());
        line = line.child(
            row()
                .gap(2.0)
                .child(
                    icon_button(
                        format!("{key}-edit"),
                        glyphs::EDIT,
                        format!("{name} を編集"),
                        t,
                    )
                    .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                        match kind {
                            SettingsFormKind::Quicklink => s.edit_quicklink(&edit_id),
                            SettingsFormKind::Command => s.edit_custom_command(&edit_id),
                            SettingsFormKind::Snippet => {
                                s.open_snippet_editor(Some(&edit_id.as_str().into()), false);
                            }
                        }
                        s.apply_pending_focus(tx);
                    }),
                )
                .child(
                    icon_button(
                        format!("{key}-delete"),
                        glyphs::TRASH,
                        format!("{name} を削除"),
                        t,
                    )
                    .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                        s.request_delete_definition(kind, &delete_id, &delete_name);
                        // The safe answer takes Enter.
                        tx.focus("dlg-cancel", true);
                    }),
                ),
        );
    }
    line.child(toggle_switch(
        format!("{key}-switch"),
        &name,
        enabled,
        t,
        move |s: &mut FridayUiState| match kind {
            SettingsFormKind::Quicklink => s.toggle_quicklink_enabled(&id),
            SettingsFormKind::Command => s.toggle_custom_command_enabled(&id),
            SettingsFormKind::Snippet => s.set_snippet_enabled(&id, !enabled),
        },
    ))
}

/// Placeholders the snippet form offers as buttons.
const SNIPPET_TOKENS: [(&str, &str); 6] = [
    ("日付", "{date}"),
    ("時刻", "{time}"),
    ("クリップボード", "{clipboard}"),
    ("選択中の文字", "{selection}"),
    ("入力欄", "{argument name=\"項目\"}"),
    ("カーソル位置", "{cursor}"),
];

/// The add / edit form of `kind`: a label above each field, then キャンセル and 追加 / 保存.
/// Enter in a one-line field and Ctrl+Enter anywhere save; Esc closes it.
fn form_panel(s: &FridayUiState, kind: SettingsFormKind, t: &FridayTheme) -> El {
    let editing = s.settings_form_edit.is_some();
    let title = if editing {
        format!("{}を編集", spaced(kind.noun()))
    } else {
        format!("{}を追加", spaced(kind.noun()))
    };
    let mut form = col()
        .key(format!("settings-form-{kind:?}"))
        .role("form")
        .label(title.trim())
        .w_full()
        .my(8.0)
        .padding(16.0)
        .gap(14.0)
        .radius(dim::RADIUS_CARD)
        .continuous_corners()
        .fill(settings_card_fill(t))
        .border(1.0, t.card_stroke)
        .child(
            text(title.trim())
                .font(typo::settings_feature_title())
                .color(t.text_primary),
        );
    for (i, spec) in kind.fields().iter().enumerate() {
        let mut label = row().gap(6.0).center_y().child(
            text(spec.label)
                .font(typo::settings_section())
                .color(t.text_primary),
        );
        if !spec.required {
            label = label.child(
                text("任意")
                    .font(typo::preview_info())
                    .color(t.text_tertiary),
            );
        }
        let key = format!("settings-form-field-{i}");
        let mut field = col().w_full().gap(6.0).child(label);
        if kind == SettingsFormKind::Snippet && i == 2 {
            field = field.child(template_field(s, key, t)).child(token_row(t));
        } else {
            let input = form_field(
                key,
                spec.label,
                spec.placeholder,
                &s.settings_form_fields[i],
                t,
                move |s: &mut FridayUiState| &mut s.settings_form_fields[i],
                |s: &mut FridayUiState| {
                    s.submit_settings_form();
                },
            )
            .h(32.0);
            let pick = match (kind, i) {
                (SettingsFormKind::Command, 1) => Some(PathPick::CommandFile),
                (SettingsFormKind::Command, 3) => Some(PathPick::CommandFolder),
                _ => None,
            };
            let mut line = row().w_full().gap(8.0).child(input);
            if let Some(pick) = pick {
                line = line.child(pick_button(format!("settings-form-pick-{i}"), pick, t).h(32.0));
            }
            field = field.child(line);
        }
        if !spec.hint.is_empty() {
            field = field.child(
                text(spec.hint)
                    .w_full()
                    .wrap()
                    .font(typo::subtitle())
                    .color(t.text_secondary),
            );
        }
        form = form.child(field);
    }
    if kind == SettingsFormKind::Snippet {
        form = form.child(
            entry_row(
                "settings-form-snippet-confirmation".to_owned(),
                "挿入時に通知する",
                "挿入後に短い通知を表示します。",
                t,
            )
            .py(0.0)
            .child(toggle_switch(
                "settings-form-snippet-confirmation-switch",
                "挿入時に通知する",
                s.snippet_form_show_confirmation,
                t,
                |s| s.snippet_form_show_confirmation = !s.snippet_form_show_confirmation,
            )),
        );
    }
    form.child(
        row()
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(settings_button(
                "settings-form-cancel",
                "キャンセル",
                t,
                FridayUiState::close_settings_form,
            ))
            .child(primary_button(
                "settings-form-submit",
                if editing { "保存" } else { "追加" },
                s.settings_form_complete(),
                t,
                |s: &mut FridayUiState| {
                    s.submit_settings_form();
                },
            )),
    )
}

/// 「参照…」: the app shell shows the picker on its next poll.
pub fn pick_button(key: String, pick: PathPick, t: &FridayTheme) -> El {
    settings_button(key, "参照…", t, |_: &mut FridayUiState| {}).on_press(
        move |s: &mut FridayUiState, tx: &mut Tx| {
            s.path_pick_requested = Some(pick);
            tx.request_poll();
        },
    )
}

/// The snippet body: several lines, Enter breaks the line.
fn template_field(s: &FridayUiState, key: String, t: &FridayTheme) -> El {
    let value = &s.settings_form_fields[2];
    col()
        .key(format!("{key}-box"))
        .w_full()
        .h(132.0)
        .radius(dim::RADIUS_CONTROL_FIELD)
        .continuous_corners()
        .clip_rounded(dim::RADIUS_CONTROL_FIELD)
        .fill(recessed_fill(t))
        .border(
            1.0,
            if value.focused {
                t.neutral_accent
            } else {
                t.card_stroke
            },
        )
        .no_window_drag()
        .scroll(ScrollSpec::default())
        .child(
            text_input(value, typo::ai_question())
                .key(key)
                .label("定型文")
                .return_inserts_newline(true)
                .w_full()
                .grow(1.0)
                .px(9.0)
                .py(7.0)
                .color(t.text_primary)
                .placeholder("よろしくお願いいたします。", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.settings_form_fields[2])
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    if ev.key == Key::Enter && (ev.mods.ctrl || ev.mods.cmd) {
                        s.submit_settings_form();
                        return true;
                    }
                    s.handle_key(ev, tx)
                }),
        )
}

fn token_row(t: &FridayTheme) -> El {
    let mut tokens = row().key("snippet-tokens").w_full().gap(4.0).flex_wrap();
    for (i, (label, token)) in SNIPPET_TOKENS.into_iter().enumerate() {
        tokens = tokens.child(
            text_button(format!("snippet-token-{i}"), label, t, |_| {})
                .label(format!("{label}を差し込む"))
                .help(token)
                .border(1.0, raised_stroke(t))
                .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                    s.insert_snippet_token(token);
                    tx.focus("settings-form-field-2", false);
                }),
        );
    }
    tokens
}
