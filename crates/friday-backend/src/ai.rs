//! Real non-blocking AI provider engine for Friday (`Ollama` HTTP streaming, local CLI providers
//! `claude` / `codex` / `gemini`, and browser fallbacks `chatgpt` / `gemini`).
//!
//! Zero external HTTP crates, zero startup I/O, and zero idle polling: requests run on a scoped
//! background thread per turn, stream chunks back via a lock-guarded buffer, and fire the host's
//! one-shot `wake` callback only when new text or completion arrives.

use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use friday_core::models::{AiProviderSummary, AiTurn, AiTurnStatus, TileTone};
use serde_json::{Map, Value};

use crate::win32;

type Wake = Arc<dyn Fn() + Send + Sync>;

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
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            default_provider: String::new(),
            ollama_enabled: false,
            ollama_model: "llama3.1".to_owned(),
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
        cfg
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
            }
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
                subtitle: format!("@ollama · {} ({})", self.ollama_model, self.ollama_endpoint),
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
        for (id, on) in [
            ("ollama", self.ollama_enabled),
            ("claude", self.claude_enabled),
            ("codex", self.codex_enabled),
            ("gemini", self.gemini_enabled),
            ("chatgpt", self.chatgpt_enabled),
            ("copilot", self.copilot_enabled),
        ] {
            if on {
                return id.to_owned();
            }
        }
        String::new()
    }
}

struct TurnUpdate {
    turn_index: usize,
    answer_markdown: String,
    status: AiTurnStatus,
}

/// Manages asynchronous streaming AI requests and cancellation.
pub struct AiRunner {
    pending_updates: Arc<Mutex<Vec<TurnUpdate>>>,
    cancel: Arc<AtomicBool>,
    wake: Option<Wake>,
}

impl AiRunner {
    pub fn new(wake: Option<Wake>) -> Self {
        Self {
            pending_updates: Arc::new(Mutex::new(Vec::new())),
            cancel: Arc::new(AtomicBool::new(false)),
            wake,
        }
    }

    /// Starts a non-blocking AI turn using explicit `@provider` routing or the configured default.
    pub fn start_turn(&mut self, cfg: &AiConfig, raw_prompt: &str, turns: &mut Vec<AiTurn>) {
        let trimmed = raw_prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        // Cancel any previous in-flight turn before starting a new one.
        self.stop(turns);

        let (explicit_provider, prompt) = split_provider_mention(trimmed);
        let provider = explicit_provider
            .map(str::to_owned)
            .unwrap_or_else(|| cfg.effective_default());

        if provider.is_empty() {
            turns.push(AiTurn {
                question: trimmed.to_owned(),
                answer_markdown: "AI プロバイダーが有効になっていません。\n\n設定 → AI から Ollama / Claude / Codex / ChatGPT / Gemini を有効にするか、`@ollama 質問` のように指定してください。".to_owned(),
                provider: "Friday AI".to_owned(),
                status: AiTurnStatus::Error,
            });
            return;
        }

        let turn_index = turns.len();
        let display_provider = provider_display_name(&provider, cfg);

        // Browser-backed providers open immediately in the system browser.
        if matches!(provider.as_str(), "chatgpt" | "copilot")
            || (provider == "gemini" && resolve_cli("gemini", &cfg.gemini_executable).is_none())
        {
            let url = browser_ai_url(&provider, prompt);
            let (answer, status) = match win32::shell_open(&url) {
                Ok(()) => (
                    format!("ブラウザで {display_provider} を開きました。\n\nURL: `{url}`"),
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

        turns.push(AiTurn {
            question: prompt.to_owned(),
            answer_markdown: String::new(),
            provider: display_provider,
            status: AiTurnStatus::Sending,
        });

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        let updates = Arc::clone(&self.pending_updates);
        let wake = self.wake.clone();
        let cfg_clone = cfg.clone();
        let prompt_owned = prompt.to_owned();

        let _ = thread::Builder::new()
            .name("friday-ai-worker".to_owned())
            .spawn(move || {
                let publish = |answer: &str, status: AiTurnStatus| {
                    if let Ok(mut list) = updates.lock() {
                        list.push(TurnUpdate {
                            turn_index,
                            answer_markdown: answer.to_owned(),
                            status,
                        });
                    }
                    if let Some(ref w) = wake {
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
            });
    }

    /// Cancels any active AI generation and marks streaming turns as stopped.
    pub fn stop(&mut self, turns: &mut [AiTurn]) {
        self.cancel.store(true, Ordering::Release);
        for turn in turns.iter_mut() {
            if matches!(turn.status, AiTurnStatus::Sending | AiTurnStatus::Streaming) {
                turn.status = AiTurnStatus::Stopped;
            }
        }
    }

    /// Applies queued streaming chunks to `turns`. Returns `true` when UI should redraw.
    pub fn poll_updates(&mut self, turns: &mut [AiTurn]) -> bool {
        let drained = {
            let Ok(mut list) = self.pending_updates.lock() else {
                return false;
            };
            if list.is_empty() {
                return false;
            }
            std::mem::take(&mut *list)
        };
        let mut changed = false;
        for u in drained {
            if let Some(turn) = turns.get_mut(u.turn_index) {
                if turn.status == AiTurnStatus::Stopped && u.status != AiTurnStatus::Stopped {
                    continue;
                }
                turn.answer_markdown = u.answer_markdown;
                turn.status = u.status;
                changed = true;
            }
        }
        changed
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

fn provider_display_name(id: &str, cfg: &AiConfig) -> String {
    match id {
        "ollama" => format!("Ollama ({})", cfg.ollama_model),
        "claude" => "Claude CLI".to_owned(),
        "codex" => "Codex CLI".to_owned(),
        "gemini" => "Gemini".to_owned(),
        "chatgpt" => "ChatGPT".to_owned(),
        "copilot" => "Microsoft 365 Copilot".to_owned(),
        other => other.to_owned(),
    }
}

fn browser_ai_url(provider: &str, prompt: &str) -> String {
    let encoded = percent_encode(prompt);
    match provider {
        "chatgpt" => format!("https://chatgpt.com/?q={encoded}"),
        "copilot" => format!("https://m365.cloud.microsoft/chat/?q={encoded}"),
        _ => format!("https://gemini.google.com/app?q={encoded}"),
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Searches `PATH` (or an explicit configured path) for a CLI tool on Windows/Unix.
pub(crate) fn resolve_cli(default_name: &str, configured: &str) -> Option<String> {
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

/// Streams a local Ollama `/api/generate` response over raw HTTP/1.1 `TcpStream`.
fn run_ollama(
    cfg: &AiConfig,
    prompt: &str,
    cancel: &AtomicBool,
    publish: &dyn Fn(&str, AiTurnStatus),
) {
    let Some((host, port, base_path)) = parse_http_endpoint(&cfg.ollama_endpoint) else {
        publish(
            &format!(
                "Ollama のエンドポイントが不正です: `{}`",
                cfg.ollama_endpoint
            ),
            AiTurnStatus::Error,
        );
        return;
    };

    let addr_str = format!("{host}:{port}");
    let Ok(mut addrs) = addr_str.to_socket_addrs() else {
        publish(
            &format!("Ollama ホストを解決できませんでした: `{addr_str}`"),
            AiTurnStatus::Error,
        );
        return;
    };
    let Some(sock) = addrs.next() else {
        publish("Ollama ホストが見つかりません。", AiTurnStatus::Error);
        return;
    };

    let Ok(mut stream) = TcpStream::connect_timeout(&sock, Duration::from_secs(3)) else {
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

    let model = if cfg.ollama_model.is_empty() {
        "llama3.1"
    } else {
        cfg.ollama_model.as_str()
    };
    let body = serde_json::json!({
        "model": model,
        "prompt": prompt,
        "stream": true
    })
    .to_string();

    let path = format!("{}/api/generate", base_path.trim_end_matches('/'));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    let http_ok = status_line.contains(" 200 ");
    let mut chunked = false;
    loop {
        let mut hdr = String::new();
        match reader.read_line(&mut hdr) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if hdr == "\r\n" || hdr == "\n" {
                    break;
                }
                if hdr.to_ascii_lowercase().starts_with("transfer-encoding:")
                    && hdr.to_ascii_lowercase().contains("chunked")
                {
                    chunked = true;
                }
            }
        }
    }
    if !http_ok {
        let mut err_body = String::new();
        let _ = reader.read_to_string(&mut err_body);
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

    let mut acc = String::new();
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Acquire) {
            publish(&acc, AiTurnStatus::Stopped);
            return;
        }
        line.clear();
        let read_res = if chunked {
            read_chunked_line(&mut reader, &mut line)
        } else {
            reader.read_line(&mut line).map(|n| n > 0)
        };
        match read_res {
            Ok(true) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                    if let Some(piece) = val.get("response").and_then(Value::as_str)
                        && !piece.is_empty()
                    {
                        acc.push_str(piece);
                        publish(&acc, AiTurnStatus::Streaming);
                    }
                    if val.get("done").and_then(Value::as_bool) == Some(true) {
                        break;
                    }
                }
            }
            Ok(false) => break,
            Err(err) => {
                if acc.is_empty() {
                    publish(&format!("Ollama 受信エラー: {err}"), AiTurnStatus::Error);
                } else {
                    publish(&acc, AiTurnStatus::Done);
                }
                return;
            }
        }
    }
    if acc.is_empty() {
        publish("応答が空でした。", AiTurnStatus::Done);
    } else {
        publish(&acc, AiTurnStatus::Done);
    }
}

fn read_chunked_line<R: BufRead>(reader: &mut R, out: &mut String) -> std::io::Result<bool> {
    loop {
        let mut size_line = String::new();
        let n = reader.read_line(&mut size_line)?;
        if n == 0 {
            return Ok(false);
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        if hex.is_empty() {
            continue;
        }
        let Ok(size) = usize::from_str_radix(hex, 16) else {
            // Fall back to treating line as raw NDJSON if server didn't strictly chunk.
            out.push_str(&size_line);
            return Ok(true);
        };
        if size == 0 {
            return Ok(false);
        }
        let mut buf = vec![0u8; size];
        reader.read_exact(&mut buf)?;
        // Consume trailing CRLF after chunk payload.
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
        out.push_str(&String::from_utf8_lossy(&buf));
        return Ok(true);
    }
}

fn parse_http_endpoint(endpoint: &str) -> Option<(String, u16, String)> {
    let rest = endpoint.trim().strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_owned(), p.parse::<u16>().ok()?),
        None => (authority.to_owned(), 80),
    };
    if host.is_empty() {
        return None;
    }
    Some((host, port, path.to_owned()))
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

    let mut cmd = Command::new(&exe);
    match kind {
        "claude" => {
            cmd.arg("-p").arg(prompt);
            if !model.is_empty() {
                cmd.arg("--model").arg(model);
            }
        }
        "codex" => {
            cmd.arg("exec").arg(prompt);
            if !model.is_empty() {
                cmd.arg("--model").arg(model);
            }
        }
        "gemini" => {
            cmd.arg("-p").arg(prompt);
        }
        _ => {
            cmd.arg(prompt);
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            publish(
                &format!("`{kind}` の起動に失敗しました: {err}"),
                AiTurnStatus::Error,
            );
            return;
        }
    };

    let mut acc = String::new();
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut buf = [0u8; 512];
        loop {
            if cancel.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                publish(&acc, AiTurnStatus::Stopped);
                return;
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                    publish(&acc, AiTurnStatus::Streaming);
                }
                Err(_) => break,
            }
        }
    }

    let status = child.wait();
    if cancel.load(Ordering::Acquire) {
        publish(&acc, AiTurnStatus::Stopped);
        return;
    }
    match status {
        Ok(s) if s.success() => {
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
        Ok(s) => {
            let mut err_txt = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut err_txt);
            }
            let detail = err_txt.trim();
            let msg = if detail.is_empty() {
                format!("`{kind}` が終了コード {:?} で失敗しました。", s.code())
            } else {
                format!("`{kind}` エラー: {detail}")
            };
            publish(&msg, AiTurnStatus::Error);
        }
        Err(err) => publish(&format!("`{kind}` 実行エラー: {err}"), AiTurnStatus::Error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn parses_http_endpoint_with_port_and_base_path() {
        assert_eq!(
            parse_http_endpoint("http://127.0.0.1:11434"),
            Some(("127.0.0.1".to_owned(), 11434, String::new()))
        );
        assert_eq!(
            parse_http_endpoint("http://localhost:8080/v1"),
            Some(("localhost".to_owned(), 8080, "/v1".to_owned()))
        );
        assert_eq!(parse_http_endpoint("https://example.com"), None);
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
}
