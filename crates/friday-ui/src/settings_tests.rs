//! Settings as a person uses it: real pointer presses and keys through the element tree (so an
//! open dropdown or dialog hears them first), on the in-memory backend.

use friday_core::models::FridayWindowKind;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::state::{PathPick, SettingsCategory, SettingsFormKind};
use crate::tokens::dim;
use crate::{FridayUiState, root_view};

struct Ui {
    rt: Runtime<FridayUiState>,
}

impl Ui {
    fn open(cat: SettingsCategory) -> Self {
        crate::rune_compat::ensure_runtime_hooks();
        let mut rt = Runtime::new(
            FridayUiState::new(),
            root_view,
            (dim::SETTINGS_WIDTH, dim::SETTINGS_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.update(|s, _| {
            s.open_window(FridayWindowKind::Settings);
            s.navigate_settings(cat);
        });
        let mut ui = Self { rt };
        ui.settle();
        ui
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.rt.frame(1.0 / 60.0);
        }
    }

    fn run(&mut self, f: impl FnOnce(&mut FridayUiState)) {
        self.rt.update(|s, _| f(s));
        self.settle();
    }

    fn state(&self) -> &FridayUiState {
        &self.rt.state
    }

    fn press(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.settle();
    }

    fn key(&mut self, key: Key) {
        self.press(key, Mods::default());
    }

    fn has(&self, key: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn shows(&self, needle: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(needle)))
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        self.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    }

    fn press_at(&mut self, x: f32, y: f32) {
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.settle();
    }

    fn click(&mut self, key: &str) {
        let target = key.to_owned();
        self.rt.update(|_, tx| tx.scroll_into_view(target));
        self.settle();
        let r = self.rect(key);
        self.press_at(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    }
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: true,
        ..Mods::default()
    }
}

#[test]
fn a_quicklink_is_edited_in_place() {
    let mut ui = Ui::open(SettingsCategory::Quicklinks);
    let before = ui.state().backend.quicklinks();
    ui.click("ql-1-edit");
    assert!(ui.has("settings-form-Quicklink") && ui.has("ql-0") && !ui.has("ql-1"));
    assert_eq!(ui.state().settings_form_fields[0].text, before[1].name);
    assert_eq!(ui.state().settings_form_fields[1].text, before[1].link);
    ui.run(|s| s.settings_form_fields[0].replace_text("新しい名前"));
    ui.click("settings-form-submit");
    let after = ui.state().backend.quicklinks();
    assert_eq!(after.len(), before.len(), "saved over, not added");
    assert_eq!(after[1].name, "新しい名前");
    assert_eq!(
        (&after[1].id, &after[1].link),
        (&before[1].id, &before[1].link)
    );
    assert!(!ui.has("settings-form-Quicklink") && ui.shows("新しい名前"));

    // Esc drops the draft and leaves Settings open.
    ui.click("ql-0-edit");
    ui.run(|s| s.settings_form_fields[0].replace_text("捨てる"));
    ui.key(Key::Escape);
    assert!(!ui.has("settings-form-Quicklink") && ui.has("settings-root"));
    assert_eq!(ui.state().backend.quicklinks(), after);
}

#[test]
fn a_command_keeps_its_folder_and_can_be_switched_off() {
    let mut ui = Ui::open(SettingsCategory::Commands);
    ui.click("cmd-0-edit");
    ui.click("settings-form-pick-3");
    assert_eq!(
        ui.state().path_pick_requested,
        Some(PathPick::CommandFolder)
    );
    ui.run(|s| s.apply_picked_path(PathPick::CommandFolder, "C:\\Projects"));
    ui.click("settings-form-submit");
    let saved = ui.state().backend.custom_commands();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].working_directory, "C:\\Projects");
    ui.click("cmd-0-switch");
    assert!(!ui.state().backend.custom_commands()[0].enabled);
}

#[test]
fn a_switched_off_snippet_is_edited_with_its_line_breaks() {
    let mut ui = Ui::open(SettingsCategory::Snippets);
    let count = ui.state().settings_snippets().len();
    ui.click("snip-0-switch");
    assert!(!ui.state().settings_snippets()[0].enabled);
    ui.click("snip-0-edit");
    assert!(ui.has("settings-form-Snippet"));
    ui.run(|s| s.settings_form_fields[2].replace_text("一行目"));
    ui.click("settings-form-field-2");
    ui.key(Key::End);
    ui.key(Key::Enter);
    ui.click("snippet-token-0");
    assert_eq!(ui.state().settings_form_fields[2].text, "一行目\n{date}");
    ui.press(Key::Enter, ctrl());
    let snippets = ui.state().settings_snippets();
    assert_eq!(snippets.len(), count);
    assert_eq!(snippets[0].template, "一行目\n{date}");
    assert!(!snippets[0].enabled, "editing does not switch it on");
}

#[test]
fn adding_needs_every_required_field() {
    let mut ui = Ui::open(SettingsCategory::Quicklinks);
    let count = ui.state().backend.quicklinks().len();
    ui.click("setting-Quicklinks-1");
    assert!(ui.has("settings-form-Quicklink"));
    ui.click("settings-form-submit");
    assert!(ui.has("settings-form-Quicklink"), "disabled while empty");
    ui.run(|s| {
        s.settings_form_fields[0].replace_text("Wiki");
        s.settings_form_fields[1].replace_text("https://wiki.example.com");
    });
    ui.click("settings-form-submit");
    assert_eq!(ui.state().backend.quicklinks().len(), count + 1);
    // Editing one while the add form is open switches to it, and back.
    ui.click("setting-Quicklinks-1");
    ui.click("ql-0-edit");
    assert!(ui.state().settings_form_edit.is_some());
    ui.click("setting-Quicklinks-1");
    assert!(ui.state().settings_form_edit.is_none());
    assert_eq!(ui.state().settings_form, Some(SettingsFormKind::Quicklink));
    assert!(ui.state().settings_form_fields[0].text.is_empty());
}

#[test]
fn deleting_asks_and_the_safe_answer_has_the_focus() {
    let mut ui = Ui::open(SettingsCategory::Quicklinks);
    let count = ui.state().backend.quicklinks().len();
    ui.click("ql-0-delete");
    assert!(ui.has("confirm-dialog"));
    ui.key(Key::Enter);
    assert!(!ui.has("confirm-dialog"));
    assert_eq!(ui.state().backend.quicklinks().len(), count);
    ui.click("ql-0-delete");
    ui.key(Key::Escape);
    assert!(!ui.has("confirm-dialog") && ui.has("settings-root"));
    assert_eq!(ui.state().backend.quicklinks().len(), count);
    ui.click("ql-0-delete");
    ui.click("dlg-confirm");
    assert_eq!(ui.state().backend.quicklinks().len(), count - 1);
}

const RETENTION: &str = "setting-Clipboard-3-control";

#[test]
fn a_dropdown_opens_picks_and_closes() {
    let mut ui = Ui::open(SettingsCategory::Clipboard);
    let days = |ui: &Ui| ui.state().backend.settings().clipboard_retention_days;
    assert_eq!(days(&ui), 7);
    ui.click(RETENTION);
    assert!(ui.has("settings-select"));
    assert_eq!(days(&ui), 7, "opening changes nothing");
    ui.click(&format!("{RETENTION}-3"));
    assert_eq!(days(&ui), 90);
    assert!(!ui.has("settings-select"));

    // Pressing it again, pressing elsewhere and Esc all close it without a change.
    ui.click(RETENTION);
    let r = ui.rect(RETENTION);
    ui.press_at(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    assert!(!ui.has("settings-select"));
    ui.click(RETENTION);
    ui.press_at(300.0, 690.0);
    assert!(!ui.has("settings-select"));
    ui.click(RETENTION);
    ui.key(Key::Escape);
    assert!(!ui.has("settings-select") && ui.has("settings-root"));
    assert_eq!(days(&ui), 90);
}

#[test]
fn a_dropdown_follows_the_keyboard() {
    let mut ui = Ui::open(SettingsCategory::Clipboard);
    let days = |ui: &Ui| ui.state().backend.settings().clipboard_retention_days;
    ui.click(RETENTION);
    ui.key(Key::Down);
    ui.key(Key::Enter);
    assert_eq!(days(&ui), 30);
    assert!(!ui.has("settings-select"), "Enter does not press it again");
    ui.click(RETENTION);
    ui.key(Key::End);
    ui.key(Key::Text(" ".into()));
    assert_eq!(days(&ui), 0);
    ui.click(RETENTION);
    ui.key(Key::Text("9".into()));
    ui.key(Key::Enter);
    assert_eq!(days(&ui), 90);
    ui.click(RETENTION);
    ui.key(Key::Home);
    ui.key(Key::Up);
    ui.key(Key::Enter);
    assert_eq!(days(&ui), 0, "wraps from the first entry to the last");
}

#[test]
fn an_open_dropdown_stays_inside_the_window() {
    for cat in SettingsCategory::ALL {
        let mut ui = Ui::open(cat);
        ui.run(|s| s.backend.settings_mut().window_management_enabled = true);
        let triggers: Vec<String> = ui
            .rt
            .elements()
            .iter()
            .filter(|e| e.role == "combobox")
            .filter_map(|e| e.key.as_deref().map(str::to_owned))
            .collect();
        for trigger in triggers {
            ui.click(&trigger);
            let list = ui.rect("settings-select");
            assert!(
                list[0] >= 0.0
                    && list[1] >= 0.0
                    && list[0] + list[2] <= dim::SETTINGS_WIDTH
                    && list[1] + list[3] <= dim::SETTINGS_HEIGHT,
                "{trigger}: {list:?}"
            );
            ui.key(Key::Escape);
        }
    }
}

#[test]
fn a_custom_search_engine_gets_its_url() {
    let mut ui = Ui::open(SettingsCategory::Fallbacks);
    let engine = "setting-Fallbacks-1-control";
    assert!(!ui.has("search-url-input"));
    ui.click(engine);
    ui.click(&format!("{engine}-4"));
    assert_eq!(ui.state().backend.settings().web_search_engine, "Custom");
    assert!(ui.has("search-url-input"));
    for bad in ["ftp://example.com/{query}", "https://example.com/"] {
        ui.run(|s| s.search_url_input.replace_text(bad));
        ui.click("search-url-save");
        assert!(ui.state().hud.as_ref().is_some_and(|h| h.is_error), "{bad}");
    }
    let url = "https://example.com/?q={query}";
    ui.run(|s| s.search_url_input.replace_text(url));
    ui.click("search-url-save");
    assert_eq!(ui.state().backend.settings().web_search_custom_url, url);
}

#[test]
fn clearing_the_clipboard_history_asks_first() {
    let mut ui = Ui::open(SettingsCategory::Clipboard);
    ui.click("setting-Clipboard-5-control-run");
    assert!(ui.has("confirm-dialog"));
    ui.click("dlg-cancel");
    assert!(!ui.has("confirm-dialog") && ui.has("settings-root"));
}

#[test]
fn a_search_result_brings_its_row_into_view() {
    let mut ui = Ui::open(SettingsCategory::General);
    ui.click("settings-search");
    ui.run(|s| s.settings_search.replace_text("タスクを見る"));
    ui.key(Key::Enter);
    assert_eq!(ui.state().settings_tab, SettingsCategory::Notes);
    let row = ui.rect("setting-Notes-8");
    assert!(
        row[1] >= dim::SETTINGS_TITLEBAR_HEIGHT && row[1] + row[3] <= dim::SETTINGS_HEIGHT,
        "{row:?}"
    );
}

#[test]
fn escape_closes_only_what_the_page_shows() {
    let mut ui = Ui::open(SettingsCategory::Quicklinks);
    ui.click("setting-Quicklinks-1");
    ui.run(|s| {
        s.settings_form_fields[0].replace_text("書きかけ");
        s.navigate_settings(SettingsCategory::Applications);
    });
    ui.run(|s| s.begin_app_alias_edit("app:code.lnk"));
    ui.key(Key::Escape);
    assert!(ui.state().app_alias_id.is_none());
    assert_eq!(ui.state().settings_form_fields[0].text, "書きかけ");
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
}

/// The switcher opens under wherever the mouse happens to rest: only moving it picks a card.
#[test]
fn a_resting_pointer_never_takes_the_switcher_selection() {
    let mut ui = Ui::open(SettingsCategory::General);
    ui.run(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    let card = ui.rect("switch-card-0");
    let (x, y) = (card[0] + card[2] / 2.0, card[1] + card[3] / 2.0);
    ui.run(|s| s.open_window(FridayWindowKind::Settings));
    ui.rt.pointer_move(x, y);
    ui.settle();
    ui.run(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    assert_eq!(ui.state().switcher_selected, 1, "opened under the pointer");
    // Windows reports the unmoved position again when a window appears under it.
    ui.rt.pointer_move(x, y);
    ui.settle();
    assert_eq!(ui.state().switcher_selected, 1, "repeated position");
    ui.rt.pointer_move(x + 4.0, y);
    ui.settle();
    assert_eq!(ui.state().switcher_selected, 0, "a real move selects");
}
