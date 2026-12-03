//! Shared definition files (C# `CommandRegistry.LoadSharedFile`, `SnippetLibrary`,
//! `CommandApprovalStore`; audit H9).
//!
//! When `loadSharedDefinitions` is on, each path in `sharedDefinitionFiles` is a JSON file with
//! `commands` and `snippets` arrays, usually on a team share. Entries are read one at a time, so
//! one bad entry does not drop the rest. Shared Commands run only after the user approves their
//! exact command line; the approval is kept in `approved-commands.json` until the line changes.

use std::collections::BTreeMap;
use std::path::Path;

use friday_core::models::{ItemId, SnippetEntry};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// A Command read from a shared file (C# `CommandDefinition` with `Source = Shared`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedCommand {
    /// `cmd:shared:<path as written>:<name>` like C#.
    pub id: String,
    pub name: String,
    pub alias: Option<String>,
    pub file: String,
    pub args: Option<String>,
    pub working_directory: Option<String>,
}

impl SharedCommand {
    /// C# `CommandDefinition.CommandLine`.
    pub fn command_line(&self) -> String {
        match self.args.as_deref().map(str::trim) {
            Some(args) if !args.is_empty() => format!("{} {args}", self.file),
            _ => self.file.clone(),
        }
    }

    /// C# `CommandDefinition.ApprovalHash`: SHA-256 of file, args and working folder.
    pub fn approval_hash(&self) -> String {
        let input = format!(
            "{}\0{}\0{}",
            self.file,
            self.args.as_deref().unwrap_or_default(),
            self.working_directory.as_deref().unwrap_or_default()
        );
        hex(&Sha256::digest(input.as_bytes()))
    }
}

/// Everything read from the shared files, plus why some of it was skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SharedDefinitions {
    pub commands: Vec<SharedCommand>,
    pub snippets: Vec<SnippetEntry>,
    pub warnings: Vec<String>,
}

/// Reads every listed file (C# `CommandRegistry.Load` with `includeShared`).
pub fn load(files: &[String]) -> SharedDefinitions {
    let mut out = SharedDefinitions::default();
    for path in files.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        load_file(path, &mut out);
    }
    out
}

fn load_file(path: &str, out: &mut SharedDefinitions) {
    let warn = |out: &mut SharedDefinitions, reason: String| {
        out.warnings
            .push(format!("共有定義を読めません: {path}: {reason}"));
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => return warn(out, error.to_string()),
    };
    let document = match serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')) {
        Ok(Value::Object(document)) => document,
        Ok(Value::Null) => return warn(out, "内容が空です".to_owned()),
        Ok(_) => return warn(out, "JSON のオブジェクトではありません".to_owned()),
        Err(error) => return warn(out, error.to_string()),
    };
    let source = full_path(path);

    let mut local_ids: Vec<String> = Vec::new();
    for (position, entry) in entries(&document, "snippets", "スニペット（snippets）", path, out)
    {
        let Value::Object(entry) = entry else {
            warn(
                out,
                format!("スニペット（snippets）の {position} 件目を読み飛ばしました"),
            );
            continue;
        };
        // C# `SnippetStore.Normalize`: name defaults to 「無題」, id to `name:<name>`, repeats
        // get `#2`, `#3`.
        let name = text_field(&entry, "name")
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "無題".to_owned());
        let id = text_field(&entry, "id")
            .filter(|i| !i.trim().is_empty())
            .unwrap_or_else(|| format!("name:{name}"));
        let mut unique = id.clone();
        let mut n = 2;
        while local_ids.contains(&unique) {
            unique = format!("{id}#{n}");
            n += 1;
        }
        local_ids.push(unique.clone());
        let shared_id = shared_snippet_id(&source, &unique);
        if out.snippets.iter().any(|s| s.id.0 == shared_id) {
            continue;
        }
        let template = text_field(&entry, "text")
            .or_else(|| text_field(&entry, "template"))
            .unwrap_or_default();
        out.snippets.push(SnippetEntry {
            id: ItemId(shared_id),
            name,
            keyword: text_field(&entry, "keyword").filter(|k| !k.trim().is_empty()),
            arguments: crate::catalog::parse_placeholders(&template),
            template,
            shared: true,
            enabled: entry
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            show_confirmation: entry
                .get("showConfirmation")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }

    for (position, entry) in entries(&document, "commands", "Command（commands）", path, out) {
        let Value::Object(entry) = entry else {
            warn(
                out,
                format!("Command（commands）の {position} 件目を読み飛ばしました"),
            );
            continue;
        };
        let name = text_field(&entry, "name").unwrap_or_default();
        let file = text_field(&entry, "file").unwrap_or_default();
        if name.trim().is_empty() || file.trim().is_empty() {
            out.warnings.push(format!(
                "Command を読み飛ばしました（name または file が空です）: {path}"
            ));
            continue;
        }
        let id = format!("cmd:shared:{path}:{name}");
        if out.commands.iter().any(|c| c.id == id) {
            out.warnings
                .push(format!("重複する Command ID を読み飛ばしました: {id}"));
            continue;
        }
        out.commands.push(SharedCommand {
            id,
            name,
            alias: text_field(&entry, "alias").filter(|a| !a.trim().is_empty()),
            file,
            args: text_field(&entry, "args"),
            working_directory: text_field(&entry, "workingDirectory"),
        });
    }
}

/// C# `ReadEntries`: the array under `key` with 1-based positions; `null` entries are reported
/// and skipped, a non-array value skips the whole array.
fn entries(
    document: &serde_json::Map<String, Value>,
    key: &str,
    label: &str,
    path: &str,
    out: &mut SharedDefinitions,
) -> Vec<(usize, Value)> {
    match document.get(key) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if item.is_null() {
                    out.warnings.push(format!(
                        "共有定義を読めません: {path}: {label}の {} 件目が空（null）のため読み飛ばしました",
                        i + 1
                    ));
                    None
                } else {
                    Some((i + 1, item.clone()))
                }
            })
            .collect(),
        Some(_) => {
            out.warnings.push(format!(
                "共有定義を読めません: {path}: {label}が配列ではないため読み飛ばしました"
            ));
            Vec::new()
        }
    }
}

fn text_field(entry: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    entry.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn full_path(path: &str) -> String {
    std::path::absolute(Path::new(path))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

/// C# `SnippetLibrary.SharedId`: `shared:` + SHA-256 of the upper-cased full path (with its
/// UTF-16 length) and the snippet's id in that file, so ids survive edits elsewhere in the file.
pub fn shared_snippet_id(source: &str, local_id: &str) -> String {
    let path = full_path(source).replace('/', "\\").to_uppercase();
    let input = format!("{}:{path}{local_id}", path.encode_utf16().count());
    format!("shared:{}", hex(&Sha256::digest(input.as_bytes())))
}

/// C# `SnippetLibrary.Merge`: personal snippets first; shared ones whose id a personal one uses
/// are dropped, and a shared keyword that a personal snippet (even a disabled one) uses does not
/// expand.
pub fn merge_snippets(personal: &[SnippetEntry], shared: &[SnippetEntry]) -> Vec<SnippetEntry> {
    let mut out = personal.to_vec();
    let keywords: Vec<String> = personal
        .iter()
        .filter_map(|s| s.keyword.as_deref())
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    for snippet in shared {
        if out.iter().any(|s| s.id == snippet.id) {
            continue;
        }
        let mut snippet = snippet.clone();
        if snippet
            .keyword
            .as_deref()
            .is_some_and(|k| keywords.contains(&k.trim().to_lowercase()))
        {
            snippet.keyword = None;
        }
        out.push(snippet);
    }
    out
}

/// C# `CommandApprovalStore`: approved shared Commands as id → [`SharedCommand::approval_hash`].
#[derive(Debug)]
pub struct ApprovalStore {
    path: std::path::PathBuf,
    approved: BTreeMap<String, String>,
}

impl ApprovalStore {
    /// An unreadable file counts as nothing approved (C# warns and asks again).
    pub fn load(path: std::path::PathBuf) -> Self {
        let approved = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| {
                serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')).ok()
            })
            .and_then(|doc| doc.get("approved").cloned())
            .and_then(|approved| serde_json::from_value(approved).ok())
            .unwrap_or_default();
        Self { path, approved }
    }

    pub fn is_approved(&self, command: &SharedCommand) -> bool {
        self.approved.get(&command.id) == Some(&command.approval_hash())
    }

    /// Keeps the approval for this run even when the file cannot be written (C# `Save`).
    pub fn approve(&mut self, command: &SharedCommand) {
        self.approved
            .insert(command.id.clone(), command.approval_hash());
        let text = serde_json::to_string_pretty(&serde_json::json!({ "approved": self.approved }))
            .unwrap_or_default();
        if let Err(error) = crate::paths::write_atomic(&self.path, text.as_bytes()) {
            crate::log_warn!("Command 承認情報を保存できませんでした: {error}");
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> std::path::PathBuf {
        crate::tests::temp_root(tag)
    }

    #[test]
    fn reads_entries_one_by_one_and_reports_the_rest() {
        let dir = temp("shared-defs");
        let file = dir.join("team.json");
        std::fs::write(
            &file,
            r#"{"commands":[{"name":"Build","file":"tool.exe","args":"--all"},null,{"name":""},{"name":"Build","file":"x"}],
               "snippets":[{"name":"署名","text":"山田 {date}","keyword":";sig","showConfirmation":true},{"text":"no name"},{"name":"署名","id":"name:署名"}]}"#,
        )
        .unwrap();
        let path = file.to_string_lossy().into_owned();
        let defs = load(&[
            path.clone(),
            "  ".into(),
            dir.join("missing.json").to_string_lossy().into_owned(),
        ]);
        assert_eq!(defs.commands.len(), 1);
        let build = &defs.commands[0];
        assert_eq!(build.id, format!("cmd:shared:{path}:Build"));
        assert_eq!(build.command_line(), "tool.exe --all");
        assert_eq!(defs.snippets.len(), 3);
        assert!(defs.snippets[0].show_confirmation);
        assert!(!defs.snippets[1].show_confirmation);
        assert!(
            defs.snippets
                .iter()
                .all(|s| s.shared && s.id.0.starts_with("shared:"))
        );
        assert_eq!(defs.snippets[1].name, "無題");
        assert_ne!(
            defs.snippets[0].id, defs.snippets[2].id,
            "repeated id gets #2"
        );
        assert_eq!(
            defs.snippets[0].arguments.len(),
            0,
            "{{date}} is not an argument"
        );
        assert_eq!(defs.warnings.len(), 4, "{:?}", defs.warnings);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn shared_ids_match_csharp() {
        // C#: SHA256("{len}:{PATH}{id}") over the upper-cased full path.
        let id = shared_snippet_id(r"C:\Share\Team.json", "name:署名");
        let input = format!(
            "{}:C:\\SHARE\\TEAM.JSON{}",
            r"C:\SHARE\TEAM.JSON".len(),
            "name:署名"
        );
        assert_eq!(
            id,
            format!("shared:{}", hex(&Sha256::digest(input.as_bytes())))
        );
        assert_eq!(id, shared_snippet_id("C:/share/team.json", "name:署名"));
    }

    #[test]
    fn personal_snippets_win_ids_and_keywords() {
        let snip = |id: &str, keyword: Option<&str>, shared: bool| SnippetEntry {
            id: ItemId(id.to_owned()),
            name: id.to_owned(),
            keyword: keyword.map(str::to_owned),
            template: String::new(),
            shared,
            enabled: !shared || id != "off",
            show_confirmation: false,
            arguments: Vec::new(),
        };
        let merged = merge_snippets(
            &[snip("p", Some(";SIG"), false)],
            &[
                snip("p", None, true),
                snip("s1", Some(";sig"), true),
                snip("s2", Some(";ok"), true),
            ],
        );
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[1].keyword, None, "personal keyword wins");
        assert_eq!(merged[2].keyword.as_deref(), Some(";ok"));
    }

    #[test]
    fn approval_follows_the_command_line() {
        let dir = temp("approvals");
        let path = dir.join("approved-commands.json");
        let mut command = SharedCommand {
            id: "cmd:shared:x:Build".into(),
            name: "Build".into(),
            alias: None,
            file: "tool.exe".into(),
            args: Some("--all".into()),
            working_directory: None,
        };
        let mut store = ApprovalStore::load(path.clone());
        assert!(!store.is_approved(&command));
        store.approve(&command);
        assert!(ApprovalStore::load(path.clone()).is_approved(&command));
        command.args = Some("--evil".into());
        assert!(
            !ApprovalStore::load(path).is_approved(&command),
            "changed line asks again"
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
