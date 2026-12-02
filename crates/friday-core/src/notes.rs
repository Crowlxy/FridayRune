//! Notes file names and the machine-local state shared with the WinUI version.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotesWindowState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_note: Option<String>,
    pub formatting_bar_expanded: bool,
}

pub fn validate_title(raw: &str) -> Result<&str, String> {
    let mut title = raw.trim();
    if title
        .get(title.len().saturating_sub(3)..)
        .is_some_and(|end| end.eq_ignore_ascii_case(".md"))
    {
        title = title[..title.len() - 3].trim();
    }
    if title.is_empty() {
        return Err("ノートの名前を入力してください。".into());
    }
    if title.starts_with('.') || title.ends_with('.') {
        return Err("ノートの名前の先頭と末尾には「.」を使えません。".into());
    }
    if title.encode_utf16().count() > 200 {
        return Err("ノートの名前は 200 文字以内で入力してください。".into());
    }
    if title
        .chars()
        .any(|ch| ch <= '\u{1f}' || r#"\/:*?"<>|"#.contains(ch))
    {
        return Err(r#"ノートの名前には \ / : * ? " < > | と制御文字を使えません。"#.into());
    }
    let stem = title
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    {
        return Err(format!(
            "「{title}」は Windows の予約名です。別の名前を入力してください。"
        ));
    }
    Ok(title)
}

pub fn aside_title(title: &str) -> String {
    const SUFFIX: &str = " (Friday)";
    let mut units = 0;
    let end = title.char_indices().find_map(|(index, ch)| {
        units += ch.len_utf16();
        (units > 200 - SUFFIX.len()).then_some(index)
    });
    let title = end.map_or(title, |end| title[..end].trim_end());
    format!("{title}{SUFFIX}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_the_windows_filename_rules() {
        assert_eq!(validate_title("  予定.MD "), Ok("予定"));
        for title in [
            ".md",
            ".隠し",
            "末尾.",
            "CON.txt",
            "Lpt9",
            "a/b",
            "a\n b",
            &"😀".repeat(101),
        ] {
            assert!(validate_title(title).is_err(), "{title}");
        }
        assert_eq!(aside_title(&"😀".repeat(101)).encode_utf16().count(), 199);
    }
}

/// File state captured before reading a note for the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteStamp {
    pub modified: std::time::SystemTime,
    pub len: u64,
}

impl NoteStamp {
    pub fn from_metadata(metadata: &std::fs::Metadata) -> Option<Self> {
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }
}
