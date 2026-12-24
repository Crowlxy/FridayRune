//! Settings right pane: the page shell with its header, plus bespoke blocks — the notice of pages
//! that are not available yet (権限 / Extension), the `WindowCommandIcon` shortcut lists
//! (ウィンドウ管理) and the AI provider list.

use friday_core::models::{AiProviderDetail, AiProviderSummary, TileTone};
use rune::{Color, El, ScrollSpec, TextStyle, Transition, col, el, row, text};

use super::catalog::info;
use super::controls::{
    SECTION_GAP, empty_state, inset_divider, master_row, master_switch, rows_section, section,
    title_el,
};
use crate::state::{FridayUiState, HotkeyTarget, SettingsCategory};
use crate::tokens::{FridayTheme, fixed, tile_tone_color, typo};
use crate::widgets::{
    form_field, settings_button, tinted_badge, toggle_switch, window_command_icon,
};

pub fn page(s: &FridayUiState, t: &FridayTheme) -> El {
    let cat = s.settings_tab;
    let i = info(cat);
    let mut body = col()
        .key(format!("settings-page-{cat:?}"))
        .w_full()
        .max_w(640.0)
        .gap(SECTION_GAP)
        .transition(Transition::none())
        .instant_changes()
        .child(page_header(s, cat, t));
    if i.available {
        body = body.child(rows_section(s, cat, t));
    } else {
        body = body.child(
            section("settings-unavailable-section".to_owned(), "", None, t).child(empty_state(
                "settings-unavailable",
                i.glyph,
                "まだ使えません",
                if cat == SettingsCategory::Permissions {
                    "Extension に対応したときに、ここで許可を設定できるようになります。"
                } else {
                    "今後のバージョンで、社内配布の Extension を追加できるようになります。"
                },
                t,
            )),
        );
    }
    match cat {
        SettingsCategory::WindowManagement => body = body.child(window_commands(s, t)),
        SettingsCategory::Ai => body = body.child(ai_providers(s, t)),
        // SettingsWindow.xaml:1755 `SettingsHint` under the 「Friday」 rows.
        SettingsCategory::About => {
            body = body.child(
                text("変更はすぐに保存されます。設定ファイルを直接編集した場合も反映されます。")
                    .key("about-hint")
                    .w_full()
                    .wrap()
                    .font(typo::subtitle())
                    .color(t.text_tertiary),
            );
        }
        _ => {}
    }

    // One scroller per page: going to another page starts at its top.
    col()
        .key(format!("settings-body-{cat:?}"))
        .role("main")
        .label(i.title)
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .px(32.0)
        .pt(12.0)
        .pb(40.0)
        .items_center()
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(18.0)
        .child(body)
}

/// Name of the page, what it is for and, for a feature that can be turned off, its switch.
fn page_header(s: &FridayUiState, cat: SettingsCategory, t: &FridayTheme) -> El {
    let i = info(cat);
    let master = master_row(cat);
    let about = master.as_ref().map_or(i.summary, |(spec, _)| spec.subtitle);
    let mut header = row()
        .key("settings-page-header")
        .w_full()
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(
                    match master {
                        Some((spec, _)) => title_el(spec, i.title, typo::settings_title(), s, t),
                        None => text(i.title)
                            .font(typo::settings_title())
                            .color(t.text_primary),
                    }
                    .role("heading"),
                )
                .child(
                    text(about)
                        .w_full()
                        .wrap()
                        .font(typo::ai_question())
                        .color(t.text_secondary),
                ),
        );
    if let Some(switch) = master_switch(s, cat, t) {
        header = header.child(switch);
    }
    header
}

fn window_commands(s: &FridayUiState, t: &FridayTheme) -> El {
    use friday_core::window_layout::ALL_WINDOW_COMMANDS;

    let enabled = s.backend.settings().window_management_enabled;
    let mut groups = col()
        .w_full()
        .gap(SECTION_GAP)
        .opacity(if enabled { 1.0 } else { 0.5 });
    for (group, commands) in ALL_WINDOW_COMMANDS
        .chunk_by(|a, b| a.group == b.group)
        .map(|commands| (commands[0].group, commands))
    {
        let mut rows = section(format!("wm-commands-{group}"), group, None, t);
        for (index, command) in commands.iter().enumerate() {
            if index > 0 {
                rows = rows.child(inset_divider(t));
            }
            let target = HotkeyTarget::WindowCommand(command.id);
            let key = format!("wm-hotkey-{}", command.short_id);
            rows = rows.child(
                row()
                    .w_full()
                    .min_h(44.0)
                    .gap(12.0)
                    .center_y()
                    .child(window_command_icon(command, t.text_secondary))
                    .child(
                        text(command.title)
                            .grow(1.0)
                            .font(typo::settings_row_title())
                            .color(t.text_primary),
                    )
                    .child(super::controls::hotkey_recorder(
                        s, &key, target, enabled, t,
                    )),
            );
        }
        groups = groups.child(rows);
    }
    groups
}

struct Provider {
    id: &'static str,
    name: &'static str,
    monogram: &'static str,
    tone: TileTone,
    sub: &'static str,
    status: &'static str,
    on: bool,
}

const PROVIDERS: [Provider; 6] = [
    Provider {
        id: "chatgpt",
        name: "ChatGPT",
        monogram: "G",
        tone: TileTone::Green,
        sub: "@chatgpt · chatgpt.com",
        status: "ブラウザ",
        on: true,
    },
    Provider {
        id: "claude",
        name: "Claude",
        monogram: "C",
        tone: TileTone::Orange,
        sub: "@claude · CLI",
        status: "接続済み",
        on: true,
    },
    Provider {
        id: "gemini",
        name: "Gemini",
        monogram: "G",
        tone: TileTone::Blue,
        sub: "@gemini · gemini.google.com",
        status: "ブラウザ",
        on: false,
    },
    Provider {
        id: "copilot",
        name: "Microsoft 365 Copilot",
        monogram: "M",
        tone: TileTone::Teal,
        sub: "@copilot · プレビュー",
        status: "未設定",
        on: false,
    },
    Provider {
        id: "codex",
        name: "Codex",
        monogram: "X",
        tone: TileTone::Ink,
        sub: "@codex · CLI",
        status: "未設定",
        on: false,
    },
    Provider {
        id: "ollama",
        name: "Ollama",
        monogram: "O",
        tone: TileTone::Slate,
        sub: "@ollama · この PC (localhost:11434)",
        status: "接続済み",
        on: true,
    },
];

fn ai_providers(s: &FridayUiState, t: &FridayTheme) -> El {
    let live = s.backend.ai_providers();
    if live.is_empty() {
        static_providers(s, t)
    } else {
        live_providers(s, &live, t)
    }
}

/// Status badge tint: detected / local HTTP read as success, browser-only as secondary.
fn provider_status_color(status: &str, t: &FridayTheme) -> Color {
    match status {
        "検出済み" | "ローカル HTTP" | "接続済み" => fixed::SUCCESS,
        "CLI 未検出" | "未設定" => t.text_tertiary,
        _ => t.text_secondary,
    }
}

fn provider_section(t: &FridayTheme) -> El {
    section("ai-providers".to_owned(), "プロバイダー", None, t)
}

fn provider_tile(tone: TileTone, monogram: &str) -> El {
    el().size(24.0, 24.0)
        .radius(6.0)
        .continuous_corners()
        .fill(tile_tone_color(tone))
        .center()
        .child(
            text(monogram)
                .font(TextStyle::new(12.0, 700.0).lh(14.0))
                .color(Color::WHITE),
        )
}

/// Live providers (`FridayBackend::ai_providers`): status, 既定 selection and the enabled switch.
fn live_providers(s: &FridayUiState, providers: &[AiProviderSummary], t: &FridayTheme) -> El {
    let default_id = s.default_ai_provider_in(providers).map(|p| p.id);
    let mut list = provider_section(t);
    for (i, p) in providers.iter().enumerate() {
        if i > 0 {
            list = list.child(inset_divider(t));
        }
        let is_default = default_id.as_deref() == Some(p.id.as_str());
        let id = p.id.clone();
        let default_ctl = if is_default {
            tinted_badge("既定", t.text_primary).key(format!("ai-default-{}", p.id))
        } else {
            let id = id.clone();
            settings_button(
                format!("ai-default-{}", p.id),
                "既定にする",
                t,
                move |s: &mut FridayUiState| s.set_ai_default_provider(&id),
            )
        };
        list = list.child(
            row()
                .key(format!("ai-provider-{}", p.id))
                .role("group")
                .label(p.name.as_str())
                .checked(is_default)
                .w_full()
                .py(10.0)
                .gap(12.0)
                .center_y()
                .child(provider_tile(p.tone, &p.monogram))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(p.name.as_str())
                                .font(typo::settings_row_title())
                                .color(t.text_primary),
                        )
                        .child(
                            text(p.subtitle.as_str())
                                .w_full()
                                .truncate()
                                .font(typo::subtitle())
                                .color(t.text_secondary),
                        ),
                )
                .child(tinted_badge(&p.status, provider_status_color(&p.status, t)))
                .child(default_ctl)
                .child(toggle_switch(
                    format!("ai-provider-{}-switch", p.id),
                    &p.name,
                    p.enabled,
                    t,
                    move |s: &mut FridayUiState| s.toggle_ai_provider(&id),
                )),
        );
        if let Some(detail) = s.backend.ai_provider_detail(&p.id) {
            list = provider_detail_rows(s, list, &detail, t);
        }
    }
    list
}

/// C# `AiSettingsPage` provider detail: the 「実行ファイル」/「接続先」 field and one switch per
/// listed model (off = hidden from 「既定のモデル」).
fn provider_detail_rows(
    s: &FridayUiState,
    mut list: El,
    detail: &AiProviderDetail,
    t: &FridayTheme,
) -> El {
    let id = detail.id.clone();
    if let (Some(label), Some(edit)) = (&detail.location_label, s.ai_location_edits.get(&id)) {
        let placeholder = if id == "ollama" {
            "http://localhost:11434"
        } else {
            "PATH から探す"
        };
        let edit_id = id.clone();
        let submit_id = id.clone();
        list = list.child(
            row()
                .key(format!("ai-provider-{id}-location"))
                .w_full()
                .pl(36.0)
                .pb(8.0)
                .gap(10.0)
                .center_y()
                .child(
                    text(label.as_str())
                        .font(typo::subtitle())
                        .color(t.text_secondary),
                )
                .child(form_field(
                    format!("ai-provider-{id}-location-input"),
                    label,
                    placeholder,
                    edit,
                    t,
                    move |s: &mut FridayUiState| {
                        s.ai_location_edits
                            .entry(edit_id.clone())
                            .or_insert_with(|| rune::TextEdit::new(""))
                    },
                    move |s: &mut FridayUiState| s.save_ai_location(&submit_id),
                ))
                .child({
                    let id = id.clone();
                    settings_button(
                        format!("ai-provider-{id}-location-save"),
                        "保存",
                        t,
                        move |s: &mut FridayUiState| s.save_ai_location(&id),
                    )
                }),
        );
    }
    for (model, visible) in &detail.models {
        let id = id.clone();
        let m = model.clone();
        let visible = *visible;
        list = list.child(
            row()
                .key(format!("ai-model-{}-{model}", detail.id))
                .w_full()
                .pl(36.0)
                .pb(6.0)
                .gap(10.0)
                .center_y()
                .child(
                    text(model.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(typo::subtitle())
                        .color(t.text_primary),
                )
                .child(toggle_switch(
                    format!("ai-model-{}-{model}-switch", detail.id),
                    &format!("{model} を「既定のモデル」に表示する"),
                    visible,
                    t,
                    move |s: &mut FridayUiState| s.backend.set_ai_model_hidden(&id, &m, visible),
                )),
        );
    }
    list
}

/// Static catalog shown only while the backend reports no providers (headless `MockBackend`).
fn static_providers(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = provider_section(t);
    for (i, p) in PROVIDERS.iter().enumerate() {
        if i > 0 {
            list = list.child(inset_divider(t));
        }
        let key: &'static str = match p.id {
            "chatgpt" => "ai.p.chatgpt",
            "claude" => "ai.p.claude",
            "gemini" => "ai.p.gemini",
            "copilot" => "ai.p.copilot",
            "codex" => "ai.p.codex",
            _ => "ai.p.ollama",
        };
        let on = s.mock_toggle(key, p.on);
        let default = p.on;
        let status_color = provider_status_color(p.status, t);
        list = list.child(
            row()
                .key(format!("ai-provider-{}", p.id))
                .role("group")
                .label(p.name)
                .w_full()
                .py(10.0)
                .gap(12.0)
                .center_y()
                .child(provider_tile(p.tone, p.monogram))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(p.name)
                                .font(typo::settings_row_title())
                                .color(t.text_primary),
                        )
                        .child(text(p.sub).font(typo::subtitle()).color(t.text_secondary)),
                )
                .child(tinted_badge(p.status, status_color))
                .child(toggle_switch(
                    format!("ai-provider-{}-switch", p.id),
                    p.name,
                    on,
                    t,
                    move |s: &mut FridayUiState| {
                        let v = !s.mock_toggle(key, default);
                        s.mock_toggles.insert(key, v);
                    },
                )),
        );
    }
    list
}
