//! Settings right pane: page shell plus bespoke blocks — 「準備中」 banners (権限 / Extension),
//! `WindowCommandIcon` vector grid (ウィンドウ管理), AI provider list, and the About lockup.

use friday_core::models::{AiProviderSummary, TileTone};
use friday_core::settings::SurfaceMaterial;
use rune::{
    Color, El, LineCap, Path, ScrollSpec, Shape, TextStyle, Transition, canvas, col, el, row, text,
};

use super::catalog::info;
use super::controls::{has_feature_head, inset_divider, rows_section, settings_card};
use super::sidebar_tile;
use crate::keycap::{KeycapKind, keycap_row};
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, fixed, tile_tone_color, typo};
use crate::widgets::{badge, caption, text_button, tinted_badge, toggle_switch};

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

    if !i.available {
        body = body.child(preparing_banner(cat, t));
    } else if cat == SettingsCategory::About {
        body = body.child(about_header(s, t));
    } else if !has_feature_head(cat) {
        body = body.child(page_header(cat, t));
    }
    body = body.child(rows_section(s, cat, t));
    match cat {
        SettingsCategory::WindowManagement => body = body.child(window_commands(t)),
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

/// Understated page identity header (Tinycast): 32×32 tone tile, bold title, one-line summary.
fn page_header(cat: SettingsCategory, t: &FridayTheme) -> El {
    let i = info(cat);
    row()
        .key("settings-page-header")
        .role("heading")
        .label(i.title)
        .w_full()
        .px(2.0)
        .gap(12.0)
        .center_y()
        .child(sidebar_tile(cat, 32.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(i.title)
                        .font(typo::settings_page_title())
                        .color(t.text_primary),
                )
                .child(
                    text(i.summary)
                        .w_full()
                        .truncate()
                        .font(typo::subtitle())
                        .color(t.text_secondary),
                ),
        )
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

/// Window command layouts: filled region inside a 28×20 frame (`WindowCommandIcon`, DESIGN §7)
/// and the `win:*` target the card runs through `ActionService::execute("open", …)`.
pub const LAYOUTS: [(&str, [f32; 4], &[&str], &str); 9] = [
    (
        "左半分",
        [0.0, 0.0, 0.5, 1.0],
        &["Ctrl", "Alt", "←"],
        "win:left",
    ),
    (
        "右半分",
        [0.5, 0.0, 0.5, 1.0],
        &["Ctrl", "Alt", "→"],
        "win:right",
    ),
    (
        "最大化",
        [0.0, 0.0, 1.0, 1.0],
        &["Ctrl", "Alt", "↵"],
        "win:maximize",
    ),
    (
        "中央",
        [0.2, 0.15, 0.6, 0.7],
        &["Ctrl", "Alt", "C"],
        "win:center",
    ),
    (
        "左上",
        [0.0, 0.0, 0.5, 0.5],
        &["Ctrl", "Alt", "U"],
        "win:top-left",
    ),
    (
        "右上",
        [0.5, 0.0, 0.5, 0.5],
        &["Ctrl", "Alt", "I"],
        "win:top-right",
    ),
    (
        "左下",
        [0.0, 0.5, 0.5, 0.5],
        &["Ctrl", "Alt", "J"],
        "win:bottom-left",
    ),
    (
        "右下",
        [0.5, 0.5, 0.5, 0.5],
        &["Ctrl", "Alt", "K"],
        "win:bottom-right",
    ),
    (
        "3分割",
        [0.0, 0.0, 1.0 / 3.0, 1.0],
        &["Ctrl", "Alt", "D"],
        "win:thirds",
    ),
];

pub fn window_command_icon(region: [f32; 4], thirds: bool, color: Color) -> El {
    let (w, h) = (28.0, 20.0);
    let (x0, y0, fw, fh) = (1.0, 1.0, w - 2.0, h - 2.0);
    let frame = Path::new()
        .polygon(vec![
            [x0, y0],
            [x0 + fw, y0],
            [x0 + fw, y0 + fh],
            [x0, y0 + fh],
        ])
        .close();
    let inset = 2.0;
    let [rx, ry, rw, rh] = region;
    let fill = [
        x0 + inset + rx * (fw - 2.0 * inset),
        y0 + inset + ry * (fh - 2.0 * inset),
        rw * (fw - 2.0 * inset),
        rh * (fh - 2.0 * inset),
    ];
    let mut shape = Shape::new()
        .view_box(w, h)
        .stroke_path(&frame, 1.2, LineCap::Round, color)
        .rounded_rect(fill, 1.0, color);
    if thirds {
        for k in 1..3 {
            let x = x0 + fw * k as f32 / 3.0;
            shape = shape.line(
                [x, y0 + 3.0],
                [x, y0 + fh - 3.0],
                1.0,
                LineCap::Round,
                color.alpha(0.6),
            );
        }
    }
    canvas(shape).size(w, h)
}

fn window_commands(t: &FridayTheme) -> El {
    let mut grid = col().w_full().padding(6.0).gap(4.0);
    for (chunk_i, chunk) in LAYOUTS.chunks(3).enumerate() {
        let mut r = row().w_full().gap(4.0);
        for (j, (label, region, keys, id)) in chunk.iter().enumerate() {
            let keys: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
            let id: &'static str = id;
            r = r.child(
                col()
                    .key(format!("wm-cmd-{}", chunk_i * 3 + j))
                    .role("button")
                    .label(*label)
                    .grow(1.0)
                    .w(0.0)
                    .h(72.0)
                    .gap(8.0)
                    .center()
                    .radius(8.0)
                    .continuous_corners()
                    .hover(t.row_hover)
                    .press(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| s.run_window_layout(id))
                    .child(window_command_icon(
                        *region,
                        *label == "3分割",
                        t.text_secondary,
                    ))
                    .child(
                        row()
                            .gap(7.0)
                            .center_y()
                            .child(text(*label).font(typo::subtitle()).color(t.text_primary))
                            .child(keycap_row(&keys, KeycapKind::Hint, t)),
                    ),
            );
        }
        grid = grid.child(r);
    }
    col()
        .w_full()
        .gap(7.0)
        .child(caption("コマンド", t).px(6.0))
        .child(card("wm-commands", t).child(grid))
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
            text_button(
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

fn about_header(s: &FridayUiState, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let surface = match st.surface_material {
        SurfaceMaterial::Acrylic => format!(
            "背景: Windows 11 ネイティブ アクリル (HostBackdropBrush) ・ 濃さ {:.0}% ・ 輝度 {:.0}%",
            st.acrylic_opacity, st.acrylic_luminosity
        ),
        SurfaceMaterial::Opaque => "背景: 不透明（ぼかしなし）".to_owned(),
    };
    card("about-header", t).child(
        row()
            .w_full()
            .padding(18.0)
            .gap(16.0)
            .center_y()
            .child(
                el().size(56.0, 56.0)
                    .radius(14.0)
                    .continuous_corners()
                    .clip_rounded(14.0)
                    .fill(if t.dark { Color::WHITE } else { Color::BLACK })
                    .center()
                    .child(
                        text(":(")
                            .font(TextStyle::new(24.0, 700.0).lh(28.0))
                            .color(if t.dark { Color::BLACK } else { Color::WHITE }),
                    ),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(4.0)
                    .child(text("Friday").font(typo::brand(22.0)).color(t.text_primary))
                    .child(
                        text(format!(
                            "{} ・ Native Rust + Rune (wgpu) ・ WindfoilChromium ・ Windows システムフォント",
                            s.display_version()
                        ))
                            // Wraps inside the card instead of running past its edge in a
                            // narrow window.
                            .w_full()
                            .wrap()
                            .font(typo::subtitle())
                            .color(t.text_secondary),
                    )
                    .child(
                        text(surface)
                            .w_full()
                            .wrap()
                            .font(typo::subtitle())
                            .color(t.text_tertiary),
                    ),
            ),
    )
}
