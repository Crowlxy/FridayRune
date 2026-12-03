//! Settings right pane: page shell plus bespoke blocks — 「準備中」 banners (権限 / Extension),
//! `WindowCommandIcon` vector grid (ウィンドウ管理), AI provider list, and the About lockup.

use friday_core::models::{AiProviderDetail, AiProviderSummary, TileTone};
use rune::{Color, El, ScrollSpec, TextStyle, Transition, col, el, row, text};

use super::catalog::info;
use super::controls::{inset_divider, rows_section, settings_card};
use super::sidebar_tile;
use crate::state::{FridayUiState, HotkeyTarget, SettingsCategory};
use crate::tokens::{FridayTheme, fixed, tile_tone_color, typo};
use crate::widgets::{
    badge, caption, form_field, settings_button, tinted_badge, toggle_switch, window_command_icon,
};

pub fn page(s: &FridayUiState, t: &FridayTheme) -> El {
    let cat = s.settings_tab;
    let i = info(cat);
    let mut body = col()
        .key(format!("settings-page-{cat:?}"))
        .w_full()
        .max_w(640.0)
        .gap(20.0)
        .transition(Transition::none())
        .instant_changes();

    // C# SettingsWindow.xaml has no per-page title block (the sidebar names the page) and no
    // About lockup card: pages start with their first section.
    if !i.available {
        body = body.child(preparing_banner(cat, t));
    }
    let rows = rows_section(s, cat, t);
    body = body.child(if cat == SettingsCategory::About {
        // SettingsWindow.xaml:1755 `SettingsHint` right under the 「Friday」 card.
        col().w_full().gap(6.0).child(rows).child(
            text("変更はすぐに保存されます。設定ファイルを直接編集した場合も反映されます。")
                .key("about-hint")
                .w_full()
                .wrap()
                .px(6.0)
                .font(typo::subtitle())
                .color(t.text_tertiary),
        )
    } else {
        rows
    });
    match cat {
        SettingsCategory::WindowManagement => body = body.child(window_commands(s, t)),
        SettingsCategory::Ai => body = body.child(ai_providers(s, t)),
        _ => {}
    }

    col()
        .key("settings-body")
        .role("main")
        .label(i.title)
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .px(28.0)
        .pt(22.0)
        .pb(28.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(18.0)
        .child(body)
}

fn card(key: &str, t: &FridayTheme) -> El {
    settings_card(key, t)
}

fn preparing_banner(cat: SettingsCategory, t: &FridayTheme) -> El {
    let i = info(cat);
    let phase = if cat == SettingsCategory::Permissions {
        "Phase 4: Extension の権限モデルと同時に提供します。"
    } else {
        "Phase 4: 社内配布の Extension の読み込みを提供します。"
    };
    card("preparing-banner", t).child(
        row()
            .w_full()
            .padding(16.0)
            .gap(14.0)
            .items_start()
            .child(sidebar_tile(cat, 34.0))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(6.0)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text(i.title)
                                    .font(typo::settings_feature_title())
                                    .color(t.text_primary),
                            )
                            .child(badge("準備中", t)),
                    )
                    .child(
                        text(i.summary)
                            .w_full()
                            .font(typo::subtitle())
                            .color(t.text_secondary),
                    )
                    .child(
                        text(phase)
                            .w_full()
                            .font(typo::subtitle())
                            .color(t.text_tertiary),
                    ),
            ),
    )
}

fn window_commands(s: &FridayUiState, t: &FridayTheme) -> El {
    use friday_core::window_layout::ALL_WINDOW_COMMANDS;

    let enabled = s.backend.settings().window_management_enabled;
    let mut groups = col()
        .w_full()
        .gap(20.0)
        .opacity(if enabled { 1.0 } else { 0.5 });
    for (group, commands) in ALL_WINDOW_COMMANDS
        .chunk_by(|a, b| a.group == b.group)
        .map(|commands| (commands[0].group, commands))
    {
        let mut rows = card(&format!("wm-commands-{group}"), t);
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
                    .px(14.0)
                    .gap(12.0)
                    .center_y()
                    .child(window_command_icon(command, t.text_secondary))
                    .child(
                        text(command.title)
                            .grow(1.0)
                            .font(typo::settings_row_title())
                            .color(t.text_primary),
                    )
                    .child(super::controls::hotkey_recorder(s, &key, target, t).disabled(!enabled)),
            );
            if enabled && s.recording_hotkey && s.hotkey_target == target {
                rows = rows.child(super::controls::recorder_callout(s, target, t));
            }
        }
        groups = groups.child(
            col()
                .w_full()
                .gap(7.0)
                .child(caption(group, t).px(6.0))
                .child(rows),
        );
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
    let list = if live.is_empty() {
        static_providers(s, t)
    } else {
        live_providers(s, &live, t)
    };
    col()
        .w_full()
        .gap(7.0)
        .child(caption("プロバイダー", t).px(6.0))
        .child(list)
}

/// Status badge tint: detected / local HTTP read as success, browser-only as secondary.
fn provider_status_color(status: &str, t: &FridayTheme) -> Color {
    match status {
        "検出済み" | "ローカル HTTP" | "接続済み" => fixed::SUCCESS,
        "CLI 未検出" | "未設定" => t.text_tertiary,
        _ => t.text_secondary,
    }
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
    let mut list = card("ai-providers", t);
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
                .px(14.0)
                .py(10.0)
                .gap(12.0)
                .center_y()
                .fill(if is_default {
                    t.selection
                } else {
                    Color::TRANSPARENT
                })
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
                .pl(50.0)
                .pr(14.0)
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
                .pl(50.0)
                .pr(14.0)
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
    let mut list = card("ai-providers", t);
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
                .px(14.0)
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
