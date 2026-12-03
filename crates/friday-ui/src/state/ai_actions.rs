//! AI Actions on the AI screen (C# `MainWindow.AiActions`, ADR-0081, audit H10): pick one of
//! seven operations for the selected (or clipboard-history) text, check the exact text that will
//! be sent, send it, then replace the selection with the answer.

use friday_core::ai_actions::{self, AiActionEntry, AiActionKind};

use super::*;

/// The text being worked on and where the flow stands (C# `_action*` fields).
#[derive(Clone, Debug)]
pub struct AiActionState {
    /// The selected or clipboard text (empty when the selection could not be read).
    pub text: String,
    pub entry: AiActionEntry,
    /// Window (and its process) the selection was read from: only it may receive the answer.
    pub target: Option<(isize, u32)>,
    /// Row selected in the list (`ai_actions::ALL` index).
    pub index: usize,
    /// The chosen operation (Ask waits for its question in the search field).
    pub kind: Option<AiActionKind>,
    /// The exact text to send and its provider, shown for confirmation.
    pub prompt: Option<(String, String)>,
    /// Sent: the latest answer belongs to this action.
    pub sent: bool,
}

/// C# `AiPolicy.FailureText` for the reasons AI Actions cannot send.
const AI_DISABLED: &str = "AI は無効です。設定の AI で有効にしてください";
const AI_NOT_INSTALLED: &str = "公式 CLI が見つかりません。設定の AI で場所を確認してください";
/// Friday (Rust) answers ChatGPT / Microsoft 365 Copilot in the browser only (audit H11), and a
/// browser hand-off would copy the selected text: AI Actions never uses them.
const AI_BROWSER_ONLY: &str = "この AI はブラウザでしか使えないため、AI Actions では使えません";

impl FridayUiState {
    /// Whether the AI screen shows the action list / confirmation instead of the conversation.
    pub fn ai_action_pending(&self) -> bool {
        self.mode == PaletteMode::Ai && self.ai_action.as_ref().is_some_and(|a| !a.sent)
    }

    /// Search field placeholder while AI Actions waits (C# `RenderAiActions`).
    pub fn ai_action_placeholder(&self) -> Option<&'static str> {
        let action = self
            .ai_action
            .as_ref()
            .filter(|_| self.ai_action_pending())?;
        Some(if action.prompt.is_some() {
            "Enter で送る · Esc でやめる"
        } else if action.kind == Some(AiActionKind::Ask) {
            "選択した文章について聞く…"
        } else {
            "↑↓ で操作を選ぶ · Enter で確認"
        })
    }

    /// The search field takes typing only for the Ask question (C# `QueryBox.IsReadOnly`).
    pub fn ai_action_query_read_only(&self) -> bool {
        self.ai_action.as_ref().is_some_and(|a| {
            self.ai_action_pending() && (a.prompt.is_some() || a.kind != Some(AiActionKind::Ask))
        })
    }

    /// C# `BeginAiActions`: a fresh conversation and the action list for `text`.
    pub fn begin_ai_actions(
        &mut self,
        text: String,
        entry: AiActionEntry,
        target: Option<(isize, u32)>,
    ) {
        self.backend.stop_ai();
        self.backend.clear_ai_conversation();
        if self.mode != PaletteMode::Ai {
            self.push_mode(PaletteMode::Ai);
        }
        self.query.clear();
        self.ai_action = Some(AiActionState {
            text,
            entry,
            target,
            index: 0,
            kind: None,
            prompt: None,
            sent: false,
        });
    }

    /// AI Actions hotkey after the selection read (C# `ShowSelectedAiActionsAsync`): an empty
    /// read (nothing selected, a password field, Friday's own window, a changed foreground) still
    /// opens the screen and says so.
    pub fn show_selected_ai_actions(&mut self, text: Option<String>, target: Option<(isize, u32)>) {
        match text.filter(|t| !t.is_empty()) {
            Some(text) => self.begin_ai_actions(text, AiActionEntry::Selection, target),
            None => {
                self.begin_ai_actions(String::new(), AiActionEntry::Selection, None);
                self.set_hud("選択中の文字を読めませんでした", true);
            }
        }
    }

    /// Clipboard history 「AI で…」 (C# `ShowClipboardAiActionsAsync`): the answer is copied,
    /// never pasted over anything.
    pub fn show_clipboard_ai_actions(&mut self, id: &ItemId) {
        let text = self
            .backend
            .search_clipboard("", ClipboardTypeFilter::All)
            .into_iter()
            .find(|c| &c.id == id && c.kind != ClipboardTypeFilter::Image)
            .map(|c| c.full_text)
            .filter(|t| !t.is_empty());
        let Some(text) = text else {
            self.set_hud("履歴の文字を読めませんでした", true);
            return;
        };
        self.close_transients();
        self.begin_ai_actions(text, AiActionEntry::ClipboardHistory, None);
    }

    /// Ends AI Actions (C# `ClearAiActions`).
    pub fn clear_ai_actions(&mut self) {
        self.ai_action = None;
    }

    /// Keys while the action list / confirmation shows (C# `HandleAiActionKey`). Returns
    /// whether the key was used.
    pub fn handle_ai_action_key(&mut self, key: &rune::Key) -> bool {
        if !self.ai_action_pending() || self.ai_in_flight() {
            return false;
        }
        let Some(action) = self.ai_action.as_mut() else {
            return false;
        };
        let count = ai_actions::ALL.len();
        match key {
            rune::Key::Escape => {
                if action.kind.is_some() {
                    action.kind = None;
                    action.prompt = None;
                    self.query.clear();
                    true
                } else {
                    // The normal Esc (back / hide) runs next.
                    self.ai_action = None;
                    false
                }
            }
            rune::Key::Enter => {
                self.activate_ai_action();
                true
            }
            rune::Key::Up if action.kind.is_none() => {
                action.index = (action.index + count - 1) % count;
                true
            }
            rune::Key::Down if action.kind.is_none() => {
                action.index = (action.index + 1) % count;
                true
            }
            _ => false,
        }
    }

    /// Enter (C# `ActivateAiAction`): sends the confirmed text, else confirms the chosen kind.
    pub fn activate_ai_action(&mut self) {
        let Some(action) = self.ai_action.as_mut() else {
            return;
        };
        if action.sent {
            return;
        }
        if let Some((prompt, provider)) = action.prompt.take() {
            action.sent = true;
            action.text.clear();
            self.query.clear();
            self.backend.clear_ai_conversation();
            self.backend.ask_ai_with_provider(Some(&provider), &prompt);
            return;
        }
        let kind = action
            .kind
            .unwrap_or(ai_actions::ALL[action.index.min(ai_actions::ALL.len() - 1)].0);
        self.confirm_ai_action(kind);
    }

    /// C# `ConfirmAiActionAsync`: builds the text to send and picks the provider, then shows
    /// them for confirmation. Ask first waits for its question.
    pub fn confirm_ai_action(&mut self, kind: AiActionKind) {
        let question = self.query.text.clone();
        let Some(action) = self.ai_action.as_mut() else {
            return;
        };
        if action.sent {
            return;
        }
        if let Some(i) = ai_actions::ALL.iter().position(|(k, _)| *k == kind) {
            action.index = i;
        }
        action.kind = Some(kind);
        action.prompt = None;
        let text = action.text.clone();
        self.close_transients();
        if kind == AiActionKind::Ask && question.trim().is_empty() {
            return;
        }
        let prompt = match ai_actions::try_build_prompt(kind, &text, &question) {
            Ok(prompt) => prompt,
            Err(error) => {
                self.set_hud(error, true);
                return;
            }
        };
        let provider = match self.ai_action_provider() {
            Ok(provider) => provider,
            Err(error) => {
                self.set_hud(error, true);
                return;
            }
        };
        if let Some(action) = self.ai_action.as_mut() {
            action.prompt = Some((prompt, provider));
        }
        self.query.clear();
    }

    /// The provider AI Actions sends to: the default one, when it can answer in Friday.
    fn ai_action_provider(&self) -> Result<String, &'static str> {
        if !self.backend.settings().ai_enabled {
            return Err(AI_DISABLED);
        }
        let providers = self.backend.ai_providers();
        let Some(provider) = self.default_ai_provider_in(&providers) else {
            return Err(AI_DISABLED);
        };
        if !provider.enabled {
            return Err(AI_DISABLED);
        }
        if is_browser_ai_provider(Some(&provider.id))
            || matches!(provider.id.as_str(), "chatgpt" | "copilot")
        {
            return Err(AI_BROWSER_ONLY);
        }
        if !provider.available {
            return Err(AI_NOT_INSTALLED);
        }
        Ok(provider.id)
    }

    /// The answer of the sent action: Ctrl+Enter replaces the selection (C#
    /// `ReplaceAiSelectionAsync`). Returns `false` when this is not an action answer.
    pub fn replace_ai_selection(&mut self, answer: String) -> bool {
        let Some(action) = self.ai_action.as_ref().filter(|a| a.sent) else {
            return false;
        };
        if !action.entry.can_replace_selection() {
            // Clipboard history: nothing to replace (C# shows no paste item).
            return true;
        }
        let target_ok = action
            .target
            .is_some_and(|(hwnd, pid)| self.backend.paste_target_matches(hwnd, pid));
        if !target_ok {
            if !matches!(
                self.backend.execute("copy-text", &ItemId(answer), false),
                ActionResult::Error { .. }
            ) {
                self.set_hud("貼り付け先が変わったため、答えをコピーしました", false);
            }
            return true;
        }
        // Pasted like a snippet: the answer does not enter the clipboard history (C#
        // `SnippetPaster`).
        self.run_action("paste_snippet", &ItemId(answer), false);
        true
    }
}
