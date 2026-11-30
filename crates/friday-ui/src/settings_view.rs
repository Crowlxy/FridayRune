//! Settings Window UI (4 sections, 21 categories, opaque surface per ADR-0104,
//! WindowModePicker, InterfaceSizePicker, 8 palettes, Liquid Glass controls).
//! Baseline scaffold ready for Phase 2 polish by Claude Code (`P2-UI-01`).

use friday_core::models::FridayWindowKind;
use friday_core::settings::{DarkPalette, InterfaceSize, LightPalette, ThemeMode, WindowMode};
use rune::{Color, Cx, El, ScrollSpec, col, el, row, spacer, text};

use crate::glyphs;
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};

pub fn view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let sidebar = col()
        .key("settings-sidebar")
        .w(dim::SETTINGS_SIDEBAR_WIDTH)
        .h_full()
        .padding(10.0)
        .gap(4.0)
        .scroll(ScrollSpec::default())
        .child(
            row()
                .w_full()
                .h(32.0)
                .px(8.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .hover(t.row_hover)
                .on_press(|s: &mut FridayUiState| s.open_window(FridayWindowKind::Palette))
                .child(text("← パレットへ戻る").font(typo::row_subtitle()).color(t.text_secondary)),
        )
        .child(cat_item(s, SettingsCategory::General, "一般", glyphs::OPTIONS, friday_core::models::TileTone::Slate, t))
        .child(cat_item(s, SettingsCategory::Applications, "アプリ", glyphs::APPLICATION, friday_core::models::TileTone::Blue, t))
        .child(cat_item(s, SettingsCategory::FileSearch, "ファイル検索", glyphs::FILE_SEARCH, friday_core::models::TileTone::Blue, t))
        .child(cat_item(s, SettingsCategory::Clipboard, "クリップボード履歴", glyphs::CLIPBOARD, friday_core::models::TileTone::Orange, t))
        .child(cat_item(s, SettingsCategory::Snippets, "スニペット", glyphs::SNIPPET, friday_core::models::TileTone::Green, t))
        .child(cat_item(s, SettingsCategory::TileLauncher, "タイルランチャー", glyphs::APPLICATION, friday_core::models::TileTone::Blue, t))
        .child(cat_item(s, SettingsCategory::Notes, "Notes", glyphs::NOTE, friday_core::models::TileTone::Amber, t))
        .child(cat_item(s, SettingsCategory::Ai, "AI", glyphs::AI, friday_core::models::TileTone::Purple, t))
        .child(cat_item(s, SettingsCategory::About, "情報", glyphs::INFO, friday_core::models::TileTone::Slate, t));

    let st = &s.backend.settings;
    let body = col()
        .key("settings-body")
        .grow(1.0)
        .h_full()
        .padding(24.0)
        .gap(16.0)
        .scroll(ScrollSpec::default())
        .child(text("一般 — 外観と Liquid Glass").font(typo::settings_title()).color(t.text_primary))
        .child(
            col()
                .w_full()
                .radius(dim::RADIUS_CARD)
                .fill(t.card_fill)
                .border(1.0, t.card_stroke)
                .child(setting_row(
                    "テーマ",
                    row()
                        .gap(6.0)
                        .child(pill_btn("ダーク", st.theme == ThemeMode::Dark, t, |s| s.backend.settings.theme = ThemeMode::Dark))
                        .child(pill_btn("ライト", st.theme == ThemeMode::Light, t, |s| s.backend.settings.theme = ThemeMode::Light)),
                    t,
                ))
                .child(el().w_full().h(1.0).fill(t.separator))
                .child(setting_row(
                    "ウィンドウモード",
                    row()
                        .gap(6.0)
                        .child(pill_btn("拡張", st.window_mode == WindowMode::Expanded, t, |s| s.backend.settings.window_mode = WindowMode::Expanded))
                        .child(pill_btn("コンパクト", st.window_mode == WindowMode::Compact, t, |s| s.backend.settings.window_mode = WindowMode::Compact)),
                    t,
                ))
                .child(el().w_full().h(1.0).fill(t.separator))
                .child(setting_row(
                    "インターフェイスの大きさ",
                    row()
                        .gap(4.0)
                        .child(pill_btn("標準", st.interface_size == InterfaceSize::Standard, t, |s| s.backend.settings.interface_size = InterfaceSize::Standard))
                        .child(pill_btn("1.1×", st.interface_size == InterfaceSize::Medium, t, |s| s.backend.settings.interface_size = InterfaceSize::Medium))
                        .child(pill_btn("1.2×", st.interface_size == InterfaceSize::Large, t, |s| s.backend.settings.interface_size = InterfaceSize::Large)),
                    t,
                ))
                .child(el().w_full().h(1.0).fill(t.separator))
                .child(setting_row(
                    "Liquid Glass",
                    pill_btn(
                        if st.liquid_glass_enabled { "オン" } else { "オフ" },
                        st.liquid_glass_enabled,
                        t,
                        |s| s.backend.settings.liquid_glass_enabled = !s.backend.settings.liquid_glass_enabled,
                    ),
                    t,
                ))
                .child(el().w_full().h(1.0).fill(t.separator))
                .child(setting_row(
                    "配色",
                    if t.dark {
                        row()
                            .gap(6.0)
                            .children(DarkPalette::ALL.into_iter().map(|p| {
                                pill_btn(p.label(), st.dark_palette == p, t, move |s| s.backend.settings.dark_palette = p)
                            }))
                    } else {
                        row()
                            .gap(6.0)
                            .children(LightPalette::ALL.into_iter().map(|p| {
                                pill_btn(p.label(), st.light_palette == p, t, move |s| s.backend.settings.light_palette = p)
                            }))
                    },
                    t,
                )),
        );

    row()
        .key("settings-root")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .fill(t.surface_solid)
        .border(1.0, t.window_border)
        .child(sidebar)
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(body)
}

fn cat_item(
    s: &FridayUiState,
    cat: SettingsCategory,
    title: &str,
    glyph: &str,
    tone: friday_core::models::TileTone,
    t: &FridayTheme,
) -> El {
    let selected = s.settings_tab == cat;
    row()
        .key(format!("set-cat-{title}"))
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .fill(if selected { t.selection } else { Color::TRANSPARENT })
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| s.navigate_settings(cat))
        .child(
            el().size(22.0, 22.0)
                .radius(6.0)
                .fill(tile_tone_color(tone))
                .center()
                .child(text(glyph).font(typo::glyph(12.0)).color(fixed::TILE_GLYPH)),
        )
        .child(text(title).font(typo::row_title()).color(t.text_primary))
}

fn setting_row(label: &str, control: El, t: &FridayTheme) -> El {
    row()
        .w_full()
        .px(14.0)
        .py(11.0)
        .center_y()
        .child(text(label).font(typo::row_title()).color(t.text_primary))
        .child(spacer())
        .child(control)
}

fn pill_btn(
    label: &str,
    active: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    el().h(28.0)
        .px(10.0)
        .radius(dim::RADIUS_CONTROL)
        .fill(if active { t.neutral_accent } else { t.control_surface })
        .hover(t.row_hover)
        .center()
        .on_press(action)
        .child(
            text(label)
                .font(typo::row_subtitle())
                .color(if active { t.on_neutral_accent } else { t.text_primary }),
        )
}
