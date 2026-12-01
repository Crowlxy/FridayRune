//! Settings cards (12px continuous corners, inset hairlines), rows (`SettingsRow` 14×11), Tinycast
//! feature-head cards (34×34 tile), and every control: toggles, combos, Shortcut Recorder,
//! WindowModePicker, unified segmented tracks (interface size / theme / 背景マテリアル), palette
//! swatches and the Acrylic slider steppers.

use friday_core::models::{HudNotice, IndexStatus};
use friday_core::settings::{
    DarkPalette, InterfaceSize, LightPalette, SurfaceMaterial, ThemeMode, WindowMode,
};
use rune::{
    Color, El, KeyEvent, Span, TextStyle, Tx, col, el, rich, row, spacer, text, text_input,
};

use super::catalog::{self, Control, Custom, RowSpec};
use super::sidebar_tile;
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{AcrylicParam, FridayUiState, SettingsCategory};
use crate::tokens::{
    FridayTheme, dim, fixed, hex, raised_fill, raised_stroke, recessed_fill, settings_card_fill,
    typo, window_mode_hues,
};
use crate::widgets::{
    badge, caption, combo, glyph, segment, segmented_track, text_button, tinted_badge,
    toggle_switch,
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
        let mut card = settings_card(format!("settings-card-{cat:?}-{start}"), t);
        for (n, spec) in rows[start..i].iter().enumerate() {
            if n > 0 {
                card = card.child(inset_divider(t));
            }
            let head = section.is_empty() && n == 0 && matches!(spec.control, Control::Bool(_));
            card = card.child(setting_row(s, cat, start + n, spec, head, t));
            if matches!(spec.control, Control::Custom(Custom::Hotkey)) && s.recording_hotkey {
                card = card.child(recorder_callout(t));
            }
        }
        let mut block = col().w_full().gap(7.0);
        if !section.is_empty() {
            block = block.child(caption(section, t).px(6.0));
        }
        block = block.child(card);
        if head_off && !section.is_empty() {
            block = block.opacity(0.5);
        }
        page = page.child(block);
    }
    page
}

/// Grouped settings card: 12px continuous corners, calm plane and a crisp 1px hairline.
pub fn settings_card(key: impl Into<String>, t: &FridayTheme) -> El {
    col()
        .key(key.into())
        .w_full()
        .radius(SETTINGS_CARD_RADIUS)
        .continuous_corners()
        .clip_rounded(SETTINGS_CARD_RADIUS)
        .fill(settings_card_fill(t))
        .border(1.0, t.card_stroke)
}

pub const SETTINGS_CARD_RADIUS: f32 = 12.0;

/// Row divider inset 14px on both sides so it never collides with the card's rounded corners.
pub fn inset_divider(t: &FridayTheme) -> El {
    row()
        .w_full()
        .h(1.0)
        .px(14.0)
        .child(el().grow(1.0).h(1.0).fill(t.separator))
}

/// Whether `cat` opens with a feature master toggle (first row: no section + a real toggle).
pub fn has_feature_head(cat: SettingsCategory) -> bool {
    matches!(
        catalog::rows(cat).first(),
        Some(RowSpec {
            section: "",
            control: Control::Bool(_),
            ..
        })
    )
}

fn read_bool(s: &FridayUiState, f: catalog::BoolField) -> bool {
    let mut tmp = s.backend.settings().clone();
    *f(&mut tmp)
}

fn is_wide(c: &Control) -> bool {
    matches!(c, Control::Custom(Custom::WindowMode | Custom::Palettes))
}

fn title_el(
    spec: &RowSpec,
    shown: &'static str,
    s: &FridayUiState,
    head: bool,
    t: &FridayTheme,
) -> El {
    let style = if head {
        TextStyle::new(15.0, 600.0).lh(20.0)
    } else {
        typo::settings_row_title()
    };
    // One-shot pulse on the title range only after choosing a row search result (DESIGN §7).
    if s.settings_pulse == Some(spec.title) {
        let span = Span::new(0, shown.len()).bg(t.neutral_accent.alpha(0.28), 3.0);
        return rich(shown, vec![span]).font(style).color(t.text_primary);
    }
    text(shown).font(style).color(t.text_primary)
}

fn setting_row(
    s: &FridayUiState,
    cat: SettingsCategory,
    idx: usize,
    spec: &RowSpec,
    head: bool,
    t: &FridayTheme,
) -> El {
    // The feature head reads like a Tinycast module card: the feature's own name in bold, its
    // one-line description, and the master switch (the row title stays the accessible label).
    let shown = if head {
        catalog::info(cat).title
    } else {
        spec.title
    };
    let mut labels = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(if head { 3.0 } else { 2.0 })
        .child(title_el(spec, shown, s, head, t));
    let subtitle = match spec.control {
        Control::Custom(Custom::IndexStatus) => index_summary(&s.backend.index_status()),
        _ => spec.subtitle.to_owned(),
    };
    if !subtitle.is_empty() {
        labels = labels.child(
            text(subtitle)
                .w_full()
                .wrap()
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
        return add_button_row(key, spec.title, t, move |s: &mut FridayUiState| {
            s.hud = Some(HudNotice {
                message: msg.into(),
                is_error: false,
            })
        });
    }
    match spec.control {
        Control::Custom(Custom::Folders) => return folder_rows(s, t),
        Control::Custom(Custom::AddFolder) => return add_folder_row(s, key, spec.title, t),
        _ => {}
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
        .py(if head { 16.0 } else { 11.0 })
        .gap(if head { 14.0 } else { 12.0 })
        .center_y();
    if head {
        r = r.pl(16.0).child(sidebar_tile(cat, 34.0));
    }
    r.child(labels).child(control)
}

/// Left-aligned `+ 〜を追加…` button filling a settings row (`SettingsAddButton`).
fn add_button_row(
    key: String,
    title: &'static str,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(title)
        .w_full()
        .px(14.0)
        .py(11.0)
        .gap(8.0)
        .center_y()
        .hover(t.row_hover)
        .press(t.row_hover)
        .on_press(action)
        .child(glyph(glyphs::ADD, 16.0, t.text_secondary))
        .child(
            text(title)
                .font(typo::settings_row_title())
                .color(t.text_primary),
        )
}

/// `307824` → `"307,824"`.
pub fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// 「インデックスの状態」 subtitle: `"307,824 件"`, or `"待機中"` before anything is configured.
pub fn index_summary(st: &IndexStatus) -> String {
    if st.item_count == 0 && st.registered_folders.is_empty() && !st.scanning {
        "待機中".to_owned()
    } else {
        format!("{} 件", group_thousands(st.item_count))
    }
}

/// Registered search folders (`index_status().registered_folders`): path, 深さ N and a trash button.
fn folder_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let folders = s.backend.index_status().registered_folders;
    let mut list = col().key("fs-folders").w_full();
    if folders.is_empty() {
        return list.child(
            row()
                .key("fs-folders-empty")
                .w_full()
                .px(14.0)
                .py(11.0)
                .child(
                    text("登録されたフォルダはありません")
                        .font(typo::subtitle())
                        .color(t.text_tertiary),
                ),
        );
    }
    for (i, f) in folders.into_iter().enumerate() {
        if i > 0 {
            list = list.child(inset_divider(t));
        }
        let path = f.path.clone();
        list = list.child(
            row()
                .key(format!("fs-folder-{i}"))
                .role("group")
                .label(f.path.as_str())
                .w_full()
                .px(14.0)
                .py(11.0)
                .gap(12.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(f.path.as_str())
                                .w_full()
                                .truncate()
                                .font(typo::settings_row_title())
                                .color(t.text_primary),
                        )
                        .child(
                            text(format!("深さ {}", f.max_depth))
                                .font(typo::subtitle())
                                .color(t.text_secondary),
                        ),
                )
                .child(
                    el().key(format!("fs-folder-{i}-delete"))
                        .role("button")
                        .label(format!("{} を削除", f.path))
                        .focusable(true)
                        .size(28.0, 28.0)
                        .radius(dim::RADIUS_ROW)
                        .hover(t.row_hover)
                        .no_window_drag()
                        .center()
                        .on_press(move |s: &mut FridayUiState| s.remove_registered_folder(&path))
                        .child(glyph(glyphs::TRASH, 16.0, fixed::DESTRUCTIVE)),
                ),
        );
    }
    list
}

/// 「フォルダを追加…」: the add button toggles an inline path field (Enter or 「追加」 submits).
fn add_folder_row(s: &FridayUiState, key: String, title: &'static str, t: &FridayTheme) -> El {
    let button = add_button_row(key, title, t, |s: &mut FridayUiState| {
        s.toggle_folder_input()
    });
    if !s.folder_input_open {
        return button;
    }
    let field = row()
        .key("fs-folder-input-box")
        .grow(1.0)
        .min_w(0.0)
        .h(28.0)
        .px(9.0)
        .center_y()
        .radius(7.0)
        .continuous_corners()
        .fill(recessed_fill(t))
        .border(
            1.0,
            if s.folder_input.focused {
                t.neutral_accent
            } else {
                t.card_stroke
            },
        )
        .no_window_drag()
        .child(
            text_input(&s.folder_input, typo::row_subtitle())
                .key("fs-folder-input")
                .label("追加するフォルダのパス")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder("C:\\Users\\…\\Documents", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.folder_input)
                .on_submit(|s: &mut FridayUiState, _tx: &mut Tx| s.submit_folder_input())
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        );
    col().w_full().child(button).child(
        row()
            .key("fs-folder-add-row")
            .w_full()
            .px(14.0)
            .pb(11.0)
            .gap(8.0)
            .center_y()
            .child(field)
            .child(text_button(
                "fs-folder-submit",
                "追加",
                t,
                |s: &mut FridayUiState| s.submit_folder_input(),
            )),
    )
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
                let v = f(s.backend.settings_mut());
                *v = !*v;
                s.notify_settings_changed();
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
    let st = s.backend.settings();
    match c {
        Custom::Hotkey => hotkey_recorder(s, key, t),
        Custom::WindowMode => row()
            .key(key.to_owned())
            .gap(14.0)
            .child(window_mode_card(s, WindowMode::Expanded, t))
            .child(window_mode_card(s, WindowMode::Compact, t)),
        Custom::InterfaceSize => {
            let mut r = segmented_track(key, "インターフェイスの大きさ", t);
            for (size, px) in InterfaceSize::ALL.into_iter().zip([11.0, 13.0, 16.0]) {
                let on = st.interface_size == size;
                let content = text("Aa")
                    .font(TextStyle::new(px, if on { 600.0 } else { 500.0 }).lh(px + 2.0))
                    .color(if on { t.text_primary } else { t.text_secondary });
                r = r.child(
                    segment(
                        format!("{key}-{size:?}"),
                        content,
                        size.label(),
                        on,
                        t,
                        move |s: &mut FridayUiState| {
                            s.backend.settings_mut().interface_size = size;
                            s.notify_settings_changed();
                        },
                    )
                    .w(44.0)
                    .px(0.0),
                );
            }
            r
        }
        Custom::Theme => {
            let mut r = segmented_track(key, "テーマ", t);
            for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
                let content = segment_label(mode.label(), st.theme == mode, t);
                r = r.child(segment(
                    format!("{key}-{mode:?}"),
                    content,
                    mode.label(),
                    st.theme == mode,
                    t,
                    move |s: &mut FridayUiState| {
                        s.backend.settings_mut().theme = mode;
                        s.notify_settings_changed();
                    },
                ));
            }
            r
        }
        Custom::Palettes => palette_picker(s, key, t),
        Custom::SurfaceMaterial => {
            let mut r = segmented_track(key, "背景スタイル", t);
            for m in SurfaceMaterial::ALL {
                let content = segment_label(m.label(), st.surface_material == m, t);
                r = r.child(segment(
                    format!("{key}-{m:?}"),
                    content,
                    m.label(),
                    st.surface_material == m,
                    t,
                    move |s: &mut FridayUiState| {
                        s.backend.settings_mut().surface_material = m;
                        s.notify_settings_changed();
                    },
                ));
            }
            r
        }
        Custom::Acrylic(p) => acrylic_stepper(s, key, p, t),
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
                s.backend.settings_mut().pop_to_root_seconds = catalog::POP_TO_ROOT[i].1;
                s.notify_settings_changed();
            })
        }
        Custom::AiModel => {
            let providers = s.backend.ai_providers();
            if !providers.is_empty() {
                let label = s
                    .default_ai_provider_in(&providers)
                    .map_or_else(|| "未設定".to_owned(), |p| p.name);
                return combo(key.to_owned(), &label, t, |s: &mut FridayUiState| {
                    s.cycle_ai_default_provider()
                });
            }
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
            .child(badge("準備中", t)),
        Custom::IndexStatus => {
            if s.backend.index_status().scanning {
                badge("走査中…", t)
            } else {
                tinted_badge("最新", fixed::SUCCESS)
            }
        }
        Custom::Rescan => text_button(
            format!("{key}-run"),
            "再走査",
            t,
            |s: &mut FridayUiState| s.rescan_index(),
        ),
        Custom::WindowGap => {
            let label = catalog::WINDOW_GAPS
                .iter()
                .find(|(_, v)| *v == st.window_gap)
                .map_or_else(|| format!("{} px", st.window_gap), |(l, _)| (*l).to_owned());
            combo(key.to_owned(), &label, t, |s: &mut FridayUiState| {
                let opts = &catalog::WINDOW_GAPS;
                let cur = s.backend.settings().window_gap;
                let i = opts
                    .iter()
                    .position(|(_, v)| *v == cur)
                    .map_or(0, |i| (i + 1) % opts.len());
                s.backend.settings_mut().window_gap = opts[i].1;
                s.notify_settings_changed();
            })
        }
        Custom::ClipRetention => {
            let label = catalog::CLIP_RETENTION
                .iter()
                .find(|(_, v)| *v == st.clipboard_retention_days)
                .map_or_else(
                    || format!("{} 日", st.clipboard_retention_days),
                    |(l, _)| (*l).to_owned(),
                );
            combo(key.to_owned(), &label, t, |s: &mut FridayUiState| {
                let opts = &catalog::CLIP_RETENTION;
                let cur = s.backend.settings().clipboard_retention_days;
                let i = opts
                    .iter()
                    .position(|(_, v)| *v == cur)
                    .map_or(0, |i| (i + 1) % opts.len());
                s.backend.settings_mut().clipboard_retention_days = opts[i].1;
                s.notify_settings_changed();
            })
        }
        Custom::SearchEngine => {
            let label = catalog::SEARCH_ENGINES
                .iter()
                .find(|e| e.eq_ignore_ascii_case(&st.web_search_engine))
                .map_or_else(|| st.web_search_engine.clone(), |e| (*e).to_owned());
            combo(key.to_owned(), &label, t, |s: &mut FridayUiState| {
                let opts = &catalog::SEARCH_ENGINES;
                let cur = s.backend.settings().web_search_engine.clone();
                let i = opts
                    .iter()
                    .position(|e| e.eq_ignore_ascii_case(&cur))
                    .map_or(0, |i| (i + 1) % opts.len());
                s.backend.settings_mut().web_search_engine = opts[i].to_owned();
                s.notify_settings_changed();
            })
        }
        Custom::ClearClipboard => text_button(
            format!("{key}-run"),
            "クリア",
            t,
            |s: &mut FridayUiState| s.clear_clipboard_history(),
        ),
        Custom::ExportBackup => text_button(
            format!("{key}-run"),
            "書き出す",
            t,
            |s: &mut FridayUiState| s.export_backup(),
        ),
        Custom::OpenDataFolder => text_button(
            format!("{key}-run"),
            "開く",
            t,
            |s: &mut FridayUiState| s.open_data_folder(),
        ),
        // Rendered as whole rows by `setting_row`.
        Custom::Folders | Custom::AddFolder => el(),
    }
}

/// Segment caption: primary + semibold when active, secondary at rest.
fn segment_label(label: &str, on: bool, t: &FridayTheme) -> El {
    text(label)
        .font(if on {
            TextStyle::new(13.0, 600.0).lh(17.0)
        } else {
            typo::row_subtitle()
        })
        .color(if on { t.text_primary } else { t.text_secondary })
}

/// Shortcut Recorder (`Ui/ShortcutRecorder`): a recessed keycap well; the field itself records.
fn hotkey_recorder(s: &FridayUiState, key: &str, t: &FridayTheme) -> El {
    let hk = &s.backend.settings().palette_hotkey;
    let mut keys = row().gap(4.0).center_y();
    if hk.is_empty() {
        keys = keys.child(
            text("ホットキーを記録")
                .font(typo::keycap())
                .color(t.text_tertiary),
        );
    } else {
        for part in hk.split('+') {
            keys = keys.child(keycap(part, KeycapKind::Standard, t));
        }
    }
    el().key(key.to_owned())
        .role("button")
        .label(format!("Friday を開くショートカット: {hk}"))
        .checked(s.recording_hotkey)
        .focusable(true)
        .min_w(132.0)
        .h(28.0)
        .px(8.0)
        .radius(7.0)
        .continuous_corners()
        .fill(if s.recording_hotkey {
            t.selection
        } else {
            recessed_fill(t)
        })
        .border(
            if s.recording_hotkey { 1.5 } else { 1.0 },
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

/// WindowModePicker thumbnail (148×88): a smooth layered ambient wallpaper (no hard stripes), a
/// crisp mini palette with a soft drop shadow, concentric 10/13px frame and a 2px neutral ring.
fn window_mode_card(s: &FridayUiState, mode: WindowMode, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let selected = st.window_mode == mode;
    let [a, b, c] = window_mode_hues(t.dark, st.dark_palette, st.light_palette);
    let (panel, edge, ink, faint) = if t.dark {
        (
            hex(0x1C1C20).alpha(0.90),
            Color::WHITE.alpha(0.14),
            Color::WHITE.alpha(0.72),
            Color::WHITE.alpha(0.22),
        )
    } else {
        (
            Color::WHITE.alpha(0.92),
            Color::BLACK.alpha(0.08),
            Color::BLACK.alpha(0.50),
            Color::BLACK.alpha(0.14),
        )
    };
    let bar = |w: f32, col: Color| el().w(w).h(3.0).radius(1.5).fill(col);
    let search_row = || {
        row()
            .w_full()
            .h(15.0)
            .px(6.0)
            .gap(4.0)
            .center_y()
            .child(el().size(5.0, 5.0).radius(2.5).border(1.0, ink))
            .child(bar(34.0, ink))
    };

    let mini = match mode {
        WindowMode::Expanded => {
            let mut body = col().w_full().px(3.0).py(3.0).gap(1.0);
            for (i, (w, hue)) in [(50.0, a), (38.0, b), (44.0, c), (30.0, a)]
                .into_iter()
                .enumerate()
            {
                body = body.child(
                    row()
                        .w_full()
                        .h(9.0)
                        .px(3.0)
                        .gap(4.0)
                        .center_y()
                        .radius(2.5)
                        .fill(if i == 0 {
                            faint.alpha(faint.a * 0.7)
                        } else {
                            Color::TRANSPARENT
                        })
                        .child(el().size(5.0, 5.0).radius(1.5).fill(hue))
                        .child(bar(w, if i == 0 { ink } else { faint })),
                );
            }
            col()
                .w(100.0)
                .h(62.0)
                .radius(6.0)
                .continuous_corners()
                .fill(panel)
                .border(1.0, edge)
                .shadow(
                    4.0,
                    12.0,
                    Color::BLACK.alpha(if t.dark { 0.45 } else { 0.22 }),
                )
                .child(search_row())
                .child(el().w_full().h(1.0).fill(faint.alpha(faint.a * 0.6)))
                .child(body)
        }
        WindowMode::Compact => col()
            .w(100.0)
            .h(16.0)
            .radius(5.0)
            .continuous_corners()
            .fill(panel)
            .border(1.0, edge)
            .shadow(
                4.0,
                12.0,
                Color::BLACK.alpha(if t.dark { 0.45 } else { 0.22 }),
            )
            .justify_center()
            .child(search_row()),
    };

    let mut thumb = el()
        .size(148.0, 88.0)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .linear_gradient(2.356, [(0.0, a), (0.55, b), (1.0, c)])
        // Layered ambient glows instead of hard horizontal stripes.
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radial_gradient(
                    [0.18, 0.22],
                    [96.0, 70.0],
                    [(0.0, c.alpha(0.55)), (1.0, c.alpha(0.0))],
                ),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radial_gradient(
                    [0.88, 0.92],
                    [90.0, 64.0],
                    [(0.0, a.alpha(0.50)), (1.0, a.alpha(0.0))],
                ),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::PI,
                    [
                        (0.0, Color::WHITE.alpha(if t.dark { 0.06 } else { 0.14 })),
                        (1.0, Color::BLACK.alpha(if t.dark { 0.18 } else { 0.04 })),
                    ],
                ),
        )
        .child(
            col()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .items_center()
                .pt(if mode == WindowMode::Compact {
                    20.0
                } else {
                    13.0
                })
                .child(mini),
        );
    if !selected {
        // Unselected thumbnails sit behind a surface-colored veil (`WindowModeVeilOpacity`).
        thumb = thumb.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(t.surface_solid.alpha(0.38)),
        );
    }
    let ring = el()
        .padding(3.0)
        .radius(13.0)
        .continuous_corners()
        .border(
            2.0,
            if selected {
                t.neutral_accent
            } else {
                Color::TRANSPARENT
            },
        )
        .hover_border(if selected {
            t.neutral_accent
        } else {
            t.outline
        })
        .child(thumb);
    col()
        .key(format!("window-mode-{mode:?}"))
        .role("radio")
        .label(mode.label())
        .checked(selected)
        .focusable(true)
        .gap(7.0)
        .items_center()
        .on_press(move |s: &mut FridayUiState| {
            s.backend.settings_mut().window_mode = mode;
            s.manually_expanded = false;
            s.notify_settings_changed();
        })
        .child(ring)
        .child(segment_label(mode.label(), selected, t))
}

/// Eight palette swatches (Dark: 標準 / ミッドナイト / フォレスト / プラム, Light: 標準 / ミスト / セージ / ラベンダー).
fn palette_picker(s: &FridayUiState, key: &str, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let swatch = |id: String,
                  label: &'static str,
                  th: FridayTheme,
                  selected: bool,
                  action: Box<dyn Fn(&mut FridayUiState)>| {
        // Dual-tone disc: the palette's surface, its card plane on the lower half, a neutral
        // accent dot and a hairline rim; the selection ring is concentric (15 + 2 + 2 = 19).
        let lower = if th.dark {
            Color::WHITE.alpha(0.10)
        } else {
            Color::BLACK.alpha(0.07)
        };
        let disc = el()
            .size(30.0, 30.0)
            .radius(15.0)
            .clip_rounded(15.0)
            .fill(th.surface_solid)
            .center()
            .child(
                el().pin(Some(0.0), Some(15.0), Some(0.0), Some(0.0))
                    .fill(lower),
            )
            .child(
                el().size(10.0, 10.0)
                    .radius(5.0)
                    .fill(th.neutral_accent)
                    .border(1.0, Color::WHITE.alpha(if th.dark { 0.18 } else { 0.55 })),
            );
        col()
            .key(id)
            .role("radio")
            .label(label)
            .checked(selected)
            .focusable(true)
            .w(68.0)
            .gap(6.0)
            .items_center()
            .on_press(move |s: &mut FridayUiState| action(s))
            .child(
                el().padding(2.0)
                    .radius(19.0)
                    .border(
                        2.0,
                        if selected {
                            t.neutral_accent
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover_border(if selected {
                        t.neutral_accent
                    } else {
                        t.outline
                    })
                    .child(
                        el().size(30.0, 30.0)
                            .radius(15.0)
                            .border(1.0, t.outline)
                            .child(disc),
                    ),
            )
            .child(
                text(label)
                    .font(if selected {
                        TextStyle::new(11.0, 600.0).lh(15.0)
                    } else {
                        typo::preview_info()
                    })
                    .color(if selected {
                        t.text_primary
                    } else {
                        t.text_secondary
                    }),
            )
    };
    let mut dark_row = row().gap(6.0);
    for p in DarkPalette::ALL {
        let th = FridayTheme::resolve(true, p, st.light_palette);
        let on = st.dark_palette == p;
        dark_row = dark_row.child(swatch(
            format!("{key}-dark-{}", p.id()),
            p.label(),
            th,
            on,
            Box::new(move |s: &mut FridayUiState| {
                s.backend.settings_mut().dark_palette = p;
                s.notify_settings_changed();
            }),
        ));
    }
    let mut light_row = row().gap(6.0);
    for p in LightPalette::ALL {
        let th = FridayTheme::resolve(false, st.dark_palette, p);
        let on = st.light_palette == p;
        light_row = light_row.child(swatch(
            format!("{key}-light-{}", p.id()),
            p.label(),
            th,
            on,
            Box::new(move |s: &mut FridayUiState| {
                s.backend.settings_mut().light_palette = p;
                s.notify_settings_changed();
            }),
        ));
    }
    let label = |l: &str| {
        text(l)
            .w(52.0)
            .font(typo::subtitle())
            .color(t.text_secondary)
    };
    col()
        .key(key.to_owned())
        .pt(2.0)
        .gap(12.0)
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

/// `−` [slider track] `+` stepper for アクリルの濃さ (20…90 %) / 輝度バランス (40…100 %), step 5.
/// Dimmed while the opaque surface is selected (the values only affect Acrylic).
fn acrylic_stepper(s: &FridayUiState, key: &str, p: AcrylicParam, t: &FridayTheme) -> El {
    const TRACK: f32 = 120.0;
    let st = s.backend.settings();
    let v = match p {
        AcrylicParam::Opacity => st.acrylic_opacity,
        AcrylicParam::Luminosity => st.acrylic_luminosity,
    };
    let (lo, hi) = p.range();
    let active = st.surface_material == SurfaceMaterial::Acrylic;
    let step_btn = |suffix: &str, g: &str, delta: f32| {
        el().key(format!("{key}-{suffix}"))
            .role("button")
            .label(if delta < 0.0 {
                "下げる"
            } else {
                "上げる"
            })
            .size(26.0, 26.0)
            .radius(13.0)
            .fill(raised_fill(t))
            .border(1.0, raised_stroke(t))
            .shadow(
                1.0,
                2.0,
                Color::BLACK.alpha(if t.dark { 0.22 } else { 0.06 }),
            )
            .hover(t.row_hover)
            .center()
            .on_press(move |s: &mut FridayUiState| s.step_acrylic(p, delta))
            .child(
                text(g)
                    .font(TextStyle::new(14.0, 500.0).lh(16.0))
                    .color(t.text_primary),
            )
    };
    let frac = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let tip = (TRACK * frac).round();
    row()
        .key(key.to_owned())
        .role("slider")
        .label(format!("{v:.0}%"))
        .gap(10.0)
        .center_y()
        .opacity(if active { 1.0 } else { 0.5 })
        .child(step_btn("minus", "−", -5.0))
        .child(
            el().w(TRACK)
                .h(6.0)
                .radius(3.0)
                .fill(recessed_fill(t))
                .child(
                    el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                        .w(tip)
                        .radius(3.0)
                        .fill(t.neutral_accent),
                )
                .child(
                    el().pin(Some(tip - 6.0), Some(-3.0), None, None)
                        .size(12.0, 12.0)
                        .radius(6.0)
                        .fill(Color::WHITE)
                        .border(0.5, Color::BLACK.alpha(0.12))
                        .shadow(1.0, 3.0, Color::BLACK.alpha(0.30)),
                ),
        )
        .child(step_btn("plus", "+", 5.0))
        .child(
            row().w(40.0).justify_end().child(
                text(format!("{v:.0}%"))
                    .font(typo::row_subtitle())
                    .color(t.text_secondary),
            ),
        )
}
