//! Typed backend service contracts separating UI (`friday-ui`) from real backend
//! implementations (Phase 3-5) and deterministic Phase 2 mocks (`crate::mock`).

use crate::models::{
    ActionEntry, AiModelChoice, AiProviderDetail, AiProviderSummary, AiTurn, BackupCategory,
    BackupOpened, BackupPreviewSection, BackupResultLine, ClipboardEntry, ClipboardTypeFilter,
    CustomCommandEntry, FileTypeFilter, IconBitmap, IndexStatus, ItemId, ItemKind, NoteDocument,
    PaletteMode, PreviewData, QuicklinkEntry, SearchPage, SnippetEntry, SwitcherWindowItem,
    TaskEntry, TileTab, UpdateStatus,
};
use crate::settings::FridaySettings;

/// Result of executing an action through `ActionService`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionResult {
    Success {
        notice: String,
    },
    NeedsConfirmation {
        title: String,
        message: String,
        confirm_label: String,
        destructive: bool,
    },
    Error {
        message: String,
    },
}

/// Search & query contract (generation-fenced so stale results never overwrite newer input).
pub trait SearchService {
    fn search_launcher(&self, generation: u64, query: &str, simulate_empty: bool) -> SearchPage;
    fn search_files(
        &self,
        generation: u64,
        query: &str,
        filter: FileTypeFilter,
        folder_scope: Option<&str>,
    ) -> SearchPage;
    fn search_clipboard(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry>;
    fn search_snippets(&self, query: &str) -> Vec<SnippetEntry>;
    fn search_tasks(&self, query: &str, show_completed: bool) -> Vec<TaskEntry>;
}

/// Preview provider contract for File Search, Clipboard, and Snippets.
pub trait PreviewService {
    fn preview_file(&self, id: &ItemId, content_query: Option<&str>) -> PreviewData;
    fn preview_clipboard(&self, id: &ItemId) -> PreviewData;
    fn preview_snippet(&self, id: &ItemId) -> PreviewData;
}

/// Context-sensitive action menu and execution contract.
pub trait ActionService {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry>;
    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult;

    /// Pastes an expanded snippet and makes its identity available for keyword confirmation.
    fn paste_expanded_snippet(&mut self, _snippet: &SnippetEntry, text: &ItemId) -> ActionResult {
        self.execute("paste_snippet", text, false)
    }
}

/// Settings, Notes, Tiles, Switcher, and AI workspace state contract.
pub trait WorkspaceService {
    fn settings(&self) -> &FridaySettings;
    fn settings_mut(&mut self) -> &mut FridaySettings;
    fn notes(&self) -> &[NoteDocument];
    fn notes_mut(&mut self) -> &mut Vec<NoteDocument>;
    fn tile_tabs(&self) -> &[TileTab];
    fn tile_tabs_mut(&mut self) -> &mut Vec<TileTab>;
    fn switcher_windows(&self) -> &[SwitcherWindowItem];
    fn ai_turns(&self) -> &[AiTurn];
    fn ask_ai(&mut self, prompt: &str);
    fn toggle_pin_clipboard(&mut self, id: &ItemId) -> bool;
    fn toggle_favorite_item(&mut self, id: &ItemId) -> bool;
    fn toggle_task_completed(&mut self, id: &ItemId) -> Result<bool, String>;
}

/// Unified backend interface implemented by both `MockBackend` (tests / headless scenes)
/// and `RealBackend` (`crates/friday-backend`, production Windows native services).
pub trait FridayBackend: SearchService + PreviewService + ActionService + WorkspaceService {
    /// Non-blocking poll hook called from the UI frame loop to pick up asynchronous updates
    /// (background index loaded, clipboard changes, refreshed desktop windows).
    /// Returns `true` when the UI should refresh its visible results.
    fn poll_background(&mut self) -> bool {
        false
    }

    /// Applies `settings.json` again when it was edited outside Friday since the last call.
    /// Returns `true` when the settings changed (the host then refreshes every window).
    fn take_settings_reloaded(&mut self) -> bool {
        false
    }

    /// Non-blocking poll hook reporting whether asynchronous icon extraction completed since the
    /// last frame. Unlike [`Self::poll_background`], this only requests a view repaint (it must
    /// not re-run search queries).
    fn poll_icons_ready(&mut self) -> bool {
        false
    }

    /// Non-blocking lookup for a real OS icon bitmap (straight-alpha sRGB RGBA8) at `target_px`
    /// device pixels.
    ///
    /// Returns `Some(IconBitmap)` immediately on cache hit, or `None` while extracting in the
    /// background (or when the item should keep its vector glyph fallback).
    fn resolve_icon(
        &self,
        _kind: ItemKind,
        _target_path: &str,
        _target_px: u32,
    ) -> Option<IconBitmap> {
        None
    }

    /// Non-blocking lookup for a square thumbnail (`target_px` device pixels, straight-alpha sRGB
    /// RGBA8) of image clip `id`, for its Clipboard list row.
    ///
    /// Returns `Some` once decoded and cached; `None` while decoding in the background, for a
    /// clip without a readable image, or when the backend has no thumbnails (the row then keeps
    /// its vector placeholder). The same bitmap (same `id`) is returned until it is evicted.
    fn resolve_clipboard_thumbnail(&self, _id: &ItemId, _target_px: u32) -> Option<IconBitmap> {
        None
    }

    /// Persist settings changes atomically to disk (and update live runtime bindings).
    /// Returns `Err` when persistence fails (e.g. corrupt `settings.json` protection or I/O error)
    /// so the UI can surface the error instead of silently losing settings edits.
    fn notify_settings_changed(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Persist an edited note document atomically to disk. Returns `Err` if persistence failed
    /// so the UI can preserve `note_dirty` and notify the user.
    fn notify_note_saved(&mut self, _index: usize) -> Result<(), String> {
        Ok(())
    }

    fn refresh_notes(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn save_note_edit(
        &mut self,
        id: &str,
        _original: &str,
        _stamp: Option<crate::notes::NoteStamp>,
        body: &str,
    ) -> Result<(String, Option<String>), String> {
        let index = self
            .notes()
            .iter()
            .position(|note| note.id == id)
            .ok_or("編集中のノートが見つかりません。")?;
        self.notes_mut()[index].body = body.to_owned();
        self.notify_note_saved(index)?;
        Ok((self.notes()[index].id.clone(), None))
    }

    fn create_note(&mut self) -> Result<String, String> {
        use crate::note_title::{UNTITLED, is_unnamed_note_title};
        if let Some(note) = self
            .notes()
            .iter()
            .find(|n| is_unnamed_note_title(&n.title) && n.body.trim().is_empty())
        {
            return Ok(note.id.clone());
        }
        let title = (1..10_000)
            .map(|n| {
                if n == 1 {
                    UNTITLED.to_owned()
                } else {
                    format!("{UNTITLED} {n}")
                }
            })
            .find(|title| self.notes().iter().all(|note| note.title != *title))
            .ok_or("空いている名前が見つかりません。")?;
        let id = format!("note:{title}");
        self.notes_mut().insert(
            0,
            NoteDocument {
                id: id.clone(),
                title,
                body: String::new(),
                updated_label: "たった今".into(),
                read_error: None,
                stamp: None,
            },
        );
        Ok(id)
    }

    fn rename_note(&mut self, id: &str, title: &str) -> Result<String, String> {
        let title = crate::notes::validate_title(title)?.to_owned();
        let note = self
            .notes_mut()
            .iter_mut()
            .find(|note| note.id == id)
            .ok_or("ノートが見つかりません。")?;
        note.title = title;
        Ok(note.id.clone())
    }

    fn add_note_task(&mut self, _content: &str) -> Result<String, String> {
        Err("タスクを追加できません。".into())
    }

    fn trash_note(&mut self, id: &str) -> Result<(), String> {
        self.notes_mut().retain(|note| note.id != id);
        Ok(())
    }

    /// Persist modified tile launcher tabs atomically to disk.
    /// Persist modified tile launcher tabs atomically to disk. Returns `Err` with the reason when
    /// the save failed; the tabs are then back to what is on disk (C# `ChangeAsync` keeps the old
    /// board and says 「保存できません。変更は反映していません」).
    fn notify_tiles_changed(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Returns `true` when `tiles.json` exists but could not be read or parsed, so the Tile
    /// Launcher stays read-only to protect the existing file (C# `TileWindow._readOnly`).
    fn tiles_read_only(&self) -> bool {
        false
    }

    /// Executable of the browser a web tile opens with (the `browser` setting, else Windows'
    /// default), for the tile's icon (C# `BrowserIcon`). `None` when it cannot be found.
    fn tile_browser_executable(&self) -> Option<String> {
        None
    }

    /// Refresh live desktop windows before displaying the Window Switcher.
    fn refresh_switcher_windows(&mut self) {}

    fn clear_switcher_windows(&mut self) {}

    /// Target of a window command or switcher commit that just requested dismissal.
    fn take_window_activation(&mut self) -> Option<isize> {
        None
    }

    /// Non-blocking lookup for a captured live desktop window thumbnail (straight-alpha sRGB RGBA8)
    /// for Window Switcher cards.
    fn resolve_window_thumbnail(
        &self,
        _window_id: &str,
        _max_width: u32,
        _max_height: u32,
    ) -> Option<IconBitmap> {
        None
    }

    /// Non-blocking poll reporting whether a background window thumbnail finished.
    fn poll_thumbnails_ready(&mut self) -> bool {
        false
    }

    /// Non-blocking poll reporting whether an asynchronous file or clipboard preview finished
    /// (requires only `refresh_preview`, never re-running a full index search).
    fn poll_preview_ready(&mut self) -> bool {
        false
    }

    /// Non-blocking poll reporting whether a global Raw Input `Ctrl` double-tap requested
    /// toggling the Tile Launcher window.
    fn poll_raw_input_tile_trigger(&mut self) -> bool {
        false
    }

    /// Non-blocking poll reporting whether a Raw Input double-click on empty desktop space
    /// (ADR-0170 — no `WH_MOUSE_LL` hook) requested opening the Tile Launcher at physical `(x, y)`.
    fn poll_desktop_double_click(&mut self) -> Option<(i32, i32)> {
        None
    }

    /// Non-blocking poll for a typed keyword whose snippet asks for arguments (C#
    /// `PromptKeywordArguments`). Returns the snippet to select in the Snippets palette; the next
    /// paste into the same window first deletes the keyword.
    fn poll_keyword_prompt(&mut self) -> Option<ItemId> {
        None
    }

    /// Drains a successful keyword expansion's requested confirmation after a backend wake.
    fn take_keyword_confirmation(&mut self) -> Option<String> {
        None
    }

    /// Clears saved per-display dragged palette positions (`palette-positions.json`) so the
    /// Palette returns to its default centered-top placement (18% from work-area top).
    fn reset_palette_positions(&mut self) -> Result<String, String> {
        Ok("パレットの位置を既定（画面中央上部）に戻しました".to_owned())
    }

    /// Returns whether a filesystem folder exists (used by Launcher `→` folder drill-in so missing
    /// directories report an immediate HUD notice instead of entering an empty view).
    fn folder_exists(&self, _path: &str) -> bool {
        true
    }

    /// Shrinks or drops transient backend caches (icon LRU, preview cache, content search cache)
    /// while all windows are hidden to keep idle RAM / Private Commit minimal.
    fn release_idle_caches(&mut self) {}

    /// Current software-update state (GitHub Releases feed, ADR-0031 port).
    fn update_status(&self) -> UpdateStatus {
        UpdateStatus::default()
    }

    /// Starts an asynchronous update check (and background staging when a newer release exists).
    /// `user_initiated` surfaces errors verbatim like C# `CheckAsync(userInitiated: true)`.
    fn check_for_updates(&mut self, _user_initiated: bool) {}

    /// Relaunches into the staged version. `Ok` means the caller must exit the process now.
    fn restart_into_update(&mut self) -> Result<(), String> {
        Err("用意できた更新はありません".to_owned())
    }

    /// Returns `true` once when the update state changed since the last poll (UI repaint hint).
    fn poll_update(&mut self) -> bool {
        false
    }

    /// Today's date on this machine (Notes `@明日` and `✅ date`). Mock and tests use UTC.
    fn local_today(&self) -> crate::note_editing::Date {
        let days = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| (d.as_secs() / 86_400) as i64);
        crate::note_editing::Date::from_unix_days(days)
    }

    /// Optional status text when the background search index is still warming up.
    fn index_status_hint(&self) -> Option<String> {
        None
    }

    /// Record that the user launched an item for a query (updates usage + query learning).
    fn record_launch(&mut self, _id: &ItemId, _query: &str) {}

    /// Headless scene helper for toggling simulated content-search loading state.
    fn set_simulate_content_loading(&mut self, _enabled: bool) {}

    /// Headless test helper for toggling simulated disconnected-share state.
    fn set_simulate_share_disconnected(&mut self, _enabled: bool) {}

    /// Live file-search index summary (item count, scanning flag, registered folders).
    fn index_status(&self) -> IndexStatus {
        IndexStatus::default()
    }

    /// Triggers an asynchronous rescan of all configured folders and updates `snapshot.bin`.
    fn trigger_index_rescan(&mut self) -> Result<String, String> {
        Ok("インデックスの再走査を開始しました".to_owned())
    }

    /// Adds a folder to `registeredFolders`, persists `settings.json`, and triggers a rescan.
    fn add_registered_folder(&mut self, _path: &str) -> Result<String, String> {
        Ok("検索フォルダを追加しました".to_owned())
    }

    /// Removes a folder from `registeredFolders`, persists `settings.json`, and triggers a rescan.
    fn remove_registered_folder(&mut self, _path: &str) -> Result<String, String> {
        Ok("検索フォルダを削除しました".to_owned())
    }

    /// Returns real AI providers with local availability and enabled/default state.
    fn ai_providers(&self) -> Vec<AiProviderSummary> {
        Vec::new()
    }

    /// Toggles an AI provider's enabled state and persists to `settings.json`.
    fn set_ai_provider_enabled(&mut self, _provider_id: &str, _enabled: bool) {}

    /// Sets the default AI provider id (e.g. `"claude"`, `"codex"`, `"ollama"`) and persists.
    fn set_ai_default_provider(&mut self, _provider_id: &str) {}

    /// The startup notice about `settings.json`, once: `(message, is_warning)` when it could not
    /// be read (C# `loaded.Warning`) or was just created (C# `loaded.Created`).
    fn take_settings_notice(&mut self) -> Option<(String, bool)> {
        None
    }

    /// 「既定のモデル」 choices (C# `AiModelChoices.For`); the first one is 自動.
    fn ai_model_choices(&self) -> Vec<AiModelChoice> {
        Vec::new()
    }

    /// Chooses the default provider and its model (empty = 自動 / the provider's default) and
    /// persists.
    fn set_ai_model_choice(&mut self, _provider_id: &str, _model: &str) {}

    /// Settings › AI detail rows (editable location, listed models) of one provider.
    fn ai_provider_detail(&self, _provider_id: &str) -> Option<AiProviderDetail> {
        None
    }

    /// Sets a provider's executable path or the Ollama endpoint and persists.
    fn set_ai_provider_location(&mut self, _provider_id: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }

    /// Hides or shows one model in 「既定のモデル」 and persists.
    fn set_ai_model_hidden(&mut self, _provider_id: &str, _model: &str, _hidden: bool) {}

    /// Re-reads the providers' model lists in the background (Ollama `/api/tags`).
    fn refresh_ai_models(&mut self) {}

    /// Bumps each time a background model list refresh finishes (repaint Settings › AI).
    fn ai_models_revision(&self) -> u64 {
        0
    }

    /// Stops any in-flight AI generation cleanly.
    fn stop_ai(&mut self) {}

    /// Sends a prompt to AI, optionally pinning a provider id (`"claude"`, `"codex"`, `"ollama"`, etc.).
    fn ask_ai_with_provider(&mut self, _provider: Option<&str>, prompt: &str) {
        self.ask_ai(prompt);
    }

    /// Discards the current AI conversation (C# `AiConversation.Start`: a new question from the
    /// Launcher starts a fresh conversation; follow-ups on the AI screen keep it).
    fn clear_ai_conversation(&mut self) {}

    /// Removes an item's recent-use record so it no longer appears in empty-query recent items
    /// (C# `MainWindow.Palette.ForgetRecent`).
    fn forget_recent(&mut self, _id: &ItemId) -> Result<(), String> {
        Ok(())
    }

    /// Opens the Friday application log file (C# `MainWindow.Palette.ToggleAppMenu` 「ログを開く」).
    fn open_log_file(&self) -> Result<String, String> {
        self.open_data_folder()
    }

    /// Whether this build can uninstall itself: an installed version only (C#
    /// `AppUninstaller.IsAvailable`).
    fn can_uninstall(&self) -> bool {
        false
    }

    /// Settings › 情報 「アンインストール」 (C# `AppUninstaller.Begin`). On `Ok` the caller quits;
    /// on `Err` nothing changed.
    fn uninstall(&mut self, _remove_data: bool) -> Result<(), String> {
        Err("このバージョンはアンインストールできません".to_owned())
    }

    /// Opens the Friday configuration/data directory (`%APPDATA%\Friday`) in Explorer.
    fn open_data_folder(&self) -> Result<String, String> {
        Ok("設定フォルダを開きました".to_owned())
    }

    /// Clears non-pinned clipboard history entries from the store.
    fn clear_clipboard_history(&mut self) -> Result<String, String> {
        Ok("クリップボード履歴をクリアしました".to_owned())
    }

    /// File name offered by the 「書き出す」 save dialog (C# `BackupService.SuggestedFileName`).
    fn backup_suggested_name(&self) -> String {
        "Friday-バックアップ.fridaybackup".to_owned()
    }

    /// Writes `categories` to `path` as a `.fridaybackup` (C# `BackupService.Export`) and returns
    /// the sentence to show.
    fn export_backup(
        &mut self,
        _path: &str,
        _categories: &[BackupCategory],
    ) -> Result<String, String> {
        Ok("書き出しました".to_owned())
    }

    /// Reads a backup file for import and keeps it open until [`Self::close_backup`].
    fn open_backup(&mut self, path: &str) -> Result<BackupOpened, String> {
        Err(format!("{path} を読めません"))
    }

    /// What importing `categories` of the open file would do (C# `BackupText.Describe`).
    fn preview_backup(&self, _categories: &[BackupCategory]) -> Vec<BackupPreviewSection> {
        Vec::new()
    }

    /// Imports `categories` of the open file, adding only what is missing (C#
    /// `BackupService.Import`). `Err` when nothing was changed.
    fn import_backup(
        &mut self,
        _categories: &[BackupCategory],
    ) -> Result<Vec<BackupResultLine>, String> {
        Err("読み込むファイルがありません".to_owned())
    }

    /// Forgets the file opened by [`Self::open_backup`].
    fn close_backup(&mut self) {}

    /// Settings › 検索アクション: every fallback destination as (id, title) in the saved order,
    /// disabled ones included (C# `Fallbacks.Available`).
    fn fallback_destinations(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Settings › 共有定義: Commands and snippets read from the shared files, and why some
    /// entries or files were skipped.
    fn shared_definitions_status(&self) -> (usize, usize, Vec<String>) {
        (0, 0, Vec::new())
    }

    /// The shared files are being read in the background (the status is not final yet).
    fn shared_definitions_loading(&self) -> bool {
        false
    }

    /// Settings › 共有定義 「再読み込み」: reads the shared files again.
    fn reload_shared_definitions(&mut self) {}

    /// Settings › アプリ: every listed app as (id, name) sorted by name, hidden ones included
    /// (C# `ApplicationPreferences.Rows`).
    fn application_rows(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Settings › アプリ 「再読み込み」: scans the Start Menu, Desktop and Store apps again.
    fn reload_applications(&mut self) {}

    /// Browsers registered under `StartMenuInternet` as (key, name), sorted by name
    /// (C# `BrowserCatalog.Enumerate`).
    fn registered_browsers(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Configured Quicklinks exposed to Settings › Quicklinks.
    fn quicklinks(&self) -> Vec<QuicklinkEntry> {
        Vec::new()
    }

    /// Adds or updates a Quicklink and persists `settings.json` / refreshes search catalog.
    fn save_quicklink(&mut self, _entry: QuicklinkEntry) -> Result<(), String> {
        Ok(())
    }

    /// Removes a Quicklink by id and persists.
    fn delete_quicklink(&mut self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    /// Configured Custom Commands exposed to Settings › Commands.
    fn custom_commands(&self) -> Vec<CustomCommandEntry> {
        Vec::new()
    }

    /// Adds or updates a Custom Command and persists.
    fn save_custom_command(&mut self, _entry: CustomCommandEntry) -> Result<(), String> {
        Ok(())
    }

    /// Removes a Custom Command by id and persists.
    fn delete_custom_command(&mut self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    /// Returns every snippet (including disabled entries) for Settings › Snippets management.
    fn all_snippets(&self) -> Vec<SnippetEntry> {
        self.search_snippets("")
    }

    /// Adds or updates a Snippet and persists `snippets.json`.
    fn save_snippet(&mut self, _entry: SnippetEntry) -> Result<(), String> {
        Ok(())
    }

    /// Deletes a Snippet by id and persists `snippets.json`.
    fn delete_snippet(&mut self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    /// Toggles a Snippet's enabled flag and persists `snippets.json`.
    fn set_snippet_enabled(&mut self, _id: &str, _enabled: bool) -> Result<(), String> {
        Ok(())
    }

    /// Snapshots the current non-Friday foreground window (HWND + app name) right before Friday
    /// steals focus, so clipboard/snippet paste and window management target the right app.
    fn remember_foreground_window(&mut self) {}

    /// Display name of the remembered foreground target application (for "貼り付け" footer/menu).
    fn paste_target_name(&self) -> Option<String> {
        None
    }

    /// Before a hidden palette shows: reads the remembered window's selection for snippets
    /// that use `{selection}` (C# `ShowPalette` + `SelectionCapture`), with a short head start.
    fn capture_selection_for_snippets(&mut self) {}

    /// Whether the remembered paste target is still window `hwnd` of process `pid` (AI Actions
    /// replace only the selection they read: C# `ReplaceAiSelectionAsync`).
    fn paste_target_matches(&self, _hwnd: isize, _pid: u32) -> bool {
        false
    }

    /// Expands a snippet template using live local date/time, clipboard history, nested snippet
    /// references, pipe modifiers, and any user-supplied argument values.
    fn expand_snippet(
        &self,
        _id: &ItemId,
        _values: &std::collections::HashMap<String, String>,
    ) -> Option<crate::template::SnippetExpansion> {
        None
    }

    /// Opens the Notes Markdown directory in Explorer.
    fn open_notes_folder(&self) -> Result<String, String> {
        Ok("ノートフォルダを開きました".to_owned())
    }

    fn notes_folder_label(&self) -> String {
        let folder = &self.settings().notes_folder;
        if folder.is_empty() {
            r"%APPDATA%\Friday\notes".into()
        } else {
            folder.clone()
        }
    }
}
