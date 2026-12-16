//! Zero-lock UI-thread shared proxy around a single [`RealBackend`] instance so independent
//! native Rune windows (Palette, Settings, Notes, Tile Launcher, Window Switcher) share one
//! search index, one SQLite clipboard store, one filesystem watcher, one icon/thumbnail cache,
//! and one Raw Input service with zero data duplication.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use friday_backend::RealBackend;
use friday_core::models::{
    ActionEntry, AiModelChoice, AiProviderDetail, AiProviderSummary, AiTurn, AiTurnStatus,
    BackupCategory, BackupOpened, BackupPreviewSection, BackupResultLine, ClipboardEntry,
    ClipboardTypeFilter, CustomCommandEntry, FileTypeFilter, FridayWindowKind, IconBitmap,
    IndexStatus, ItemId, ItemKind, NoteDocument, PaletteMode, PreviewData, QuicklinkEntry,
    SearchPage, SnippetEntry, SwitcherWindowItem, TaskEntry, TileSize, TileTab,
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
    ai_rev: AtomicU64,
    update_rev: AtomicU64,
    /// [`ai_fingerprint`] of the shared turns when `ai_rev` last moved: background polls that
    /// changed only the clipboard, apps or shared definitions leave AI mirrors alone (H2).
    ai_fingerprint: Cell<u64>,
    on_change: RefCell<HashMap<FridayWindowKind, Box<dyn Fn()>>>,
    /// Whether the Palette is on screen. A notes-only change skips the hidden Palette (M02):
    /// it dropped its notes mirror on hide and re-reads it when shown.
    palette_visible: RefCell<Option<Box<dyn Fn() -> bool>>>,
}

/// Change marker for the shared AI conversation (FNV-1a over every turn's text, lengths and
/// status), so a same-length replacement of an answer is noticed too.
fn ai_fingerprint(turns: &[AiTurn]) -> u64 {
    fn mix(hash: &mut u64, value: u64) {
        *hash ^= value;
        *hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    fn mix_text(hash: &mut u64, value: &str) {
        mix(hash, value.len() as u64);
        for byte in value.bytes() {
            mix(hash, u64::from(byte));
        }
    }
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    mix(&mut hash, turns.len() as u64);
    for turn in turns {
        mix_text(&mut hash, &turn.question);
        mix_text(&mut hash, &turn.answer_markdown);
        mix_text(&mut hash, &turn.provider);
        mix(
            &mut hash,
            match turn.status {
                AiTurnStatus::Sending => 1,
                AiTurnStatus::Streaming => 2,
                AiTurnStatus::Done => 3,
                AiTurnStatus::Stopped => 4,
                AiTurnStatus::Error => 5,
            },
        );
    }
    hash
}

/// Whether a settings change moves what the notes mirrors hold (the folder or the feature).
fn notes_settings_changed(before: &FridaySettings, after: &FridaySettings) -> bool {
    before.notes_folder != after.notes_folder || before.notes_enabled != after.notes_enabled
}

impl SharedBackendHub {
    pub fn new(backend: RealBackend) -> Rc<Self> {
        Rc::new(Self {
            settings_rev: Arc::new(AtomicU64::new(1)),
            position_reset_rev: Arc::new(AtomicU64::new(0)),
            notes_rev: AtomicU64::new(1),
            tiles_rev: AtomicU64::new(1),
            ai_rev: AtomicU64::new(1),
            update_rev: AtomicU64::new(1),
            ai_fingerprint: Cell::new(ai_fingerprint(backend.ai_turns())),
            backend: RefCell::new(backend),
            on_change: RefCell::new(HashMap::new()),
            palette_visible: RefCell::new(None),
        })
    }

    pub fn ensure_raw_input_registered(&self) {
        self.backend.borrow_mut().ensure_raw_input_registered();
    }

    pub fn release_idle_caches(&self) {
        self.backend.borrow_mut().release_idle_caches();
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

    /// Lets notes-only wakes skip the Palette while it is hidden.
    pub fn set_palette_visibility_probe(&self, visible: impl Fn() -> bool + 'static) {
        *self.palette_visible.borrow_mut() = Some(Box::new(visible));
    }

    /// Wakes every window for a notes-only change, except a hidden Palette (M02): Notes
    /// auto-save no longer runs the hidden Palette's poll every few seconds.
    pub fn wake_for_notes(&self) {
        let palette_hidden = self
            .palette_visible
            .borrow()
            .as_ref()
            .is_some_and(|visible| !visible());
        for (kind, w) in self.on_change.borrow().iter() {
            if !(palette_hidden && *kind == FridayWindowKind::Palette) {
                w();
            }
        }
    }

    /// Bumps `ai_rev` only when the shared AI turns actually changed. Returns the revision.
    fn note_ai_turns(&self, turns: &[AiTurn]) -> u64 {
        let fingerprint = ai_fingerprint(turns);
        if self.ai_fingerprint.replace(fingerprint) == fingerprint {
            self.ai_rev.load(Ordering::Acquire)
        } else {
            self.ai_rev.fetch_add(1, Ordering::AcqRel) + 1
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
            notes_cache: OnceCell::new(),
            notes_rev: self.notes_rev.load(Ordering::Acquire),
            tiles_cache: OnceCell::new(),
            tiles_rev: self.tiles_rev.load(Ordering::Acquire),
            switcher_cache: Vec::new(),
            ai_cache: OnceCell::new(),
            ai_rev: self.ai_rev.load(Ordering::Acquire),
            update_rev: self.update_rev.load(Ordering::Acquire),
        }
    }
}

/// Per-window [`FridayBackend`] adapter backed by a single [`SharedBackendHub`].
///
/// The mirrors satisfy borrowed read APIs. Notes, tiles, and AI populate on first use,
/// invalidate on revision changes, and are dropped when the window goes idle.
pub struct SharedBackendProxy {
    hub: Rc<SharedBackendHub>,
    settings_cache: FridaySettings,
    settings_rev: u64,
    notes_cache: OnceCell<Vec<NoteDocument>>,
    notes_rev: u64,
    tiles_cache: OnceCell<Vec<TileTab>>,
    tiles_rev: u64,
    switcher_cache: Vec<SwitcherWindowItem>,
    ai_cache: OnceCell<Vec<AiTurn>>,
    ai_rev: u64,
    update_rev: u64,
}

impl SharedBackendProxy {
    fn sync_mirrors(&mut self) -> bool {
        let s_rev = self.hub.settings_rev.load(Ordering::Acquire);
        let n_rev = self.hub.notes_rev.load(Ordering::Acquire);
        let t_rev = self.hub.tiles_rev.load(Ordering::Acquire);
        let a_rev = self.hub.ai_rev.load(Ordering::Acquire);
        if s_rev == self.settings_rev
            && n_rev == self.notes_rev
            && t_rev == self.tiles_rev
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
            self.notes_cache.take();
            self.notes_rev = n_rev;
        }
        if t_rev != self.tiles_rev {
            self.tiles_cache.take();
            self.tiles_rev = t_rev;
        }
        if a_rev != self.ai_rev {
            self.ai_cache.take();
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
        self.notes_cache
            .get_or_init(|| self.hub.backend.borrow().notes().to_vec())
    }

    fn notes_mut(&mut self) -> &mut Vec<NoteDocument> {
        self.notes();
        self.notes_cache.get_mut().unwrap()
    }

    fn tile_tabs(&self) -> &[TileTab] {
        self.tiles_cache
            .get_or_init(|| self.hub.backend.borrow().tile_tabs().to_vec())
    }

    fn tile_tabs_mut(&mut self) -> &mut Vec<TileTab> {
        self.tile_tabs();
        self.tiles_cache.get_mut().unwrap()
    }

    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        &self.switcher_cache
    }

    fn ai_turns(&self) -> &[AiTurn] {
        self.ai_cache
            .get_or_init(|| self.hub.backend.borrow().ai_turns().to_vec())
    }

    fn ask_ai(&mut self, prompt: &str) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.ask_ai(prompt);
            self.ai_cache.take();
            self.hub
                .ai_fingerprint
                .set(ai_fingerprint(guard.ai_turns()));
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
            self.notes_cache.take();
            res
        };
        self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_for_notes();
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
            self.notes_cache.take();
            result
        };
        if result.is_ok() {
            self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
            self.hub.wake_for_notes();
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
            // Only a new notes folder or feature switch makes the notes mirrors stale (H2).
            // `sync_mirrors` just ran, so the mirror still holds the settings from before the
            // reload: no clone on this per-poll path.
            let notes_moved =
                reloaded && notes_settings_changed(&self.settings_cache, guard.settings());
            if reloaded {
                self.settings_cache = guard.settings().clone();
            }
            if notes_moved {
                self.notes_cache.take();
            }
            reloaded.then_some(notes_moved)
        };
        if let Some(notes_moved) = reloaded {
            self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
            if notes_moved {
                self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
            }
            self.hub.wake_all();
            changed = true;
        }
        let bg = {
            let mut guard = self.hub.backend.borrow_mut();
            let b = guard.poll_background();
            if b {
                // Clipboard, app and shared-definition updates leave the AI conversation alone.
                let a_rev = self.hub.note_ai_turns(guard.ai_turns());
                if a_rev != self.ai_rev {
                    self.ai_cache.take();
                    self.ai_rev = a_rev;
                }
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

    fn resolve_clipboard_thumbnail(&self, id: &ItemId, target_px: u32) -> Option<IconBitmap> {
        self.hub
            .backend
            .borrow()
            .resolve_clipboard_thumbnail(id, target_px)
    }

    /// Persists first (B08): only a saved change reaches the shared settings, this window's
    /// mirror and the other windows. On a failed save this window keeps the edit it shows (the
    /// error HUD names the failure), the backend keeps what is on disk, and nothing is woken.
    fn notify_settings_changed(&mut self) -> Result<(), String> {
        let result = {
            let mut guard = self.hub.backend.borrow_mut();
            let before = guard.settings().clone();
            *guard.settings_mut() = self.settings_cache.clone();
            let result = guard.notify_settings_changed();
            // The backend drops its draft either way; what it reports now is what is on disk.
            // A save that succeeded but failed to apply still has to reach every window.
            let persisted = result.is_ok() || *guard.settings() != before;
            if !persisted {
                return result;
            }
            self.settings_cache = guard.settings().clone();
            if notes_settings_changed(&before, &self.settings_cache) {
                self.notes_cache.take();
                self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
            }
            result
        };
        self.settings_rev = self.hub.settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_all();
        result
    }

    fn notify_note_saved(&mut self, index: usize) -> Result<(), String> {
        let result = {
            let mut guard = self.hub.backend.borrow_mut();
            if let Some(notes) = self.notes_cache.take() {
                *guard.notes_mut() = notes;
            }
            guard.notify_note_saved(index)
        };
        self.notes_rev = self.hub.notes_rev.fetch_add(1, Ordering::AcqRel) + 1;
        self.hub.wake_for_notes();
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
            if let Some(tiles) = self.tiles_cache.take() {
                *guard.tile_tabs_mut() = tiles;
            }
            guard.notify_tiles_changed()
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
        let mut guard = self.hub.backend.borrow_mut();
        guard.refresh_switcher_windows();
        self.switcher_cache = guard.switcher_windows().to_vec();
    }

    fn clear_switcher_windows(&mut self) {
        self.hub.backend.borrow_mut().clear_switcher_windows();
        self.switcher_cache = Vec::new();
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
        if self.hub.backend.borrow_mut().poll_update() {
            self.hub.update_rev.fetch_add(1, Ordering::AcqRel);
            self.hub.wake_all();
        }
        let revision = self.hub.update_rev.load(Ordering::Acquire);
        std::mem::replace(&mut self.update_rev, revision) != revision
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
        self.switcher_cache = Vec::new();
        self.notes_cache.take();
        self.tiles_cache.take();
        self.ai_cache.take();
        self.hub.backend.borrow_mut().release_view_caches();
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
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.stop_ai();
            self.ai_cache.take();
            self.hub
                .ai_fingerprint
                .set(ai_fingerprint(guard.ai_turns()));
        }
        self.ai_rev = self.hub.ai_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn ask_ai_with_provider(&mut self, provider: Option<&str>, prompt: &str) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.ask_ai_with_provider(provider, prompt);
            self.ai_cache.take();
            self.hub
                .ai_fingerprint
                .set(ai_fingerprint(guard.ai_turns()));
        }
        self.ai_rev = self.hub.ai_rev.fetch_add(1, Ordering::AcqRel) + 1;
    }

    fn clear_ai_conversation(&mut self) {
        {
            let mut guard = self.hub.backend.borrow_mut();
            guard.clear_ai_conversation();
            self.ai_cache.take();
            self.hub
                .ai_fingerprint
                .set(ai_fingerprint(guard.ai_turns()));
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
            self.tiles_cache.take();
            self.notes_cache.take();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(answer: &str, status: AiTurnStatus) -> AiTurn {
        AiTurn {
            question: "q".to_owned(),
            answer_markdown: answer.to_owned(),
            provider: "p".to_owned(),
            status,
        }
    }

    #[test]
    fn ai_fingerprint_moves_only_when_the_conversation_does() {
        let mut turns = vec![turn("a", AiTurnStatus::Streaming)];
        let streaming = ai_fingerprint(&turns);
        assert_eq!(ai_fingerprint(&turns.clone()), streaming);
        turns[0].answer_markdown.push_str("bc");
        let longer = ai_fingerprint(&turns);
        assert_ne!(longer, streaming);
        turns[0].status = AiTurnStatus::Done;
        assert_ne!(ai_fingerprint(&turns), longer);
        let done = ai_fingerprint(&turns);
        turns.push(turn("", AiTurnStatus::Sending));
        assert_ne!(ai_fingerprint(&turns), done);
        assert_ne!(ai_fingerprint(&[]), done);
        // Same lengths and status, different text.
        let same_len = vec![turn("xyz", AiTurnStatus::Done)];
        let other = vec![turn("abc", AiTurnStatus::Done)];
        assert_ne!(ai_fingerprint(&same_len), ai_fingerprint(&other));
    }

    #[test]
    fn stop_ai_drops_the_cached_turns_and_advances_the_ai_revision() {
        let root = std::env::temp_dir().join(format!(
            "friday-app-test-stop-ai-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let backend =
            RealBackend::start_in(friday_backend::paths::FridayPaths::from_root(&root), false);
        let hub = SharedBackendHub::new(backend);
        let mut proxy = hub.proxy();
        // Fill the mirror with a (stale) Streaming turn, as the view would hold mid-answer.
        proxy
            .ai_cache
            .set(vec![turn("partial", AiTurnStatus::Streaming)])
            .unwrap();
        let rev_before = proxy.ai_rev;
        let hub_rev_before = hub.ai_rev.load(Ordering::Acquire);

        proxy.stop_ai();

        assert!(
            proxy.ai_cache.get().is_none(),
            "stop_ai must drop the mirror"
        );
        assert!(proxy.ai_rev > rev_before);
        assert_eq!(proxy.ai_rev, hub.ai_rev.load(Ordering::Acquire));
        assert!(hub.ai_rev.load(Ordering::Acquire) > hub_rev_before);
        assert!(
            proxy
                .ai_turns()
                .iter()
                .all(|t| !matches!(t.status, AiTurnStatus::Streaming | AiTurnStatus::Sending))
        );
        drop(proxy);
        drop(hub);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn only_the_notes_folder_or_switch_invalidates_notes_mirrors() {
        let before = FridaySettings::default();
        let mut after = before.clone();
        after.palette_hotkey = "Ctrl+Space".to_owned();
        after.clipboard_enabled = !before.clipboard_enabled;
        assert!(!notes_settings_changed(&before, &after));
        after.notes_folder = "D:/notes".to_owned();
        assert!(notes_settings_changed(&before, &after));
        let mut toggled = before.clone();
        toggled.notes_enabled = !before.notes_enabled;
        assert!(notes_settings_changed(&before, &toggled));
    }
}
