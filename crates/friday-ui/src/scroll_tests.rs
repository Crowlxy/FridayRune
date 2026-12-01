//! Keyboard scroll-follow: ↑↓ / PageUp / PageDown / Home / End keep the selected row inside its
//! list viewport (Launcher, File Search `virtual_rows`, Clipboard, Snippets, Tasks).

use friday_core::models::{ItemId, PaletteMode, SearchStatus};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::{FridayUiState, root_view};

struct Ui {
    rt: Runtime<FridayUiState>,
}

impl Ui {
    fn new() -> Self {
        let mut rt = Runtime::new(
            FridayUiState::new(),
            root_view,
            (750.0, 475.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        Self { rt }
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.rt.frame(1.0 / 60.0);
        }
    }

    fn with(&mut self, f: impl FnOnce(&mut FridayUiState)) {
        self.rt.update(|s, _| f(s));
        self.settle();
    }

    fn press(&mut self, key: Key, mods: Mods) -> bool {
        let ev = KeyEvent { key, mods };
        let mut handled = false;
        self.rt.update(|s, tx| handled = s.handle_key(&ev, tx));
        self.rt.frame(1.0 / 60.0);
        self.rt.frame(1.0 / 60.0);
        handled
    }

    fn key(&mut self, key: Key) -> bool {
        self.press(key, Mods::default())
    }

    fn state(&self) -> &FridayUiState {
        &self.rt.state
    }

    fn rect(&self, key: &str) -> Option<[f32; 4]> {
        self.rt.presented(key).map(|(r, _)| r)
    }

    /// The selected row lies fully inside its list viewport.
    fn assert_selected_visible(&self, what: &str) {
        let (list, row) = self.state().selected_row_key().expect("selected row key");
        let v = self
            .rect(list)
            .unwrap_or_else(|| panic!("{what}: viewport {list} missing"));
        let r = self
            .rect(&row)
            .unwrap_or_else(|| panic!("{what}: row {row} not mounted"));
        let (top, bottom) = (v[1] - 0.5, v[1] + v[3] + 0.5);
        assert!(
            r[1] >= top && r[1] + r[3] <= bottom,
            "{what}: row {row} at y {}..{} outside viewport {}..{}",
            r[1],
            r[1] + r[3],
            v[1],
            v[1] + v[3]
        );
    }
}

/// Replaces the current mode's search results with `n` distinct rows.
fn fill_search(s: &mut FridayUiState, n: usize) {
    let base = s
        .search_page
        .items
        .first()
        .cloned()
        .or_else(|| s.search_page.fallbacks.first().cloned())
        .expect("mock results");
    s.search_page.items = (0..n)
        .map(|i| {
            let mut it = base.clone();
            it.id = ItemId(format!("scroll-test-{i}"));
            it.title = format!("scroll_test_{i}.rs");
            it.section = base.section.clone();
            it.arguments.clear();
            it
        })
        .collect();
    s.search_page.fallbacks.clear();
    s.search_page.status = SearchStatus::Ready;
    s.calc_card = None;
    s.color_card = None;
    s.selected = 0;
    s.generation += 1;
}

fn launcher_with(n: usize) -> Ui {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.set_query("a");
        s.refresh_results();
        fill_search(s, n);
    });
    ui
}

fn files_with(n: usize) -> Ui {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.push_mode(PaletteMode::FileSearch);
        fill_search(s, n);
    });
    ui
}

#[test]
fn launcher_down_arrow_scrolls_selected_row_into_view() {
    let mut ui = launcher_with(40);
    let list_top = ui.rect("launcher-list").expect("list")[1];
    let first = ui.rect("item-0-scroll-test-0").expect("first row")[1];
    for step in 1..=25 {
        assert!(ui.key(Key::Down));
        assert_eq!(ui.state().selected, step);
        ui.assert_selected_visible(&format!("launcher ↓ #{step}"));
    }
    // The list really scrolled: the first row moved up out of the viewport.
    let moved = ui.rect("item-0-scroll-test-0").map_or(f32::MIN, |r| r[1]);
    assert!(moved < list_top, "first row still at {moved} (was {first})");
    for step in (0..25).rev() {
        assert!(ui.key(Key::Up));
        assert_eq!(ui.state().selected, step);
        ui.assert_selected_visible(&format!("launcher ↑ to {step}"));
    }
    // Back on the first row the list is at its top again, section header included.
    assert_eq!(
        ui.rect("item-0-scroll-test-0").expect("first row")[1],
        first
    );
}

#[test]
fn launcher_page_keys_home_end_follow_selection() {
    let mut ui = launcher_with(40);
    assert!(ui.key(Key::PageDown));
    assert_eq!(ui.state().selected, crate::keys::PAGE_ROWS);
    ui.assert_selected_visible("PageDown");
    assert!(ui.key(Key::PageDown));
    assert_eq!(ui.state().selected, 2 * crate::keys::PAGE_ROWS);
    ui.assert_selected_visible("PageDown ×2");
    assert!(ui.key(Key::PageUp));
    assert_eq!(ui.state().selected, crate::keys::PAGE_ROWS);
    ui.assert_selected_visible("PageUp");

    // With text in the field, plain Home / End stay with the caret; Ctrl+End jumps the list.
    assert!(!ui.key(Key::End));
    assert_eq!(ui.state().selected, crate::keys::PAGE_ROWS);
    let ctrl = Mods {
        ctrl: true,
        ..Default::default()
    };
    assert!(ui.press(Key::End, ctrl));
    assert_eq!(ui.state().selected, 39);
    ui.assert_selected_visible("Ctrl+End");
    assert!(ui.press(Key::Home, ctrl));
    assert_eq!(ui.state().selected, 0);
    ui.assert_selected_visible("Ctrl+Home");
}

#[test]
fn file_search_virtual_rows_follow_arrows_and_jumps() {
    let mut ui = files_with(200);
    for step in 1..=20 {
        assert!(ui.key(Key::Down));
        assert_eq!(ui.state().selected, step);
        ui.assert_selected_visible(&format!("files ↓ #{step}"));
    }
    // Empty query: End / Home jump the list, reaching rows the virtual list hasn't built.
    assert!(ui.key(Key::End));
    assert_eq!(ui.state().selected, 199);
    ui.assert_selected_visible("files End");
    assert!(ui.key(Key::PageUp));
    assert_eq!(ui.state().selected, 199 - crate::keys::PAGE_ROWS);
    ui.assert_selected_visible("files PageUp");
    assert!(ui.key(Key::Home));
    assert_eq!(ui.state().selected, 0);
    ui.assert_selected_visible("files Home");
}

#[test]
fn clipboard_snippets_and_tasks_follow_arrows() {
    for mode in [
        PaletteMode::Clipboard,
        PaletteMode::Snippets,
        PaletteMode::Tasks,
    ] {
        let mut ui = Ui::new();
        ui.with(|s| {
            s.push_mode(mode);
            match mode {
                PaletteMode::Clipboard => {
                    let base = s.clipboard_items[0].clone();
                    s.clipboard_items = (0..30)
                        .map(|i| {
                            let mut c = base.clone();
                            c.id = ItemId(format!("clip-{i}"));
                            c.pinned = false;
                            c
                        })
                        .collect();
                }
                PaletteMode::Snippets => {
                    let base = s.snippet_items[0].clone();
                    s.snippet_items = (0..30)
                        .map(|i| {
                            let mut c = base.clone();
                            c.id = ItemId(format!("snip-{i}"));
                            c.arguments.clear();
                            c
                        })
                        .collect();
                }
                _ => {
                    let base = s.task_items[0].clone();
                    s.task_items = (0..30)
                        .map(|i| {
                            let mut c = base.clone();
                            c.id = ItemId(format!("task-{i}"));
                            c
                        })
                        .collect();
                }
            }
            s.selected = 0;
        });
        for step in 1..=20 {
            assert!(ui.key(Key::Down));
            assert_eq!(ui.state().selected, step, "{mode:?}");
            ui.assert_selected_visible(&format!("{mode:?} ↓ #{step}"));
        }
        assert!(ui.key(Key::PageUp));
        ui.assert_selected_visible(&format!("{mode:?} PageUp"));
    }
}

#[test]
fn typing_returns_a_scrolled_list_to_its_top() {
    let mut ui = launcher_with(40);
    let first = ui.rect("item-0-scroll-test-0").expect("first row")[1];
    for _ in 0..20 {
        ui.key(Key::Down);
    }
    assert_ne!(ui.rect("item-0-scroll-test-0").map(|r| r[1]), Some(first));
    // What `on_input_change` does after an edit, with the same rows kept for the check.
    ui.rt.update(|s, tx| {
        s.selected = 0;
        crate::keys::reveal_selection(s, tx);
    });
    ui.settle();
    assert_eq!(
        ui.rect("item-0-scroll-test-0").expect("first row")[1],
        first
    );
}

#[test]
fn tab_on_a_folder_completes_a_typed_path() {
    use friday_core::models::ItemKind;
    for mode in [PaletteMode::Launcher, PaletteMode::FileSearch] {
        let mut ui = Ui::new();
        ui.with(|s| {
            s.push_mode(mode);
            if mode == PaletteMode::Launcher {
                s.set_query("a");
                s.refresh_results();
            }
            fill_search(s, 3);
            // The backend's direct path browse answered `C:\Users\` with these entries.
            s.set_query(r"C:\Users\");
            s.search_page.items[1].kind = ItemKind::Folder;
            s.search_page.items[1].target_path = r"C:\Users\demo".to_owned();
            s.search_page.items[2].kind = ItemKind::File;
            s.search_page.items[2].target_path = r"C:\Users\notes.txt".to_owned();
            s.selected = 1;
        });
        assert!(ui.key(Key::Tab), "{mode:?}");
        assert_eq!(ui.state().query.text, r"C:\Users\demo\", "{mode:?}");
        assert_eq!(ui.state().mode, mode, "Tab must not hand a path to AI");
        assert_eq!(ui.state().selected, 0);
    }
}

#[test]
fn tab_without_a_typed_path_keeps_its_old_meaning() {
    use crate::state::is_path_query;
    for q in [
        r"C:\",
        "c:/x",
        r"\\server\share",
        r"~\Desktop",
        "~/x",
        r"%USERPROFILE%\x",
    ] {
        assert!(is_path_query(q), "{q}");
    }
    for q in ["", "見積", "C:", "pdf", "%", "a:b", "http://x"] {
        assert!(!is_path_query(q), "{q}");
    }
    // Launcher, plain text: Tab still opens AI with the text.
    let mut ui = launcher_with(3);
    assert!(ui.key(Key::Tab));
    assert_eq!(ui.state().mode, PaletteMode::Ai);
}
