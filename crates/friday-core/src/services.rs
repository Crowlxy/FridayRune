//! Typed backend service contracts separating UI (`friday-ui`) from real backend
//! implementations (Phase 3-5) and deterministic Phase 2 mocks (`crate::mock`).

use crate::models::{
    ActionEntry, AiTurn, ClipboardEntry, ClipboardTypeFilter, FileTypeFilter, ItemId, NoteDocument,
    PaletteMode, PreviewData, SearchPage, SnippetEntry, SwitcherWindowItem, TaskEntry, TileTab,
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
