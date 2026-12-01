//! Typed backend service contracts separating UI (`friday-ui`) from real backend
//! implementations (Phase 3-5) and deterministic Phase 2 mocks (`crate::mock`).

use crate::models::{
    ActionEntry, AiProviderSummary, AiTurn, ClipboardEntry, ClipboardTypeFilter, FileTypeFilter,
    IconBitmap, IndexStatus, ItemId, ItemKind, NoteDocument, PaletteMode, PreviewData, SearchPage,
    SnippetEntry, SwitcherWindowItem, TaskEntry, TileTab,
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
    fn toggle_task_completed(&mut self, id: &ItemId) -> bool;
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

    /// Persist settings changes atomically to disk (and update live runtime bindings).
    fn notify_settings_changed(&mut self) {}

    /// Persist an edited note document atomically to disk.
    fn notify_note_saved(&mut self, _index: usize) {}

    /// Persist modified tile launcher tabs atomically to disk.
    fn notify_tiles_changed(&mut self) {}

    /// Refresh live desktop windows before displaying the Window Switcher.
    fn refresh_switcher_windows(&mut self) {}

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

    /// Stops any in-flight AI generation cleanly.
    fn stop_ai(&mut self) {}

    /// Opens the Friday configuration/data directory (`%APPDATA%\Friday`) in Explorer.
    fn open_data_folder(&self) -> Result<String, String> {
        Ok("設定フォルダを開きました".to_owned())
    }

    /// Clears non-pinned clipboard history entries from the store.
    fn clear_clipboard_history(&mut self) -> Result<String, String> {
        Ok("クリップボード履歴をクリアしました".to_owned())
    }

    /// Exports settings, tiles, and snippets as an atomic JSON backup file and returns its path.
    fn export_backup(&self) -> Result<String, String> {
        Ok("設定を書き出しました".to_owned())
    }
}
