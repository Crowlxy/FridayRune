//! Pure Palette domain rules ported 1:1 from Old Friday (`Friday.Core`):
//! - `AiQuery` (`ai `, `@claude `, `@codex `, `@local `, `@chatgpt `, `@gemini `, `@copilot `, fullwidth `＠`)
//! - `Fallbacks` (ADR-0147: section title with 72-char middle truncation, ordering, disabled filtering, verbs)
//! - `KindDescriptor` (exact OpenVerb, SectionTitle, CanReveal)
//! - `ClipboardRules.Landing` (first unpinned entry when query is empty)
//! - `PaletteRows.WithoutShortcutDuplicates` (ADR-0102 `.lnk` / `.url` deduplication)

use std::collections::{HashMap, HashSet};

use crate::models::{ClipboardEntry, ItemKind};

// ── AiQuery (Friday.Core.Ai.AiQuery) ─────────────────────────────────────────

/// Parsed Launcher AI syntax (`ai ...`, `@claude ...`, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiAsk {
    /// Target provider id (`None` = configured default provider / auto).
    pub provider: Option<String>,
    /// Trimmed question text after the trigger word and whitespace.
    pub prompt: String,
}

const AI_MENTIONS: [(&str, &str); 8] = [
    ("claude", "claude"),
    ("codex", "codex"),
    ("local", "ollama"),
    ("chatgpt", "chatgpt"),
    ("chatgpt-web", "chatgpt-web"),
    ("gemini", "gemini"),
    ("copilot", "copilot"),
    ("copilot-web", "copilot-web"),
];

/// Parses Launcher AI query prefixes (`ai `, `@claude `, `@local `, fullwidth `＠`, etc.).
/// Returns `None` when AI is disabled or the trigger is not followed by whitespace.
pub fn parse_ai_query(query: &str, ai_enabled: bool) -> Option<AiAsk> {
    if !ai_enabled {
        return None;
    }
    let trimmed = query.trim_start();
    let normalized;
    let text = if let Some(rest) = trimmed.strip_prefix('＠') {
        normalized = format!("@{rest}");
        normalized.as_str()
    } else {
        trimmed
    };
    if let Some(plain) = rest_after_word(text, "ai") {
        return Some(AiAsk {
            provider: None,
            prompt: plain.to_owned(),
        });
    }
    for (name, provider) in AI_MENTIONS {
        let prefix = format!("@{name}");
        if let Some(rest) = rest_after_word(text, &prefix) {
            return Some(AiAsk {
                provider: Some(provider.to_owned()),
                prompt: rest.to_owned(),
            });
        }
    }
    None
}

fn rest_after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    if !head.eq_ignore_ascii_case(word) {
        return None;
    }
    let after = text.get(word.len()..)?;
    let mut chars = after.chars();
    let ws = chars.next()?;
    if !ws.is_whitespace() {
        return None;
    }
    Some(chars.as_str().trim())
}

/// Whether `provider` hands the question off to a web browser (copy + open browser).
/// ChatGPT and Microsoft 365 Copilot answer in Friday only with their sign-in (audit H11, not
/// ported), so they hand off too.
pub fn is_browser_ai_provider(provider: Option<&str>) -> bool {
    matches!(
        provider,
        Some("gemini" | "chatgpt" | "chatgpt-web" | "copilot" | "copilot-web")
    )
}

/// Display name for an AI provider id (`None` or unknown -> `"AI"`).
pub fn ai_provider_name(provider: Option<&str>) -> &'static str {
    match provider {
        Some("claude") => "Claude",
        Some("codex") => "Codex",
        Some("ollama") => "Ollama",
        Some("chatgpt" | "chatgpt-web") => "ChatGPT",
        Some("gemini") => "Gemini",
        Some("copilot" | "copilot-web") => "Microsoft 365 Copilot",
        _ => "AI",
    }
}

/// Target display name shown in the Launcher AI row (`AiQuery.Target`).
pub fn ai_ask_target(ask: &AiAsk, default_provider: &str) -> &'static str {
    if let Some(p) = ask.provider.as_deref() {
        return ai_provider_name(Some(p));
    }
    let def = default_provider.trim().to_ascii_lowercase();
    if def.is_empty() {
        ai_provider_name(None)
    } else {
        ai_provider_name(Some(def.as_str()))
    }
}

/// Row title for a Launcher AI ask entry (`AiQuery.AskTitle`).
pub fn ai_ask_title(ask: &AiAsk, default_provider: &str) -> String {
    let target = ai_ask_target(ask, default_provider);
    if is_browser_ai_provider(ask.provider.as_deref()) {
        format!("質問をコピーして {target} を開く")
    } else {
        format!("{target} に聞く")
    }
}

// ── Fallbacks (Friday.Core.Palette.Fallbacks, ADR-0147) ──────────────────────

pub const FALLBACK_WEB_SEARCH_ID: &str = "web-search";
pub const FALLBACK_FILE_SEARCH_ID: &str = "file-search";
pub const FALLBACK_AI_ID: &str = "ai";
pub const FALLBACK_TITLE_QUERY_LIMIT: usize = 72;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FallbackKind {
    WebSearch,
    FileSearch,
    Quicklink,
    Ai,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackEntry {
    pub id: String,
    pub kind: FallbackKind,
    pub title: String,
    pub link: Option<String>,
}

/// Quicklink fallback ID matching C# `Fallbacks.QuicklinkId`: `"ql:{path}"`.
pub fn fallback_quicklink_id(path: &str) -> String {
    format!("ql:{path}")
}

/// Section header for fallbacks: `"「{q}」を次で使う"`, middle-truncated at `limit` chars with `…`.
pub fn fallback_section_title(query: &str, limit: usize) -> String {
    let q = query.trim();
    let chars: Vec<char> = q.chars().collect();
    if chars.len() > limit && limit >= 3 {
        let head = limit / 2;
        let tail = limit - head - 1;
        let head_str: String = chars[..head].iter().collect();
        let tail_str: String = chars[chars.len() - tail..].iter().collect();
        format!("「{head_str}…{tail_str}」を次で使う")
    } else {
        format!("「{q}」を次で使う")
    }
}

/// Orders `available` fallbacks by `stored_order` (unknown/removed IDs skipped; new ones appended),
/// then filters out any IDs in `disabled`.
/// C# `Fallbacks.Move`: swaps `id` with its neighbour `delta` away in the shown order and
/// returns the whole order, so destinations added later keep their place.
pub fn move_fallback(shown: &[String], id: &str, delta: isize) -> Vec<String> {
    let mut ids = shown.to_vec();
    if let Some(from) = ids.iter().position(|i| i == id)
        && let Some(to) = from.checked_add_signed(delta)
        && to < ids.len()
    {
        ids.swap(from, to);
    }
    ids
}

pub fn order_and_filter_fallbacks(
    available: Vec<FallbackEntry>,
    stored_order: &[String],
    disabled: &[String],
) -> Vec<FallbackEntry> {
    let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
    let mut remaining: HashMap<String, FallbackEntry> = HashMap::new();
    let mut original_ids = Vec::with_capacity(available.len());
    for entry in available {
        if !remaining.contains_key(&entry.id) {
            original_ids.push(entry.id.clone());
            remaining.insert(entry.id.clone(), entry);
        }
    }
    let mut result = Vec::new();
    for id in stored_order {
        if let Some(entry) = remaining.remove(id)
            && !disabled_set.contains(entry.id.as_str())
        {
            result.push(entry);
        }
    }
    for id in original_ids {
        if let Some(entry) = remaining.remove(&id)
            && !disabled_set.contains(entry.id.as_str())
        {
            result.push(entry);
        }
    }
    result
}

/// Footer primary verb for a fallback row (`Fallbacks.OpenVerb`).
pub fn fallback_open_verb(kind: FallbackKind) -> &'static str {
    match kind {
        FallbackKind::WebSearch => "Web で検索",
        FallbackKind::FileSearch => "ファイルを検索",
        FallbackKind::Ai => "AI に聞く",
        FallbackKind::Quicklink => "Quicklink を開く",
    }
}

/// Web search fallback row title matching C# `WebSearch.Title`.
pub fn web_search_fallback_title(engine: &str) -> String {
    let name = match engine.trim().to_ascii_lowercase().as_str() {
        "" | "google" => "Google",
        "bing" => "Bing",
        "duckduckgo" => "DuckDuckGo",
        "yahoo" | "yahoojapan" => "Yahoo! JAPAN",
        // C# `WebSearch.EngineName`: Custom and anything else is 「Web」.
        _ => "Web",
    };
    format!("{name} で検索")
}

// ── KindDescriptor (Friday.Core.Palette.KindDescriptor) ──────────────────────

/// Exact primary action verb in footer & Ctrl+K (`KindDescriptor.OpenVerb`).
pub fn kind_open_verb(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Application => "アプリケーションを開く",
        ItemKind::File => "ファイルを開く",
        ItemKind::Folder => "フォルダを開く",
        ItemKind::Quicklink => "Quicklink を開く",
        ItemKind::Command => "Command を実行",
        ItemKind::WindowsSetting => "Windows 設定を開く",
        ItemKind::SystemAction => "実行",
        ItemKind::BuiltinFeature => "開く",
        ItemKind::WindowCommand => "実行",
        ItemKind::WebFallback => "Web で検索",
        ItemKind::FileSearchFallback => "ファイルを検索",
        ItemKind::AiFallback => "AI に聞く",
    }
}

/// Whether Explorer reveal (`Ctrl+Enter`) is offered for this item kind (`KindDescriptor.CanReveal`).
pub fn can_reveal_kind(kind: ItemKind, path: &str) -> bool {
    matches!(
        kind,
        ItemKind::File | ItemKind::Folder | ItemKind::Application
    ) && !path
        .get(..17)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"shell:AppsFolder\"))
}

// ── ClipboardRules.Landing (Friday.Core.Clipboard.ClipboardRules) ────────────

/// Initial selection index when opening Clipboard history with an empty query:
/// lands on the first unpinned entry so pinned items do not block pasting what was just copied.
/// Falls back to `0` when all entries are pinned or when a query is active.
pub fn clipboard_landing_index(entries: &[ClipboardEntry], query: &str) -> usize {
    if !query.trim().is_empty() || entries.is_empty() {
        return 0;
    }
    entries.iter().position(|e| !e.pinned).unwrap_or(0)
}

// ── Shortcut duplicate filtering (PaletteRows.WithoutShortcutDuplicates) ─────

/// Minimal hit descriptor for [`without_shortcut_duplicates`].
pub trait ShortcutDedupHit {
    fn dedup_id(&self) -> &str;
    fn dedup_name(&self) -> &str;
    fn dedup_path(&self) -> &str;
    fn dedup_is_app(&self) -> bool;
    fn dedup_is_file(&self) -> bool;
    fn dedup_is_folder(&self) -> bool;
    fn dedup_pinned(&self) -> bool;
}

/// Removes `.lnk`/`.url` file hits that duplicate a discovered app (by path or stem), and
/// shortcut-derived file/folder hits that duplicate an indexed path. Pinned items are always kept.
pub fn without_shortcut_duplicates<T: ShortcutDedupHit>(hits: Vec<T>) -> Vec<T> {
    let is_from_shortcut = |h: &T| h.dedup_is_app() || h.dedup_id().starts_with("app:");
    let mut app_paths = HashSet::new();
    let mut app_names = HashSet::new();
    let mut indexed_paths = HashSet::new();
    let mut has_apps = false;

    for h in &hits {
        if is_from_shortcut(h) {
            has_apps = true;
            app_paths.insert(h.dedup_path().to_ascii_lowercase());
            app_names.insert(h.dedup_name().to_ascii_lowercase());
        } else if h.dedup_is_file() || h.dedup_is_folder() {
            indexed_paths.insert(h.dedup_path().to_ascii_lowercase());
        }
    }
    if !has_apps {
        return hits;
    }
    hits.into_iter()
        .filter(|h| {
            if h.dedup_pinned() {
                return true;
            }
            if is_from_shortcut(h) {
                return !((h.dedup_is_file() || h.dedup_is_folder())
                    && indexed_paths.contains(&h.dedup_path().to_ascii_lowercase()));
            }
            if h.dedup_is_file() {
                let path = h.dedup_path();
                let leaf = path.rsplit(['\\', '/']).next().unwrap_or(path);
                if let Some((stem, ext)) = leaf.rsplit_once('.')
                    && (ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url"))
                    && (app_paths.contains(&path.to_ascii_lowercase())
                        || app_names.contains(&stem.to_ascii_lowercase()))
                {
                    return false;
                }
            }
            true
        })
        .collect()
}

/// Stable launcher result ID for a personal definition, including definitions migrated without IDs.
pub fn definition_catalog_id(prefix: &str, section: &str, id: &str, name: &str) -> String {
    if let Some(index) = id
        .strip_prefix(section)
        .and_then(|id| id.strip_prefix("-legacy-"))
    {
        format!("{prefix}:{index}:{name}")
    } else {
        format!("{prefix}:{id}")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn move_fallback_swaps_neighbours_and_keeps_the_ends() {
        let ids: Vec<String> = ["web", "files", "ai"].map(String::from).to_vec();
        assert_eq!(
            super::move_fallback(&ids, "files", -1),
            ["files", "web", "ai"]
        );
        assert_eq!(
            super::move_fallback(&ids, "files", 1),
            ["web", "ai", "files"]
        );
        assert_eq!(super::move_fallback(&ids, "web", -1), ids);
        assert_eq!(super::move_fallback(&ids, "ai", 1), ids);
        assert_eq!(super::move_fallback(&ids, "gone", 1), ids);
    }

    use super::*;
    use crate::models::{ClipboardTypeFilter, ItemId};

    #[test]
    fn ai_query_parses_prefixes_mentions_and_fullwidth_at() {
        assert_eq!(parse_ai_query("ai hello", false), None);
        assert_eq!(parse_ai_query("aim hello", true), None);
        assert_eq!(parse_ai_query("@claudeX hello", true), None);
        assert_eq!(
            parse_ai_query("  AI  rust async  ", true),
            Some(AiAsk {
                provider: None,
                prompt: "rust async".to_owned(),
            })
        );
        assert_eq!(
            parse_ai_query("＠local 要約して", true),
            Some(AiAsk {
                provider: Some("ollama".to_owned()),
                prompt: "要約して".to_owned(),
            })
        );
        let gem = parse_ai_query("@gemini test", true).unwrap();
        assert_eq!(ai_ask_title(&gem, ""), "質問をコピーして Gemini を開く");
        let claude = parse_ai_query("@claude test", true).unwrap();
        assert_eq!(ai_ask_title(&claude, ""), "Claude に聞く");
        let plain = parse_ai_query("ai test", true).unwrap();
        assert_eq!(ai_ask_title(&plain, "codex"), "Codex に聞く");
        assert_eq!(ai_ask_title(&plain, ""), "AI に聞く");
    }

    #[test]
    fn fallback_section_title_middle_truncates_at_72_chars() {
        assert_eq!(
            fallback_section_title("  rust  ", FALLBACK_TITLE_QUERY_LIMIT),
            "「rust」を次で使う"
        );
        let long = "a".repeat(40) + &"b".repeat(40);
        let title = fallback_section_title(&long, 10);
        assert_eq!(title, "「aaaaa…bbbb」を次で使う");
    }

    #[test]
    fn fallbacks_order_and_disabled_match_csharp() {
        let avail = vec![
            FallbackEntry {
                id: FALLBACK_WEB_SEARCH_ID.into(),
                kind: FallbackKind::WebSearch,
                title: "Google で検索".into(),
                link: None,
            },
            FallbackEntry {
                id: FALLBACK_FILE_SEARCH_ID.into(),
                kind: FallbackKind::FileSearch,
                title: "ファイルを検索".into(),
                link: None,
            },
            FallbackEntry {
                id: FALLBACK_AI_ID.into(),
                kind: FallbackKind::Ai,
                title: "AI に聞く".into(),
                link: None,
            },
        ];
        let ordered = order_and_filter_fallbacks(
            avail,
            &["ai".into(), "missing".into(), "web-search".into()],
            &["file-search".into()],
        );
        let ids: Vec<&str> = ordered.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["ai", "web-search"]);
    }

    #[test]
    fn clipboard_landing_skips_pinned_when_query_empty() {
        let clip = |id: &str, pinned: bool| ClipboardEntry {
            id: ItemId::from(id),
            kind: ClipboardTypeFilter::Text,
            title: id.into(),
            full_text: id.into(),
            source_app: "App".into(),
            timestamp_label: "1分前".into(),
            created_unix: None,
            date_group: "今日".into(),
            size_label: "1 B".into(),
            pinned,
            dimensions: None,
            color_rgba: None,
            file_missing: false,
        };
        let entries = vec![clip("p1", true), clip("p2", true), clip("u1", false)];
        assert_eq!(clipboard_landing_index(&entries, ""), 2);
        assert_eq!(clipboard_landing_index(&entries, "p"), 0);
        let all_pinned = vec![clip("p1", true)];
        assert_eq!(clipboard_landing_index(&all_pinned, ""), 0);
    }

    #[test]
    fn shortcut_duplicates_drops_matching_lnk_unless_pinned() {
        struct H(&'static str, &'static str, &'static str, bool, bool, bool);
        impl ShortcutDedupHit for H {
            fn dedup_id(&self) -> &str {
                self.0
            }
            fn dedup_name(&self) -> &str {
                self.1
            }
            fn dedup_path(&self) -> &str {
                self.2
            }
            fn dedup_is_app(&self) -> bool {
                self.3
            }
            fn dedup_is_file(&self) -> bool {
                self.4
            }
            fn dedup_is_folder(&self) -> bool {
                false
            }
            fn dedup_pinned(&self) -> bool {
                self.5
            }
        }
        let hits = vec![
            H(
                "app:code",
                "Visual Studio Code",
                r"C:\Start\Visual Studio Code.lnk",
                true,
                false,
                false,
            ),
            H(
                "file:1",
                "Visual Studio Code.lnk",
                r"C:\Desktop\Visual Studio Code.lnk",
                false,
                true,
                false,
            ),
            H(
                "file:2",
                "Visual Studio Code.lnk",
                r"C:\Other\Visual Studio Code.lnk",
                false,
                true,
                true,
            ),
        ];
        let out = without_shortcut_duplicates(hits);
        let ids: Vec<&str> = out.iter().map(|h| h.0).collect();
        assert_eq!(ids, vec!["app:code", "file:2"]);
    }
}
