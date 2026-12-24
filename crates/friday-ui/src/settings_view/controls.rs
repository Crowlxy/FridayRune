//! Settings sections: a heading, then rows split by hairlines on the page itself (no card around
//! each), and every control: toggles, dropdowns, Shortcut Recorder, WindowModePicker, segmented
//! tracks, palette swatches and the Acrylic slider steppers.

use friday_core::models::{BackupCategory, IndexStatus};
use friday_core::settings::{
    DarkPalette, InterfaceSize, LightPalette, SurfaceMaterial, ThemeMode, WindowCycleMode,
    WindowMode,
};
use rune::{
    Align, Beat, Color, Cursor, Drag, Easing, El, GrowthSpec, LineCap, LoopSpec, Path, Phase,
    Sequence, Shape, Span, TextStyle, Tx, canvas, col, el, rich, row, spacer, text, text_input,
};

use super::catalog::{self, Control, Custom, RowSpec};
use super::definitions::{definition_rows, pick_button};
use super::select::select;
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{
    AcrylicParam, FridayUiState, HotkeyTarget, PathPick, SelectId, SettingsCategory,
    SettingsFormKind, normalize_hotkey,
};
use crate::tokens::{
    FridayTheme, accent_ink, dim, fixed, hex, on_accent_ink, raised_fill, raised_stroke,
    recessed_fill, settings_card_fill, typo, window_mode_hues,
};
use crate::widgets::{
    badge, form_field, glyph, segment, segmented_track, settings_button, settings_button_disabled,
    settings_button_enabled, tinted_badge, toggle_switch,
};

/// The feature's master switch: the first row, when it has no section and is a real toggle. The
/// page header draws it ([`master_switch`]).
pub fn master_row(cat: SettingsCategory) -> Option<(&'static RowSpec, catalog::BoolField)> {
    match catalog::rows(cat).first() {
        Some(
            spec @ RowSpec {
                section: "",
                control: Control::Bool(field),
                ..
            },
        ) => Some((spec, *field)),
        _ => None,
    }
}

/// The master switch of `cat` as the page header's trailing control.
pub fn master_switch(s: &FridayUiState, cat: SettingsCategory, t: &FridayTheme) -> Option<El> {
    let (spec, _) = master_row(cat)?;
    let key = format!("setting-{cat:?}-0");
    Some(
        row()
            .key(key.clone())
            .role("group")
            .label(spec.title)
            .child(control_el(s, &key, spec, t)),
    )
}

/// Every catalog row of `cat` in its sections, below the page header. While the feature is off
/// ([`master_row`]), they dim to 50 % (DESIGN §7).
pub fn rows_section(s: &FridayUiState, cat: SettingsCategory, t: &FridayTheme) -> El {
    let rows = catalog::rows(cat);
    let mut page = col().w_full().gap(SECTION_GAP);
    let master = master_row(cat);
    let off = master.is_some_and(|(_, field)| !read_bool(s, field));
    let mut i = usize::from(master.is_some());
    while i < rows.len() {
        let name = rows[i].section;
        let start = i;
        while i < rows.len() && rows[i].section == name {
            i += 1;
        }
        let add = (start..i).find(|&n| add_kind(&rows[n]).is_some());
        let mut block = section(
            format!("settings-section-{cat:?}-{start}"),
            name,
            add.map(|n| add_button(s, format!("setting-{cat:?}-{n}"), &rows[n], t)),
            t,
        );
        let shown = (start..i).filter(|&n| Some(n) != add);
        for (n, index) in shown.enumerate() {
            if n > 0 {
                block = block.child(inset_divider(t));
            }
            block = block.child(setting_row(s, cat, index, &rows[index], t));
        }
        if cat == SettingsCategory::Navigation {
            block = block.child(
                text(NAVIGATION_HINT)
                    .key("navigation-hint")
                    .w_full()
                    .wrap()
                    .pt(8.0)
                    .font(typo::subtitle())
                    .color(t.text_secondary),
            );
        }
        if off {
            block = block.opacity(0.5);
            if cat == SettingsCategory::Notes {
                block = block.inert();
            }
        }
        page = page.child(block);
    }
    page
}

/// Space between two sections of a page.
pub const SECTION_GAP: f32 = 28.0;

/// A section: its heading with an optional trailing action, a hairline, then the rows the caller
/// adds. `name` "" leaves the heading out.
pub fn section(key: String, name: &str, action: Option<El>, t: &FridayTheme) -> El {
    let mut block = col().key(key).w_full();
    if !name.is_empty() {
        let mut head = row().w_full().min_h(28.0).pb(6.0).center_y().child(
            text(name)
                .role("heading")
                .font(typo::settings_heading())
                .color(t.text_primary),
        );
        if let Some(action) = action {
            head = head.child(spacer()).child(action);
        }
        block = block.child(head);
    }
    block.child(inset_divider(t))
}

/// What an 「〜を追加…」 row opens: a definition form, or (`None`) the folder field.
fn add_kind(spec: &RowSpec) -> Option<Option<SettingsFormKind>> {
    match spec.control {
        Control::Custom(Custom::AddQuicklink) => Some(Some(SettingsFormKind::Quicklink)),
        Control::Custom(Custom::AddCommand) => Some(Some(SettingsFormKind::Command)),
        Control::Custom(Custom::AddSnippet) => Some(Some(SettingsFormKind::Snippet)),
        Control::Custom(Custom::AddFolder) => Some(None),
        _ => None,
    }
}

/// The 「追加」 button at the end of a list section's heading; pressing it again closes the form.
fn add_button(s: &FridayUiState, key: String, spec: &RowSpec, t: &FridayTheme) -> El {
    let kind = add_kind(spec).flatten();
    let open = match kind {
        Some(kind) => s.settings_form == Some(kind) && s.settings_form_edit.is_none(),
        None => s.folder_input_open,
    };
    let mut button = row()
        .key(key)
        .role("button")
        .label(spec.title.trim_end_matches('…'))
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .pl(8.0)
        .pr(11.0)
        .gap(5.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL_FIELD)
        .continuous_corners()
        .fill(raised_fill(t))
        .border(1.0, raised_stroke(t))
        .hover(t.row_hover)
        .press_scale(0.97)
        .no_window_drag()
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
            match kind {
                Some(kind) => {
                    s.toggle_settings_form(kind);
                    if s.settings_form == Some(kind) {
                        s.pending_focus = Some("settings-form-field-0".to_owned());
                    }
                }
                None => {
                    s.toggle_folder_input();
                    if s.folder_input_open {
                        s.pending_focus = Some("fs-folder-input".to_owned());
                    }
                }
            }
            s.apply_pending_focus(tx);
        })
        .child(glyph(glyphs::ADD, 12.0, t.text_secondary))
        .child(
            text("追加")
                .font(typo::row_subtitle())
                .color(t.text_primary),
        );
    if open || s.settings_pulse == Some(spec.title) {
        button = button.fill(t.selection);
    }
    button
}

/// Raised panel for the few blocks that are more than a list of rows.
pub fn settings_card(key: impl Into<String>, t: &FridayTheme) -> El {
    col()
        .key(key.into())
        .w_full()
        .radius(dim::RADIUS_CARD)
        .continuous_corners()
        .clip_rounded(dim::RADIUS_CARD)
        .fill(settings_card_fill(t))
        .border(1.0, t.card_stroke)
}

/// SettingsWindow.xaml:1317, under the Navigation shortcuts.
pub const NAVIGATION_HINT: &str = "修飾キー（Alt など）を押したままキーを繰り返し押すと次のウィンドウへ進み、離すと切り替わります。開いたらそのまま文字を打つと、題名・アプリ名で絞り込めます（押したままでも打てます）。絞り込み欄が空のときは、数字キーでカードの番号の窓へ飛べます。Tab・矢印で選び、Enter で切り替え、Esc で閉じます。";

/// Hairline between two rows.
pub fn inset_divider(t: &FridayTheme) -> El {
    el().w_full()
        .h(1.0)
        .fill(t.separator.alpha(t.separator.a * 0.72))
}

fn read_bool(s: &FridayUiState, f: catalog::BoolField) -> bool {
    let mut tmp = s.backend.settings().clone();
    *f(&mut tmp)
}

fn is_wide(c: &Control) -> bool {
    matches!(
        c,
        Control::Custom(
            Custom::WindowMode | Custom::Palettes | Custom::Theme | Custom::NotesFolder
        )
    )
}

pub(super) fn title_el(
    spec: &RowSpec,
    shown: &str,
    style: TextStyle,
    s: &FridayUiState,
    t: &FridayTheme,
) -> El {
    // One-shot pulse on the title range only after choosing a row search result (DESIGN §7).
    if s.settings_pulse == Some(spec.title) {
        let span = Span::new(0, shown.len()).bg(accent_ink(t).alpha(0.24), 3.0);
        return rich(shown, vec![span]).font(style).color(t.text_primary);
    }
    text(shown).font(style).color(t.text_primary)
}

fn setting_row(
    s: &FridayUiState,
    cat: SettingsCategory,
    idx: usize,
    spec: &RowSpec,
    t: &FridayTheme,
) -> El {
    let update = matches!(spec.control, Control::Custom(Custom::UpdateCheck))
        .then(|| s.backend.update_status());
    let shown = if update.is_some() {
        // C# `VersionText.Text = $"バージョン {DisplayVersion}"`.
        format!("{} {}", spec.title, s.display_version())
    } else {
        spec.title.to_owned()
    };
    let mut labels = col().grow(1.0).min_w(0.0).gap(2.0).child(title_el(
        spec,
        &shown,
        typo::settings_row_title(),
        s,
        t,
    ));
    let subtitle = match spec.control {
        Control::Custom(Custom::IndexStatus) => index_summary(&s.backend.index_status()),
        Control::Custom(Custom::CycleMode) => match s.backend.settings().window_cycle_mode {
            WindowCycleMode::Sizes => "同じ半分の操作を繰り返すと、½・⅓・⅔ の順に幅を変えます。",
            WindowCycleMode::Displays => {
                "同じ半分の操作を繰り返すと、隣のディスプレイへ移動します。"
            }
            WindowCycleMode::Off => "同じ半分の操作を繰り返しても、同じ位置のままです。",
        }
        .to_owned(),
        Control::Custom(Custom::Uninstall) if !s.backend.can_uninstall() => {
            "インストールしていない Friday（開発版など）では使えません。".to_owned()
        }
        _ => spec.subtitle.to_owned(),
    };
    if let Some(st) = &update {
        labels = labels.child(update_status_line(st.busy, &st.status_text, t));
    } else if !subtitle.is_empty() {
        labels = labels.child(
            text(subtitle)
                .w_full()
                .wrap()
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    let key = format!("setting-{cat:?}-{idx}");

    match spec.control {
        Control::Custom(Custom::Folders) => return folder_rows(s, t),
        Control::Custom(Custom::QuicklinkList) => {
            return definition_rows(s, SettingsFormKind::Quicklink, t);
        }
        Control::Custom(Custom::CommandList) => {
            return definition_rows(s, SettingsFormKind::Command, t);
        }
        Control::Custom(Custom::SnippetList) => {
            return definition_rows(s, SettingsFormKind::Snippet, t);
        }
        Control::Custom(Custom::ExportBackup) => return backup_export_rows(s, t),
        Control::Custom(Custom::ClipExclusions) => return clip_exclusion_rows(s, t),
        Control::Custom(Custom::Uninstall) => return uninstall_rows(s, key, spec.title, labels, t),
        Control::Custom(Custom::FallbackList) => return fallback_rows(s, t),
        Control::Custom(Custom::AppList) => return app_rows(s, t),
        Control::Custom(Custom::SharedFiles) => return shared_file_rows(s, t),
        Control::Custom(Custom::SharedStatus) => return shared_status_rows(s, t),
        Control::Custom(Custom::ImportBackup) => return backup_import_rows(s, t),
        _ => {}
    }

    let st = s.backend.settings();
    let enabled = match cat {
        SettingsCategory::WindowManagement => st.window_management_enabled,
        SettingsCategory::Navigation => st.navigation_enabled,
        _ => true,
    };
    let mut control = control_el(s, &key, spec, t).disabled(!enabled);
    if cat == SettingsCategory::Notes
        && spec.title == "書式バーを表示する"
        && !st.notes_render_markdown
    {
        labels = labels.opacity(0.5);
        control = control.disabled(true).opacity(0.5);
    }
    if is_wide(&spec.control) {
        return col()
            .key(key)
            .role("group")
            .label(spec.title)
            .w_full()
            .py(14.0)
            .gap(12.0)
            .child(labels)
            .child(control);
    }
    let line = row()
        .key(key)
        .role("group")
        .label(spec.title)
        .w_full()
        .min_h(ROW_MIN_HEIGHT)
        .py(10.0)
        .gap(16.0)
        .center_y()
        .child(labels)
        .child(control);
    if matches!(spec.control, Control::Custom(Custom::SearchEngine))
        && st
            .web_search_engine
            .eq_ignore_ascii_case(catalog::CUSTOM_ENGINE)
    {
        return col().w_full().child(line).child(search_url_row(s, t));
    }
    line
}

/// A one-line row and one with a subtitle keep the same rhythm.
const ROW_MIN_HEIGHT: f32 = 52.0;

/// Under 「検索エンジン」 while it is 「カスタム」: the URL searches go to.
fn search_url_row(s: &FridayUiState, t: &FridayTheme) -> El {
    col()
        .key("search-url")
        .w_full()
        .pb(12.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(form_field(
                    "search-url-input",
                    "検索エンジンの URL",
                    "https://example.com/search?q={query}",
                    &s.search_url_input,
                    t,
                    |s: &mut FridayUiState| &mut s.search_url_input,
                    |s: &mut FridayUiState| {
                        s.save_search_url();
                    },
                ))
                .child(settings_button_enabled(
                    "search-url-save",
                    "保存",
                    s.search_url_input.text.trim() != s.backend.settings().web_search_custom_url,
                    t,
                    |s: &mut FridayUiState| {
                        s.save_search_url();
                    },
                )),
        )
        .child(
            text("検索する文字が入る位置に {query} を書きます。")
                .w_full()
                .wrap()
                .font(typo::subtitle())
                .color(t.text_secondary),
        )
}

/// Settings › 情報 「アンインストール」 (C# `Uninstall_Click`): the button opens an inline
/// confirmation with 「設定とデータも削除する」; Cancel is the safe default (nothing on Enter).
fn uninstall_rows(
    s: &FridayUiState,
    key: String,
    title: &'static str,
    labels: El,
    t: &FridayTheme,
) -> El {
    let available = s.backend.can_uninstall();
    let head = row()
        .key(key.clone())
        .role("group")
        .label(title)
        .w_full()
        .min_h(ROW_MIN_HEIGHT)
        .py(10.0)
        .gap(16.0)
        .center_y()
        .child(labels)
        .child(settings_button_enabled(
            format!("{key}-run"),
            "アンインストール…",
            available,
            t,
            |s: &mut FridayUiState| s.toggle_uninstall_confirm(),
        ));
    if !(available && s.uninstall_open) {
        return head;
    }
    let confirm = settings_card("uninstall-confirm", t)
        .role("group")
        .label("Friday をアンインストールしますか？")
        .mb(8.0)
        .padding(16.0)
        .gap(12.0)
        .child(
            text("Friday をアンインストールしますか？")
                .font(typo::settings_feature_title())
                .color(t.text_primary),
        )
        .child(
            text("Friday を終了し、インストールしたファイル、ショートカット、サインイン時の起動を削除します。")
                .w_full()
                .wrap()
                .font(typo::subtitle())
                .color(t.text_secondary),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text("設定とデータも削除する")
                                .font(typo::settings_row_title())
                                .color(t.text_primary),
                        )
                        .child(
                            text("設定、ノート、スニペット、クリップボードの履歴、バックアップなどを含みます。元に戻せません。")
                                .w_full()
                                .wrap()
                                .font(typo::subtitle())
                                .color(t.text_secondary),
                        ),
                )
                .child(toggle_switch(
                    "uninstall-remove-data",
                    "設定とデータも削除する",
                    s.uninstall_remove_data,
                    t,
                    |s: &mut FridayUiState| s.uninstall_remove_data = !s.uninstall_remove_data,
                )),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(spacer())
                .child(settings_button(
                    "uninstall-cancel",
                    "キャンセル",
                    t,
                    |s: &mut FridayUiState| s.toggle_uninstall_confirm(),
                ))
                .child(
                    settings_button(
                        "uninstall-confirm-run",
                        "アンインストール",
                        t,
                        |s: &mut FridayUiState| s.confirm_uninstall(),
                    )
                    .color(fixed::DESTRUCTIVE),
                ),
        );
    col().w_full().child(head).child(confirm)
}

/// 28×28 icon button of a list row; the caller adds the action.
pub(super) fn icon_button(
    key: impl Into<String>,
    icon: &str,
    label: impl Into<String>,
    t: &FridayTheme,
) -> El {
    let label = label.into();
    el().key(key.into())
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(dim::RADIUS_ROW)
        .hover(t.row_hover)
        .press_scale(0.95)
        .no_window_drag()
        .center()
        .child(glyph(icon, 16.0, t.text_secondary))
}

/// The [`icon_button`] that takes an entry out of a list.
fn trash_button(
    key: String,
    label: String,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    icon_button(key, glyphs::TRASH, label, t).on_press(action)
}

/// One configured entry: title and (unless empty) subtitle, then the trailing controls.
pub(super) fn entry_row(key: String, title: &str, subtitle: &str, t: &FridayTheme) -> El {
    let mut labels = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(title)
            .w_full()
            .truncate()
            .font(typo::settings_row_title())
            .color(t.text_primary),
    );
    if !subtitle.is_empty() {
        labels = labels.child(
            text(subtitle)
                .w_full()
                .truncate()
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    row()
        .key(key)
        .role("group")
        .label(title)
        .w_full()
        .min_h(ROW_MIN_HEIGHT)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .child(labels)
}

/// Message row shown when a settings list has no entries.
fn empty_list_row(key: &str, message: &str, t: &FridayTheme) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .py(16.0)
        .child(text(message).font(typo::subtitle()).color(t.text_tertiary))
}

/// What a list shows before it has entries: what it is for, not only that it is empty.
pub(super) fn empty_state(key: &str, icon: &str, title: &str, hint: &str, t: &FridayTheme) -> El {
    col()
        .key(key.to_owned())
        .w_full()
        .py(36.0)
        .gap(4.0)
        .items_center()
        .child(glyph(icon, 24.0, t.text_tertiary).mb(8.0))
        .child(
            text(title)
                .font(typo::settings_feature_title())
                .color(t.text_primary),
        )
        .child(
            text(hint)
                .max_w(360.0)
                .wrap()
                .align(Align::Center)
                .font(typo::subtitle())
                .color(t.text_secondary),
        )
}

/// Settings › クリップボード › 除外 (C# 「除外するアプリ」「除外するウィンドウ」): each entry with a
/// delete button, then one field that adds an app (`*.exe`) or a window title pattern.
fn clip_exclusion_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let mut list = col().key("clip-excl").w_full().child(
        col()
            .key("clip-excl-add")
            .w_full()
            .pt(12.0)
            .pb(12.0)
            .gap(10.0)
            .child(list_intro(
                "除外するアプリとウィンドウ",
                "ここに挙げたアプリやウィンドウでコピーしたものは記録しません。",
                t,
            ))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(form_field(
                        "clip-excl-input",
                        "除外するアプリまたはウィンドウの題名",
                        "KeePass.exe または *パスワード*",
                        &s.clip_exclusion_input,
                        t,
                        |s: &mut FridayUiState| &mut s.clip_exclusion_input,
                        |s: &mut FridayUiState| {
                            s.add_clip_exclusion();
                        },
                    ))
                    .child(settings_button_enabled(
                        "clip-excl-add-button",
                        "追加",
                        !s.clip_exclusion_input.text.trim().is_empty(),
                        t,
                        |s: &mut FridayUiState| {
                            s.add_clip_exclusion();
                        },
                    )),
            ),
    );
    let entries = st
        .clipboard_excluded_apps
        .iter()
        .enumerate()
        .map(|(i, e)| (true, i, e, "アプリ"))
        .chain(
            st.clipboard_excluded_titles
                .iter()
                .enumerate()
                .map(|(i, e)| (false, i, e, "ウィンドウの題名")),
        );
    for (app, i, entry, kind) in entries {
        let key = format!("clip-excl-{}-{i}", if app { "app" } else { "title" });
        list = list
            .child(inset_divider(t))
            .child(entry_row(key.clone(), entry, kind, t).child(trash_button(
                format!("{key}-delete"),
                format!("{entry} を除外から外す"),
                t,
                move |s: &mut FridayUiState| s.remove_clip_exclusion(app, i),
            )));
    }
    list
}

/// Title and explanation above a field that adds to a list.
fn list_intro(title: &str, hint: &str, t: &FridayTheme) -> El {
    col()
        .w_full()
        .gap(2.0)
        .child(
            text(title)
                .font(typo::settings_row_title())
                .color(t.text_primary),
        )
        .child(
            text(hint)
                .w_full()
                .wrap()
                .font(typo::subtitle())
                .color(t.text_secondary),
        )
}

/// Settings › 検索アクション › 項目と順序 (C# `FallbackList`): each destination in the launcher's
/// order with 「上へ」「下へ」 and a switch that shows or hides it.
fn fallback_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let disabled = &s.backend.settings().fallbacks_disabled;
    let items = s.backend.fallback_destinations();
    let mut list = col().key("fallbacks").w_full();
    if items.is_empty() {
        return list.child(empty_list_row(
            "fallbacks-empty",
            "検索アクションはありません",
            t,
        ));
    }
    let last = items.len() - 1;
    for (i, (id, title)) in items.into_iter().enumerate() {
        let key = format!("fallback-{i}");
        let on = !disabled.contains(&id);
        let (up_id, down_id, switch_id) = (id.clone(), id.clone(), id.clone());
        let mut row = entry_row(key.clone(), &title, "", t);
        row = row
            .child(move_button(
                format!("{key}-up"),
                format!("{title} を上へ"),
                glyphs::CHEVRON_UP,
                i > 0,
                t,
                move |s: &mut FridayUiState| s.move_fallback(&up_id, -1),
            ))
            .child(move_button(
                format!("{key}-down"),
                format!("{title} を下へ"),
                glyphs::CHEVRON_DOWN,
                i < last,
                t,
                move |s: &mut FridayUiState| s.move_fallback(&down_id, 1),
            ))
            .child(toggle_switch(
                format!("{key}-switch"),
                &title,
                on,
                t,
                move |s: &mut FridayUiState| s.toggle_fallback(&switch_id),
            ));
        list = list.child(row);
        if i < last {
            list = list.child(inset_divider(t));
        }
    }
    list
}

/// Filtered Settings › アプリ list, kept between frames: the backend hands out an owned copy of
/// the catalog on every call, so the lowercase filter only reruns when the filter text, the
/// catalog or the aliases changed.
#[derive(Default)]
pub(crate) struct AppListCache {
    query: String,
    all: Vec<(String, String)>,
    aliases: std::collections::BTreeMap<String, Vec<String>>,
    /// Indices into `all` of the rows that match `query`.
    shown: Vec<usize>,
    /// Bumped whenever `shown` changes, so the virtual list rekeys.
    generation: u64,
}

impl AppListCache {
    fn refresh(
        &mut self,
        query: &str,
        all: Vec<(String, String)>,
        aliases: &std::collections::BTreeMap<String, Vec<String>>,
    ) {
        if self.generation != 0
            && self.query == query
            && self.all == all
            && self.aliases == *aliases
        {
            return;
        }
        // C# `ApplicationPreferences.Matches`.
        self.shown = all
            .iter()
            .enumerate()
            .filter(|(_, (id, name))| {
                query.is_empty()
                    || name.to_lowercase().contains(query)
                    || aliases
                        .get(id)
                        .is_some_and(|names| names.join(", ").to_lowercase().contains(query))
            })
            .map(|(index, _)| index)
            .collect();
        query.clone_into(&mut self.query);
        self.all = all;
        self.aliases.clone_from(aliases);
        self.generation += 1;
    }

    #[cfg(test)]
    pub(crate) fn shown_len(&self) -> usize {
        self.shown.len()
    }

    fn entry(&self, row: usize) -> Option<(&str, &str)> {
        let (id, name) = self.all.get(*self.shown.get(row)?)?;
        Some((id, name))
    }
}

/// The row key of an app: its stable id, never its position in the filtered list.
fn app_row_key(id: &str) -> String {
    format!("app-{id}")
}

/// Settings › アプリ (C# `ApplicationList`): a filter, then every app with its aliases, an
/// 「別名」 button that opens an inline field, and a switch that shows it in the launcher.
/// Only the mounted rows are built (Rune `virtual_rows`).
fn app_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let query = s.app_filter.text.trim().to_lowercase();
    let (total, shown, generation) = {
        let mut cache = s.app_list_cache.borrow_mut();
        cache.refresh(
            &query,
            s.backend.application_rows(),
            &s.backend.settings().applications_aliases,
        );
        (cache.all.len(), cache.shown.len(), cache.generation)
    };
    let mut list =
        col()
            .key("apps")
            .w_full()
            .child(row().key("apps-filter").w_full().py(12.0).child(form_field(
                "apps-filter-input",
                "アプリを絞り込む",
                "名前または別名で絞り込む",
                &s.app_filter,
                t,
                |s: &mut FridayUiState| &mut s.app_filter,
                |_: &mut FridayUiState| {},
            )));
    if shown == 0 {
        let message = if total == 0 {
            "アプリはまだありません".to_owned()
        } else {
            format!(
                "「{}」に一致するアプリはありません",
                s.app_filter.text.trim()
            )
        };
        return list
            .child(inset_divider(t))
            .child(empty_list_row("apps-empty", &message, t));
    }
    let theme = *t;
    list = list.child(
        col()
            .key("apps-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                shown,
                APP_ROW_HEIGHT,
                |s: &FridayUiState, i| {
                    let cache = s.app_list_cache.borrow();
                    cache
                        .entry(i)
                        .map_or_else(|| format!("app-missing-{i}"), |(id, _)| app_row_key(id))
                        .into()
                },
                move |s: &FridayUiState, i| app_row(s, i, &theme),
            )
            .virtual_rows_version(generation)
            .virtual_overscan(0.5, 0.25),
    );
    list
}

/// Estimated height of one app row (title and subtitle, 10 px padding, the divider above).
const APP_ROW_HEIGHT: f32 = 58.0;

/// One app (divider, line and, while its aliases are edited, the alias field), keyed by app id.
fn app_row(s: &FridayUiState, index: usize, t: &FridayTheme) -> El {
    let (id, name) = {
        let cache = s.app_list_cache.borrow();
        match cache.entry(index) {
            Some((id, name)) => (id.to_owned(), name.to_owned()),
            None => return el(),
        }
    };
    let st = s.backend.settings();
    let aliases = st
        .applications_aliases
        .get(&id)
        .map(|names| names.join(", "))
        .unwrap_or_default();
    let key = app_row_key(&id);
    let visible = !st.applications_hidden.contains(&id);
    let editing = s.app_alias_id.as_deref() == Some(id.as_str());
    let subtitle = if aliases.is_empty() {
        "別名なし".to_owned()
    } else {
        format!("別名: {aliases}")
    };
    let mut line = entry_row(format!("{key}-line"), &name, &subtitle, t);
    if !editing {
        let edit_id = id.clone();
        let focus_key = format!("{key}-alias-input");
        line = line.child(
            settings_button(
                format!("{key}-alias"),
                "別名…",
                t,
                |_: &mut FridayUiState| {},
            )
            .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                s.begin_app_alias_edit(&edit_id);
                tx.focus(focus_key.clone(), false);
            }),
        );
    }
    let switch_id = id.clone();
    line = line.child(toggle_switch(
        format!("{key}-switch"),
        &name,
        visible,
        t,
        move |s: &mut FridayUiState| s.toggle_app_hidden(&switch_id),
    ));
    let mut item = col()
        .key(key.clone())
        .w_full()
        .child(inset_divider(t))
        .child(line);
    if editing {
        item = item.child(
            row()
                .key(format!("{key}-alias-edit"))
                .w_full()
                .pb(12.0)
                .gap(8.0)
                .center_y()
                .child(form_field(
                    format!("{key}-alias-input"),
                    &format!("{name} の別名"),
                    "code, vs（読点かカンマで区切る）",
                    &s.app_alias_input,
                    t,
                    |s: &mut FridayUiState| &mut s.app_alias_input,
                    |s: &mut FridayUiState| s.commit_app_alias_edit(),
                ))
                .child(settings_button(
                    format!("{key}-alias-cancel"),
                    "キャンセル",
                    t,
                    FridayUiState::cancel_app_alias_edit,
                ))
                .child(settings_button(
                    format!("{key}-alias-save"),
                    "保存",
                    t,
                    |s: &mut FridayUiState| s.commit_app_alias_edit(),
                )),
        );
    }
    item
}

/// Settings › 共有定義 › 定義ファイル (C# `SharedList`): each file with a delete button, then a
/// path field with 「追加」 and 「参照…」.
fn shared_file_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let files = &s.backend.settings().shared_definition_files;
    let mut list = col().key("shared-files").w_full();
    if files.is_empty() {
        list = list.child(empty_list_row(
            "shared-files-empty",
            "定義ファイルはまだありません",
            t,
        ));
    }
    for (i, path) in files.iter().enumerate() {
        let key = format!("shared-file-{i}");
        list = list
            .child(entry_row(key.clone(), path, "", t).child(trash_button(
                format!("{key}-delete"),
                format!("{path} を一覧から外す"),
                t,
                move |s: &mut FridayUiState| s.remove_shared_file(i),
            )))
            .child(inset_divider(t));
    }
    list.child(
        row()
            .key("shared-file-add")
            .w_full()
            .py(12.0)
            .gap(8.0)
            .center_y()
            .child(form_field(
                "shared-file-input",
                "定義ファイルのパス",
                "W:\\共有\\friday\\definitions.json",
                &s.shared_file_input,
                t,
                |s: &mut FridayUiState| &mut s.shared_file_input,
                |s: &mut FridayUiState| {
                    s.add_shared_file(None);
                },
            ))
            .child(settings_button_enabled(
                "shared-file-add-button",
                "追加",
                !s.shared_file_input.text.trim().is_empty(),
                t,
                |s: &mut FridayUiState| {
                    s.add_shared_file(None);
                },
            ))
            .child(
                settings_button(
                    "shared-file-pick-button",
                    "参照…",
                    t,
                    |_: &mut FridayUiState| {},
                )
                .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
                    s.shared_file_pick_requested = true;
                    tx.request_poll();
                }),
            ),
    )
}

/// Settings › 共有定義 › 読み込んだ内容: counts, why entries were skipped, and 「再読み込み」.
/// The note on approval is C#'s text under the switch.
fn shared_status_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let (commands, snippets, warnings) = s.backend.shared_definitions_status();
    let summary = if !s.backend.settings().shared_definitions_enabled {
        "共有定義は無効です".to_owned()
    } else if s.backend.shared_definitions_loading() {
        "読み込んでいます…".to_owned()
    } else {
        format!("Commands {commands} 件・スニペット {snippets} 件")
    };
    let mut list = col().key("shared-status").w_full().child(
        entry_row(
            "shared-status-summary".to_owned(),
            &summary,
            "共有の Command は、初回と内容が変わったときに実行を確認します",
            t,
        )
        .child(settings_button(
            "shared-status-reload",
            "再読み込み",
            t,
            |s: &mut FridayUiState| s.reload_shared_definitions(),
        )),
    );
    for (i, warning) in warnings.iter().take(5).enumerate() {
        list = list.child(inset_divider(t)).child(
            row()
                .key(format!("shared-warning-{i}"))
                .w_full()
                .py(8.0)
                .child(
                    text(warning)
                        .w_full()
                        .wrap()
                        .font(typo::subtitle())
                        .color(fixed::DESTRUCTIVE),
                ),
        );
    }
    if warnings.len() > 5 {
        list = list.child(inset_divider(t)).child(empty_list_row(
            "shared-warning-more",
            &format!("ほか {} 件", warnings.len() - 5),
            t,
        ));
    }
    list
}

/// 28×28 chevron button that moves a list entry; dimmed and inert at the ends.
fn move_button(
    key: String,
    label: String,
    icon: &'static str,
    enabled: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let b = el()
        .key(key)
        .role("button")
        .label(label)
        .size(28.0, 28.0)
        .radius(dim::RADIUS_ROW)
        .no_window_drag()
        .center();
    if enabled {
        b.focusable(true)
            .hover(t.row_hover)
            .on_press(action)
            .child(glyph(icon, 14.0, t.text_secondary))
    } else {
        b.child(glyph(icon, 14.0, t.text_tertiary))
    }
}

/// What each backup category holds (C# `BackupPage` check box descriptions).
fn backup_hint(category: BackupCategory) -> &'static str {
    match category {
        BackupCategory::Settings => {
            "PC ごとの項目（ノートのフォルダ、サインイン時の起動など）は含みません"
        }
        BackupCategory::Quicklinks => "登録した Quicklink",
        BackupCategory::Commands => "登録した Command",
        BackupCategory::Snippets => "スニペットの本文とキーワード",
        BackupCategory::Notes => "ノートのフォルダにある Markdown ファイル",
        BackupCategory::Usage => "よく使う項目、学習、お気に入り",
    }
}

/// Settings › バックアップ › 書き出し: a switch per category and 「書き出す…」 (C# `ExportChecks`).
fn backup_export_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = col().key("bk-export").w_full();
    for category in BackupCategory::ALL {
        list = list
            .child(
                entry_row(
                    format!("bk-ex-{}", category.key()),
                    category.label(),
                    backup_hint(category),
                    t,
                )
                .child(toggle_switch(
                    format!("bk-ex-{}-switch", category.key()),
                    category.label(),
                    s.backup_export.contains(&category),
                    t,
                    move |s: &mut FridayUiState| s.toggle_backup_export(category),
                )),
            )
            .child(inset_divider(t));
    }
    list.child(
        entry_row(
            "bk-ex-run".to_owned(),
            "ファイルに書き出す",
            "選んだものを 1 つのファイル（.fridaybackup）にまとめます",
            t,
        )
        .child(settings_button_enabled(
            "bk-ex-run-button",
            "書き出す…",
            !s.backup_export.is_empty(),
            t,
            |s: &mut FridayUiState| s.request_backup_export(),
        )),
    )
}

/// Settings › バックアップ › 読み込み (C# `BackupPage` import panel): pick a file, choose what to
/// take, read the preview, then import. Results of the last import stay listed below.
fn backup_import_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = col().key("bk-import").w_full();
    let Some(opened) = &s.backup_opened else {
        list = list.child(
            entry_row(
                "bk-im-pick".to_owned(),
                "ファイルから読み込む",
                "今あるものはそのままで、無いものだけを足します",
                t,
            )
            .child(settings_button(
                "bk-im-pick-button",
                "ファイルを選ぶ…",
                t,
                |s: &mut FridayUiState| s.request_backup_open(),
            )),
        );
        if !s.backup_result.is_empty() {
            let mut lines = col().key("bk-im-result").w_full().py(10.0).gap(4.0);
            for (i, line) in s.backup_result.iter().enumerate() {
                lines = lines.child(
                    text(line.text.as_str())
                        .key(format!("bk-im-result-{i}"))
                        .w_full()
                        .wrap()
                        .font(typo::subtitle())
                        .color(if line.failed {
                            fixed::DESTRUCTIVE
                        } else {
                            t.text_secondary
                        }),
                );
            }
            list = list.child(inset_divider(t)).child(lines);
        }
        return list;
    };
    let made = match (&opened.created_at, &opened.app_version) {
        (Some(at), Some(v)) => format!(
            "{} に Friday {v} で作成",
            at.get(..16).unwrap_or(at).replace('T', " ")
        ),
        (Some(at), None) => format!("{} に作成", at.get(..16).unwrap_or(at).replace('T', " ")),
        _ => opened.path.clone(),
    };
    list = list.child(
        entry_row("bk-im-file".to_owned(), &opened.file_name, &made, t)
            .child(settings_button(
                "bk-im-other",
                "別のファイル…",
                t,
                |s: &mut FridayUiState| s.request_backup_open(),
            ))
            .child(settings_button(
                "bk-im-cancel",
                "キャンセル",
                t,
                |s: &mut FridayUiState| s.close_backup(),
            )),
    );
    for (category, count) in &opened.categories {
        let category = *category;
        let subtitle = if category.has_count() {
            format!("{count} 件")
        } else {
            backup_hint(category).to_owned()
        };
        list = list.child(inset_divider(t)).child(
            entry_row(
                format!("bk-im-{}", category.key()),
                category.label(),
                &subtitle,
                t,
            )
            .child(toggle_switch(
                format!("bk-im-{}-switch", category.key()),
                category.label(),
                s.backup_import.contains(&category),
                t,
                move |s: &mut FridayUiState| s.toggle_backup_import(category),
            )),
        );
    }
    if !s.backup_preview.is_empty() {
        let mut preview = col().key("bk-im-preview").w_full().py(10.0).gap(8.0);
        for (i, section) in s.backup_preview.iter().enumerate() {
            let mut block = col()
                .key(format!("bk-im-preview-{i}"))
                .w_full()
                .gap(2.0)
                .child(
                    text(section.title.as_str())
                        .w_full()
                        .wrap()
                        .font(typo::settings_row_title())
                        .color(t.text_primary),
                );
            for item in &section.items {
                block = block.child(
                    text(item.as_str())
                        .w_full()
                        .wrap()
                        .font(typo::subtitle())
                        .color(t.text_secondary),
                );
            }
            preview = preview.child(block);
        }
        list = list.child(inset_divider(t)).child(preview);
    }
    list.child(inset_divider(t)).child(
        entry_row(
            "bk-im-run".to_owned(),
            "選んだものを読み込む",
            "読み込む前の状態は自動で残します（最新の 5 つ）",
            t,
        )
        .child(settings_button_enabled(
            "bk-im-run-button",
            "読み込む",
            !s.backup_import.is_empty(),
            t,
            |s: &mut FridayUiState| {
                s.import_backup();
            },
        )),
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

/// Registered search folders (`index_status().registered_folders`): path, how many levels are
/// indexed and a delete button; while one is being added, its field leads the list.
fn folder_rows(s: &FridayUiState, t: &FridayTheme) -> El {
    let folders = s.backend.index_status().registered_folders;
    let mut list = col().key("fs-folders").w_full();
    if s.folder_input_open {
        list = list
            .child(
                row()
                    .key("fs-folder-add-row")
                    .w_full()
                    .py(12.0)
                    .gap(8.0)
                    .center_y()
                    .child(form_field(
                        "fs-folder-input",
                        "追加するフォルダのパス",
                        "C:\\Users\\…\\Documents",
                        &s.folder_input,
                        t,
                        |s: &mut FridayUiState| &mut s.folder_input,
                        FridayUiState::submit_folder_input,
                    ))
                    .child(pick_button(
                        "fs-folder-pick".to_owned(),
                        PathPick::SearchFolder,
                        t,
                    ))
                    .child(settings_button(
                        "fs-folder-cancel",
                        "キャンセル",
                        t,
                        FridayUiState::toggle_folder_input,
                    ))
                    .child(settings_button_enabled(
                        "fs-folder-submit",
                        "追加",
                        !s.folder_input.text.trim().is_empty(),
                        t,
                        FridayUiState::submit_folder_input,
                    )),
            )
            .child(inset_divider(t));
    }
    if folders.is_empty() {
        return list.child(empty_state(
            "fs-folders-empty",
            glyphs::FOLDER,
            "登録されたフォルダはありません",
            "フォルダを追加すると、中のファイルをファイル検索から探せます。",
            t,
        ));
    }
    for (i, f) in folders.into_iter().enumerate() {
        if i > 0 {
            list = list.child(inset_divider(t));
        }
        let key = format!("fs-folder-{i}");
        let path = f.path.clone();
        list = list.child(
            entry_row(
                key.clone(),
                &f.path,
                &format!("{} 階層下まで検索します", f.max_depth),
                t,
            )
            .child(select(
                s,
                &format!("{key}-depth"),
                SelectId::FolderDepth(f.path.clone()),
                &format!("{} を検索する深さ", f.path),
                t,
            ))
            .child(trash_button(
                format!("{key}-delete"),
                format!("{} を一覧から外す", f.path),
                t,
                move |s: &mut FridayUiState| s.remove_registered_folder(&path),
            )),
        );
    }
    list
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
        Control::Choice(id, options, default) => select(
            s,
            &ckey,
            SelectId::Choice(id, options, default),
            spec.title,
            t,
        ),
        Control::Value(v) => text(v).font(typo::row_subtitle()).color(t.text_secondary),
        // Only the audit's guard still names this kind; no catalog row uses it.
        Control::Button(_) => el(),
        Control::Custom(c) => custom_control(s, &ckey, spec.title, c, t),
    }
}

fn custom_control(s: &FridayUiState, key: &str, title: &str, c: Custom, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let dropdown = |id: SelectId| select(s, key, id, title, t);
    match c {
        Custom::Hotkey(target) => hotkey_recorder(s, key, target, true, t),
        Custom::CycleMode => dropdown(SelectId::CycleMode),
        Custom::EscapeKeyBehavior => dropdown(SelectId::EscapeKey),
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
            let mut r = row()
                .key(key.to_owned())
                .role("radiogroup")
                .label("テーマ")
                .gap(14.0);
            for mode in [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light] {
                r = r.child(theme_card(s, key, mode, t));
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
        Custom::PopToRoot => dropdown(SelectId::PopToRoot),
        Custom::AiModel => dropdown(SelectId::AiModel),
        Custom::IndexStatus => {
            if s.backend.index_status().scanning {
                badge("走査中…", t)
            } else {
                tinted_badge("最新", fixed::SUCCESS)
            }
        }
        Custom::Rescan => settings_button(
            format!("{key}-run"),
            "再走査",
            t,
            |s: &mut FridayUiState| s.rescan_index(),
        ),
        Custom::WindowGap => {
            let disable = !st.window_management_enabled;
            let mut stepper = row()
                .key(key.to_owned())
                .h(28.0)
                .pl(10.0)
                .pr(3.0)
                .gap(2.0)
                .center_y()
                .radius(dim::RADIUS_CONTROL_FIELD)
                .continuous_corners()
                .fill(recessed_fill(t))
                .border(1.0, t.card_stroke)
                .child(
                    text_input(&s.window_gap_input, typo::row_subtitle())
                        .key(format!("{key}-value"))
                        .label("ウィンドウの間隔")
                        .w(30.0)
                        .single_line()
                        .color(t.text_primary)
                        .disabled(disable)
                        .on_edit(|s: &mut FridayUiState| &mut s.window_gap_input)
                        .on_input_change(|s: &mut FridayUiState, _| {
                            if let Ok(value) = s.window_gap_input.text.parse::<i32>()
                                && (0..=32).contains(&value)
                                && value != s.backend.settings().window_gap
                            {
                                s.backend.settings_mut().window_gap = value;
                                s.notify_settings_changed();
                            }
                        })
                        .on_submit(|s: &mut FridayUiState, _| {
                            let st = s.backend.settings_mut();
                            let gap = s
                                .window_gap_input
                                .text
                                .parse::<i32>()
                                .unwrap_or(st.window_gap)
                                .clamp(0, 32);
                            st.window_gap = gap;
                            s.window_gap_input = rune::TextEdit::new(gap.to_string());
                            s.notify_settings_changed();
                        }),
                );
            for (icon, label, suffix, delta, limit) in [
                (glyphs::CHEVRON_DOWN, "間隔を狭くする", "down", -1, 0),
                (glyphs::CHEVRON_UP, "間隔を広くする", "up", 1, 32),
            ] {
                let off = disable || st.window_gap == limit;
                stepper = stepper.child(
                    icon_button(format!("{key}-{suffix}"), icon, label, t)
                        .size(22.0, 22.0)
                        .radius(RECORDER_INNER_RADIUS)
                        .disabled(off)
                        .opacity(if off { 0.35 } else { 1.0 })
                        .on_press(move |s: &mut FridayUiState| {
                            let st = s.backend.settings_mut();
                            st.window_gap = (st.window_gap + delta).clamp(0, 32);
                            s.window_gap_input = rune::TextEdit::new(st.window_gap.to_string());
                            s.notify_settings_changed();
                        }),
                );
            }
            stepper
        }
        Custom::ClipRetention => dropdown(SelectId::ClipRetention),
        Custom::ClipDefaultAction => dropdown(SelectId::ClipDefaultAction),
        Custom::ClipMaxItems => dropdown(SelectId::ClipMaxItems),
        Custom::SearchEngine => dropdown(SelectId::SearchEngine),
        Custom::ClearClipboard => settings_button(
            format!("{key}-run"),
            "クリア…",
            t,
            |_: &mut FridayUiState| {},
        )
        .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
            s.request_clear_clipboard_history();
            tx.focus("dlg-cancel", true);
        }),
        Custom::ResetPalettePositions => settings_button(
            format!("{key}-run"),
            "リセット",
            t,
            |s: &mut FridayUiState| s.reset_palette_positions(),
        ),
        Custom::OpenLog => settings_button(
            format!("{key}-run"),
            "開く",
            t,
            // Not `FridayUiState::open_log_file`: that also hides the palette, which here would
            // close Settings.
            |s: &mut FridayUiState| {
                let r = s.backend.open_log_file();
                s.show_result(r);
            },
        ),
        Custom::OpenDataFolder => settings_button(
            format!("{key}-run"),
            "開く",
            t,
            |s: &mut FridayUiState| s.open_data_folder(),
        ),
        Custom::NotesFolder => {
            let mut buttons = row()
                .gap(8.0)
                .child(
                    settings_button("notes-folder-pick", "選ぶ…", t, |_: &mut FridayUiState| {})
                        .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
                            s.notes_folder_pick_requested = true;
                            tx.request_poll();
                        }),
                )
                .child(settings_button(
                    "notes-folder-open",
                    "開く",
                    t,
                    FridayUiState::open_notes_folder,
                ));
            if !st.notes_folder.is_empty() {
                buttons = buttons.child(
                    settings_button(
                        "notes-folder-reset",
                        "既定に戻す",
                        t,
                        |_: &mut FridayUiState| {},
                    )
                    .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
                        s.notes_folder_pending = Some(String::new());
                        tx.request_poll();
                    }),
                );
            }
            col()
                .gap(8.0)
                .child(
                    text(s.backend.notes_folder_label())
                        .font(typo::subtitle())
                        .color(t.text_secondary)
                        .wrap(),
                )
                .child(buttons)
        }
        Custom::NotesInbox => {
            // The box owns the height / padding / border and centres the single-line field
            // vertically (a bare `text_input` with a fixed height draws its glyphs at the top).
            let field = row()
                .key("notes-inbox-box")
                .w_full()
                .h(28.0)
                .px(8.0)
                .center_y()
                .radius(6.0)
                .fill(recessed_fill(t))
                .border(
                    1.0,
                    if s.notes_inbox_edit.focused {
                        accent_ink(t)
                    } else {
                        t.card_stroke
                    },
                )
                .no_window_drag()
                .child(
                    text_input(&s.notes_inbox_edit, typo::row_title())
                        .key("notes-inbox-input")
                        .label("タスクの追加先")
                        .single_line()
                        .grow(1.0)
                        .min_w(0.0)
                        .color(t.text_primary)
                        .placeholder("タスク", t.text_secondary)
                        .on_edit(|s: &mut FridayUiState| &mut s.notes_inbox_edit)
                        .on_focus_change(|s: &mut FridayUiState, focused, _| {
                            if !focused {
                                s.save_notes_inbox();
                            }
                        })
                        .on_input_key(|s: &mut FridayUiState, event, _| {
                            if event.key == rune::Key::Enter && !s.notes_inbox_edit.is_composing() {
                                s.save_notes_inbox();
                                true
                            } else {
                                false
                            }
                        }),
                );
            let mut inbox = col().w(188.0).gap(4.0).child(field);
            if let Err(error) = friday_core::notes::validate_title(&s.notes_inbox_edit.text) {
                inbox = inbox.child(
                    text(error)
                        .font(typo::subtitle())
                        .color(crate::tokens::fixed::DESTRUCTIVE)
                        .wrap(),
                );
            }
            inbox
        }
        Custom::AutoUpdate => {
            let enabled = s.backend.update_status().enabled;
            let switch = toggle_switch(
                key.to_owned(),
                "更新を自動で確認する",
                st.update_check_automatically,
                t,
                |s: &mut FridayUiState| s.toggle_auto_update_check(),
            );
            if enabled {
                switch
            } else {
                // C# `UpdateToggle.IsEnabled = enabled`: shown, dimmed, not operable.
                switch.disabled(true).opacity(0.5)
            }
        }
        Custom::UpdateCheck => {
            let st = s.backend.update_status();
            // C# `RefreshUpdateStatus`: the label follows the staged version, and the button
            // only works while updating is possible and nothing is in progress.
            let label = if st.ready_version.is_some() {
                "再起動して更新"
            } else {
                "更新を確認"
            };
            if st.enabled && !st.busy {
                settings_button(format!("{key}-run"), label, t, |_: &mut FridayUiState| {})
                    .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
                        if s.press_update_button() {
                            // The staged version is launching: quit through the normal path
                            // (`on_quit` keeps an open note), like the tray 「終了」.
                            tx.quit();
                        }
                    })
            } else {
                settings_button_disabled(format!("{key}-run"), label, t)
            }
        }
        Custom::Changelog => {
            settings_button(format!("{key}-run"), "開く", t, |_: &mut FridayUiState| {}).on_press(
                |s: &mut FridayUiState, tx: &mut Tx| {
                    // The release page of the newest known version (the Rust backend has no bundled
                    // CHANGELOG.md; C# rendered that into a local HTML page).
                    let opened = s
                        .backend
                        .update_status()
                        .release_url
                        .is_some_and(|url| tx.open_url(&url).is_ok());
                    if !opened {
                        s.set_hud("変更履歴を開けません", true);
                    }
                },
            )
        }
        // Rendered as whole rows by `setting_row`.
        Custom::Folders
        | Custom::AddFolder
        | Custom::QuicklinkList
        | Custom::AddQuicklink
        | Custom::CommandList
        | Custom::AddCommand
        | Custom::SnippetList
        | Custom::AddSnippet
        | Custom::ExportBackup
        | Custom::ImportBackup
        | Custom::ClipExclusions
        | Custom::FallbackList
        | Custom::AppList
        | Custom::SharedFiles
        | Custom::SharedStatus
        | Custom::Uninstall => el(),
        Custom::ReloadApps => settings_button(
            format!("{key}-run"),
            "再読み込み",
            t,
            |s: &mut FridayUiState| s.reload_apps(),
        ),
        Custom::Browser => dropdown(SelectId::Browser),
    }
}

/// Update status under 「バージョン x.y.z」: the brand loader (three blocks stepping, C#
/// `FridayMotion Motion="loader"`, 8pt high) leads the line while a check or download runs.
fn update_status_line(busy: bool, status: &str, t: &FridayTheme) -> El {
    let mut line = row().key("update-status").w_full().gap(6.0).center_y();
    if busy {
        let mut loader = row()
            .key("update-busy")
            .role("progressbar")
            .label("更新を確認しています")
            .h(8.0)
            .gap(2.0)
            .center_y();
        for i in 0..3 {
            loader = loader.child(
                el().key(format!("update-busy-{i}"))
                    .size(5.0, 5.0)
                    .radius(1.0)
                    .fill(t.text_secondary)
                    .looping(LoopSpec::opacity(0.96, f64::from(i) * 0.32, 0.32, 1.0)),
            );
        }
        line = line.child(loader);
    }
    if !status.is_empty() {
        line = line.child(
            text(status)
                .shrink()
                .min_w(0.0)
                .wrap()
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    line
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

/// Modifier keycaps held right now (recorder live preview), in Windows order.
fn held_modifier_names(m: rune::Mods) -> Vec<&'static str> {
    let mut out = Vec::new();
    if m.ctrl || m.cmd {
        out.push("Ctrl");
    }
    if m.alt {
        out.push("Alt");
    }
    if m.shift {
        out.push("Shift");
    }
    if m.logo {
        out.push("Win");
    }
    out
}

/// Crisp vector checkmark (never a blurry font glyph) for selection badges.
pub(super) fn check_mark(px: f32, color: Color) -> El {
    let path = Path::new()
        .move_to([3.0, 6.8])
        .line_to([5.6, 9.2])
        .line_to([10.2, 4.0]);
    let shape = Shape::new()
        .view_box(13.0, 13.0)
        .stroke_path(&path, 1.7, LineCap::Round, color);
    canvas(shape).size(px, px)
}

/// Crisp vector ↺ (counter-clockwise arrow) for 「既定に戻す」.
fn reset_arrow(color: Color) -> El {
    let shape = Shape::new()
        .view_box(12.0, 12.0)
        .stroke_svg("M3.2 4.2 A4 4 0 1 1 2.2 7.2", 1.3, LineCap::Round, color)
        .stroke_svg("M3.4 1.6 L3.2 4.2 L5.8 4.4", 1.3, LineCap::Round, color);
    canvas(shape).size(12.0, 12.0)
}

/// Round selection badge (accent disc + checkmark) pinned to a card's top-right corner.
fn check_badge(t: &FridayTheme) -> El {
    el().pin(None, Some(6.0), Some(6.0), None)
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(accent_ink(t))
        .border(1.0, Color::WHITE.alpha(if t.dark { 0.20 } else { 0.70 }))
        .shadow(1.0, 3.0, Color::BLACK.alpha(0.25))
        .center()
        .child(check_mark(13.0, on_accent_ink(t)))
}

/// Shell of the Shortcut Recorder: a 28 px field like the other controls, with a 3 px inset, so the
/// 22 px field inside is 4 round within the 7 round shell (outer = inner + inset).
const RECORDER_HEIGHT: f32 = 28.0;
const RECORDER_INSET: f32 = 3.0;
const RECORDER_INNER_RADIUS: f32 = dim::RADIUS_CONTROL_FIELD - RECORDER_INSET;
/// Inline action buttons (✕ unbind / cancel, ↺ default) fill the shell's inner height.
const RECORDER_ACTION: f32 = RECORDER_HEIGHT - 2.0 * RECORDER_INSET;

/// The red dot announces "listening" with one pop and two slow breaths, then rests solid. The
/// sequence is finite on purpose: a visible window at rest must request no frames
/// (`idle_tests`), and the cue only matters when recording starts.
const RECORDING_DOT_BEATS: &[Beat] = &[
    Beat::new(0.0),
    Beat::new(0.18).scale(1.45).easing(Easing::EASE_OUT),
    Beat::new(0.4).easing(Easing::EASE_IN_OUT),
    Beat::new(0.9).opacity(0.35).easing(Easing::EASE_IN_OUT),
    Beat::new(1.4).easing(Easing::EASE_IN_OUT),
];

/// Borderless icon button inside the recorder. It rests at 78 % (>= 3:1 contrast
/// in both Light and Dark) and brightens to 100 % with the recorder's hover or keyboard focus.
fn recorder_icon_button(
    key: String,
    return_focus_to: String,
    icon: El,
    label: String,
    enabled: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let mut b = el()
        .key(key)
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(enabled)
        .disabled(!enabled)
        .size(RECORDER_ACTION, RECORDER_ACTION)
        .radius(RECORDER_INNER_RADIUS)
        .continuous_corners()
        .center()
        .child(icon);
    if enabled {
        b = b
            .hover(t.row_hover)
            .press_scale(0.9)
            .group_opacity(0.78, 1.0)
            .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                action(s);
                tx.focus(return_focus_to.clone(), true);
            });
    } else {
        b = b.opacity(0.45);
    }
    b
}

/// Shortcut Recorder (`Ui/ShortcutRecorder`), modelled on macOS System Settings: one compact
/// field that is the whole control.
///
/// - Set: the chord as keycaps; ↺ (only when it differs from Friday's default) and ✕ sit inside
///   the field and brighten on hover or keyboard focus.
/// - Unset: a quiet 「クリックして記録」 placeholder.
/// - Recording: the field takes an accent ring, a pulsing red dot and the modifiers held so far
///   (「キーを押してください」 until one is down); an inline ✕ cancels (Esc and a press elsewhere
///   do too). Nothing opens underneath, so the row keeps its height.
pub(super) fn hotkey_recorder(
    s: &FridayUiState,
    key: &str,
    target: HotkeyTarget,
    enabled: bool,
    t: &FridayTheme,
) -> El {
    let hk = target.get(s.backend.settings()).to_owned();
    let recording = enabled && s.recording_hotkey && s.hotkey_target == target;
    let default = target.default_chord();
    let mut keys = row().gap(3.0).center_y();
    if recording {
        let held = held_modifier_names(s.hotkey_held_mods);
        keys = keys.child(
            el().key(format!("{key}-rec-dot"))
                .size(7.0, 7.0)
                .radius(3.5)
                .fill(fixed::DESTRUCTIVE)
                .mr(3.0)
                .sequence(Sequence::new(RECORDING_DOT_BEATS)),
        );
        if held.is_empty() {
            keys = keys.child(
                text("キーを押してください")
                    .font(TextStyle::new(12.0, 600.0).lh(16.0))
                    .color(t.text_primary),
            );
        } else {
            for m in held {
                keys = keys.child(keycap(m, KeycapKind::Standard, t));
            }
            keys = keys.child(
                text("+ …")
                    .font(TextStyle::new(12.0, 600.0).lh(16.0))
                    .color(t.text_secondary),
            );
        }
    } else if hk.is_empty() {
        keys = keys.child(
            text("クリックして記録")
                .font(typo::subtitle())
                .color(t.text_tertiary),
        );
    } else {
        for part in hk.split('+') {
            keys = keys.child(keycap(part, KeycapKind::Standard, t));
        }
    }
    let inner_height = RECORDER_HEIGHT - 2.0 * RECORDER_INSET;
    let mut field = row()
        .key(key.to_owned())
        .role("button")
        .label(match (recording, hk.is_empty()) {
            (true, _) => format!("{}のショートカットを記録中", target.label()),
            (false, true) => format!("{}のショートカット: 未設定", target.label()),
            (false, false) => format!("{}のショートカット: {hk}", target.label()),
        })
        .help(if recording {
            "Ctrl・Alt・Win のいずれかを含む組み合わせを押すと保存されます（Esc で取り消し）"
        } else {
            "クリックしてショートカットを記録"
        })
        .checked(recording)
        .focusable(enabled)
        .disabled(!enabled)
        .min_w(124.0)
        .h(inner_height)
        .px(8.0)
        .radius(RECORDER_INNER_RADIUS)
        .continuous_corners()
        .center()
        .child(keys);
    if enabled {
        field = field
            .hover(t.row_hover)
            .press_scale(0.98)
            .on_press(move |s: &mut FridayUiState| s.toggle_hotkey_recording(target));
    }
    let mut wrap = row()
        .key(format!("{key}-recorder"))
        .disabled(!enabled)
        .h(RECORDER_HEIGHT)
        .px(RECORDER_INSET)
        .gap(2.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL_FIELD)
        .continuous_corners()
        .fill(if recording {
            t.selection
        } else {
            recessed_fill(t)
        })
        .border(
            if recording { 1.5 } else { 1.0 },
            if recording {
                accent_ink(t)
            } else {
                t.card_stroke
            },
        )
        .child(field);
    if enabled {
        wrap = wrap
            .hover_border(if recording { accent_ink(t) } else { t.outline })
            .hover_group();
    }
    if recording {
        wrap = wrap.child(recorder_icon_button(
            "hotkey-cancel".to_owned(),
            key.to_owned(),
            glyph(glyphs::DISMISS, 12.0, t.text_secondary),
            "キャンセル (Esc)".to_owned(),
            true,
            t,
            |s: &mut FridayUiState| s.cancel_hotkey_recording(),
        ));
        return wrap;
    }
    if !default.is_empty() && normalize_hotkey(&hk) != normalize_hotkey(&default) {
        wrap = wrap.child(recorder_icon_button(
            format!("{key}-reset"),
            key.to_owned(),
            reset_arrow(t.text_secondary),
            format!("既定（{default}）に戻す"),
            enabled,
            t,
            move |s: &mut FridayUiState| {
                s.reset_hotkey(target);
            },
        ));
    }
    if !hk.is_empty() {
        wrap = wrap.child(recorder_icon_button(
            format!("{key}-clear"),
            key.to_owned(),
            glyph(glyphs::DISMISS, 12.0, t.text_secondary),
            format!("{}のショートカットを解除", target.label()),
            enabled,
            t,
            move |s: &mut FridayUiState| s.clear_hotkey(target),
        ));
    }
    wrap
}

/// Desktop behind the miniature windows of the 「ウィンドウモード」 and 「テーマ」 cards.
fn thumb_wall(dark: bool) -> Color {
    hex(if dark { 0x343842 } else { 0xDDE2EA })
}

/// WindowModePicker thumbnail (148×88): a plain desktop with a mini palette on it, concentric
/// 10/13px frame and a 2px ring around the chosen one.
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
        .fill(thumb_wall(t.dark))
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
                accent_ink(t)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover_border(if selected { accent_ink(t) } else { t.outline })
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

/// Mini Friday window drawn in `th`'s colours: a search row, a hairline and three result rows
/// (the first selected), used by the theme cards.
fn mini_window(th: &FridayTheme, w: f32, h: f32) -> El {
    let ink = th.text_primary.alpha(0.78);
    let faint = th.text_secondary.alpha(0.40);
    let bar = |w: f32, c: Color| el().w(w).h(3.0).radius(1.5).fill(c);
    let mut body = col().w_full().px(3.0).py(3.0).gap(1.0);
    for (i, bw) in [0.56_f32, 0.42, 0.50].into_iter().enumerate() {
        body = body.child(
            row()
                .w_full()
                .h(9.0)
                .px(3.0)
                .gap(4.0)
                .center_y()
                .radius(2.5)
                .fill(if i == 0 {
                    th.selection
                } else {
                    Color::TRANSPARENT
                })
                .child(el().size(5.0, 5.0).radius(1.5).fill(th.neutral_accent))
                .child(bar(w * bw, if i == 0 { ink } else { faint })),
        );
    }
    col()
        .w(w)
        .h(h)
        .radius(6.0)
        .continuous_corners()
        .clip_rounded(6.0)
        .fill(th.surface_solid)
        .border(1.0, th.panel_border)
        .shadow(
            3.0,
            10.0,
            Color::BLACK.alpha(if th.dark { 0.45 } else { 0.18 }),
        )
        .child(
            row()
                .w_full()
                .h(14.0)
                .px(6.0)
                .gap(4.0)
                .center_y()
                .child(el().size(5.0, 5.0).radius(2.5).border(1.0, ink))
                .child(bar(w * 0.42, ink)),
        )
        .child(el().w_full().h(1.0).fill(th.separator))
        .child(body)
}

/// Theme Mode preview card (システム / ダーク / ライト): a wallpaper with a mini window in that
/// appearance (システム splits dark | light), a 2px neutral selection ring and a check badge.
fn theme_card(s: &FridayUiState, key: &str, mode: ThemeMode, t: &FridayTheme) -> El {
    const W: f32 = 132.0;
    const H: f32 = 82.0;
    let st = s.backend.settings();
    let selected = st.theme == mode;
    let dark_th = FridayTheme::resolve(true, st.dark_palette, st.light_palette);
    let light_th = FridayTheme::resolve(false, st.dark_palette, st.light_palette);
    let half = |dark: bool, th: &FridayTheme, w: f32| {
        col()
            .w(w)
            .h_full()
            .fill(thumb_wall(dark))
            .items_center()
            .pt(14.0)
            .child(mini_window(th, w - 22.0, 56.0))
    };
    let scene = match mode {
        ThemeMode::Dark => row().w_full().h_full().child(half(true, &dark_th, W)),
        ThemeMode::Light => row().w_full().h_full().child(half(false, &light_th, W)),
        ThemeMode::System => row()
            .w_full()
            .h_full()
            .child(half(true, &dark_th, W / 2.0))
            .child(half(false, &light_th, W / 2.0)),
    };
    let mut thumb = el()
        .size(W, H)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .border(1.0, t.outline)
        .child(scene);
    if mode == ThemeMode::System {
        // Crisp divider between the dark and light halves.
        thumb = thumb.child(
            el().pin(Some(W / 2.0 - 0.5), Some(0.0), None, Some(0.0))
                .w(1.0)
                .fill(Color::WHITE.alpha(0.55)),
        );
    }
    if selected {
        thumb = thumb.child(check_badge(t));
    } else {
        thumb = thumb.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(t.surface_solid.alpha(0.22)),
        );
    }
    let ring = el()
        .padding(3.0)
        .radius(13.0)
        .continuous_corners()
        .border(
            2.0,
            if selected {
                accent_ink(t)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover_border(if selected { accent_ink(t) } else { t.outline })
        .child(thumb);
    col()
        .key(format!("{key}-{mode:?}"))
        .role("radio")
        .label(mode.label())
        .checked(selected)
        .focusable(true)
        .gap(7.0)
        .items_center()
        .press_scale(0.98)
        .on_press(move |s: &mut FridayUiState| {
            s.backend.settings_mut().theme = mode;
            s.notify_settings_changed();
        })
        .child(ring)
        .child(segment_label(mode.label(), selected, t))
}

/// One palette card: a miniature of the palette (surface, raised card with text bars, the
/// selection tint and its accent dot) over its name; the chosen card carries the ring + badge.
fn palette_card(
    id: String,
    label: &'static str,
    th: &FridayTheme,
    selected: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    const W: f32 = 88.0;
    const H: f32 = 56.0;
    let bar = |w: f32, c: Color| el().w(w).h(4.0).radius(2.0).fill(c);
    let mut preview = el()
        .size(W, H)
        .radius(9.0)
        .continuous_corners()
        .clip_rounded(9.0)
        .fill(th.surface_solid)
        .border(1.0, t.outline)
        .child(
            col()
                .pin(Some(7.0), Some(7.0), Some(7.0), None)
                .padding(6.0)
                .gap(4.0)
                .radius(5.0)
                .fill(th.card_fill)
                .border(1.0, th.card_stroke)
                .child(bar(40.0, th.text_primary.alpha(0.85)))
                .child(bar(26.0, th.text_secondary.alpha(0.55))),
        )
        .child(
            el().pin(Some(7.0), None, None, Some(8.0))
                .size(30.0, 8.0)
                .radius(3.0)
                .fill(th.selection),
        )
        .child(
            el().pin(None, None, Some(8.0), Some(8.0))
                .size(8.0, 8.0)
                .radius(4.0)
                .fill(th.neutral_accent),
        );
    if selected {
        preview = preview.child(
            el().pin(None, Some(4.0), Some(4.0), None)
                .size(14.0, 14.0)
                .radius(7.0)
                .fill(accent_ink(t))
                .center()
                .child(check_mark(10.0, on_accent_ink(t))),
        );
    }
    col()
        .key(id)
        .role("radio")
        .label(label)
        .checked(selected)
        .focusable(true)
        .w(W + 6.0)
        .gap(6.0)
        .items_center()
        .press_scale(0.97)
        .on_press(action)
        .child(
            el().padding(1.0)
                .radius(11.0)
                .continuous_corners()
                .border(
                    2.0,
                    if selected {
                        accent_ink(t)
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover_border(if selected { accent_ink(t) } else { t.outline })
                .child(preview),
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
}

/// Palette picker: a ダーク row and a ライト row of visual cards. The row the window is drawn
/// with right now carries 「適用中」, so it is always clear which choice is
/// visible; picking a palette of the other appearance still saves it and says when it applies.
fn palette_picker(s: &FridayUiState, key: &str, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let group = |dark: bool, cards: El| {
        let applied = t.dark == dark;
        let name = if dark { "ダーク" } else { "ライト" };
        let mut head = row()
            .gap(8.0)
            .center_y()
            .child(text(name).font(typo::subtitle()).color(if applied {
                t.text_primary
            } else {
                t.text_secondary
            }));
        if applied {
            head = head.child(badge("適用中", t).key(format!(
                "{key}-{}-applied",
                if dark { "dark" } else { "light" }
            )));
        } else {
            head = head.child(
                text(if dark {
                    "ダークテーマのときに使われます"
                } else {
                    "ライトテーマのときに使われます"
                })
                .font(typo::preview_info())
                .color(t.text_tertiary),
            );
        }
        col()
            .key(format!(
                "{key}-{}-group",
                if dark { "dark" } else { "light" }
            ))
            .w_full()
            .gap(10.0)
            .child(head)
            .child(cards)
    };
    let mut dark_row = row().gap(8.0);
    for p in DarkPalette::ALL {
        let th = FridayTheme::resolve(true, p, st.light_palette);
        let applied = t.dark;
        dark_row = dark_row.child(palette_card(
            format!("{key}-dark-{}", p.id()),
            p.label(),
            &th,
            st.dark_palette == p,
            t,
            move |s: &mut FridayUiState| {
                s.backend.settings_mut().dark_palette = p;
                if s.notify_settings_changed() && !applied {
                    s.set_hud(
                        format!("「{}」はダークテーマのときに使われます", p.label()),
                        false,
                    );
                }
            },
        ));
    }
    let mut light_row = row().gap(8.0);
    for p in LightPalette::ALL {
        let th = FridayTheme::resolve(false, st.dark_palette, p);
        let applied = !t.dark;
        light_row = light_row.child(palette_card(
            format!("{key}-light-{}", p.id()),
            p.label(),
            &th,
            st.light_palette == p,
            t,
            move |s: &mut FridayUiState| {
                s.backend.settings_mut().light_palette = p;
                if s.notify_settings_changed() && !applied {
                    s.set_hud(
                        format!("「{}」はライトテーマのときに使われます", p.label()),
                        false,
                    );
                }
            },
        ));
    }
    // Only the palettes the chosen theme can ever draw with are offered: 「ダーク」 hides the light
    // set, 「ライト」 hides the dark set, 「システム」 shows both (it switches between them).
    let mut picker = col().key(key.to_owned()).w_full().gap(20.0);
    if st.theme != ThemeMode::Light {
        picker = picker.child(group(true, dark_row));
    }
    if st.theme != ThemeMode::Dark {
        picker = picker.child(group(false, light_row));
    }
    picker
}

/// Track width of the Acrylic sliders and the hit area around their 6px rail.
const SLIDER_TRACK: f32 = 148.0;
const SLIDER_HIT: f32 = 24.0;

/// Value at pointer x on a slider track of width `w` for `p`'s range.
pub fn slider_value_at(p: AcrylicParam, x: f32, w: f32) -> f32 {
    let (lo, hi) = p.range();
    lo + (x / w.max(1.0)).clamp(0.0, 1.0) * (hi - lo)
}

/// アクリルの濃さ (20…90 %) / 輝度バランス (40…100 %): `−` [draggable slider] `+` and the
/// value. Pressing or dragging anywhere on the generous 24px hit area sets the value (whole
/// percent) live; releasing saves it once. `−` / `+` still step by 5. Dimmed while the opaque
/// surface is selected (the values only affect Acrylic).
fn acrylic_stepper(s: &FridayUiState, key: &str, p: AcrylicParam, t: &FridayTheme) -> El {
    let st = s.backend.settings();
    let v = s.acrylic_value(p);
    let (lo, hi) = p.range();
    let active = st.surface_material == SurfaceMaterial::Acrylic;
    let dragging = s.acrylic_dragging == Some(p);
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
            .press_scale(0.94)
            .center()
            .on_press(move |s: &mut FridayUiState| s.step_acrylic(p, delta))
            .child(
                text(g)
                    .font(TextStyle::new(14.0, 500.0).lh(16.0))
                    .color(t.text_primary),
            )
    };
    let frac = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let tip = (SLIDER_TRACK * frac).round();
    let knob = if dragging { 16.0 } else { 14.0 };
    let rail_y = (SLIDER_HIT - 6.0) / 2.0;
    let track = el()
        .key(format!("{key}-track"))
        .w(SLIDER_TRACK)
        .h(SLIDER_HIT)
        .cursor(Cursor::Pointer)
        .hover_group()
        .on_drag(move |s: &mut FridayUiState, d: &mut Drag, _tx: &mut Tx| {
            let value = slider_value_at(p, d.x, d.w);
            match d.phase {
                Phase::Down => {
                    d.data = s.acrylic_value(p);
                    s.acrylic_dragging = Some(p);
                    s.set_acrylic(p, value, false);
                }
                Phase::Move => s.set_acrylic(p, value, false),
                Phase::Up => {
                    s.acrylic_dragging = None;
                    if d.cancelled() {
                        s.set_acrylic(p, d.data, false);
                    } else {
                        s.set_acrylic(p, value, true);
                    }
                }
            }
        })
        .child(
            el().pin(Some(0.0), Some(rail_y), Some(0.0), None)
                .h(6.0)
                .radius(3.0)
                .fill(recessed_fill(t))
                .border(0.5, t.card_stroke)
                .child(
                    el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                        .w(tip)
                        .radius(3.0)
                        .fill(accent_ink(t)),
                ),
        )
        // Hover / drag halo behind the thumb.
        .child(
            el().pin(Some(tip - 12.0), Some(SLIDER_HIT / 2.0 - 12.0), None, None)
                .size(24.0, 24.0)
                .radius(12.0)
                .fill(accent_ink(t).alpha(0.18))
                .group_opacity(if dragging { 1.0 } else { 0.0 }, 1.0),
        )
        .child(
            el().key(format!("{key}-thumb"))
                .pin(
                    Some(tip - knob / 2.0),
                    Some(SLIDER_HIT / 2.0 - knob / 2.0),
                    None,
                    None,
                )
                .size(knob, knob)
                .radius(knob / 2.0)
                .fill(Color::WHITE)
                .border(
                    if dragging { 1.5 } else { 0.5 },
                    if dragging {
                        accent_ink(t)
                    } else {
                        Color::BLACK.alpha(0.14)
                    },
                )
                .shadow(1.0, 3.0, Color::BLACK.alpha(0.30)),
        );
    row()
        .key(key.to_owned())
        .role("slider")
        .label(format!("{v:.0}%"))
        .gap(10.0)
        .center_y()
        .opacity(if active { 1.0 } else { 0.5 })
        .child(step_btn("minus", "−", -5.0))
        .child(track)
        .child(step_btn("plus", "+", 5.0))
        .child(
            row().w(40.0).justify_end().child(
                text(format!("{v:.0}%"))
                    .font(if dragging {
                        TextStyle::new(13.0, 600.0).lh(17.0)
                    } else {
                        typo::row_subtitle()
                    })
                    .color(if dragging {
                        t.text_primary
                    } else {
                        t.text_secondary
                    }),
            ),
        )
}
