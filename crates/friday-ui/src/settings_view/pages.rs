//! Settings right pane: page shell plus bespoke blocks — 「準備中」 banners (権限 / Extension),
//! `WindowCommandIcon` vector grid (ウィンドウ管理), AI provider list, and the About lockup.

use friday_core::models::{HudNotice, TileTone};
use friday_glass::BackdropStatus;
use rune::{
    Color, El, LineCap, Path, ScrollSpec, Shape, TextStyle, canvas, col, el, row, spacer, text,
};

use super::catalog::info;
use super::controls::rows_section;
use crate::keycap::{KeycapKind, keycap_row};
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};
use crate::widgets::{badge, caption, glyph, tinted_badge, toggle_switch};

pub fn page(s: &FridayUiState, t: &FridayTheme) -> El {
    let cat = s.settings_tab;
    let i = info(cat);
    let mut body = col()
        .key(format!("settings-page-{cat:?}"))
        .w_full()
        .max_w(640.0)
        .gap(18.0);

    if !i.available {
        body = body.child(preparing_banner(cat, t));
    }
    if cat == SettingsCategory::About {
        body = body.child(about_header(s, t));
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
        .px(24.0)
        .py(20.0)
        .scroll(ScrollSpec::default())
        .child(body)
}

fn card(key: &str, t: &FridayTheme) -> El {
    col()
        .key(key.to_owned())
        .w_full()
        .radius(dim::RADIUS_CARD)
        .fill(t.card_fill)
        .border(1.0, t.card_stroke)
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
            .child(
                el().size(30.0, 30.0)
                    .radius(8.0)
                    .fill(tile_tone_color(i.tone))
                    .center()
                    .child(glyph(i.glyph, 16.0, fixed::TILE_GLYPH)),
            )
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

/// Window command layouts: filled region inside a 28×20 frame (`WindowCommandIcon`, DESIGN §7).
const LAYOUTS: [(&str, [f32; 4], &[&str]); 9] = [
    ("左半分", [0.0, 0.0, 0.5, 1.0], &["Ctrl", "Alt", "←"]),
    ("右半分", [0.5, 0.0, 0.5, 1.0], &["Ctrl", "Alt", "→"]),
    ("最大化", [0.0, 0.0, 1.0, 1.0], &["Ctrl", "Alt", "↵"]),
    ("中央", [0.2, 0.15, 0.6, 0.7], &["Ctrl", "Alt", "C"]),
    ("左上", [0.0, 0.0, 0.5, 0.5], &["Ctrl", "Alt", "U"]),
    ("右上", [0.5, 0.0, 0.5, 0.5], &["Ctrl", "Alt", "I"]),
    ("左下", [0.0, 0.5, 0.5, 0.5], &["Ctrl", "Alt", "J"]),
    ("右下", [0.5, 0.5, 0.5, 0.5], &["Ctrl", "Alt", "K"]),
    ("3分割", [0.0, 0.0, 1.0 / 3.0, 1.0], &["Ctrl", "Alt", "D"]),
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
    let mut grid = col().w_full();
    for (chunk_i, chunk) in LAYOUTS.chunks(3).enumerate() {
        if chunk_i > 0 {
            grid = grid.child(el().w_full().h(1.0).fill(t.separator));
        }
        let mut r = row().w_full();
        for (j, (label, region, keys)) in chunk.iter().enumerate() {
            if j > 0 {
                r = r.child(el().w(1.0).h(64.0).fill(t.separator));
            }
            let keys: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
            let label_s = *label;
            r = r.child(
                col()
                    .key(format!("wm-cmd-{}", chunk_i * 3 + j))
                    .role("button")
                    .label(*label)
                    .grow(1.0)
                    .w(0.0)
                    .h(64.0)
                    .gap(6.0)
                    .center()
                    .hover(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| {
                        s.hud = Some(HudNotice {
                            message: format!("「{label_s}」を実行（モック）"),
                            is_error: false,
                        })
                    })
                    .child(window_command_icon(
                        *region,
                        *label == "3分割",
                        t.text_secondary,
                    ))
                    .child(
                        row()
                            .gap(6.0)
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
        .gap(8.0)
        .child(caption("コマンド", t).px(4.0))
        .child(
            card("wm-commands", t)
                .clip_rounded(dim::RADIUS_CARD)
                .child(grid),
        )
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
    let mut list = card("ai-providers", t);
    for (i, p) in PROVIDERS.iter().enumerate() {
        if i > 0 {
            list = list.child(el().w_full().h(1.0).fill(t.separator));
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
        let status_color = match p.status {
            "接続済み" => fixed::SUCCESS,
            "未設定" => t.text_tertiary,
            _ => t.text_secondary,
        };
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
                .child(
                    el().size(24.0, 24.0)
                        .radius(6.0)
                        .fill(tile_tone_color(p.tone))
                        .center()
                        .child(
                            text(p.monogram)
                                .font(TextStyle::new(12.0, 700.0).lh(14.0))
                                .color(Color::WHITE),
                        ),
                )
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
    col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .px(4.0)
                .gap(8.0)
                .center_y()
                .child(caption("プロバイダー", t))
                .child(spacer())
                .child(badge("モック", t)),
        )
        .child(list)
}

fn about_header(s: &FridayUiState, t: &FridayTheme) -> El {
    let st = &s.backend.settings;
    let glass = if !st.liquid_glass_enabled {
        "Liquid Glass: オフ（不透明な下地）".to_owned()
    } else {
        match &s.backdrop_status {
            BackdropStatus::LiveDesktopCapture { monitor_name } => {
                format!("Liquid Glass: 背面リアルタイム屈折（{monitor_name}）")
            }
            BackdropStatus::Paused => "Liquid Glass: 取り込み一時停止中".to_owned(),
            BackdropStatus::ProceduralFallback { reason } => {
                format!("Liquid Glass: 代替の背景（{reason}）")
            }
        }
    };
    card("about-header", t).child(
        row()
            .w_full()
            .padding(18.0)
            .gap(16.0)
            .center_y()
            .child(
                el().size(56.0, 56.0)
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
                        text("0.1.0 ・ Native Rust + Rune (wgpu)")
                            .font(typo::subtitle())
                            .color(t.text_secondary),
                    )
                    .child(
                        text(glass)
                            .w_full()
                            .font(typo::subtitle())
                            .color(t.text_tertiary),
                    ),
            ),
    )
}
