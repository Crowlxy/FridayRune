//! Real non-blocking AI provider engine for Friday (`Ollama` HTTP streaming, local CLI providers
//! `claude` / `codex` / `gemini`, and browser fallbacks `chatgpt` / `gemini`).
//!
//! Zero external HTTP crates, zero startup I/O, and zero idle polling: requests run on a scoped
//! background thread per turn, stream chunks back via a lock-guarded buffer, and fire the host's
//! one-shot `wake` callback only when new text or completion arrives.

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use friday_core::models::{AiProviderSummary, AiTurn, AiTurnStatus, TileTone};
use serde_json::{Map, Value};

use crate::win32;

type Wake = Arc<dyn Fn() + Send + Sync>;

const CONVERSATION_INSTRUCTION: &str = "道具を使わず、この会話に書かれた文だけで答えてください。";

/// Parsed provider configuration loaded from `settings.json` (`ai` object).
#[derive(Clone, Debug)]
pub struct AiConfig {
    pub default_provider: String,
    pub ollama_enabled: bool,
    pub ollama_model: String,
    pub ollama_endpoint: String,
    pub claude_enabled: bool,
    pub claude_model: String,
    pub claude_executable: String,
    pub codex_enabled: bool,
    pub codex_model: String,
    pub codex_executable: String,
    pub gemini_enabled: bool,
    pub gemini_executable: String,
    pub chatgpt_enabled: bool,
    pub copilot_enabled: bool,
    /// `providers.<id>.hiddenModels`: models left out of 「既定のモデル」 (C# `HiddenModels`).
    pub hidden_models: std::collections::BTreeMap<String, Vec<String>>,
}

/// Providers whose model can be chosen, in C# `AiPolicy.ProviderOrder` (ChatGPT and Copilot
/// answer only in the browser here, audit H11).
pub const MODEL_PROVIDERS: [&str; 3] = ["claude", "codex", "ollama"];

/// The model Ollama uses when none is set.
const OLLAMA_FALLBACK_MODEL: &str = "llama3.1";

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            default_provider: String::new(),
            ollama_enabled: false,
            ollama_model: String::new(),
            ollama_endpoint: "http://127.0.0.1:11434".to_owned(),
            claude_enabled: false,
            claude_model: String::new(),
            claude_executable: String::new(),
            codex_enabled: false,
            codex_model: String::new(),
            codex_executable: String::new(),
            gemini_enabled: false,
            gemini_executable: String::new(),
            chatgpt_enabled: false,
            copilot_enabled: false,
            hidden_models: std::collections::BTreeMap::new(),
        }
    }
}

impl AiConfig {
    pub fn from_raw(raw: &Map<String, Value>) -> Self {
        let mut cfg = Self::default();
        let Some(ai) = raw.get("ai").and_then(Value::as_object) else {
            return cfg;
        };
        if let Some(dp) = ai.get("defaultProvider").and_then(Value::as_str) {
            cfg.default_provider = dp.trim().to_ascii_lowercase();
        }
        let Some(providers) = ai.get("providers").and_then(Value::as_object) else {
            return cfg;
        };
        let get_str = |p: &str, k: &str| -> Option<String> {
            providers
                .get(p)?
                .as_object()?
                .get(k)?
                .as_str()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        let get_bool =
            |p: &str, k: &str| -> Option<bool> { providers.get(p)?.as_object()?.get(k)?.as_bool() };

        if let Some(b) = get_bool("ollama", "enabled") {
            cfg.ollama_enabled = b;
        }
        if let Some(m) = get_str("ollama", "model") {
            cfg.ollama_model = m;
        }
        if let Some(ep) = get_str("ollama", "endpoint") {
            cfg.ollama_endpoint = ep;
        }
        if let Some(b) = get_bool("claude", "enabled") {
            cfg.claude_enabled = b;
        }
        if let Some(m) = get_str("claude", "model") {
            cfg.claude_model = m;
        }
        if let Some(e) = get_str("claude", "executable") {
            cfg.claude_executable = e;
        }
        if let Some(b) = get_bool("codex", "enabled") {
            cfg.codex_enabled = b;
        }
        if let Some(m) = get_str("codex", "model") {
            cfg.codex_model = m;
        }
        if let Some(e) = get_str("codex", "executable") {
            cfg.codex_executable = e;
        }
        if let Some(b) = get_bool("gemini", "enabled") {
            cfg.gemini_enabled = b;
        }
        if let Some(e) = get_str("gemini", "executable") {
            cfg.gemini_executable = e;
        }
        if let Some(b) = get_bool("chatgpt", "enabled") {
            cfg.chatgpt_enabled = b;
        }
        if let Some(b) = get_bool("copilot", "enabled") {
            cfg.copilot_enabled = b;
        }
        for id in MODEL_PROVIDERS {
            let hidden: Vec<String> = providers
                .get(id)
                .and_then(Value::as_object)
                .and_then(|p| p.get("hiddenModels"))
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if !hidden.is_empty() {
                cfg.hidden_models.insert(id.to_owned(), hidden);
            }
        }
        cfg
    }

    /// `providers.<id>.model` (empty = the provider's own default).
    pub fn model(&self, id: &str) -> &str {
        match id {
            "ollama" => &self.ollama_model,
            "claude" => &self.claude_model,
            "codex" => &self.codex_model,
            _ => "",
        }
    }

    pub fn set_model(&mut self, id: &str, model: &str) {
        let model = model.trim().to_owned();
        match id {
            "ollama" => self.ollama_model = model,
            "claude" => self.claude_model = model,
            "codex" => self.codex_model = model,
            _ => {}
        }
    }

    /// The editable location of `id`: the CLI executable, or the Ollama endpoint.
    pub fn location(&self, id: &str) -> Option<&str> {
        match id {
            "ollama" => Some(&self.ollama_endpoint),
            "claude" => Some(&self.claude_executable),
            "codex" => Some(&self.codex_executable),
            "gemini" => Some(&self.gemini_executable),
            _ => None,
        }
    }

    /// Sets the location of `id`. An Ollama endpoint must be HTTP on this PC.
    pub fn set_location(&mut self, id: &str, value: &str) -> Result<(), String> {
        let value = value.trim().to_owned();
        match id {
            "ollama" => {
                let value = if value.is_empty() {
                    AiConfig::default().ollama_endpoint
                } else {
                    value
                };
                if parse_http_endpoint(&value).is_none() {
                    return Err("Ollama の接続先には、この PC の HTTP アドレス (localhost、127.0.0.1、[::1]) を指定してください".to_owned());
                }
                self.ollama_endpoint = value;
            }
            "claude" => self.claude_executable = value,
            "codex" => self.codex_executable = value,
            "gemini" => self.gemini_executable = value,
            _ => return Err("この AI には設定する場所がありません".to_owned()),
        }
        Ok(())
    }

    /// Whether `model` shows in 「既定のモデル」: the chosen model is never hidden (C#
    /// `AiModelChoices.IsVisible`).
    pub fn model_visible(&self, id: &str, model: &str) -> bool {
        model == self.model(id)
            || !self
                .hidden_models
                .get(id)
                .is_some_and(|hidden| hidden.iter().any(|m| m == model))
    }

    /// C# `AiModelChoices.SetHidden`: the chosen model is not hidden.
    pub fn set_model_hidden(&mut self, id: &str, model: &str, hidden: bool) {
        let chosen = self.model(id) == model;
        let list = self.hidden_models.entry(id.to_owned()).or_default();
        list.retain(|m| m != model);
        if hidden && !chosen {
            list.push(model.to_owned());
        }
        if list.is_empty() {
            self.hidden_models.remove(id);
        }
    }

    /// 「既定のモデル」 choices (C# `AiModelChoices.For`): 自動, then for each enabled provider its
    /// default, the listed models that are not hidden, and the chosen model when not listed.
    /// `listed` holds the models read from each provider (Ollama's `/api/tags`).
    pub fn model_choices(
        &self,
        default_provider: &str,
        listed: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> Vec<friday_core::models::AiModelChoice> {
        use friday_core::models::AiModelChoice;
        let mut out = vec![AiModelChoice {
            provider: String::new(),
            model: String::new(),
            title: "自動".to_owned(),
            selected: default_provider.is_empty(),
        }];
        for id in MODEL_PROVIDERS {
            if !self.provider_enabled(id) {
                continue;
            }
            let name = provider_name(id);
            let chosen = self.model(id);
            let is_default = default_provider.eq_ignore_ascii_case(id);
            out.push(AiModelChoice {
                provider: id.to_owned(),
                model: String::new(),
                title: format!("{name} · 既定"),
                selected: is_default && chosen.is_empty(),
            });
            let models = listed.get(id).map(Vec::as_slice).unwrap_or_default();
            for model in models.iter().filter(|m| self.model_visible(id, m)) {
                out.push(AiModelChoice {
                    provider: id.to_owned(),
                    model: model.clone(),
                    title: format!("{name} · {model}"),
                    selected: is_default && model == chosen,
                });
            }
            if !chosen.is_empty() && !models.iter().any(|m| m == chosen) {
                out.push(AiModelChoice {
                    provider: id.to_owned(),
                    model: chosen.to_owned(),
                    title: format!("{name} · {chosen}"),
                    selected: is_default,
                });
            }
        }
        out
    }

    pub fn write_to_raw(&self, raw: &mut Map<String, Value>) {
        let ai_val = raw
            .entry("ai".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !ai_val.is_object() {
            *ai_val = Value::Object(Map::new());
        }
        let Some(ai) = ai_val.as_object_mut() else {
            return;
        };
        ai.insert(
            "defaultProvider".to_owned(),
            Value::String(self.default_provider.clone()),
        );
        let prov_val = ai
            .entry("providers".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !prov_val.is_object() {
            *prov_val = Value::Object(Map::new());
        }
        let Some(providers) = prov_val.as_object_mut() else {
            return;
        };
        for (id, enabled) in [
            ("ollama", self.ollama_enabled),
            ("claude", self.claude_enabled),
            ("codex", self.codex_enabled),
            ("gemini", self.gemini_enabled),
            ("chatgpt", self.chatgpt_enabled),
            ("copilot", self.copilot_enabled),
        ] {
            let entry = providers
                .entry(id.to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("enabled".to_owned(), Value::Bool(enabled));
                // C# `AiSettingsConverter.Write`: model and hiddenModels, the endpoint or the
                // executable.
                if MODEL_PROVIDERS.contains(&id) {
                    obj.insert("model".to_owned(), Value::String(self.model(id).to_owned()));
                    let hidden = self.hidden_models.get(id).cloned().unwrap_or_default();
                    obj.insert(
                        "hiddenModels".to_owned(),
                        Value::Array(hidden.into_iter().map(Value::String).collect()),
                    );
                }
                let location_key = if id == "ollama" {
                    "endpoint"
                } else {
                    "executable"
                };
                if let Some(location) = self.location(id) {
                    obj.insert(location_key.to_owned(), Value::String(location.to_owned()));
                }
            }
        }
    }

    fn ollama_model_or_default(&self) -> &str {
        if self.ollama_model.is_empty() {
            OLLAMA_FALLBACK_MODEL
        } else {
            &self.ollama_model
        }
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        match id.to_ascii_lowercase().as_str() {
            "ollama" => self.ollama_enabled = enabled,
            "claude" => self.claude_enabled = enabled,
            "codex" => self.codex_enabled = enabled,
            "gemini" => self.gemini_enabled = enabled,
            "chatgpt" => self.chatgpt_enabled = enabled,
            "copilot" => self.copilot_enabled = enabled,
            _ => {}
        }
    }

    pub(crate) fn provider_enabled(&self, id: &str) -> bool {
        match id {
            "ollama" => self.ollama_enabled,
            "claude" => self.claude_enabled,
            "codex" => self.codex_enabled,
            "gemini" => self.gemini_enabled,
            "chatgpt" => self.chatgpt_enabled,
            "copilot" => self.copilot_enabled,
            _ => false,
        }
    }

    pub fn summaries(&self) -> Vec<AiProviderSummary> {
        let claude_cli = resolve_cli("claude", &self.claude_executable);
        let codex_cli = resolve_cli("codex", &self.codex_executable);
        let gemini_cli = resolve_cli("gemini", &self.gemini_executable);
        let effective_default = self.effective_default();

        vec![
            AiProviderSummary {
                id: "chatgpt".to_owned(),
                name: "ChatGPT".to_owned(),
                monogram: "G".to_owned(),
                tone: TileTone::Green,
                subtitle: "@chatgpt · chatgpt.com".to_owned(),
                status: "ブラウザ".to_owned(),
                available: true,
                enabled: self.chatgpt_enabled,
                is_default: effective_default == "chatgpt",
            },
            AiProviderSummary {
                id: "claude".to_owned(),
                name: "Claude".to_owned(),
                monogram: "C".to_owned(),
                tone: TileTone::Orange,
                subtitle: "@claude · CLI".to_owned(),
                status: if claude_cli.is_some() {
                    "検出済み".to_owned()
                } else {
                    "CLI 未検出".to_owned()
                },
                available: claude_cli.is_some(),
                enabled: self.claude_enabled,
                is_default: effective_default == "claude",
            },
            AiProviderSummary {
                id: "gemini".to_owned(),
                name: "Gemini".to_owned(),
                monogram: "G".to_owned(),
                tone: TileTone::Blue,
                subtitle: if gemini_cli.is_some() {
                    "@gemini · CLI / ブラウザ".to_owned()
                } else {
                    "@gemini · gemini.google.com".to_owned()
                },
                status: if gemini_cli.is_some() {
                    "検出済み".to_owned()
                } else {
                    "ブラウザ".to_owned()
                },
                available: true,
                enabled: self.gemini_enabled,
                is_default: effective_default == "gemini",
            },
            AiProviderSummary {
                id: "copilot".to_owned(),
                name: "Microsoft 365 Copilot".to_owned(),
                monogram: "M".to_owned(),
                tone: TileTone::Teal,
                subtitle: "@copilot · ブラウザ".to_owned(),
                status: "ブラウザ".to_owned(),
                available: true,
                enabled: self.copilot_enabled,
                is_default: effective_default == "copilot",
            },
            AiProviderSummary {
                id: "codex".to_owned(),
                name: "Codex".to_owned(),
                monogram: "X".to_owned(),
                tone: TileTone::Ink,
                subtitle: "@codex · CLI".to_owned(),
                status: if codex_cli.is_some() {
                    "検出済み".to_owned()
                } else {
                    "CLI 未検出".to_owned()
                },
                available: codex_cli.is_some(),
                enabled: self.codex_enabled,
                is_default: effective_default == "codex",
            },
            AiProviderSummary {
                id: "ollama".to_owned(),
                name: "Ollama".to_owned(),
                monogram: "O".to_owned(),
                tone: TileTone::Slate,
                subtitle: format!(
                    "@ollama · {} ({})",
                    self.ollama_model_or_default(),
                    self.ollama_endpoint
                ),
                status: "ローカル HTTP".to_owned(),
                available: true,
                enabled: self.ollama_enabled,
                is_default: effective_default == "ollama",
            },
        ]
    }

    pub fn effective_default(&self) -> String {
        if !self.default_provider.is_empty() {
            return self.default_provider.clone();
        }
        // C# `AiPolicy.ProviderOrder` / `AiRouter` (audit A-06): the first enabled provider that is
        // ready, else the first enabled one (its own error then explains why). A CLI is ready when
        // it is found; Ollama and the browser AIs count as ready (no network probe per question).
        // Gemini is never chosen automatically (C# has no Gemini provider; ask it with @gemini).
        let order = [
            ("claude", self.claude_enabled),
            ("codex", self.codex_enabled),
            ("ollama", self.ollama_enabled),
            ("chatgpt", self.chatgpt_enabled),
            ("copilot", self.copilot_enabled),
        ];
        let ready = |id: &str| match id {
            "claude" => resolve_cli("claude", &self.claude_executable).is_some(),
            "codex" => resolve_cli("codex", &self.codex_executable).is_some(),
            _ => true,
        };
        order
            .iter()
            .find(|(id, on)| *on && ready(id))
            .or_else(|| order.iter().find(|(_, on)| *on))
            .map(|(id, _)| (*id).to_owned())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TurnKey {
    generation: u64,
    turn_id: u64,
}

struct TurnUpdate {
    answer_markdown: String,
    status: AiTurnStatus,
}

fn is_in_flight(status: AiTurnStatus) -> bool {
    matches!(status, AiTurnStatus::Sending | AiTurnStatus::Streaming)
}

// Only one worker owns the mailbox. Switching turns revokes the old worker's key,
// so even workers that are slow to cancel cannot add queued updates.
#[derive(Default)]
struct TurnMailbox {
    key: Option<TurnKey>,
    pending: Option<TurnUpdate>,
    terminal: bool,
}

impl TurnMailbox {
    fn begin(&mut self, key: TurnKey) {
        *self = Self {
            key: Some(key),
            ..Self::default()
        };
    }

    fn publish(&mut self, key: TurnKey, answer: &str, status: AiTurnStatus) -> bool {
        if self.key != Some(key) || self.terminal {
            return false;
        }
        if let Some(update) = &mut self.pending {
            update.answer_markdown.clear();
            update.answer_markdown.push_str(answer);
            update.status = status;
        } else {
            self.pending = Some(TurnUpdate {
                answer_markdown: answer.to_owned(),
                status,
            });
        }
        self.terminal = !is_in_flight(status);
        true
    }
}

/// Manages asynchronous streaming AI requests and cancellation.
pub struct AiRunner {
    mailbox: Arc<Mutex<TurnMailbox>>,
    generation: u64,
    turn_id: u64,
    cancel: Arc<AtomicBool>,
    wake: Option<Wake>,
}

impl AiRunner {
    pub fn new(wake: Option<Wake>) -> Self {
        Self {
            mailbox: Arc::default(),
            generation: 0,
            turn_id: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            wake,
        }
    }

    /// Starts a non-blocking AI turn using explicit `@provider` routing or the configured default.
    pub fn start_turn(
        &mut self,
        ai_enabled: bool,
        cfg: &AiConfig,
        raw_prompt: &str,
        turns: &mut Vec<AiTurn>,
    ) {
        let trimmed = raw_prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        // Cancel any previous in-flight turn before starting a new one.
        self.stop(turns);
        self.turn_id += 1;
        let key = TurnKey {
            generation: self.generation,
            turn_id: self.turn_id,
        };

        let (explicit_provider, prompt) = split_provider_mention(trimmed);
        let provider = explicit_provider
            .map(str::to_owned)
            .unwrap_or_else(|| cfg.effective_default());
        let display_provider = if provider.is_empty() {
            "Friday AI".to_owned()
        } else {
            provider_display_name(&provider, cfg)
        };

        if prompt.chars().count() > 32_000 {
            turns.push(AiTurn {
                question: trimmed.to_owned(),
                answer_markdown: "質問が長すぎます（上限 32,000 文字）。".to_owned(),
                provider: display_provider,
                status: AiTurnStatus::Error,
            });
            return;
        }

        if !ai_enabled || !cfg.provider_enabled(&provider) {
            let answer_markdown = if !ai_enabled {
                "AI は無効です。設定の AI で有効にしてください。".to_owned()
            } else if provider.is_empty() {
                "AI プロバイダーが有効になっていません。設定の AI で有効にしてください。".to_owned()
            } else {
                format!("{display_provider} は無効か利用できません。設定の AI を確認してください。")
            };
            turns.push(AiTurn {
                question: trimmed.to_owned(),
                answer_markdown,
                provider: display_provider,
                status: AiTurnStatus::Error,
            });
            return;
        }

        // Browser-backed providers open immediately in the system browser (matching Friday `AiBrowserHandoff`).
        if matches!(provider.as_str(), "chatgpt" | "copilot" | "gemini") {
            let url = browser_ai_url(&provider);
            let (answer, status) = match win32::shell_open(url) {
                Ok(()) => (
                    format!("ブラウザで {display_provider} を開きました。質問は送っていません。"),
                    AiTurnStatus::Done,
                ),
                Err(err) => (
                    format!("ブラウザを開けませんでした: {err}"),
                    AiTurnStatus::Error,
                ),
            };
            turns.push(AiTurn {
                question: prompt.to_owned(),
                answer_markdown: answer,
                provider: display_provider,
                status,
            });
            return;
        }

        let prompt_owned = prompt_for(turns, prompt);
        turns.push(AiTurn {
            question: prompt.to_owned(),
            answer_markdown: String::new(),
            provider: display_provider,
            status: AiTurnStatus::Sending,
        });

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.mailbox.lock().unwrap().begin(key);
        let mailbox = Arc::clone(&self.mailbox);
        let wake = self.wake.clone();
        let cfg_clone = cfg.clone();

        if thread::Builder::new()
            .name("friday-ai-worker".to_owned())
            .spawn(move || {
                let publish = |answer: &str, status: AiTurnStatus| {
                    let should_wake = {
                        let mut mailbox = mailbox.lock().unwrap();
                        let was_empty = mailbox.pending.is_none();
                        mailbox.publish(key, answer, status) && was_empty
                    };
                    if should_wake && let Some(ref w) = wake {
                        w();
                    }
                };

                match provider.as_str() {
                    "ollama" => run_ollama(&cfg_clone, &prompt_owned, &cancel, &publish),
                    "claude" => run_cli(
                        "claude",
                        &cfg_clone.claude_executable,
                        &cfg_clone.claude_model,
                        &prompt_owned,
                        &cancel,
                        &publish,
                    ),
                    "codex" => run_cli(
                        "codex",
                        &cfg_clone.codex_executable,
                        &cfg_clone.codex_model,
                        &prompt_owned,
                        &cancel,
                        &publish,
                    ),
                    "gemini" => run_cli(
                        "gemini",
                        &cfg_clone.gemini_executable,
                        "",
                        &prompt_owned,
                        &cancel,
                        &publish,
                    ),
                    other => publish(
                        &format!("未対応のプロバイダーです: `{other}`"),
                        AiTurnStatus::Error,
                    ),
                }
            })
            .is_err()
        {
            self.mailbox.lock().unwrap().publish(
                key,
                "AI の処理を開始できませんでした。",
                AiTurnStatus::Error,
            );
            self.poll_updates(turns);
        }
    }

    /// Cancels the active AI generation and marks the streaming turn as stopped.
    pub fn stop(&mut self, turns: &mut [AiTurn]) {
        self.cancel.store(true, Ordering::Release);
        let update = {
            let mut mailbox = self.mailbox.lock().unwrap();
            std::mem::take(&mut *mailbox).pending
        };
        if let Some(turn) = turns.last_mut() {
            Self::apply_update(turn, update);
            if is_in_flight(turn.status) {
                turn.status = AiTurnStatus::Stopped;
            }
        }
    }

    /// Clears the conversation and invalidates updates from every prior generation.
    pub fn clear(&mut self, turns: &mut Vec<AiTurn>) {
        self.stop(turns);
        self.generation += 1;
        turns.clear();
    }

    /// Applies the latest update for the active turn. Returns whether the UI should redraw.
    pub fn poll_updates(&mut self, turns: &mut [AiTurn]) -> bool {
        let update = self.mailbox.lock().unwrap().pending.take();
        turns
            .last_mut()
            .is_some_and(|turn| Self::apply_update(turn, update))
    }

    fn apply_update(turn: &mut AiTurn, update: Option<TurnUpdate>) -> bool {
        if let Some(update) = update
            && is_in_flight(turn.status)
        {
            turn.answer_markdown = update.answer_markdown;
            turn.status = update.status;
            return true;
        }
        false
    }
}

impl Drop for AiRunner {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Splits optional leading `@provider <prompt>` routing syntax.
pub(crate) fn split_provider_mention(input: &str) -> (Option<&'static str>, &str) {
    let trimmed = input.trim();
    let Some(rest) = trimmed.strip_prefix('@') else {
        return (None, trimmed);
    };
    let (tag, after) = match rest.find(char::is_whitespace) {
        Some(idx) => (&rest[..idx], rest[idx..].trim()),
        None => (rest, ""),
    };
    let matched = match tag.to_ascii_lowercase().as_str() {
        "ollama" => Some("ollama"),
        "claude" => Some("claude"),
        "codex" => Some("codex"),
        "gemini" => Some("gemini"),
        "chatgpt" | "gpt" => Some("chatgpt"),
        "copilot" => Some("copilot"),
        _ => None,
    };
    match matched {
        Some(p) if !after.is_empty() => (Some(p), after),
        _ => (None, trimmed),
    }
}

/// The short provider name used in 「既定のモデル」 (C# `AiProviderInfo.DisplayName`).
fn provider_name(id: &str) -> &'static str {
    match id {
        "ollama" => "Ollama",
        "claude" => "Claude",
        "codex" => "Codex",
        "gemini" => "Gemini",
        "chatgpt" => "ChatGPT",
        "copilot" => "Copilot",
        _ => "AI",
    }
}

fn provider_display_name(id: &str, cfg: &AiConfig) -> String {
    match id {
        "ollama" => format!("Ollama ({})", cfg.ollama_model_or_default()),
        "claude" => "Claude CLI".to_owned(),
        "codex" => "Codex CLI".to_owned(),
        "gemini" => "Gemini".to_owned(),
        "chatgpt" => "ChatGPT".to_owned(),
        "copilot" => "Microsoft 365 Copilot".to_owned(),
        other => other.to_owned(),
    }
}

/// The provider's official entry page. The question never goes into the URL (C#
/// `AiBrowserHandoff`): it would stay in the browser history and the site's logs.
fn browser_ai_url(provider: &str) -> &'static str {
    match provider {
        "chatgpt" | "chatgpt-web" => "https://chatgpt.com/",
        "copilot" | "copilot-web" => "https://m365.cloud.microsoft/chat",
        _ => "https://gemini.google.com/app",
    }
}

/// C# `AiPolicy.MaximumPromptCharacters` (UTF-16 units).
const MAX_PROMPT_UNITS: usize = 32_000;

/// What `question` sends after `history` (C# `AiConversation.PromptFor`): the earlier finished
/// questions and answers first, dropping the oldest while the whole is over 32,000 UTF-16
/// units; the question alone when even one exchange does not fit.
pub(crate) fn prompt_for(history: &[AiTurn], question: &str) -> String {
    let mut kept: Vec<&AiTurn> = history
        .iter()
        .filter(|t| {
            matches!(t.status, AiTurnStatus::Done | AiTurnStatus::Stopped)
                && !t.answer_markdown.is_empty()
        })
        .collect();
    while !kept.is_empty() {
        let mut text = "これまでの会話です。続けて、最後の質問に答えてください。\n".to_owned();
        for turn in &kept {
            text.push_str("\n[質問]\n");
            text.push_str(turn.question.trim());
            text.push_str("\n\n[回答]\n");
            text.push_str(turn.answer_markdown.trim());
            text.push('\n');
        }
        text.push_str("\n[最後の質問]\n");
        text.push_str(question.trim());
        if text.encode_utf16().count() <= MAX_PROMPT_UNITS {
            return text;
        }
        kept.remove(0);
    }
    question.to_owned()
}

/// Searches `PATH` (or an explicit configured path) for a CLI tool on Windows/Unix.
pub(crate) fn resolve_cli(default_name: &str, configured: &str) -> Option<String> {
    // Settings › AI renders call this for every provider on each frame; a PATH scan is many
    // file checks, so a result is reused for a few seconds (a newly installed CLI still shows up).
    type CliCache = Mutex<Vec<(String, String, Option<String>, Instant)>>;
    static CACHE: CliCache = Mutex::new(Vec::new());
    const FRESH: Duration = Duration::from_secs(3);
    if let Ok(cache) = CACHE.lock()
        && let Some((.., found, at)) = cache
            .iter()
            .find(|(name, cfg, ..)| name == default_name && cfg == configured)
        && at.elapsed() < FRESH
    {
        return found.clone();
    }
    let found = resolve_cli_uncached(default_name, configured);
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|(name, cfg, ..)| !(name == default_name && cfg == configured));
        cache.push((
            default_name.to_owned(),
            configured.to_owned(),
            found.clone(),
            Instant::now(),
        ));
    }
    found
}

fn resolve_cli_uncached(default_name: &str, configured: &str) -> Option<String> {
    let configured = configured.trim();
    if !configured.is_empty() && Path::new(configured).is_file() {
        return Some(configured.to_owned());
    }
    let path_var = env::var_os("PATH")?;
    let candidates: Vec<String> = if cfg!(windows) {
        vec![
            format!("{default_name}.exe"),
            format!("{default_name}.cmd"),
            format!("{default_name}.bat"),
            default_name.to_owned(),
        ]
    } else {
        vec![default_name.to_owned()]
    };
    for dir in env::split_paths(&path_var) {
        for cand in &candidates {
            let full = dir.join(cand);
            if full.is_file() {
                return Some(full.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Streams a local Ollama `/api/chat` response over raw HTTP/1.1 `TcpStream` (C#
/// `OllamaProtocol.ChatBody`: the instruction as a `system` message, the question as `user`).
fn run_ollama(
    cfg: &AiConfig,
    prompt: &str,
    cancel: &AtomicBool,
    publish: &dyn Fn(&str, AiTurnStatus),
) {
    let Some(endpoint) = parse_http_endpoint(&cfg.ollama_endpoint) else {
        publish(
            "Ollama の接続先には、この PC の HTTP アドレス (localhost、127.0.0.1、[::1]) を指定してください。",
            AiTurnStatus::Error,
        );
        return;
    };

    let Ok(mut stream) = TcpStream::connect_timeout(&endpoint, Duration::from_secs(3)) else {
        publish(
            &format!(
                "Ollama (`{}`) に接続できませんでした。Ollama が起動しているか確認してください。",
                cfg.ollama_endpoint
            ),
            AiTurnStatus::Error,
        );
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let model = cfg.ollama_model_or_default();
    let body = serde_json::json!({
        "model": model,
        "stream": true,
        "messages": [
            {"role": "system", "content": CONVERSATION_INSTRUCTION},
            {"role": "user", "content": prompt},
        ],
    })
    .to_string();

    let req = format!(
        "POST /api/chat HTTP/1.1\r\nHost: {endpoint}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if let Err(err) = stream.write_all(req.as_bytes()) {
        publish(&format!("Ollama 送信エラー: {err}"), AiTurnStatus::Error);
        return;
    }

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    if reader.read_line(&mut status_line).is_err() || status_line.is_empty() {
        publish("Ollama から応答がありませんでした。", AiTurnStatus::Error);
        return;
    }
    let http_ok = status_line.split_ascii_whitespace().nth(1) == Some("200");
    let mut chunked = false;
    let mut content_length = None;
    loop {
        let mut hdr = String::new();
        match reader.read_line(&mut hdr) {
            Ok(0) | Err(_) => {
                publish(
                    "Ollama の HTTP 応答が途中で途切れました。",
                    AiTurnStatus::Error,
                );
                return;
            }
            Ok(_) => {
                if hdr == "\r\n" || hdr == "\n" {
                    break;
                }
                if let Some((name, value)) = hdr.split_once(':') {
                    if name.eq_ignore_ascii_case("transfer-encoding") {
                        chunked |= value
                            .split(',')
                            .any(|part| part.trim().eq_ignore_ascii_case("chunked"));
                    } else if name.eq_ignore_ascii_case("content-length") {
                        content_length = value.trim().parse::<u64>().ok();
                    }
                }
            }
        }
    }
    if !http_ok {
        let mut err_body = String::new();
        let _ = reader.take(8192).read_to_string(&mut err_body);
        publish(
            &format!(
                "Ollama エラー ({}): {}",
                status_line.trim(),
                err_body.trim()
            ),
            AiTurnStatus::Error,
        );
        return;
    }

    if chunked {
        let decoded = ChunkedBody {
            reader,
            remaining: 0,
            needs_crlf: false,
            finished: false,
        };
        stream_ollama_response(BufReader::new(decoded), cancel, publish);
    } else if let Some(length) = content_length {
        stream_ollama_response(BufReader::new(reader.take(length)), cancel, publish);
    } else {
        stream_ollama_response(reader, cancel, publish);
    }
}

fn stream_ollama_response(
    mut reader: impl BufRead,
    cancel: &AtomicBool,
    publish: &dyn Fn(&str, AiTurnStatus),
) {
    let mut acc = String::new();
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Acquire) {
            publish(&acc, AiTurnStatus::Stopped);
            return;
        }
        line.clear();
        let read = reader.read_line(&mut line);
        if cancel.load(Ordering::Acquire) {
            publish(&acc, AiTurnStatus::Stopped);
            return;
        }
        let error = match read {
            Err(err) => format!("Ollama 受信エラー: {err}"),
            Ok(0) => "Ollama の応答が完了前に途切れました。".to_owned(),
            Ok(_) if !line.ends_with('\n') => "Ollama の応答が行の途中で途切れました。".to_owned(),
            Ok(_) if line.trim().is_empty() => continue,
            Ok(_) => match serde_json::from_str::<Value>(&line) {
                Ok(value)
                    if value
                        .get("remote_host")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())
                        || value
                            .get("remote_model")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty()) =>
                {
                    "Ollama のクラウドモデルは利用できません（ローカルモデルのみ許可されています）。"
                        .to_owned()
                }
                Ok(value) if value.get("error").is_some() => {
                    format!(
                        "Ollama エラー: {}",
                        value["error"]
                            .as_str()
                            .unwrap_or("応答を確認できませんでした。")
                    )
                }
                Ok(value) if value.get("done").and_then(Value::as_bool).is_some() => {
                    // `/api/chat` streams `message.content`; `response` is the `/api/generate` form.
                    if let Some(piece) = value
                        .pointer("/message/content")
                        .or_else(|| value.get("response"))
                        .and_then(Value::as_str)
                        && !piece.is_empty()
                    {
                        acc.push_str(piece);
                        publish(&acc, AiTurnStatus::Streaming);
                    }
                    if value["done"] == true {
                        publish(
                            if acc.is_empty() {
                                "応答が空でした。"
                            } else {
                                &acc
                            },
                            AiTurnStatus::Done,
                        );
                        return;
                    }
                    continue;
                }
                _ => "Ollama の応答形式が不正です。".to_owned(),
            },
        };
        if !acc.is_empty() {
            acc.push_str("\n\n");
        }
        acc.push_str(&error);
        publish(&acc, AiTurnStatus::Error);
        return;
    }
}

struct ChunkedBody<R> {
    reader: R,
    remaining: usize,
    needs_crlf: bool,
    finished: bool,
}

impl<R: BufRead> Read for ChunkedBody<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};

        if self.finished || out.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            if self.needs_crlf {
                let mut crlf = [0; 2];
                self.reader.read_exact(&mut crlf)?;
                if crlf != *b"\r\n" {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "invalid chunk separator",
                    ));
                }
            }
            let mut header = String::new();
            if self.reader.by_ref().take(1024).read_line(&mut header)? == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "missing chunk size"));
            }
            let size_line = header
                .strip_suffix("\r\n")
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, "invalid chunk header"))?;
            let hex = size_line
                .split_once(';')
                .map_or(size_line, |(size, _)| size);
            self.remaining = usize::from_str_radix(hex, 16)
                .map_err(|err| Error::new(ErrorKind::InvalidData, err))?;
            if self.remaining == 0 {
                self.finished = true;
                return Ok(0);
            }
            self.needs_crlf = true;
        }
        let limit = self.remaining.min(out.len());
        let read = self.reader.read(&mut out[..limit])?;
        if read == 0 {
            return Err(Error::new(ErrorKind::UnexpectedEof, "truncated chunk body"));
        }
        self.remaining -= read;
        Ok(read)
    }
}

/// C# `OllamaProtocol.Models`: the local model names of an `/api/tags` body, without remote or
/// cloud models, deduplicated. `None` when the body is not a model list.
pub(crate) fn parse_ollama_tags(body: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(body).ok()?;
    let mut out: Vec<String> = Vec::new();
    for model in value.get("models")?.as_array()? {
        let name = model.get("name")?.as_str()?;
        if name.trim().is_empty() {
            return None;
        }
        let remote = ["remote_host", "remote_model"].iter().any(|key| {
            model.get(*key).is_some_and(|v| match v {
                Value::Null => false,
                Value::String(s) => !s.is_empty(),
                _ => true,
            })
        });
        if remote || name.to_ascii_lowercase().contains("cloud") {
            continue;
        }
        if !out.iter().any(|m| m == name) {
            out.push(name.to_owned());
        }
    }
    Some(out)
}

/// The local models Ollama at `endpoint` lists (`GET /api/tags`, body up to 1 MiB like C#).
/// Blocking; call it off the UI thread.
pub(crate) fn fetch_ollama_models(endpoint: &str) -> Result<Vec<String>, String> {
    let addr = parse_http_endpoint(endpoint).ok_or("Ollama の接続先が正しくありません")?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|_| "Ollama に接続できませんでした".to_owned())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = format!("GET /api/tags HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Ollama 送信エラー: {e}"))?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| format!("Ollama 受信エラー: {e}"))?;
    if status_line.split_ascii_whitespace().nth(1) != Some("200") {
        return Err(format!("Ollama エラー ({})", status_line.trim()));
    }
    let mut chunked = false;
    let mut content_length = None;
    loop {
        let mut hdr = String::new();
        if reader.read_line(&mut hdr).map_err(|e| e.to_string())? == 0 {
            return Err("Ollama の応答が途中で途切れました".to_owned());
        }
        if hdr == "\r\n" || hdr == "\n" {
            break;
        }
        if let Some((name, value)) = hdr.split_once(':') {
            if name.eq_ignore_ascii_case("transfer-encoding") {
                chunked |= value
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("chunked"));
            } else if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<u64>().ok();
            }
        }
    }
    const LIMIT: u64 = 1_048_576;
    let mut body = String::new();
    let read = if chunked {
        ChunkedBody {
            reader,
            remaining: 0,
            needs_crlf: false,
            finished: false,
        }
        .take(LIMIT + 1)
        .read_to_string(&mut body)
    } else {
        reader
            .take(content_length.unwrap_or(LIMIT + 1).min(LIMIT + 1))
            .read_to_string(&mut body)
    };
    read.map_err(|e| format!("Ollama 受信エラー: {e}"))?;
    if body.len() as u64 > LIMIT {
        return Err("Ollama の応答が大きすぎます".to_owned());
    }
    parse_ollama_tags(&body).ok_or_else(|| "Ollama の応答を読めませんでした".to_owned())
}

fn parse_http_endpoint(endpoint: &str) -> Option<SocketAddr> {
    let (scheme, rest) = endpoint.trim().split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = if let Some(tail) = authority.strip_prefix("[::1]") {
        (
            "[::1]",
            if tail.is_empty() {
                "80"
            } else {
                tail.strip_prefix(':')?
            },
        )
    } else {
        authority.split_once(':').unwrap_or((authority, "80"))
    };
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse().ok().filter(|&port| port != 0)?;
    if host == "[::1]" {
        Some(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))
    } else if host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" {
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
    } else {
        None
    }
}

fn run_cli(
    kind: &str,
    configured_exe: &str,
    model: &str,
    prompt: &str,
    cancel: &AtomicBool,
    publish: &dyn Fn(&str, AiTurnStatus),
) {
    let Some(exe) = resolve_cli(kind, configured_exe) else {
        publish(
            &format!(
                "`{kind}` CLI が見つかりません。PATH にインストールするか、設定で実行ファイルを指定してください。"
            ),
            AiTurnStatus::Error,
        );
        return;
    };

    let mut acc = String::new();
    let structured = matches!(kind, "claude" | "codex");
    let result = (|| {
        let work = structured
            .then(CliWorkDir::create)
            .transpose()
            .map_err(|e| e.to_string())?;
        let exe = std::path::absolute(exe).map_err(|e| e.to_string())?;
        let command = || {
            let mut cmd = Command::new(&exe);
            if let Some(work) = &work {
                cmd.current_dir(&work.0);
            }
            cmd
        };
        let mut cmd = command();
        let input = match kind {
            "claude" => {
                cmd.args([
                    "-p",
                    "--safe-mode",
                    "--tools",
                    "",
                    "--disallowedTools",
                    "*",
                    "--max-turns",
                    "1",
                    "--permission-mode",
                    "dontAsk",
                    "--permission-prompts",
                    "none",
                    "--no-session-persistence",
                    "--setting-sources",
                    "",
                    "--disable-slash-commands",
                    "--no-chrome",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--include-partial-messages",
                    "--system-prompt",
                    CONVERSATION_INSTRUCTION,
                ])
                .env("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1")
                .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
                Some(format!(
                    "{}\n",
                    serde_json::json!({
                        "type": "user", "message": { "role": "user", "content": prompt },
                        "parent_tool_use_id": null, "session_id": ""
                    })
                ))
            }
            "codex" => {
                let mut features = String::new();
                let Some((status, _)) =
                    drive_cli(command().args(["features", "list"]), None, cancel, |line| {
                        features.push_str(line);
                        Ok(())
                    })?
                else {
                    return Ok(None);
                };
                let supported: std::collections::HashSet<_> = features
                    .lines()
                    .filter_map(|line| {
                        let parts: Vec<_> = line.split_whitespace().collect();
                        (parts.len() >= 3 && !parts.contains(&"removed")).then(|| parts[0])
                    })
                    .collect();
                if !status.success()
                    || !supported.contains("shell_tool")
                    || !supported.contains("hooks")
                {
                    return Err("Codex CLI の安全設定を確認できませんでした。対応する版を使用してください。".to_owned());
                }
                cmd.args([
                    "exec",
                    "--ignore-user-config",
                    "--ignore-rules",
                    "--sandbox",
                    "read-only",
                    "--skip-git-repo-check",
                    "--ephemeral",
                    "--color",
                    "never",
                    "--json",
                ]);
                for config in [
                    "model_provider=\"openai\"",
                    "forced_login_method=\"chatgpt\"",
                    "approval_policy=\"never\"",
                    "sandbox_mode=\"read-only\"",
                    "web_search=\"disabled\"",
                    "project_doc_max_bytes=0",
                    "mcp_servers={}",
                    "check_for_update_on_startup=false",
                    "analytics.enabled=false",
                ] {
                    cmd.args(["-c", config]);
                }
                cmd.arg("-c").arg(format!(
                    "developer_instructions=\"{CONVERSATION_INSTRUCTION}\""
                ));
                for feature in [
                    "shell_tool",
                    "unified_exec",
                    "hooks",
                    "memories",
                    "plugins",
                    "apps",
                    "browser_use",
                    "browser_use_external",
                    "computer_use",
                    "image_generation",
                    "multi_agent",
                    "multi_agent_v2",
                    "view_image",
                    "in_app_browser",
                    "code_mode_host",
                    "skill_mcp_dependency_install",
                    "skill_search",
                ] {
                    if supported.contains(feature) {
                        cmd.args(["--disable", feature]);
                    }
                }
                Some(prompt.to_owned())
            }
            _ => {
                cmd.arg("-p").arg(prompt);
                None
            }
        };
        if structured && !model.is_empty() {
            cmd.args(["--model", model]);
        }
        if kind == "codex" {
            cmd.arg("-");
        }
        let mut completed = !structured;
        let status = drive_cli(&mut cmd, input, cancel, |line| {
            let previous = acc.len();
            if !structured {
                acc.push_str(line);
            } else if !line.trim().is_empty() {
                handle_cli_event(kind, line, &mut acc, &mut completed)?;
            }
            if acc.len() != previous && (!structured || !completed) {
                publish(&acc, AiTurnStatus::Streaming);
            }
            Ok(())
        })?;
        match status {
            None => Ok(None),
            Some((status, _)) if status.success() && completed => Ok(Some(())),
            Some((status, _)) if status.success() => Err("応答が完了前に途切れました。".to_owned()),
            Some((status, stderr)) if stderr.trim().is_empty() => {
                Err(format!("終了コード {:?} で失敗しました。", status.code()))
            }
            Some((_, stderr)) => Err(stderr.trim().to_owned()),
        }
    })();

    match result {
        Ok(None) => publish(&acc, AiTurnStatus::Stopped),
        Ok(Some(())) => {
            let trimmed = acc.trim();
            publish(
                if trimmed.is_empty() {
                    "応答が空でした。"
                } else {
                    trimmed
                },
                AiTurnStatus::Done,
            );
        }
        Err(error) => publish(&format!("`{kind}` エラー: {error}"), AiTurnStatus::Error),
    }
}

fn handle_cli_event(
    kind: &str,
    line: &str,
    acc: &mut String,
    completed: &mut bool,
) -> Result<(), String> {
    let protocol_error =
        || "AI の応答を確認できませんでした。CLI の版と設定を確認してください。".to_owned();
    let tool_error = || "AI が道具を使おうとしたため停止しました。".to_owned();
    let frame = serde_json::from_str::<Value>(line).map_err(|_| protocol_error())?;
    let event_type = frame["type"].as_str().ok_or_else(protocol_error)?;
    if kind == "claude" {
        let is_tool =
            |value: &Value| matches!(value["type"].as_str(), Some("tool_use" | "server_tool_use"));
        match event_type {
            "system"
                if ["tools", "mcp_servers"]
                    .iter()
                    .any(|key| frame[key].as_array().is_some_and(|list| !list.is_empty())) =>
            {
                return Err(tool_error());
            }
            "stream_event" => {
                let event = &frame["event"];
                if is_tool(&event["content_block"]) {
                    return Err(tool_error());
                }
                if event["delta"]["type"] == "text_delta" {
                    acc.push_str(event["delta"]["text"].as_str().unwrap_or_default());
                }
            }
            "assistant" => {
                if let Some(blocks) = frame["message"]["content"].as_array() {
                    if blocks.iter().any(is_tool) {
                        return Err(tool_error());
                    }
                    if acc.is_empty() {
                        for block in blocks.iter().filter(|block| block["type"] == "text") {
                            acc.push_str(block["text"].as_str().unwrap_or_default());
                        }
                    }
                }
            }
            "result" if frame["is_error"] == false => {
                if let Some(answer) = frame["result"].as_str().filter(|answer| !answer.is_empty()) {
                    answer.clone_into(acc);
                }
                *completed = true;
            }
            "result" | "error" => return Err(protocol_error()),
            "control_request" => return Err(tool_error()),
            _ => {}
        }
    } else {
        if let Some(item) = frame.get("item") {
            match item["type"].as_str() {
                Some("agent_message") if event_type == "item.completed" => {
                    if !acc.is_empty() {
                        acc.push_str("\n\n");
                    }
                    acc.push_str(item["text"].as_str().unwrap_or_default());
                }
                Some("agent_message" | "reasoning" | "userMessage") => {}
                _ => return Err(tool_error()),
            }
        }
        match event_type {
            "turn.completed" => *completed = true,
            "turn.failed" | "error" => return Err(protocol_error()),
            _ => {}
        }
    }
    Ok(())
}

struct CliWorkDir(PathBuf);

impl CliWorkDir {
    fn create() -> std::io::Result<Self> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(std::io::Error::other)?
            .as_nanos();
        let path = env::temp_dir().join(format!("friday-ai-{}-{stamp}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for CliWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

#[cfg(windows)]
mod cli_job {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::ptr;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        per_process_time: i64,
        per_job_time: i64,
        flags: u32,
        minimum_working_set: usize,
        maximum_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io_counters: [u64; 6],
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
        fn SetInformationJobObject(
            job: RawHandle,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: RawHandle) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    pub(super) fn spawn(command: &mut Command) -> io::Result<(Child, OwnedHandle)> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
        const EXTENDED_LIMIT_INFORMATION: i32 = 9;

        // SAFETY: Null arguments create an anonymous, non-inheritable job.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: A successful CreateJobObjectW gives us a unique handle to own.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let limits = ExtendedLimits {
            basic: BasicLimits {
                flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: The live job handle and C-layout limits match the information class.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                EXTENDED_LIMIT_INFORMATION,
                (&raw const limits).cast(),
                std::mem::size_of::<ExtendedLimits>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // Assign before the suspended process can launch a child outside the job.
        let mut child = command
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .spawn()?;
        // SAFETY: Both owned handles remain live for the operation.
        let assigned =
            unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) };
        if assigned == 0 {
            let error = io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        // SAFETY: The owned full-access process handle targets only this suspended child.
        let status = unsafe { NtResumeProcess(child.as_raw_handle()) };
        if status < 0 {
            // SAFETY: Converts the returned NTSTATUS with no pointer arguments.
            let error =
                io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32);
            drop(job);
            let _ = child.wait();
            return Err(error);
        }
        Ok((child, job))
    }
}

fn drive_cli(
    cmd: &mut Command,
    input: Option<String>,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str) -> Result<(), String>,
) -> Result<Option<(ExitStatus, String)>, String> {
    enum Output {
        Line(String),
        Stderr(String),
        Error(std::io::Error),
    }

    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    // Strip sensitive API-key environment variables from AI CLI subprocesses (matching Friday `AiPolicy`).
    for (key, _) in env::vars() {
        let upper = key.to_ascii_uppercase();
        if upper.starts_with("ANTHROPIC_")
            || upper.starts_with("OPENAI_")
            || upper.starts_with("GEMINI_")
            || upper.starts_with("AZURE_OPENAI_")
            || upper == "GOOGLE_API_KEY"
        {
            cmd.env_remove(&key);
        }
    }
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    let (mut child, job) =
        cli_job::spawn(cmd).map_err(|error| format!("CLI の開始に失敗しました: {error}"))?;
    #[cfg(windows)]
    let mut job = Some(job);
    #[cfg(not(windows))]
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let (send, receive) = mpsc::sync_channel(16);
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let send = send.clone();
        thread::spawn(move || {
            if let Err(e) = stdin.write_all(input.as_bytes())
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                let _ = send.send(Output::Error(e));
            }
        });
    }
    let stderr = child.stderr.take().expect("piped stderr");
    let stderr_sender = send.clone();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut limited = stderr.take(16_384);
        let _ = limited.read_to_end(&mut bytes);
        let _ = std::io::copy(&mut limited.into_inner(), &mut std::io::sink());
        let _ = stderr_sender.send(Output::Stderr(String::from_utf8_lossy(&bytes).into_owned()));
    });
    let stdout = child.stdout.take().expect("piped stdout");
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let message = match reader.read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => Output::Line(String::from_utf8_lossy(&bytes).into_owned()),
                Err(e) => {
                    let _ = send.send(Output::Error(e));
                    break;
                }
            };
            if send.send(message).is_err() {
                break;
            }
        }
    });

    let poll = Duration::from_millis(50);
    let mut stderr = String::new();
    let mut status = None;
    let result = loop {
        if cancel.load(Ordering::Acquire) {
            break Ok(None);
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    status = Some(exit);
                    #[cfg(windows)]
                    drop(job.take());
                }
                Ok(None) => {}
                Err(error) => break Err(error.to_string()),
            }
        }
        match receive.recv_timeout(poll) {
            Ok(Output::Line(line)) => {
                if let Err(error) = on_line(&line) {
                    break Err(error);
                }
            }
            Ok(Output::Stderr(message)) => stderr = message,
            Ok(Output::Error(error)) => break Err(error.to_string()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(status) = status {
                    return Ok(Some((status, stderr)));
                }
                thread::sleep(poll);
            }
        }
    };
    #[cfg(windows)]
    drop(job.take());
    #[cfg(not(windows))]
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(question: &str, answer: &str, status: AiTurnStatus) -> AiTurn {
        AiTurn {
            question: question.to_owned(),
            answer_markdown: answer.to_owned(),
            provider: "Claude".to_owned(),
            status,
        }
    }

    #[test]
    fn late_updates_are_ignored_after_clear_and_pending_updates_coalesce() {
        let mut runner = AiRunner::new(None);
        let old = TurnKey {
            generation: runner.generation,
            turn_id: 1,
        };
        runner.turn_id = old.turn_id;
        runner.mailbox.lock().unwrap().begin(old);
        let mut turns = vec![turn("old", "", AiTurnStatus::Sending)];
        runner.clear(&mut turns);

        let current = TurnKey {
            generation: runner.generation,
            turn_id: 2,
        };
        runner.mailbox.lock().unwrap().begin(current);
        turns.push(turn("new", "", AiTurnStatus::Sending));
        {
            let mut mailbox = runner.mailbox.lock().unwrap();
            assert!(!mailbox.publish(old, "late", AiTurnStatus::Streaming));
            assert!(!mailbox.publish(old, "late stop", AiTurnStatus::Stopped));
            assert!(!mailbox.publish(old, "late completion", AiTurnStatus::Done));
            assert!(mailbox.publish(current, "partial", AiTurnStatus::Streaming));
            assert!(mailbox.publish(current, "latest", AiTurnStatus::Streaming));
        }
        assert!(runner.poll_updates(&mut turns));
        assert_eq!(turns[0].answer_markdown, "latest");
        assert!(!runner.poll_updates(&mut turns));
        {
            let mut mailbox = runner.mailbox.lock().unwrap();
            assert!(mailbox.publish(current, "final", AiTurnStatus::Done));
            assert!(!mailbox.publish(current, "late stream", AiTurnStatus::Streaming));
        }
        assert!(runner.poll_updates(&mut turns));
        assert_eq!(turns[0].status, AiTurnStatus::Done);
        assert_eq!(turns[0].answer_markdown, "final");
    }

    #[test]
    fn a_follow_up_carries_the_finished_exchanges() {
        assert_eq!(prompt_for(&[], " 最初 "), " 最初 ");
        let history = [
            turn("一つ目", "答え1", AiTurnStatus::Done),
            turn("失敗", "エラー", AiTurnStatus::Error),
            turn("止めた", "途中", AiTurnStatus::Stopped),
        ];
        assert_eq!(
            prompt_for(&history, "次は？"),
            "これまでの会話です。続けて、最後の質問に答えてください。\n\
             \n[質問]\n一つ目\n\n[回答]\n答え1\n\
             \n[質問]\n止めた\n\n[回答]\n途中\n\
             \n[最後の質問]\n次は？"
        );
        // The oldest exchange goes first when the whole is too long.
        let long = "あ".repeat(31_990);
        let history = [
            turn("古い", &long, AiTurnStatus::Done),
            turn("新しい", "短い", AiTurnStatus::Done),
        ];
        let prompt = prompt_for(&history, "質問");
        assert!(
            !prompt.contains("古い") && prompt.contains("新しい"),
            "{}",
            prompt.chars().take(60).collect::<String>()
        );
        assert_eq!(
            prompt_for(
                &[turn("q", &"あ".repeat(32_000), AiTurnStatus::Done)],
                "質問"
            ),
            "質問"
        );
    }

    #[test]
    fn browser_hand_off_never_puts_the_question_in_the_url() {
        for provider in ["chatgpt", "copilot", "gemini", "chatgpt-web", "copilot-web"] {
            assert!(!browser_ai_url(provider).contains('?'), "{provider}");
        }
    }

    #[test]
    fn parses_provider_mentions_and_keeps_regular_prompts() {
        assert_eq!(
            split_provider_mention("@ollama Rust を要約して"),
            (Some("ollama"), "Rust を要約して")
        );
        assert_eq!(
            split_provider_mention("@CLAUDE hello world"),
            (Some("claude"), "hello world")
        );
        assert_eq!(split_provider_mention("普通の質問"), (None, "普通の質問"));
        assert_eq!(split_provider_mention("@ollama"), (None, "@ollama"));
    }

    #[cfg(windows)]
    #[test]
    fn job_fixture() {
        match env::var("FRIDAY_BACKEND_JOB_TEST").as_deref() {
            Ok("parent") => {
                let mut descendant = Command::new(env::current_exe().unwrap())
                    .args(["--exact", "ai::tests::job_fixture", "--nocapture"])
                    .env("FRIDAY_BACKEND_JOB_TEST", "descendant")
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap();
                println!("descendant:{}", descendant.id());
                std::io::stdout().flush().unwrap();
                let _ = descendant.wait();
            }
            Ok("descendant") => thread::sleep(Duration::from_secs(60)),
            _ => {}
        }
    }

    #[cfg(windows)]
    #[test]
    fn job_close_terminates_the_entire_spawned_process_tree() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
            fn WaitForSingleObject(handle: RawHandle, timeout: u32) -> u32;
        }
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--exact", "ai::tests::job_fixture", "--nocapture"])
            .env("FRIDAY_BACKEND_JOB_TEST", "parent")
            .stdout(Stdio::piped());
        let (mut child, job) = cli_job::spawn(&mut command).unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(pid) = line.strip_prefix("descendant:") {
                    let _ = send.send(pid.parse::<u32>().unwrap());
                    return;
                }
            }
        });
        let pid = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        // SAFETY: Requests only synchronization rights to the observed descendant process.
        let raw = unsafe { OpenProcess(0x0010_0000, 0, pid) } as RawHandle;
        assert!(!raw.is_null());
        // SAFETY: OpenProcess returned a live owned handle.
        let descendant = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: The process handle remains live and zero is a non-blocking wait.
        let before = unsafe { WaitForSingleObject(descendant.as_raw_handle(), 0) };
        assert_eq!(before, 258);
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        child.wait().unwrap();
        // SAFETY: The process handle remains live across the bounded wait.
        let after = unsafe { WaitForSingleObject(descendant.as_raw_handle(), 5000) };
        assert_eq!(after, 0);
        reader.join().unwrap();
    }

    #[test]
    fn ollama_accepts_only_explicit_http_loopback_endpoints() {
        for (input, addr) in [
            ("http://127.0.0.1:11434", "127.0.0.1:11434"),
            ("HTTP://LocalHost:8080/", "127.0.0.1:8080"),
            ("http://[::1]:11434", "[::1]:11434"),
            ("http://[::1]/", "[::1]:80"),
        ] {
            assert_eq!(parse_http_endpoint(input), Some(addr.parse().unwrap()));
        }
        for input in [
            "https://localhost",
            "http://::1/",
            "http://192.0.2.1",
            "http://127.0.0.2",
            "http://127.1",
            "http://localhost.example",
            "http://localhost@192.0.2.1",
            "http://localhost:80/v1",
            "http://127.0.0.1?",
            "http://localhost#",
            "http://[::1%2]",
            "http://localhost:0",
        ] {
            assert_eq!(parse_http_endpoint(input), None, "{input}");
        }
    }

    #[test]
    fn ollama_decodes_multiple_lines_and_split_utf8_across_http_chunks() {
        let body = "{\"response\":\"日\",\"done\":false}\n{\"response\":\"本\",\"done\":false}\n{\"done\":true}\n";
        let split = body.find('日').unwrap() + 1;
        let mut wire = Vec::new();
        for chunk in [&body.as_bytes()[..split], &body.as_bytes()[split..]] {
            write!(wire, "{:X};extension=yes\r\n", chunk.len()).unwrap();
            wire.extend_from_slice(chunk);
            wire.extend_from_slice(b"\r\n");
        }
        wire.extend_from_slice(b"0\r\n\r\n");
        let decoded = ChunkedBody {
            reader: wire.as_slice(),
            remaining: 0,
            needs_crlf: false,
            finished: false,
        };
        let updates = std::cell::RefCell::new(Vec::new());
        stream_ollama_response(
            BufReader::new(decoded),
            &AtomicBool::new(false),
            &|text, status| {
                updates.borrow_mut().push((text.to_owned(), status));
            },
        );
        assert_eq!(
            updates.into_inner(),
            [
                ("日".to_owned(), AiTurnStatus::Streaming),
                ("日本".to_owned(), AiTurnStatus::Streaming),
                ("日本".to_owned(), AiTurnStatus::Done),
            ]
        );
    }

    #[test]
    fn ollama_reads_chat_message_content() {
        let body = "{\"message\":{\"role\":\"assistant\",\"content\":\"こん\"},\"done\":false}
{\"message\":{\"role\":\"assistant\",\"content\":\"にちは\"},\"done\":false}
{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true}
";
        let updates = std::cell::RefCell::new(Vec::new());
        stream_ollama_response(body.as_bytes(), &AtomicBool::new(false), &|text, status| {
            updates.borrow_mut().push((text.to_owned(), status));
        });
        assert_eq!(
            updates.into_inner().last().cloned(),
            Some(("こんにちは".to_owned(), AiTurnStatus::Done))
        );
    }

    #[test]
    fn ollama_preserves_partial_answer_and_reports_premature_end() {
        let first = b"{\"response\":\"partial\",\"done\":false}\n";
        let mut wire = format!("{:X}\r\n", first.len()).into_bytes();
        wire.extend_from_slice(first);
        wire.extend_from_slice(b"\r\n10\r\n{\"done");
        let truncated = ChunkedBody {
            reader: wire.as_slice(),
            remaining: 0,
            needs_crlf: false,
            finished: false,
        };
        for reader in [
            Box::new(first.as_slice()) as Box<dyn BufRead>,
            Box::new(BufReader::new(truncated)),
        ] {
            let updates = std::cell::RefCell::new(Vec::new());
            stream_ollama_response(reader, &AtomicBool::new(false), &|text, status| {
                updates.borrow_mut().push((text.to_owned(), status))
            });
            let updates = updates.into_inner();
            assert_eq!(updates[0], ("partial".to_owned(), AiTurnStatus::Streaming));
            assert_eq!(updates[1].1, AiTurnStatus::Error);
            assert!(updates[1].0.starts_with("partial\n\nOllama"));
        }
    }

    #[test]
    fn automatic_provider_follows_csharp_order() {
        let off = AiConfig {
            ollama_enabled: false,
            claude_enabled: false,
            codex_enabled: false,
            gemini_enabled: false,
            chatgpt_enabled: false,
            copilot_enabled: false,
            default_provider: String::new(),
            ..AiConfig::default()
        };
        let cfg = AiConfig {
            ollama_enabled: true,
            chatgpt_enabled: true,
            gemini_enabled: true,
            ..off.clone()
        };
        assert_eq!(cfg.effective_default(), "ollama");
        let cfg = AiConfig {
            copilot_enabled: true,
            chatgpt_enabled: true,
            ..off.clone()
        };
        assert_eq!(cfg.effective_default(), "chatgpt");
        // Gemini is never chosen automatically.
        let cfg = AiConfig {
            gemini_enabled: true,
            ..off.clone()
        };
        assert_eq!(cfg.effective_default(), "");
        let cfg = AiConfig {
            default_provider: "gemini".to_owned(),
            ..off
        };
        assert_eq!(cfg.effective_default(), "gemini");
    }

    #[test]
    fn ai_turns_reject_disabled_global_and_provider_settings() {
        let mut runner = AiRunner::new(None);
        let cfg = AiConfig {
            default_provider: "ollama".to_owned(),
            chatgpt_enabled: true,
            ..AiConfig::default()
        };
        let mut turns = Vec::new();
        runner.start_turn(false, &cfg, "@chatgpt example", &mut turns);
        runner.start_turn(true, &cfg, "@copilot example", &mut turns);
        runner.start_turn(true, &cfg, "example", &mut turns);
        assert_eq!(turns.len(), 3);
        assert!(turns.iter().all(|turn| turn.status == AiTurnStatus::Error));
        assert!(turns[0].answer_markdown.contains("AI は無効"));
        assert!(turns[1].answer_markdown.contains("Copilot は無効"));
        assert!(
            turns[2]
                .answer_markdown
                .contains("Ollama (llama3.1) は無効")
        );
        assert!(!runner.poll_updates(&mut turns));
    }

    #[test]
    fn safe_cli_streams_render_reply_text_and_reject_tool_events() {
        let mut answer = String::new();
        let mut completed = false;
        handle_cli_event(
            "claude",
            r#"{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"一部"}}}"#,
            &mut answer,
            &mut completed,
        )
        .unwrap();
        assert_eq!(answer, "一部");
        assert!(!completed);
        handle_cli_event(
            "claude",
            r#"{"type":"result","is_error":false,"result":"全文"}"#,
            &mut answer,
            &mut completed,
        )
        .unwrap();
        assert_eq!(answer, "全文");
        assert!(completed);

        answer.clear();
        completed = false;
        handle_cli_event(
            "codex",
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"返答"}}"#,
            &mut answer,
            &mut completed,
        )
        .unwrap();
        assert_eq!(answer, "返答");
        assert!(
            handle_cli_event(
                "codex",
                r#"{"type":"item.started","item":{"type":"command_execution"}}"#,
                &mut answer,
                &mut completed
            )
            .is_err()
        );
        assert!(!completed);
        handle_cli_event(
            "codex",
            r#"{"type":"turn.completed"}"#,
            &mut answer,
            &mut completed,
        )
        .unwrap();
        assert!(completed);
    }

    #[test]
    fn cli_drains_stderr_and_cancels_while_waiting_for_stdout() {
        const CHILD_MODE: &str = "FRIDAY_BACKEND_TEST_CLI_CHILD";
        match env::var(CHILD_MODE).as_deref() {
            Ok("stderr") => {
                std::io::stderr()
                    .lock()
                    .write_all(&vec![b'e'; 256 * 1024])
                    .unwrap();
                println!("stdout after stderr");
                return;
            }
            Ok("silent") => {
                println!("ready to cancel");
                thread::sleep(Duration::from_secs(3));
                return;
            }
            _ => {}
        }
        let child = |mode| {
            let mut cmd = Command::new(env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "ai::tests::cli_drains_stderr_and_cancels_while_waiting_for_stdout",
                "--nocapture",
            ])
            .env(CHILD_MODE, mode);
            cmd
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let deadline = Arc::clone(&cancel);
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(10));
            deadline.store(true, Ordering::Release);
        });
        let mut output = String::new();
        let (status, errors) = drive_cli(&mut child("stderr"), None, &cancel, |line| {
            output.push_str(line);
            Ok(())
        })
        .unwrap()
        .expect("the child should finish without timing out");
        assert!(status.success());
        assert_eq!(errors.len(), 16_384);
        assert!(output.contains("stdout after stderr"));

        let start = std::time::Instant::now();
        let stopped = drive_cli(&mut child("silent"), None, &cancel, |line| {
            if line.contains("ready to cancel") {
                cancel.store(true, Ordering::Release);
            }
            Ok(())
        })
        .unwrap();
        assert!(stopped.is_none());
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn ai_config_roundtrips_with_raw_json_without_clobbering_unknown_keys() {
        let mut raw: Map<String, Value> = serde_json::from_str(
            r#"{
                "ai": {
                    "defaultProvider": "ollama",
                    "keepWarmMinutes": 10,
                    "providers": {
                        "ollama": { "enabled": true, "model": "qwen2.5", "endpoint": "http://127.0.0.1:11434" },
                        "claude": { "enabled": false, "executable": "" }
                    }
                }
            }"#,
        )
        .unwrap();
        let mut cfg = AiConfig::from_raw(&raw);
        assert_eq!(cfg.default_provider, "ollama");
        assert!(cfg.ollama_enabled);
        assert_eq!(cfg.ollama_model, "qwen2.5");
        assert!(!cfg.claude_enabled);

        cfg.set_enabled("claude", true);
        cfg.default_provider = "claude".to_owned();
        cfg.write_to_raw(&mut raw);

        assert_eq!(raw["ai"]["keepWarmMinutes"], 10);
        assert_eq!(raw["ai"]["defaultProvider"], "claude");
        assert_eq!(raw["ai"]["providers"]["claude"]["enabled"], true);
        assert_eq!(raw["ai"]["providers"]["ollama"]["model"], "qwen2.5");
    }

    #[test]
    fn audit_m20_model_choices_hidden_models_and_locations_roundtrip() {
        let mut raw: Map<String, Value> = serde_json::from_str(
            r#"{ "ai": { "providers": {
                "ollama": { "enabled": true, "model": "qwen2.5", "hiddenModels": ["phi3"] },
                "claude": { "enabled": true }
            } } }"#,
        )
        .unwrap();
        let mut cfg = AiConfig::from_raw(&raw);
        assert_eq!(cfg.hidden_models["ollama"], vec!["phi3".to_owned()]);

        let mut listed = std::collections::BTreeMap::new();
        listed.insert(
            "ollama".to_owned(),
            vec!["llama3.1".to_owned(), "phi3".to_owned()],
        );
        let choices = cfg.model_choices("ollama", &listed);
        let titles: Vec<&str> = choices.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "自動",
                "Claude · 既定",
                "Ollama · 既定",
                "Ollama · llama3.1",
                "Ollama · qwen2.5",
            ]
        );
        // The chosen (unlisted) model is the selected one.
        assert!(choices[4].selected);
        assert_eq!(choices.iter().filter(|c| c.selected).count(), 1);
        assert!(cfg.model_choices("", &listed)[0].selected);

        // The chosen model can never be hidden.
        cfg.set_model_hidden("ollama", "qwen2.5", true);
        assert!(cfg.model_visible("ollama", "qwen2.5"));
        cfg.set_model_hidden("ollama", "phi3", false);
        cfg.set_model_hidden("ollama", "llama3.1", true);
        assert!(!cfg.model_visible("ollama", "llama3.1"));

        assert!(
            cfg.set_location("ollama", "http://example.com:11434")
                .is_err()
        );
        cfg.set_location("ollama", " http://localhost:11500 ")
            .unwrap();
        cfg.set_location("claude", r"C:\tools\claude.exe").unwrap();
        cfg.write_to_raw(&mut raw);
        let ollama = &raw["ai"]["providers"]["ollama"];
        assert_eq!(ollama["endpoint"], "http://localhost:11500");
        assert_eq!(ollama["model"], "qwen2.5");
        assert_eq!(ollama["hiddenModels"], serde_json::json!(["llama3.1"]));
        assert_eq!(
            raw["ai"]["providers"]["claude"]["executable"],
            r"C:\tools\claude.exe"
        );
        assert_eq!(raw["ai"]["providers"]["claude"]["model"], "");
        // An empty endpoint goes back to the default.
        cfg.set_location("ollama", "").unwrap();
        assert_eq!(cfg.ollama_endpoint, AiConfig::default().ollama_endpoint);
    }

    #[test]
    fn audit_m20_ollama_tags_skip_remote_and_cloud_models() {
        let body = r#"{"models":[
            {"name":"llama3.1:latest"},
            {"name":"gpt-oss:120b-cloud"},
            {"name":"remote","remote_host":"https://ollama.com"},
            {"name":"llama3.1:latest"},
            {"name":"qwen2.5","remote_model":null}
        ]}"#;
        assert_eq!(
            parse_ollama_tags(body).unwrap(),
            vec!["llama3.1:latest".to_owned(), "qwen2.5".to_owned()]
        );
        assert!(parse_ollama_tags(r#"{"error":"x"}"#).is_none());
        assert!(parse_ollama_tags(r#"{"models":[{"name":""}]}"#).is_none());
    }

    #[test]
    fn audit_m20_fetches_ollama_tags_over_local_http() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let n = socket.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..n]).starts_with("GET /api/tags "));
            let body = r#"{"models":[{"name":"mistral"}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            );
            socket.write_all(reply.as_bytes()).unwrap();
        });
        let models = fetch_ollama_models(&format!("http://127.0.0.1:{port}")).unwrap();
        server.join().unwrap();
        assert_eq!(models, vec!["mistral".to_owned()]);
    }

    #[test]
    fn ollama_rejects_remote_cloud_model_responses_and_oversized_prompts() {
        let cancel = AtomicBool::new(false);
        let updates = Mutex::new(Vec::new());
        let body =
            "{\"response\":\"hi\",\"remote_host\":\"https://cloud.example\",\"done\":true}\n";
        stream_ollama_response(std::io::Cursor::new(body), &cancel, &|text, status| {
            updates.lock().unwrap().push((text.to_owned(), status));
        });
        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].1, AiTurnStatus::Error);
        assert!(updates[0].0.contains("クラウドモデル"));

        let mut runner = AiRunner::new(None);
        let cfg = AiConfig {
            ollama_enabled: true,
            default_provider: "ollama".to_owned(),
            ..AiConfig::default()
        };
        let mut turns = Vec::new();
        let long_prompt = "あ".repeat(32_001);
        runner.start_turn(true, &cfg, &long_prompt, &mut turns);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].status, AiTurnStatus::Error);
        assert!(turns[0].answer_markdown.contains("32,000"));
    }
}
