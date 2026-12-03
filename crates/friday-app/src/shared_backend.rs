//! Zero-lock UI-thread shared proxy around a single [`RealBackend`] instance so independent
//! native Rune windows (Palette, Settings, Notes, Tile Launcher, Window Switcher) share one
//! search index, one SQLite clipboard store, one filesystem watcher, one icon/thumbnail cache,
//! and one Raw Input service with zero data duplication.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use friday_backend::RealBackend;
use friday_core::models::{
    ActionEntry, AiModelChoice, AiProviderDetail, AiProviderSummary, AiTurn, BackupCategory,
    BackupOpened, BackupPreviewSection, BackupResultLine, ClipboardEntry, ClipboardTypeFilter,
    CustomCommandEntry, FileTypeFilter, FridayWindowKind, IconBitmap, IndexStatus, ItemId,
    ItemKind, NoteDocument, PaletteMode, PreviewData, QuicklinkEntry, SearchPage, SnippetEntry,
    SwitcherWindowItem, TaskEntry, TileSize, TileTab,
};
use friday_core::placement::PalettePosition;
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::FridaySettings;
use friday_core::template::SnippetExpansion;

/// Single UI-thread hub backing every independent window in the process.
pub struct SharedBackendHub {
    backend: RefCell<RealBackend>,
    settings_rev: Arc<AtomicU64>,
    position_reset_rev: Arc<AtomicU64>,
    notes_rev: AtomicU64,
    tiles_rev: AtomicU64,
    switcher_rev: AtomicU64,
    ai_rev: AtomicU64,
    on_change: RefCell<HashMap<FridayWindowKind, Box<dyn Fn()>>>,
}

impl SharedBackendHub {
    pub fn new(backend: RealBackend) -> Rc<Self> {
        Rc::new(Self {
            backend: RefCell::new(backend),
            settings_rev: Arc::new(AtomicU64::new(1)),
            position_reset_rev: Arc::new(AtomicU64::new(0)),
            notes_rev: AtomicU64::new(1),
            tiles_rev: AtomicU64::new(1),
            switcher_rev: AtomicU64::new(1),
            ai_rev: AtomicU64::new(1),
            on_change: RefCell::new(HashMap::new()),
        })
    }

    pub fn ensure_raw_input_registered(&self) {
        self.backend.borrow_mut().ensure_raw_input_registered();
    }

    pub fn set_waker(&self, kind: FridayWindowKind, waker: impl Fn() + 'static) {
        self.on_change.borrow_mut().insert(kind, Box::new(waker));
    }

    pub fn remove_waker(&self, kind: FridayWindowKind) {
        self.on_change.borrow_mut().remove(&kind);
    }

    pub fn wake_all(&self) {
        for w in self.on_change.borrow().values() {
            w();
        }
    }

    pub fn settings_revision_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.settings_rev)
    }

    pub fn position_reset_revision_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.position_reset_rev)
    }

    pub fn load_palette_positions(&self) -> BTreeMap<String, PalettePosition> {
        self.backend.borrow().load_palette_positions()
    }

    pub fn save_palette_positions(&self, positions: &BTreeMap<String, PalettePosition>) {
        let _ = self.backend.borrow().save_palette_positions(positions);
    }

    pub fn settings(&self) -> std::cell::Ref<'_, FridaySettings> {
        std::cell::Ref::map(self.backend.borrow(), |backend| backend.settings())
    }

    pub fn tile_launcher_enabled(&self) -> bool {
        self.backend.borrow().settings().tile_launcher_enabled
    }

    pub fn notes_enabled(&self) -> bool {
        self.backend.borrow().settings().notes_enabled
    }

    pub fn tile_tab_grid(&self, tab_idx: usize) -> (usize, usize, TileSize) {
        let guard = self.backend.borrow();
        let tabs = guard.tile_tabs();
        let tab = tabs.get(tab_idx).or_else(|| tabs.first());
        tab.map_or((5, 3, TileSize::Standard), |t| (t.columns, t.rows, t.size))
    }

    pub fn proxy(self: &Rc<Self>) -> SharedBackendProxy {
        let guard = self.backend.borrow();
        SharedBackendProxy {
            hub: Rc::clone(self),
            settings_cache: guard.settings().clone(),
            settings_rev: self.settings_rev.load(Ordering::Acquire),
            notes_cache: guard.notes().to_vec(),
            notes_rev: self.notes_rev.load(Ordering::Acquire),
            tiles_cache: guard.tile_tabs().to_vec(),
            tiles_rev: self.tiles_rev.load(Ordering::Acquire),
            switcher_cache: guard.switcher_windows().to_vec(),
            switcher_rev: self.switcher_rev.load(Ordering::Acquire),
            ai_cache: guard.ai_turns().to_vec(),
            ai_rev: self.ai_rev.load(Ordering::Acquire),
        }
    }
}

/// Per-window [`FridayBackend`] adapter backed by a single [`SharedBackendHub`].
///
/// Local read-only mirrors (`settings_cache`, `notes_cache`, `tiles_cache`, `switcher_cache`,
/// `ai_cache`) satisfy `&self` borrow signatures safely without `unsafe` and synchronize
/// whenever another window bumps a revision counter.
pub struct SharedBackendProxy {
    hub: Rc<SharedBackendHub>,
    settings_cache: FridaySettings,
    settings_rev: u64,
    notes_cache: Vec<NoteDocument>,
    notes_rev: u64,
    tiles_cache: Vec<TileTab>,
    tiles_rev: u64,
    switcher_cache: Vec<SwitcherWindowItem>,
    switcher_rev: u64,
    ai_cache: Vec<AiTurn>,
    ai_rev: u64,
}

impl SharedBackendProxy {
    fn sync_mirrors(&mut self) -> bool {
        let s_rev = self.hub.settings_rev.load(Ordering::Acquire);
        let n_rev = self.hub.notes_rev.load(Ordering::Acquire);
        let t_rev = self.hub.tiles_rev.load(Ordering::Acquire);
        let w_rev = self.hub.switcher_rev.load(Ordering::Acquire);
        let a_rev = self.hub.ai_rev.load(Ordering::Acquire);
        if s_rev == self.settings_rev
            && n_rev == self.notes_rev
            && t_rev == self.tiles_rev
            && w_rev == self.switcher_rev
            && a_rev == self.ai_rev
        {
            return false;
        }
        let guard = self.hub.backend.borrow();
        if s_rev != self.settings_rev {
            self.settings_cache = guard.settings().clone();
            self.settings_rev = s_rev;
        }
        if n_rev != self.notes_rev {
            self.notes_cache = guard.notes().to_vec();
            self.notes_rev = n_rev;
        }
        if t_rev != self.tiles_rev {
            self.tiles_cache = guard.tile_tabs().to_vec();
            self.tiles_rev = t_rev;
        }
        if w_rev != self.switcher_rev {
            self.switcher_cache = guard.switcher_windows().to_vec();
            self.switcher_rev = w_rev;
        }
        if a_rev != self.ai_rev {
            self.ai_cache = guard.ai_turns().to_vec();
            self.ai_rev = a_rev;
        }
        true
    }
}

impl SearchService for SharedBackendProxy {
    fn search_launcher(&self, generation: u64, query: &str, simulate_empty: bool) -> SearchPage {
        self.hub
            .backend
            .borrow()
            .search_launcher(generation, query, simulate_empty)
    }

    fn search_files(
        &self,
        generation: u64,
        query: &str,
        filter: FileTypeFilter,
        folder_scope: Option<&str>,
    ) -> SearchPage {
        self.hub
            .backend
            .borrow()
            .search_files(generation, query, filter, folder_scope)
    }

    fn search_clipboard(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        self.hub.backend.borrow().search_clipboard(query, filter)
    }

    fn search_snippets(&self, query: &str) -> Vec<SnippetEntry> {
        self.hub.backend.borrow().search_snippets(query)
    }

    fn search_tasks(&self, query: &str, show_completed: bool) -> Vec<TaskEntry> {
        self.hub
            .backend
            .borrow()
            .search_tasks(query, show_completed)
    }
}

impl PreviewService for SharedBackendProxy {
    fn preview_file(&self, id: &ItemId, content_query: Option<&str>) -> PreviewData {
        self.hub.backend.borrow().preview_file(id, content_query)
    }

    fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
        self.hub.backend.borrow().preview_clipboard(id)
    }

    fn preview_snippet(&self, id: &ItemId) -> PreviewData {
        self.hub.backend.borrow().preview_snippet(id)
    }
}

impl ActionService for SharedBackendProxy {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
        self.hub.backend.borrow().actions_for(mode, id)
    }

    fn paste_expanded_snippet(&mut self, snippet: &SnippetEntry, text: &ItemId) -> ActionResult {
        self.hub
            .backend
            .borrow_mut()
            .paste_expanded_snippet(snippet, text)
    }

    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        self.hub
            .backend
            .borrow_mut()
            .execute(action_id, target, confirmed)
    }
}

impl WorkspaceService for SharedBackendProxy {
    fn settings(&self) -> &FridaySettings {
        &self.settings_cache
    }

    fn settings_mut(&mut self) -> &mut FridaySettings {
        &mut self.settings_cache
    }

    fn notes(&self) -> &[NoteDocument] {
        &self.notes_cache
    }

    fn notes_mut(&mut self) -> &mut Vec<NoteDocument> {
        &mut self.notes_cache
    }

    fn tile_tabs(&self) -> &[TileTab] {
        &self.tiles_cache
    }

    fn tile_tabs_mut(&mut self) -> &mut Vec<TileTab> {
        &mut self.tiles_cache
    }

    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        &self.switcher_cache
    }

    fn ai_turns(&self) -> &[AiTurn] {
        &self.ai_cache
    }

    fn ask_ai(&mut self, prompt: &str) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.ask_ai(prompt);
            self.ai_cache = guard.ai_turns().to_vec();
        }
        self.ai_rev = self.hub.ai_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn toggle_pin_clipboard(&mut self, id: &ItemId) -> bool {
        self.hub.backend.borrow_mut().toggle_pin_clipboard(id)
    }

    fn toggle_favorite_item(&mut self, id: &ItemId) -> bool {
        self.hub.backend.borrow_mut().toggle_favorite_item(id)
    }

    fn toggle_task_completed(&mut self, id: &ItemId) -> Result<bool, String> {
        let ok = {
            let mut guard = self.hub.backend.borrow_mut();
            let res = guard.toggle_task_completed(id);
            self.notes_cache = guard.notes().to_vec();
            res
        };
        self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
        ok
    }
}

impl SharedBackendProxy {
    fn notes_op<T>(
        &mut self,
        operation: impl FnOnce(&mut RealBackend) -> Result<T, String>,
    ) -> Result<T, String> {
        let result = {
            let mut backend = self.hub.backend.borrow_mut();
            let result = operation(&mut backend);
            self.notes_cache = backend.notes().to_vec();
            result
        };
        if result.is_ok() {
            self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
            self.hub.wake_all();
        }
        result
    }
}

impl FridayBackend for SharedBackendProxy {
    fn poll_background(&mut self) -> bool {
        let mut changed = self.sync_mirrors();
        // settings.json edited outside Friday (S-01): every window picks up the new values.
        let reloaded = {
            let mut guard = self.hub.backend.borrow_mut();
            let reloaded = guard.take_settings_reloaded();
            if reloaded {
                self.settings_cache = guard.settings().clone();
                self.notes_cache = guard.notes().to_vec();
            }
            reloaded
        };
        if reloaded {
            self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
            self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
            self.hub.wake_all();
            changed = true;
        }
        let bg = {
            let mut guard = self.hub.backend.borrow_mut();
            let b = guard.poll_background();
            if b {
                self.ai_cache = guard.ai_turns().to_vec();
                self.ai_rev = self.hub.ai_rev.fetch_add(1, Ordering::AcqRel) + 1;
            }
            b
        };
        if bg {
            changed = true;
        }
        changed
    }

    fn poll_icons_ready(&mut self) -> bool {
        self.hub.backend.borrow_mut().poll_icons_ready()
    }

    fn resolve_icon(
        &self,
        kind: ItemKind,
        target_path: &str,
        target_px: u32,
    ) -> Option<IconBitmap> {
        self.hub
            .backend
            .borrow()
            .resolve_icon(kind, target_path, target_px)
    }

    fn notify_settings_changed(&mut self) -> Result<(), String> {
        let result = {
            let mut guard = self.hub.backend.borrow_mut();
            let changed_folder = guard.settings().notes_folder != self.settings_cache.notes_folder;
            *guard.settings_mut() = self.settings_cache.clone();
            let res = guard.notify_settings_changed();
            self.settings_cache = guard.settings().clone();
            if changed_folder && res.is_ok() {
                self.notes_cache = guard.notes().to_vec();
                self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
            }
            res
        };
        self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
        result
    }

    fn notify_note_saved(&mut self, index: usize) -> Result<(), String> {
        let result = {
            let mut guard = self.hub.backend.borrow_mut();
            *guard.notes_mut() = self.notes_cache.clone();
            let res = guard.notify_note_saved(index);
            self.notes_cache = guard.notes().to_vec();
            res
        };
        self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
        result
    }

    fn refresh_notes(&mut self) -> Result<(), String> {
        self.notes_op(|backend| backend.refresh_notes())
    }

    fn save_note_edit(
        &mut self,
        id: &str,
        original: &str,
        stamp: Option<friday_core::notes::NoteStamp>,
        body: &str,
    ) -> Result<(String, Option<String>), String> {
        self.notes_op(|backend| backend.save_note_edit(id, original, stamp, body))
    }

    fn create_note(&mut self) -> Result<String, String> {
        self.notes_op(|backend| backend.create_note())
    }

    fn rename_note(&mut self, id: &str, title: &str) -> Result<String, String> {
        self.notes_op(|backend| backend.rename_note(id, title))
    }

    fn add_note_task(&mut self, content: &str) -> Result<String, String> {
        self.notes_op(|backend| backend.add_note_task(content))
    }

    fn trash_note(&mut self, id: &str) -> Result<(), String> {
        self.notes_op(|backend| backend.trash_note(id))
    }

    fn notify_tiles_changed(&mut self) -> Result<(), String> {
        let result = {
            let mut guard = self.hub.backend.borrow_mut();
            *guard.tile_tabs_mut() = self.tiles_cache.clone();
            let result = guard.notify_tiles_changed();
            self.tiles_cache = guard.tile_tabs().to_vec();
            result
        };
        self.tiles_rev = self.hub.tiles_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
        result
    }

    fn tiles_read_only(&self) -> bool {
        self.hub.backend.borrow().tiles_read_only()
    }

    fn tile_browser_executable(&self) -> Option<String> {
        self.hub.backend.borrow().tile_browser_executable()
    }

    fn refresh_switcher_windows(&mut self) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.refresh_switcher_windows();
            self.switcher_cache = guard.switcher_windows().to_vec();
        }
        self.switcher_rev = self.hub.switcher_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn clear_switcher_windows(&mut self) {
        self.hub.backend.borrow_mut().clear_switcher_windows();
        self.switcher_cache = Vec::new();
        self.switcher_rev = self.hub.switcher_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn take_window_activation(&mut self) -> Option<isize> {
        self.hub.backend.borrow_mut().take_window_activation()
    }

    fn resolve_window_thumbnail(
        &self,
        window_id: &str,
        max_width: u32,
        max_height: u32,
    ) -> Option<IconBitmap> {
        self.hub
            .backend
            .borrow()
            .resolve_window_thumbnail(window_id, max_width, max_height)
    }

    fn poll_thumbnails_ready(&mut self) -> bool {
        self.hub.backend.borrow_mut().poll_thumbnails_ready()
    }

    fn poll_preview_ready(&mut self) -> bool {
        self.hub.backend.borrow_mut().poll_preview_ready()
    }

    fn update_status(&self) -> friday_core::models::UpdateStatus {
        self.hub.backend.borrow().update_status()
    }

    fn check_for_updates(&mut self, user_initiated: bool) {
        self.hub
            .backend
            .borrow_mut()
            .check_for_updates(user_initiated);
        self.hub.wake_all();
    }

    fn restart_into_update(&mut self) -> Result<(), String> {
        self.hub.backend.borrow_mut().restart_into_update()
    }

    /// The backend change flag is consumed once; wake every window so all of them re-read
    /// `update_status()` (shared across Settings and any other open view).
    fn poll_update(&mut self) -> bool {
        let changed = self.hub.backend.borrow_mut().poll_update();
        if changed {
            self.hub.wake_all();
        }
        changed
    }

    fn poll_raw_input_tile_trigger(&mut self) -> bool {
        self.hub.backend.borrow_mut().poll_raw_input_tile_trigger()
    }

    fn poll_desktop_double_click(&mut self) -> Option<(i32, i32)> {
        self.hub.backend.borrow_mut().poll_desktop_double_click()
    }

    fn poll_keyword_prompt(&mut self) -> Option<ItemId> {
        self.hub.backend.borrow_mut().poll_keyword_prompt()
    }

    fn take_keyword_confirmation(&mut self) -> Option<String> {
        self.hub.backend.borrow_mut().take_keyword_confirmation()
    }

    fn reset_palette_positions(&mut self) -> Result<String, String> {
        let res = self.hub.backend.borrow_mut().reset_palette_positions();
        if res.is_ok() {
            self.hub.position_reset_rev.fetch_add(1, Ordering::AcqRel);
            self.hub.wake_all();
        }
        res
    }

    fn folder_exists(&self, path: &str) -> bool {
        self.hub.backend.borrow().folder_exists(path)
    }

    fn release_idle_caches(&mut self) {
        self.hub.backend.borrow_mut().release_idle_caches();
    }

    fn index_status_hint(&self) -> Option<String> {
        self.hub.backend.borrow().index_status_hint()
    }

    fn record_launch(&mut self, id: &ItemId, query: &str) {
        self.hub.backend.borrow_mut().record_launch(id, query);
    }

    fn index_status(&self) -> IndexStatus {
        self.hub.backend.borrow().index_status()
    }

    fn trigger_index_rescan(&mut self) -> Result<String, String> {
        self.hub.backend.borrow_mut().trigger_index_rescan()
    }

    fn add_registered_folder(&mut self, path: &str) -> Result<String, String> {
        self.hub.backend.borrow_mut().add_registered_folder(path)
    }

    fn remove_registered_folder(&mut self, path: &str) -> Result<String, String> {
        self.hub.backend.borrow_mut().remove_registered_folder(path)
    }

    fn ai_providers(&self) -> Vec<AiProviderSummary> {
        self.hub.backend.borrow().ai_providers()
    }

    fn set_ai_provider_enabled(&mut self, provider_id: &str, enabled: bool) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.set_ai_provider_enabled(provider_id, enabled);
            self.settings_cache = guard.settings().clone();
        }
        self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
    }

    fn set_ai_default_provider(&mut self, provider_id: &str) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.set_ai_default_provider(provider_id);
            self.settings_cache = guard.settings().clone();
        }
        self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
    }

    fn take_settings_notice(&mut self) -> Option<(String, bool)> {
        self.hub.backend.borrow_mut().take_settings_notice()
    }

    fn ai_model_choices(&self) -> Vec<AiModelChoice> {
        self.hub.backend.borrow().ai_model_choices()
    }

    fn set_ai_model_choice(&mut self, provider_id: &str, model: &str) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.set_ai_model_choice(provider_id, model);
            self.settings_cache = guard.settings().clone();
        }
        self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
    }

    fn ai_provider_detail(&self, provider_id: &str) -> Option<AiProviderDetail> {
        self.hub.backend.borrow().ai_provider_detail(provider_id)
    }

    fn set_ai_provider_location(&mut self, provider_id: &str, value: &str) -> Result<(), String> {
        let result = self
            .hub
            .backend
            .borrow_mut()
            .set_ai_provider_location(provider_id, value);
        self.hub.wake_all();
        result
    }

    fn set_ai_model_hidden(&mut self, provider_id: &str, model: &str, hidden: bool) {
        self.hub
            .backend
            .borrow_mut()
            .set_ai_model_hidden(provider_id, model, hidden);
        self.hub.wake_all();
    }

    fn refresh_ai_models(&mut self) {
        self.hub.backend.borrow_mut().refresh_ai_models();
    }

    fn ai_models_revision(&self) -> u64 {
        self.hub.backend.borrow().ai_models_revision()
    }

    fn stop_ai(&mut self) {
        self.hub.backend.borrow_mut().stop_ai();
    }

    fn ask_ai_with_provider(&mut self, provider: Option<&str>, prompt: &str) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.ask_ai_with_provider(provider, prompt);
            self.ai_cache = guard.ai_turns().to_vec();
        }
        self.ai_rev = self.hub.ai_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn clear_ai_conversation(&mut self) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.clear_ai_conversation();
            self.ai_cache = guard.ai_turns().to_vec();
        }
        self.ai_rev = self.hub.ai_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn forget_recent(&mut self, id: &ItemId) -> Result<(), String> {
        self.hub.backend.borrow_mut().forget_recent(id)
    }

    fn open_log_file(&self) -> Result<String, String> {
        self.hub.backend.borrow().open_log_file()
    }

    fn can_uninstall(&self) -> bool {
        self.hub.backend.borrow().can_uninstall()
    }

    fn uninstall(&mut self, remove_data: bool) -> Result<(), String> {
        let result = self.hub.backend.borrow_mut().uninstall(remove_data);
        // Poll every window now so the one that asked quits.
        self.hub.wake_all();
        result
    }

    fn open_data_folder(&self) -> Result<String, String> {
        self.hub.backend.borrow().open_data_folder()
    }

    fn clear_clipboard_history(&mut self) -> Result<String, String> {
        self.hub.backend.borrow_mut().clear_clipboard_history()
    }

    fn backup_suggested_name(&self) -> String {
        self.hub.backend.borrow().backup_suggested_name()
    }

    fn export_backup(
        &mut self,
        path: &str,
        categories: &[BackupCategory],
    ) -> Result<String, String> {
        self.hub
            .backend
            .borrow_mut()
            .export_backup(path, categories)
    }

    fn open_backup(&mut self, path: &str) -> Result<BackupOpened, String> {
        self.hub.backend.borrow_mut().open_backup(path)
    }

    fn preview_backup(&self, categories: &[BackupCategory]) -> Vec<BackupPreviewSection> {
        self.hub.backend.borrow().preview_backup(categories)
    }

    fn import_backup(
        &mut self,
        categories: &[BackupCategory],
    ) -> Result<Vec<BackupResultLine>, String> {
        let res = {
            let mut guard = self.hub.backend.borrow_mut();
            let r = guard.import_backup(categories);
            self.settings_cache = guard.settings().clone();
            self.tiles_cache = guard.tile_tabs().to_vec();
            self.notes_cache = guard.notes().to_vec();
            r
        };
        // Every window shows settings, tiles or notes that the import may have added to.
        self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.tiles_rev = self.hub.tiles_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
        res
    }

    fn close_backup(&mut self) {
        self.hub.backend.borrow_mut().close_backup();
    }

    fn fallback_destinations(&self) -> Vec<(String, String)> {
        self.hub.backend.borrow().fallback_destinations()
    }

    fn shared_definitions_status(&self) -> (usize, usize, Vec<String>) {
        self.hub.backend.borrow().shared_definitions_status()
    }

    fn shared_definitions_loading(&self) -> bool {
        self.hub.backend.borrow().shared_definitions_loading()
    }

    fn reload_shared_definitions(&mut self) {
        self.hub.backend.borrow_mut().reload_shared_definitions();
    }

    fn application_rows(&self) -> Vec<(String, String)> {
        self.hub.backend.borrow().application_rows()
    }

    fn reload_applications(&mut self) {
        self.hub.backend.borrow_mut().reload_applications();
    }

    fn registered_browsers(&self) -> Vec<(String, String)> {
        self.hub.backend.borrow().registered_browsers()
    }

    fn quicklinks(&self) -> Vec<QuicklinkEntry> {
        self.hub.backend.borrow().quicklinks()
    }

    fn save_quicklink(&mut self, entry: QuicklinkEntry) -> Result<(), String> {
        self.hub.backend.borrow_mut().save_quicklink(entry)
    }

    fn delete_quicklink(&mut self, id: &str) -> Result<(), String> {
        self.hub.backend.borrow_mut().delete_quicklink(id)
    }

    fn custom_commands(&self) -> Vec<CustomCommandEntry> {
        self.hub.backend.borrow().custom_commands()
    }

    fn save_custom_command(&mut self, entry: CustomCommandEntry) -> Result<(), String> {
        self.hub.backend.borrow_mut().save_custom_command(entry)
    }

    fn delete_custom_command(&mut self, id: &str) -> Result<(), String> {
        self.hub.backend.borrow_mut().delete_custom_command(id)
    }

    fn all_snippets(&self) -> Vec<SnippetEntry> {
        self.hub.backend.borrow().all_snippets()
    }

    fn save_snippet(&mut self, entry: SnippetEntry) -> Result<(), String> {
        self.hub.backend.borrow_mut().save_snippet(entry)
    }

    fn delete_snippet(&mut self, id: &str) -> Result<(), String> {
        self.hub.backend.borrow_mut().delete_snippet(id)
    }

    fn set_snippet_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        self.hub
            .backend
            .borrow_mut()
            .set_snippet_enabled(id, enabled)
    }

    fn remember_foreground_window(&mut self) {
        self.hub.backend.borrow_mut().remember_foreground_window();
    }

    fn paste_target_name(&self) -> Option<String> {
        self.hub.backend.borrow().paste_target_name()
    }

    fn capture_selection_for_snippets(&mut self) {
        self.hub
            .backend
            .borrow_mut()
            .capture_selection_for_snippets();
    }

    fn paste_target_matches(&self, hwnd: isize, pid: u32) -> bool {
        self.hub.backend.borrow().paste_target_matches(hwnd, pid)
    }

    fn expand_snippet(
        &self,
        id: &ItemId,
        values: &HashMap<String, String>,
    ) -> Option<SnippetExpansion> {
        self.hub.backend.borrow().expand_snippet(id, values)
    }

    fn open_notes_folder(&self) -> Result<String, String> {
        self.hub.backend.borrow().open_notes_folder()
    }

    fn notes_folder_label(&self) -> String {
        self.hub.backend.borrow().notes_folder_label()
    }
}
