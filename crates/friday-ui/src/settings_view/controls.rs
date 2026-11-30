//! Settings cards, rows (`SettingsCard` / `SettingsRow` 14×11), feature heads (30×30 tile), and every
//! control: toggles, combos, Shortcut Recorder, WindowModePicker, InterfaceSizePicker, theme /
//! palette pickers, Liquid Glass steppers and the live BackdropStatus badge.

use friday_core::models::HudNotice;
use friday_core::settings::{
    DarkPalette, InterfaceSize, LightPalette, LiquidGlassQuality, ThemeMode, WindowMode,
};
use friday_glass::BackdropStatus;
use rune::{Color, El, Span, TextStyle, col, el, rich, row, spacer, text};

use super::catalog::{self, Control, Custom, RowSpec};
use super::sidebar_tile;
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, GlassParam, SettingsCategory};
use crate::tokens::{FridayTheme, dim, fixed, typo, window_mode_hues};
use crate::widgets::{
    badge, caption, combo, glyph, segment, text_button, tinted_badge, toggle_switch,
};

/// Renders every catalog row of `cat`, grouped into section cards. A feature head (first row with
/// no section and a real toggle) leads; while it is off, the other sections dim to 50 % (DESIGN §7).
pub fn rows_section(s: &FridayUiState, cat: SettingsCategory, t: &FridayTheme) -> El {
    let rows = catalog::rows(cat);
    let mut page = col().w_full().gap(18.0);
    let head_off = match rows.first() {
        Some(RowSpec {
            section: "",
            control: Control::Bool(f),
            ..
        }) => !read_bool(s, *f),
        _ => false,
    };
    let mut i = 0;
    while i < rows.len() {
        let section = rows[i].section;
        let start = i;
        while i < rows.len() && rows[i].section == section {
            i += 1;
        }
        let mut card = col()
            .key(format!("settings-card-{cat:?}-{start}"))
            .w_full()
            .radius(dim::RADIUS_CARD)
            .fill(t.card_fill)
            .border(1.0, t.card_stroke);
        for (n, spec) in rows[start..i].iter().enumerate() {
            if n > 0 {
                card = card.child(el().w_full().h(1.0).fill(t.separator));
            }
            let head = section.is_empty() && n == 0 && matches!(spec.control, Control::Bool(_));
            card = card.child(setting_row(s, cat, start + n, spec, head, t));
            if matches!(spec.control, Control::Custom(Custom::Hotkey)) && s.recording_hotkey {
                card = card.child(recorder_callout(t));
            }
        }
        let mut block = col().w_full().gap(8.0);
        if !section.is_empty() {
            block = block.child(caption(section, t).px(4.0));
        }
        block = block.child(card);
        if head_off && !section.is_empty() {
            block = block.opacity(0.5);
        }
        page = page.child(block);
    }
    page
}

fn read_bool(s: &FridayUiState, f: catalog::BoolField) -> bool {
    let mut tmp = s.backend.settings.clone();
    *f(&mut tmp)
}

fn is_wide(c: &Control) -> bool {
    matches!(c, Control::Custom(Custom::WindowMode | Custom::Palettes))
}

fn title_el(spec: &RowSpec, s: &FridayUiState, head: bool, t: &FridayTheme) -> El {
    let style = if head {
        typo::settings_feature_title()
    } else {
        typo::settings_row_title()
    };
    // One-shot pulse on the title range only after choosing a row search result (DESIGN §7).
    if s.settings_pulse == Some(spec.title) {
        let span = Span::new(0, spec.title.len()).bg(t.neutral_accent.alpha(0.28), 3.0);
        return rich(spec.title, vec![span])
            .font(style)
            .color(t.text_primary);
    }
    text(spec.title).font(style).color(t.text_primary)
}

fn setting_row(
    s: &FridayUiState,
    cat: SettingsCategory,
    idx: usize,
    spec: &RowSpec,
    head: bool,
    t: &FridayTheme,
) -> El {
    let mut labels = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(title_el(spec, s, head, t));
    if !spec.subtitle.is_empty() {
        labels = labels.child(
            text(spec.subtitle)
                .w_full()
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    let key = format!("setting-{cat:?}-{idx}");

    // 「〜を追加…」 rows are a left-aligned add button filling the row (`SettingsAddButton`).
    if let Control::Button(msg) = spec.control
        && spec.title.ends_with('…')
        && spec.title.contains("追加")
    {
        return row()
            .key(key)
            .role("button")
            .label(spec.title)
            .w_full()
            .px(14.0)
            .py(11.0)
            .gap(8.0)
            .center_y()
            .hover(t.row_hover)
            .on_press(move |s: &mut FridayUiState| {
                s.hud = Some(HudNotice {
                    message: msg.into(),
                    is_error: false,
                })
            })
            .child(glyph(glyphs::ADD, 16.0, t.text_secondary))
            .child(
                text(spec.title)
                    .font(typo::settings_row_title())
                    .color(t.text_primary),
            );
    }

    let control = control_el(s, &key, spec, t);
    if is_wide(&spec.control) {
        return col()
            .key(key.clone())
            .role("group")
            .label(spec.title)
            .w_full()
            .px(14.0)
            .py(11.0)
            .gap(10.0)
            .child(labels)
            .child(control);
    }
    let mut r = row()
        .key(key.clone())
        .role("group")
        .label(spec.title)
        .w_full()
        .px(14.0)
        .py(11.0)
        .gap(12.0)
        .center_y();
    if head {
        r = r.child(
            el().size(30.0, 30.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .child(sidebar_tile(cat, 30.0)),
        );
    }
    r.child(labels).child(control)
}

fn control_el(s: &FridayUiState, key: &str, spec: &RowSpec, t: &FridayTheme) -> El {
    let ckey = format!("{key}-control");
    match spec.control {
        Control::Bool(f) => toggle_switch(
            ckey,
            spec.title,
            read_bool(s, f),
            t,
            move |s: &mut FridayUiState| {
                let v = f(&mut s.backend.settings);
                *v = !*v;
            },
        ),
        Control::Mock(id, d) => toggle_switch(
            ckey,
            spec.title,
            s.mock_toggle(id, d),
            t,
            move |s: &mut FridayUiState| {
                let v = !s.mock_toggle(id, d);
                s.mock_toggles.insert(id, v);
            },
        ),
        Control::Choice(id, opts, d) => {
            let cur = s.mock_choice(id, d).min(opts.len() - 1);
            combo(ckey, opts[cur], t, move |s: &mut FridayUiState| {
                let next = (s.mock_choice(id, d) + 1) % opts.len();
                s.mock_choices.insert(id, next);
            })
        }
        Control::Value(v) => text(v).font(typo::row_subtitle()).color(t.text_secondary),
        Control::Button(msg) => {
            let editable = spec.section == "登録済み";
            let mut r = row().gap(4.0).center_y().child(text_button(
                format!("{ckey}-run"),
                if editable { "編集" } else { "開く" },
                t,
                move |s: &mut FridayUiState| {
                    s.hud = Some(HudNotice {
                        message: msg.into(),
                        is_error: false,
                    });
                },
            ));
            if editable {
                r = r.child(
                    el().key(format!("{ckey}-delete"))
                        .role("button")
                        .label(format!("{} を削除", spec.title))
                        .size(28.0, 28.0)
                        .radius(dim::RADIUS_ROW)
                        .hover(t.row_hover)
                        .center()
                        .on_press(|s: &mut FridayUiState| {
                            s.hud = Some(HudNotice {
                                message: "削除の確認ダイアログ（モック）".into(),
                                is_error: false,
                            })
                        })
                        .child(glyph(glyphs::TRASH, 16.0, fixed::DESTRUCTIVE)),
                );
            }
            r
        }
        Control::Custom(c) => custom_control(s, &ckey, c, t),
    }
}

fn custom_control(s: &FridayUiState, key: &str, c: Custom, t: &FridayTheme) -> El {
    let st = &s.backend.settings;
    match c {
        Custom::Hotkey => hotkey_recorder(s, key, t),
        Custom::WindowMode => row()
            .key(key.to_owned())
            .gap(14.0)
            .child(window_mode_card(s, WindowMode::Expanded, t))
            .child(window_mode_card(s, WindowMode::Compact, t)),
        Custom::InterfaceSize => {
            let mut r = row()
                .key(key.to_owned())
                .role("radiogroup")
                .label("インターフェイスの大きさ")
                .gap(6.0);
            for (size, px) in InterfaceSize::ALL.into_iter().zip([12.0, 15.0, 18.0]) {
                let content = text("Aa")
                    .font(TextStyle::new(px, 500.0).lh(px + 2.0))
                    .color(t.text_primary);
                r = r.child(
                    segment(
                        format!("{key}-{size:?}"),
                        content,
                        size.label(),
                        st.interface_size == size,
                        t,
                        move |s: &mut FridayUiState| {
                            s.backend.settings.interface_size = size;
                        },
                    )
                    .w(40.0)
                    .px(0.0),
                );
            }
            r
        }
        Custom::Theme => {
            let mut r = row()
                .key(key.to_owned())
                .role("radiogroup")
                .label("テーマ")
                .gap(6.0);
            for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
                let content = text(mode.label())
                    .font(typo::row_subtitle())
                    .color(t.text_primary);
                r = r.child(segment(
                    format!("{key}-{mode:?}"),
                    content,
                    mode.label(),
                    st.theme == mode,
                    t,
                    move |s: &mut FridayUiState| {
                        s.backend.settings.theme = mode;
                    },
                ));
            }
            r
        }
        Custom::Palettes => palette_picker(s, key, t),
        Custom::GlassQuality => {
            let mut r = row()
                .key(key.to_owned())
                .role("radiogroup")
                .label("Liquid Glass の品質")
                .gap(6.0);
            let opts = [
                (LiquidGlassQuality::High, "高 (8波長分散)"),
                (LiquidGlassQuality::Balanced, "バランス (RGB)"),
                (LiquidGlassQuality::Reduced, "軽量"),
            ];
            for (q, label) in opts {
                let content = text(label).font(typo::subtitle()).color(t.text_primary);
                r = r.child(segment(
                    format!("{key}-{q:?}"),
                    content,
                    q.label(),
                    st.glass_quality == q,
                    t,
                    move |s: &mut FridayUiState| {
                        s.backend.settings.glass_quality = q;
                    },
                ));
            }
            r
        }
        Custom::Glass(p) => glass_stepper(s, key, p, t),
        Custom::BackdropStatus => {
            let (label, color) = match &s.backdrop_status {
                BackdropStatus::LiveDesktopCapture { monitor_name } => (
                    format!("ライブ取り込み中 ・ {monitor_name}"),
                    fixed::SUCCESS,
                ),
                BackdropStatus::Paused => ("一時停止中".to_owned(), t.text_secondary),
                BackdropStatus::ProceduralFallback { reason } => {
                    (format!("代替の背景 ・ {reason}"), fixed::WARNING)
                }
            };
            row()
                .key(key.to_owned())
                .role("status")
                .label(label.as_str())
                .max_w(260.0)
                .child(tinted_badge(&label, color))
        }
        Custom::PopToRoot => {
            let cur = catalog::POP_TO_ROOT
                .iter()
                .position(|(_, v)| *v == st.pop_to_root_seconds);
            let label = match cur {
                Some(i) => catalog::POP_TO_ROOT[i].0.to_owned(),
                // A hand-edited value outside the steps is still shown (DESIGN §7).
                None => format!("{} 秒後", st.pop_to_root_seconds),
            };
            combo(key.to_owned(), &label, t, move |s: &mut FridayUiState| {
                let i = cur.map_or(0, |i| (i + 1) % catalog::POP_TO_ROOT.len());
                s.backend.settings.pop_to_root_seconds = catalog::POP_TO_ROOT[i].1;
            })
        }
        Custom::AiModel => {
            const MODELS: [&str; 4] = [
                "Claude Sonnet",
                "GPT-5",
                "Gemini 2.5 Pro",
                "llama3.1 (Ollama)",
            ];
            let cur = s.mock_choice("ai.model", 3) % MODELS.len();
            combo(key.to_owned(), MODELS[cur], t, |s: &mut FridayUiState| {
                let next = (s.mock_choice("ai.model", 3) + 1) % MODELS.len();
                s.mock_choices.insert("ai.model", next);
            })
        }
        Custom::ApiKey => row()
            .key(key.to_owned())
            .gap(8.0)
            .center_y()
            .child(
                text("••••••••")
                    .font(typo::row_subtitle())
                    .color(t.text_secondary),
            )
            .child(badge("モック — Phase 3 で DPAPI 接続", t)),
    }
}

/// Shortcut Recorder (`Ui/ShortcutRecorder`): the 120×24 field itself starts recording.
fn hotkey_recorder(s: &FridayUiState, key: &str, t: &FridayTheme) -> El {
    let hk = &s.backend.settings.palette_hotkey;
    let mut keys = row().gap(3.0).center_y();
    if hk.is_empty() {
        keys = keys.child(
            text("ホットキーを記録")
                .font(typo::keycap())
                .color(t.text_tertiary),
        );
    } else {
        for part in hk.split('+') {
            keys = keys.child(keycap(part, KeycapKind::Field, t));
        }
    }
    el().key(key.to_owned())
        .role("button")
        .label(format!("Friday を開くショートカット: {hk}"))
        .checked(s.recording_hotkey)
        .focusable(true)
        .w(120.0)
        .h(24.0)
        .radius(6.0)
        .fill(if s.recording_hotkey {
            t.selection
        } else {
            t.card_fill
        })
        .border(
            1.0,
            if s.recording_hotkey {
                t.neutral_accent
            } else {
                t.card_stroke
            },
        )
        .hover(t.row_hover)
        .center()
        .on_press(|s: &mut FridayUiState| s.recording_hotkey = !s.recording_hotkey)
        .child(keys)
}

/// Recording callout (`キーを押してください…` + example at 50 % + esc hint).
fn recorder_callout(t: &FridayTheme) -> El {
    row()
        .key("hotkey-callout")
        .w_full()
        .px(14.0)
        .pb(12.0)
        .child(spacer())
        .child(
            col()
                .key("hotkey-callout-bubble")
                .role("status")
                .label("キーを押してください")
                .w(200.0)
                .padding(10.0)
                .gap(8.0)
                .radius(dim::RADIUS_HUD)
                .fill(t.menu_surface)
                .border(1.0, t.card_stroke)
                .shadow(6.0, 16.0, Color::BLACK.alpha(0.24))
                .child(
                    row()
                        .w_full()
                        .child(keycap("esc", KeycapKind::Hint, t))
                        .child(spacer()),
                )
                .child(
                    row()
                        .w_full()
                        .gap(4.0)
                        .justify_center()
                        .opacity(0.5)
                        .child(keycap("Alt", KeycapKind::Hero, t))
                        .child(keycap("A", KeycapKind::Hero, t)),
                )
                .child(
                    text("キーを押してください…")
                        .w_full()
                        .font(typo::subtitle())
                        .color(t.text_primary),
                )
                .child(
                    text("Esc でキャンセル")
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                ),
        )
}

/// WindowModePicker thumbnail (148×88): flowing wallpaper + mini palette, neutral selection ring.
fn window_mode_card(s: &FridayUiState, mode: WindowMode, t: &FridayTheme) -> El {
    let st = &s.backend.settings;
    let selected = st.window_mode == mode;
    let [a, b, c] = window_mode_hues(t.dark, st.dark_palette, st.light_palette);
    let panel = if t.dark {
        Color::BLACK.alpha(0.55)
    } else {
        Color::WHITE.alpha(0.78)
    };
    let ink = if t.dark {
        Color::WHITE.alpha(0.55)
    } else {
        Color::BLACK.alpha(0.4)
    };
    let faint = if t.dark {
        Color::WHITE.alpha(0.22)
    } else {
        Color::BLACK.alpha(0.16)
    };
    let bar = |w: f32, col: Color| el().w(w).h(3.0).radius(1.5).fill(col);

    let mini = match mode {
        WindowMode::Expanded => {
            let mut body = col().w_full().px(5.0).py(4.0).gap(4.0);
            for (i, w) in [52.0, 40.0, 46.0, 34.0].into_iter().enumerate() {
                body = body.child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .child(el().size(5.0, 5.0).radius(1.5).fill(ink))
                        .child(bar(w, if i == 0 { ink } else { faint })),
                );
            }
            col()
                .w(96.0)
                .h(60.0)
                .radius(4.0)
                .fill(panel)
                .border(1.0, faint)
                .child(
                    row()
                        .w_full()
                        .h(13.0)
                        .px(5.0)
                        .gap(4.0)
                        .center_y()
                        .child(el().size(5.0, 5.0).radius(2.5).border(1.0, ink))
                        .child(bar(30.0, ink)),
                )
                .child(el().w_full().h(1.0).fill(faint))
                .child(body)
        }
        WindowMode::Compact => row()
            .w(96.0)
            .h(14.0)
            .radius(4.0)
            .px(5.0)
            .gap(4.0)
            .center_y()
            .fill(panel)
            .border(1.0, faint)
            .child(el().size(5.0, 5.0).radius(2.5).border(1.0, ink))
            .child(bar(30.0, ink)),
    };

    let mut thumb = el()
        .size(148.0, 88.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .linear_gradient(2.356, [(0.0, a), (0.55, b), (1.0, c)])
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    0.35,
                    [
                        (0.0, b.alpha(0.0)),
                        (0.5, c.alpha(0.55)),
                        (1.0, a.alpha(0.0)),
                    ],
                ),
        )
        .child(
            el().pin(Some(-20.0), Some(30.0), Some(-20.0), None)
                .h(2.0)
                .fill(Color::WHITE.alpha(0.35)),
        )
        .child(
            el().pin(Some(-20.0), Some(56.0), Some(-20.0), None)
                .h(1.0)
                .fill(Color::WHITE.alpha(0.25)),
        )
        .child(
            col()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .items_center()
                .pt(if mode == WindowMode::Compact {
                    18.0
                } else {
                    14.0
                })
                .child(mini),
        );
    if !selected {
        // Unselected thumbnails sit behind a surface-colored veil (`WindowModeVeilOpacity`).
        thumb = thumb.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(t.surface_solid.alpha(0.42)),
        );
    }
    let ring = el()
        .padding(3.0)
        .radius(11.0)
        .border(
            2.0,
            if selected {
                t.neutral_accent
            } else {
                Color::TRANSPARENT
            },
        )
        .child(thumb);
    col()
        .key(format!("window-mode-{mode:?}"))
        .role("radio")
        .label(mode.label())
        .checked(selected)
        .focusable(true)
        .gap(6.0)
        .items_center()
        .on_press(move |s: &mut FridayUiState| {
            s.backend.settings.window_mode = mode;
            s.manually_expanded = false;
        })
        .child(ring)
        .child(
            el().h(22.0)
                .px(10.0)
                .radius(dim::RADIUS_ROW)
                .fill(if selected {
                    t.selection
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .child(
                    text(mode.label())
                        .font(typo::row_subtitle())
                        .color(if selected {
                            t.text_primary
                        } else {
                            t.text_secondary
                        }),
                ),
        )
}

/// Eight palette swatches (Dark: 標準 / ミッドナイト / フォレスト / プラム, Light: 標準 / ミスト / セージ / ラベンダー).
fn palette_picker(s: &FridayUiState, key: &str, t: &FridayTheme) -> El {
    let st = &s.backend.settings;
    let swatch = |id: String,
                  label: &'static str,
                  surface: Color,
                  accent: Color,
                  selected: bool,
                  action: Box<dyn Fn(&mut FridayUiState)>| {
        col()
            .key(id)
            .role("radio")
            .label(label)
            .checked(selected)
            .focusable(true)
            .w(64.0)
            .gap(4.0)
            .items_center()
            .on_press(move |s: &mut FridayUiState| action(s))
            .child(
                el().padding(2.0)
                    .radius(18.0)
                    .border(
                        2.0,
                        if selected {
                            t.neutral_accent
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .child(
                        el().size(28.0, 28.0)
                            .radius(14.0)
                            .fill(surface)
                            .border(1.0, t.outline)
                            .center()
                            .child(el().size(10.0, 10.0).radius(5.0).fill(accent)),
                    ),
            )
            .child(text(label).font(typo::preview_info()).color(if selected {
                t.text_primary
            } else {
                t.text_secondary
            }))
    };
    let mut dark_row = row().gap(4.0);
    for p in DarkPalette::ALL {
        let th = FridayTheme::resolve(true, p, st.light_palette);
        let on = st.dark_palette == p;
        dark_row = dark_row.child(swatch(
            format!("{key}-dark-{}", p.id()),
            p.label(),
            th.surface_solid,
            th.neutral_accent,
            on,
            Box::new(move |s: &mut FridayUiState| s.backend.settings.dark_palette = p),
        ));
    }
    let mut light_row = row().gap(4.0);
    for p in LightPalette::ALL {
        let th = FridayTheme::resolve(false, st.dark_palette, p);
        let on = st.light_palette == p;
        light_row = light_row.child(swatch(
            format!("{key}-light-{}", p.id()),
            p.label(),
            th.surface_solid,
            th.neutral_accent,
            on,
            Box::new(move |s: &mut FridayUiState| s.backend.settings.light_palette = p),
        ));
    }
    let label = |l: &str| {
        text(l)
            .w(48.0)
            .font(typo::subtitle())
            .color(t.text_secondary)
    };
    col()
        .key(key.to_owned())
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(label("ダーク"))
                .child(dark_row),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(label("ライト"))
                .child(light_row),
        )
}

/// `−` [value bar] `+` stepper for Liquid Glass density / refraction / dispersion (0…100, step 5).
fn glass_stepper(s: &FridayUiState, key: &str, p: GlassParam, t: &FridayTheme) -> El {
    let st = &s.backend.settings;
    let v = match p {
        GlassParam::Density => st.glass_density,
        GlassParam::Refraction => st.glass_refraction,
        GlassParam::Dispersion => st.glass_dispersion,
    };
    let step_btn = |suffix: &str, g: &str, delta: f32| {
        el().key(format!("{key}-{suffix}"))
            .role("button")
            .label(if delta < 0.0 {
                "下げる"
            } else {
                "上げる"
            })
            .size(28.0, 28.0)
            .radius(dim::RADIUS_ROW)
            .fill(t.control_surface)
            .hover(t.row_hover)
            .center()
            .on_press(move |s: &mut FridayUiState| s.step_glass(p, delta))
            .child(
                text(g)
                    .font(TextStyle::new(15.0, 500.0).lh(17.0))
                    .color(t.text_primary),
            )
    };
    let frac = (v / 100.0).clamp(0.0, 1.0);
    row()
        .key(key.to_owned())
        .role("slider")
        .label(format!("{v:.0}"))
        .gap(8.0)
        .center_y()
        .child(step_btn("minus", "−", -5.0))
        .child(
            el().w(120.0)
                .h(4.0)
                .radius(2.0)
                .fill(t.control_surface)
                .child(
                    el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                        .w(120.0 * frac)
                        .radius(2.0)
                        .fill(t.neutral_accent),
                ),
        )
        .child(step_btn("plus", "+", 5.0))
        .child(
            text(format!("{v:.0}"))
                .w(28.0)
                .font(typo::row_subtitle())
                .color(t.text_secondary),
        )
}
