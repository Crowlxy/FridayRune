//! Settings dropdowns (`combo` → a listbox): what each one offers, which entry is in effect, and
//! what choosing one writes. The view is `settings_view::select`.

use friday_core::settings::{ClipboardAction, EscapeKeyBehavior, WindowCycleMode};
use rune::{Key, KeyEvent, Tx};

use super::{FridayUiState, browser_choices};
use crate::settings_view::catalog;

/// Which setting a dropdown edits.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectId {
    EscapeKey,
    PopToRoot,
    AiModel,
    ClipRetention,
    ClipDefaultAction,
    ClipMaxItems,
    SearchEngine,
    Browser,
    CycleMode,
    /// Levels indexed below the registered folder with this path.
    FolderDepth(String),
    /// Catalog `Control::Choice`: id, options and default index.
    Choice(&'static str, &'static [&'static str], usize),
}

/// The value one entry writes. Entries carry their value, so a list that changed behind an open
/// dropdown (models, browsers) can never apply the wrong one.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectValue {
    Escape(EscapeKeyBehavior),
    Number(u32),
    Clip(ClipboardAction),
    Engine(String),
    Browser(Option<String>),
    Cycle(WindowCycleMode),
    Model { provider: String, model: String },
    Provider(String),
    Index(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectOption {
    pub label: String,
    pub value: SelectValue,
    /// In effect now.
    pub selected: bool,
}

/// The open dropdown.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsSelect {
    pub id: SelectId,
    /// Element key of the trigger the list hangs from; entries are keyed `{trigger}-{index}`.
    pub trigger: String,
    pub label: String,
    pub options: Vec<SelectOption>,
    /// Entry the keyboard is on.
    pub active: usize,
}

impl SettingsSelect {
    pub fn option_key(&self, index: usize) -> String {
        format!("{}-{index}", self.trigger)
    }
}

/// Models listed while the backend reports no provider (headless `MockBackend`).
const SAMPLE_MODELS: [&str; 4] = [
    "Claude Sonnet",
    "GPT-5",
    "Gemini 2.5 Pro",
    "llama3.1 (Ollama)",
];
const SAMPLE_MODEL_ID: &str = "ai.model";
const SAMPLE_MODEL_DEFAULT: usize = 3;

const FOLDER_DEPTHS: [u32; 7] = [1, 2, 3, 4, 6, 10, 20];

/// Labelled numbers, plus the stored one when a hand-edited file holds something else.
fn numbers(
    choices: impl IntoIterator<Item = (String, u32)>,
    current: u32,
    other: impl Fn(u32) -> String,
) -> Vec<SelectOption> {
    let mut out: Vec<SelectOption> = choices
        .into_iter()
        .map(|(label, value)| SelectOption {
            label,
            value: SelectValue::Number(value),
            selected: value == current,
        })
        .collect();
    if !out.iter().any(|o| o.selected) {
        out.push(SelectOption {
            label: other(current),
            value: SelectValue::Number(current),
            selected: true,
        });
    }
    out
}

fn labelled(choices: &[(&str, u32)]) -> Vec<(String, u32)> {
    choices.iter().map(|(l, v)| ((*l).to_owned(), *v)).collect()
}

impl FridayUiState {
    pub fn select_options(&self, id: &SelectId) -> Vec<SelectOption> {
        let st = self.backend.settings();
        match id {
            SelectId::EscapeKey => EscapeKeyBehavior::ALL
                .into_iter()
                .map(|b| SelectOption {
                    label: b.label().to_owned(),
                    value: SelectValue::Escape(b),
                    selected: b == st.escape_key_behavior,
                })
                .collect(),
            SelectId::PopToRoot => numbers(
                labelled(&catalog::POP_TO_ROOT),
                st.pop_to_root_seconds,
                |n| format!("{n} 秒後"),
            ),
            SelectId::ClipRetention => numbers(
                labelled(&catalog::CLIP_RETENTION),
                st.clipboard_retention_days,
                |n| format!("{n} 日"),
            ),
            SelectId::ClipMaxItems => {
                let label = |n: u32| {
                    format!(
                        "{} 件",
                        crate::settings_view::controls::group_thousands(n as usize)
                    )
                };
                numbers(
                    catalog::CLIP_MAX_ITEMS.map(|n| (label(n), n)),
                    st.clipboard_max_items,
                    label,
                )
            }
            SelectId::FolderDepth(path) => {
                let depth = self
                    .backend
                    .index_status()
                    .registered_folders
                    .iter()
                    .find(|f| f.path == *path)
                    .map_or(6, |f| f.max_depth as u32);
                let label = |n: u32| format!("{n} 階層");
                let mut out = numbers(FOLDER_DEPTHS.map(|n| (label(n), n)), depth, label);
                out.sort_by_key(|o| match o.value {
                    SelectValue::Number(n) => n,
                    _ => 0,
                });
                out
            }
            SelectId::ClipDefaultAction => ClipboardAction::ALL
                .into_iter()
                .map(|a| SelectOption {
                    label: a.label().to_owned(),
                    value: SelectValue::Clip(a),
                    selected: a == st.clipboard_default_action,
                })
                .collect(),
            SelectId::CycleMode => WindowCycleMode::ALL
                .into_iter()
                .map(|m| SelectOption {
                    label: m.label().to_owned(),
                    value: SelectValue::Cycle(m),
                    selected: m == st.window_cycle_mode,
                })
                .collect(),
            SelectId::SearchEngine => catalog::SEARCH_ENGINES
                .iter()
                .map(|(id, label)| SelectOption {
                    label: (*label).to_owned(),
                    value: SelectValue::Engine((*id).to_owned()),
                    selected: id.eq_ignore_ascii_case(&st.web_search_engine),
                })
                .collect(),
            SelectId::Browser => {
                let current = st.browser.as_deref();
                browser_choices(current, self.backend.registered_browsers())
                    .into_iter()
                    .map(|(key, label)| SelectOption {
                        label,
                        selected: match (key.as_deref(), current) {
                            (None, None) => true,
                            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                            _ => false,
                        },
                        value: SelectValue::Browser(key),
                    })
                    .collect()
            }
            SelectId::AiModel => self.ai_model_options(),
            SelectId::Choice(id, options, default) => options
                .iter()
                .enumerate()
                .map(|(i, label)| SelectOption {
                    label: (*label).to_owned(),
                    value: SelectValue::Index(i),
                    selected: i == self.mock_choice(id, *default),
                })
                .collect(),
        }
    }

    /// 「既定のモデル」: every model of the enabled providers, else the providers themselves.
    fn ai_model_options(&self) -> Vec<SelectOption> {
        let models = self.backend.ai_model_choices();
        if !models.is_empty() {
            return models
                .into_iter()
                .map(|c| SelectOption {
                    label: c.title,
                    selected: c.selected,
                    value: SelectValue::Model {
                        provider: c.provider,
                        model: c.model,
                    },
                })
                .collect();
        }
        let providers = self.backend.ai_providers();
        if providers.is_empty() {
            let current = self.mock_choice(SAMPLE_MODEL_ID, SAMPLE_MODEL_DEFAULT);
            return SAMPLE_MODELS
                .iter()
                .enumerate()
                .map(|(i, label)| SelectOption {
                    label: (*label).to_owned(),
                    value: SelectValue::Index(i),
                    selected: i == current,
                })
                .collect();
        }
        let current = self.default_ai_provider_in(&providers).map(|p| p.id);
        let any_enabled = providers.iter().any(|p| p.enabled);
        providers
            .into_iter()
            .filter(|p| p.enabled || !any_enabled)
            .map(|p| SelectOption {
                label: p.name,
                selected: current.as_ref() == Some(&p.id),
                value: SelectValue::Provider(p.id),
            })
            .collect()
    }

    /// Text on the closed trigger: the entry in effect.
    pub fn select_label(&self, id: &SelectId) -> String {
        if let Some(on) = self.select_options(id).into_iter().find(|o| o.selected) {
            return on.label;
        }
        match id {
            SelectId::AiModel => self
                .default_ai_provider()
                .map_or_else(|| "未設定".to_owned(), |p| p.name),
            SelectId::SearchEngine => self.backend.settings().web_search_engine.clone(),
            _ => String::new(),
        }
    }

    /// Opens the dropdown hanging from the element keyed `trigger`, or closes it when it is the
    /// one already open.
    pub fn toggle_select(&mut self, id: SelectId, trigger: &str, label: &str, tx: &mut Tx) {
        if self
            .settings_select
            .take()
            .is_some_and(|open| open.trigger == trigger)
        {
            return;
        }
        self.open_select(id, trigger, label);
        if let Some(select) = &self.settings_select {
            tx.scroll_into_view(select.option_key(select.active));
        }
    }

    /// Opens the dropdown under the element keyed `trigger`; one with nothing to offer stays shut.
    pub fn open_select(&mut self, id: SelectId, trigger: &str, label: &str) {
        self.cancel_hotkey_recording();
        let options = self.select_options(&id);
        if options.is_empty() {
            return;
        }
        self.settings_select = Some(SettingsSelect {
            id,
            trigger: trigger.to_owned(),
            label: label.to_owned(),
            active: options.iter().position(|o| o.selected).unwrap_or(0),
            options,
        });
    }

    /// Applies entry `index` of the open dropdown and closes it.
    pub fn choose_select(&mut self, index: usize) {
        let Some(mut select) = self.settings_select.take() else {
            return;
        };
        if index >= select.options.len() {
            return;
        }
        let option = select.options.swap_remove(index);
        if option.selected {
            return;
        }
        let settings = self.backend.settings_mut();
        match (select.id, option.value) {
            (_, SelectValue::Escape(b)) => settings.escape_key_behavior = b,
            (_, SelectValue::Clip(a)) => settings.clipboard_default_action = a,
            (_, SelectValue::Cycle(m)) => settings.window_cycle_mode = m,
            (_, SelectValue::Engine(id)) => {
                let custom = id == catalog::CUSTOM_ENGINE;
                settings.web_search_engine = id;
                if custom {
                    self.search_url_input =
                        rune::TextEdit::new(self.backend.settings().web_search_custom_url.clone());
                    self.pending_focus = Some("search-url-input".to_owned());
                }
            }
            (_, SelectValue::Browser(key)) => settings.browser = key,
            (SelectId::PopToRoot, SelectValue::Number(n)) => settings.pop_to_root_seconds = n,
            (SelectId::ClipRetention, SelectValue::Number(n)) => {
                settings.clipboard_retention_days = n;
            }
            (SelectId::ClipMaxItems, SelectValue::Number(n)) => settings.clipboard_max_items = n,
            // These save through their own backend call.
            (SelectId::FolderDepth(path), SelectValue::Number(n)) => {
                let r = self.backend.set_registered_folder_depth(&path, n as usize);
                self.show_result(r);
                return;
            }
            (_, SelectValue::Model { provider, model }) => {
                self.backend.set_ai_model_choice(&provider, &model);
                self.set_hud(format!("既定のモデルを {} にしました", option.label), false);
                return;
            }
            (_, SelectValue::Provider(id)) => {
                self.set_ai_default_provider(&id);
                return;
            }
            (SelectId::Choice(id, ..), SelectValue::Index(i)) => {
                self.mock_choices.insert(id, i);
                return;
            }
            (_, SelectValue::Index(i)) => {
                self.mock_choices.insert(SAMPLE_MODEL_ID, i);
                return;
            }
            (_, SelectValue::Number(_)) => return,
        }
        self.notify_settings_changed();
    }

    /// Keys while a dropdown is open (WAI-ARIA listbox): arrows, Home / End and typing move,
    /// Enter / Space choose, Esc and Tab close. Everything else is swallowed.
    pub fn select_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(select) = &mut self.settings_select else {
            return false;
        };
        let last = select.options.len() - 1;
        let to = match &ev.key {
            Key::Escape => {
                self.settings_select = None;
                return true;
            }
            Key::Tab => {
                // Closes, and lets focus move on from the trigger.
                self.settings_select = None;
                return false;
            }
            Key::Enter => {
                let active = select.active;
                self.choose_select(active);
                self.apply_pending_focus(tx);
                return true;
            }
            Key::Text(t) if t == " " => {
                let active = select.active;
                self.choose_select(active);
                self.apply_pending_focus(tx);
                return true;
            }
            Key::Up => select.active.checked_sub(1).unwrap_or(last),
            Key::Down => (select.active + 1) % (last + 1),
            Key::Home | Key::PageUp => 0,
            Key::End | Key::PageDown => last,
            Key::Text(t) => {
                let typed = catalog::normalize(t);
                (1..=last + 1)
                    .map(|step| (select.active + step) % (last + 1))
                    .find(|&i| catalog::normalize(&select.options[i].label).starts_with(&typed))
                    .unwrap_or(select.active)
            }
            _ => return true,
        };
        select.active = to;
        tx.scroll_into_view(select.option_key(to));
        true
    }
}
