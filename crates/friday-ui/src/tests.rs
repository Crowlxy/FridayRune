//! Headless UI tests (no GPU): build the root view inside `rune::Runtime` and drive the state machine
//! through the same `handle_key` entry point `friday-app` uses, plus pointer clicks on keyed elements.

use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{DarkPalette, SurfaceMaterial, ThemeMode, WindowMode};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::settings_view::catalog::{self, SearchHit};
use crate::state::{AcrylicParam, SettingsCategory};
use crate::{FridayUiState, root_view};

struct Ui {
    rt: Runtime<FridayUiState>,
    t: f64,
}

impl Ui {
    fn new() -> Self {
        crate::rune_compat::ensure_runtime_hooks();
        let mut rt = Runtime::new(
            FridayUiState::new(),
            root_view,
            (750.0, 475.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        Self { rt, t: 0.0 }
    }

    fn frame(&mut self) {
        self.t += 1.0 / 60.0;
        self.rt.frame(self.t);
    }

    /// Runs several frames so springs / layout animations settle.
    fn settle(&mut self) {
        for _ in 0..90 {
            self.frame();
        }
    }

    fn state(&self) -> &FridayUiState {
        &self.rt.state
    }

    fn with(&mut self, f: impl FnOnce(&mut FridayUiState)) {
        self.rt.update(|s, _| f(s));
        self.frame();
    }

    fn press(&mut self, key: Key, mods: Mods) -> bool {
        let ev = KeyEvent { key, mods };
        let mut handled = false;
        self.rt.update(|s, tx| handled = s.handle_key(&ev, tx));
        self.frame();
        handled
    }

    fn key(&mut self, key: Key) -> bool {
        self.press(key, Mods::default())
    }

    fn ctrl(&mut self, c: char) -> bool {
        self.press(
            Key::Command(c),
            Mods {
                cmd: true,
                ctrl: true,
                ..Default::default()
            },
        )
    }

    fn has(&self, key: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn has_prefix(&self, prefix: &str) -> usize {
        self.rt
            .elements()
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with(prefix)) && !e.exiting)
            .count()
    }

    fn backdrop_blur(&self, key: &str) -> f32 {
        self.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .map(|e| e.backdrop_blur)
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    }

    fn material_count(&self) -> usize {
        self.rt.system_materials().len()
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        self.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    }

    /// Settles transitions, wheels the element's scroll view until it is on screen, then clicks it.
    fn click(&mut self, key: &str) {
        self.settle();
        let mut sign = 1.0;
        for _ in 0..40 {
            let r = self.rect(key);
            if r[1] >= 0.0 && r[1] + r[3] <= 475.0 {
                break;
            }
            let dy = if r[1] + r[3] > 475.0 { -120.0 } else { 120.0 } * sign;
            self.rt.pointer_move(r[0] + r[2] / 2.0, 240.0);
            self.rt.wheel(r[0] + r[2] / 2.0, 240.0, dy);
            self.settle();
            if self.rect(key) == r {
                sign = -sign;
            }
        }
        let r = self.rect(key);
        assert!(
            r[1] >= 0.0 && r[1] + r[3] <= 475.0,
            "{key} not scrolled into view: {r:?}"
        );
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
    }

    fn mode(&mut self, m: PaletteMode) {
        self.with(|s| s.push_mode(m));
        self.settle();
    }
}

// ── Build coverage ───────────────────────────────────────────────────────────

#[test]
fn every_palette_mode_builds_with_its_surface() {
    let mut ui = Ui::new();
    assert!(ui.has("palette-root"));
    assert!(ui.has("search-input"));
    assert!(ui.has("footer-menu-btn"));
    assert!(ui.has_prefix("item-") > 0, "launcher rows");

    for (mode, marker) in [
        (PaletteMode::FileSearch, "split-left"),
        (PaletteMode::Clipboard, "split-left"),
        (PaletteMode::Snippets, "split-left"),
        (PaletteMode::Tasks, "task-rows"),
        (PaletteMode::Ai, "ai-pane"),
    ] {
        ui.mode(mode);
        assert_eq!(ui.state().mode, mode);
        assert!(ui.has(marker), "{mode:?} should render {marker}");
    }
    ui.mode(PaletteMode::FileSearch);
    assert!(ui.has("preview-pane"));
    assert!(ui.has("filter-button"));
}

#[test]
fn every_window_builds() {
    let mut ui = Ui::new();
    for (w, root) in [
        (FridayWindowKind::Settings, "settings-root"),
        (FridayWindowKind::Notes, "notes-root"),
        (FridayWindowKind::WindowSwitcher, "switcher-root"),
        (FridayWindowKind::Palette, "palette-root"),
    ] {
        ui.with(|s| s.open_window(w));
        assert!(ui.has(root), "{w:?} should render {root}");
    }
}

#[test]
fn every_settings_category_renders_its_page() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Settings));
    assert_eq!(SettingsCategory::ALL.len(), 20);
    for cat in SettingsCategory::ALL {
        ui.with(|s| s.navigate_settings(cat));
        assert!(
            ui.has(&format!("settings-page-{cat:?}")),
            "page for {cat:?}"
        );
        assert!(
            ui.has(&format!("set-cat-{cat:?}")),
            "sidebar item for {cat:?}"
        );
    }
    ui.with(|s| s.navigate_settings(SettingsCategory::WindowManagement));
    for command in friday_core::window_layout::ALL_WINDOW_COMMANDS {
        assert!(ui.has(&format!("wm-hotkey-{}", command.short_id)));
    }
    ui.with(|s| s.navigate_settings(SettingsCategory::Ai));
    assert_eq!(
        ui.has_prefix("ai-provider-") / 2,
        6,
        "provider rows + switches"
    );
}

#[test]
fn secondary_windows_render_their_chrome() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    for k in [
        "notes-header",
        "notes-toolbar",
        "note-editor",
        "notes-footer",
        "notes-root",
    ] {
        assert!(ui.has(k), "notes: {k}");
    }
    ui.click("note-format");
    assert!(ui.has("notes-format-bar") && ui.has("fmt-heading"));
    let before = ui.state().note_editor.text.len();
    ui.click("fmt-task");
    assert!(ui.state().note_editor.text.len() > before && ui.state().note_dirty);

    ui.rt.pointer_move(0.0, 0.0);
    ui.with(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    assert!(ui.has("switch-card-0"));
    assert!(!ui.has("switcher-footer"));
    assert_eq!(ui.state().switcher_selected, 1);
    ui.key(Key::Right);
    assert_eq!(ui.state().switcher_selected, 2);
    ui.key(Key::Enter);
    assert_eq!(ui.state().active_window, FridayWindowKind::Palette);
}

// ── Palette keyboard ─────────────────────────────────────────────────────────

#[test]
fn arrow_keys_move_selection() {
    let mut ui = Ui::new();
    assert_eq!(ui.state().selected, 0);
    ui.key(Key::Down);
    ui.key(Key::Down);
    assert_eq!(ui.state().selected, 2);
    ui.key(Key::Up);
    assert_eq!(ui.state().selected, 1);
    ui.key(Key::Up);
    ui.key(Key::Up);
    assert_eq!(
        ui.state().selected,
        0,
        "Up clamps at the first row (MoveSelection)"
    );
    let last = ui.state().selectable_count() - 1;
    for _ in 0..=last + 2 {
        ui.key(Key::Down);
    }
    assert_eq!(ui.state().selected, last, "Down clamps at the last row");
}

#[test]
fn ctrl_k_toggles_action_popover_and_typing_filters_it() {
    let mut ui = Ui::new();
    assert!(ui.ctrl('k'));
    assert!(ui.state().popover_open);
    assert!(ui.has("action-popover") && ui.has("popover-header"));
    let all = ui.state().filtered_popover_actions().len();
    assert!(all > 0);
    ui.key(Key::Text("zzzz".into()));
    assert!(ui.state().filtered_popover_actions().len() < all);
    // C# `PopoverMenu`: Esc clears the menu filter first, then closes.
    ui.key(Key::Escape);
    assert!(ui.state().popover_open);
    ui.key(Key::Escape);
    assert!(!ui.state().popover_open);
    ui.ctrl('k');
    ui.ctrl('k');
    assert!(!ui.state().popover_open, "Ctrl+K closes it again");
}

#[test]
fn escape_ladder_popover_then_query_then_mode() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.with(|s| s.set_query("report"));
    ui.ctrl('k');
    assert!(ui.state().popover_open);

    ui.key(Key::Escape);
    assert!(!ui.state().popover_open);
    assert_eq!(ui.state().query.text, "report");

    ui.key(Key::Escape);
    assert!(ui.state().query.text.is_empty());
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);

    ui.key(Key::Escape);
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
}

#[test]
fn ctrl_y_quick_look_and_ctrl_p_filter_in_file_search() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.ctrl('y');
    assert!(ui.state().quick_look_open);
    assert!(ui.has("quick-look"));
    ui.key(Key::Escape);
    assert!(!ui.state().quick_look_open);

    ui.ctrl('p');
    assert!(ui.state().filter_menu_open);
    assert!(ui.has("filter-dropdown"));
    ui.key(Key::Down);
    ui.key(Key::Enter);
    assert!(!ui.state().filter_menu_open);
    assert_ne!(
        ui.state().file_filter,
        friday_core::models::FileTypeFilter::default()
    );
}

#[test]
fn compact_mode_expands_on_down() {
    let mut ui = Ui::new();
    ui.with(|s| s.backend.settings_mut().window_mode = friday_core::settings::WindowMode::Compact);
    ui.settle();
    assert!(ui.state().is_compact());
    let root_h = |ui: &Ui| {
        ui.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("palette-root"))
            .map(|e| e.rect[3])
            .unwrap()
    };
    assert!(
        root_h(&ui) < 80.0,
        "compact height ≈ 64, got {}",
        root_h(&ui)
    );
    ui.key(Key::Down);
    assert!(ui.state().manually_expanded);
    assert!(!ui.state().is_compact());
    ui.settle();
    assert!(root_h(&ui) > 400.0, "expanded height, got {}", root_h(&ui));
}

#[test]
fn clipboard_ctrl_digit_and_keycaps() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Clipboard);
    ui.with(|s| s.ctrl_held = true);
    // Number keys belong to the pinned shelf only (Friday `ClipboardRules`): the mock has one
    // pinned clip, listed first, so only row 0 carries a keycap.
    let pinned = ui
        .state()
        .clipboard_items
        .iter()
        .filter(|c| c.pinned)
        .count();
    assert_eq!(pinned, 1, "mock seeds exactly one pinned clip");
    assert!(ui.state().clipboard_items[0].pinned);
    assert!(ui.has("clip-shortcut-0"));
    assert!(!ui.has("clip-shortcut-1"), "unpinned rows have no number");
    ui.with(|s| s.selected = 2);
    ui.ctrl('2');
    assert_eq!(
        ui.state().selected,
        2,
        "no second pinned clip: Ctrl+2 does nothing"
    );
    assert!(!ui.state().hide_requested);
    ui.ctrl('1');
    assert_eq!(
        ui.state().selected,
        0,
        "Ctrl+1 pastes the first pinned clip"
    );
    assert!(ui.state().hud.is_some(), "paste reports a HUD");
    assert!(
        ui.state().hide_requested,
        "a successful paste dismisses the palette"
    );
}

#[test]
fn tasks_space_and_ctrl_d() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Tasks);
    let first = ui.state().task_items.first().cloned().expect("mock tasks");
    assert!(ui.has("task-check-0"));
    // C# `QueryBox_KeyDown` has no Space binding: the palette leaves Space to the search field.
    assert!(!ui.key(Key::Text(" ".into())));
    ui.with(|s| {
        s.set_query("");
        s.refresh_results();
        s.selected = 0;
    });
    // Enter toggles the task (C# `ExecuteSelected` → `ToggleTaskDoneAsync`).
    ui.key(Key::Enter);
    let now = ui
        .state()
        .backend
        .search_tasks("", true)
        .into_iter()
        .find(|t| t.id == first.id)
        .map(|t| t.completed);
    assert_eq!(now, Some(!first.completed));
    let shown = ui.state().show_completed_tasks;
    ui.ctrl('d');
    assert_ne!(ui.state().show_completed_tasks, shown);
}

#[test]
fn left_menu_click_opens_windows_and_toggles() {
    let mut ui = Ui::new();
    ui.click("footer-menu-btn");
    assert!(ui.state().left_menu_open);
    // C# `ToggleAppMenu`: 設定を開く / ログを開く / Friday を終了, nothing else.
    assert!(ui.has("left-menu-log") && ui.has("left-menu-exit"));
    assert!(!ui.has("left-menu-tiles") && !ui.has("left-menu-surface"));
    ui.click("left-menu-settings");
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);

    ui.with(|s| s.open_window(FridayWindowKind::Palette));
    ui.with(|s| s.toggle_left_menu());
    ui.click("left-menu-exit");
    assert!(ui.state().exit_requested);
}

// ── Surfaces: Windows 11 Acrylic vs Opaque, frosted popovers ─────────────────

#[test]
fn acrylic_and_opaque_surfaces_on_every_translucent_window() {
    let mut ui = Ui::new();
    for window in [
        FridayWindowKind::Palette,
        FridayWindowKind::Notes,
        FridayWindowKind::WindowSwitcher,
    ] {
        ui.with(|s| {
            s.open_window(window);
            s.backend.settings_mut().surface_material = SurfaceMaterial::Acrylic;
        });
        ui.settle();
        assert_eq!(
            ui.material_count(),
            1,
            "{window:?}: Acrylic requests one native system material"
        );
        ui.with(|s| s.backend.settings_mut().surface_material = SurfaceMaterial::Opaque);
        ui.settle();
        assert_eq!(
            ui.material_count(),
            0,
            "{window:?}: Opaque draws the solid surface without a material"
        );
    }

    // Settings shares the window surface: Acrylic requests one material, Opaque none.
    ui.with(|s| {
        s.backend.settings_mut().surface_material = SurfaceMaterial::Acrylic;
        s.open_window(FridayWindowKind::Settings);
    });
    ui.settle();
    assert_eq!(
        ui.material_count(),
        1,
        "Settings draws the same Acrylic window surface"
    );
    ui.with(|s| s.backend.settings_mut().surface_material = SurfaceMaterial::Opaque);
    ui.settle();
    assert_eq!(ui.material_count(), 0, "Opaque Settings has no material");

    // Compact mode keeps the Acrylic surface on the 64px bar.
    ui.with(|s| {
        s.backend.settings_mut().surface_material = SurfaceMaterial::Acrylic;
        s.open_window(FridayWindowKind::Palette);
        s.backend.settings_mut().window_mode = WindowMode::Compact;
        s.query.clear();
        s.manually_expanded = false;
        s.refresh_results();
    });
    ui.settle();
    assert_eq!(ui.material_count(), 1);
}

#[test]
fn acrylic_scrim_stays_translucent_and_calibrated() {
    use crate::widgets::acrylic_scrim_alpha;
    assert!((acrylic_scrim_alpha(52.0, true) - 0.62).abs() < 0.01);
    assert!((acrylic_scrim_alpha(52.0, false) - 0.74).abs() < 0.01);
    for o in [0.0, 20.0, 52.0, 90.0, 100.0, 500.0] {
        for dark in [true, false] {
            assert!(
                acrylic_scrim_alpha(o, dark) < 1.0,
                "alpha >= 1.0 would silently drop the material"
            );
        }
    }
}

#[test]
fn acrylic_scrim_densifies_without_live_blur() {
    let root_alpha = |ui: &Ui| {
        ui.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("palette-root"))
            .map(|e| e.fill.a)
            .expect("palette-root")
    };
    // Headless: no OS blur behind the window → dense matte fallback.
    let mut ui = Ui::new();
    ui.settle();
    assert!((root_alpha(&ui) - 0.94).abs() < 0.01, "{}", root_alpha(&ui));

    // Eligible Windows 11 surface → calibrated translucent scrim over the live Acrylic.
    ui.rt
        .set_window_backdrop_supported(rune::WindowBackdrop::Acrylic, true);
    ui.with(|s| s.refresh_results());
    ui.settle();
    assert!((root_alpha(&ui) - 0.62).abs() < 0.01, "{}", root_alpha(&ui));

    // Opaque is fully solid either way.
    ui.with(|s| s.backend.settings_mut().surface_material = SurfaceMaterial::Opaque);
    ui.settle();
    assert!((root_alpha(&ui) - 1.0).abs() < 1e-4);
}

/// Glass slots (by mark) whose rect sits inside the element keyed `key`.
fn glass_marks_inside(ui: &Ui, key: &str) -> Vec<u32> {
    let r = ui.rect(key);
    ui.rt
        .effect_slots()
        .filter(|slot| {
            let g = slot.rect;
            g[0] >= r[0] - 0.5
                && g[1] >= r[1] - 0.5
                && g[0] + g[2] <= r[0] + r[2] + 0.5
                && g[1] + g[3] <= r[1] + r[3] + 0.5
        })
        .map(|slot| slot.mark)
        .collect()
}

#[test]
fn popovers_and_dialogs_are_thick_liquid_glass() {
    use friday_ui_glass::MARK_GLASS_THICK;
    let mut ui = Ui::new();
    ui.with(|s| {
        s.set_query("見積");
        s.selected = 1;
        s.refresh_results();
        s.open_popover();
    });
    ui.settle();
    assert!(ui.has("action-popover-glass"));
    assert!(glass_marks_inside(&ui, "action-popover").contains(&MARK_GLASS_THICK));
    // The glass replaces the old frosted scrim: nothing blurs or fills under it.
    assert_eq!(ui.backdrop_blur("action-popover"), 0.0);

    ui.with(|s| {
        s.popover_open = false;
        s.toggle_left_menu();
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "left-menu").contains(&MARK_GLASS_THICK));
    assert!(ui.has("left-menu-settings"));

    ui.with(|s| {
        s.left_menu_open = false;
        s.push_mode(PaletteMode::FileSearch);
        s.toggle_filter_menu();
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "filter-dropdown").contains(&MARK_GLASS_THICK));

    ui.with(|s| {
        s.filter_menu_open = false;
        s.selected = 3;
        s.refresh_preview();
        s.quick_look_open = true;
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "quick-look").contains(&MARK_GLASS_THICK));

    ui.with(|s| {
        s.quick_look_open = false;
        s.confirm_dialog = Some(friday_core::models::ConfirmDialog {
            title: "削除しますか？".into(),
            message: "元に戻せません。".into(),
            confirm_label: "削除".into(),
            cancel_label: "キャンセル".into(),
            destructive: true,
            default_confirm: false,
            pending_action_id: "delete".into(),
            pending_target_id: friday_core::models::ItemId::from("x"),
        });
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "confirm-dialog").contains(&MARK_GLASS_THICK));
}

#[test]
fn floating_controls_are_regular_glass_and_content_is_flat() {
    use friday_ui_glass::MARK_GLASS_REGULAR;
    let mut ui = Ui::new();
    ui.with(|s| {
        s.backend.settings_mut().ai_quick_ask_tab = true;
        s.set_query("1980*1.1");
        s.refresh_results();
    });
    ui.settle();
    // Cards are list content: flat, like the rows around them.
    assert!(glass_marks_inside(&ui, "calc-card").is_empty());
    assert!(glass_marks_inside(&ui, "quick-ai").contains(&MARK_GLASS_REGULAR));

    ui.with(|s| {
        s.set_query("#1F4E79");
        s.refresh_results();
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "color-card").is_empty());

    ui.with(|s| {
        s.hud = Some(friday_core::models::HudNotice {
            message: "コピーしました".into(),
            is_error: false,
        })
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "hud-toast").contains(&MARK_GLASS_REGULAR));

    ui.with(|s| {
        s.hud = None;
        s.open_window(FridayWindowKind::Notes);
        s.note_toolbar_open = true;
        s.note_find_open = true;
    });
    ui.settle();
    // Notes uses GPU UiGlassCompositor: the floating format and find bars use Regular Liquid Glass,
    // popovers/switcher/dialogs use Thick/Menu, and the fixed header toolbar is plain.
    assert!(glass_marks_inside(&ui, "notes-toolbar").is_empty());
    assert!(glass_marks_inside(&ui, "notes-format-bar").contains(&MARK_GLASS_REGULAR));
    assert!(glass_marks_inside(&ui, "note-find-bar").contains(&MARK_GLASS_REGULAR));
    ui.with(|s| s.note_switcher_open = true);
    ui.settle();
    assert!(glass_marks_inside(&ui, "note-switcher").contains(&friday_ui_glass::MARK_GLASS_THICK));

    ui.with(|s| {
        s.open_window(FridayWindowKind::Palette);
        s.mode = PaletteMode::FileSearch;
        s.refresh_results();
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "filter-button").contains(&MARK_GLASS_REGULAR));

    ui.with(|s| {
        s.open_window(FridayWindowKind::WindowSwitcher);
        s.switcher.searching = true;
        s.switcher.holding = true;
    });
    ui.settle();
    assert!(glass_marks_inside(&ui, "switcher-query-field").contains(&MARK_GLASS_REGULAR));
    assert!(glass_marks_inside(&ui, "switcher-footer-pill").contains(&MARK_GLASS_REGULAR));
}

#[test]
fn quick_ai_pill_and_tab_are_off_by_default() {
    let mut ui = Ui::new();
    assert!(!ui.state().backend.settings().ai_quick_ask_tab);
    assert!(!ui.has("quick-ai"), "pill is opt-in");
    let turns = ui.state().backend.ai_turns().len();
    ui.with(|s| s.set_query("今日の予定"));
    assert!(ui.key(Key::Tab), "Tab is still swallowed in the palette");
    assert_eq!(
        ui.state().mode,
        PaletteMode::Launcher,
        "Tab must not open AI while the setting is off"
    );
    assert_eq!(
        ui.state().backend.ai_turns().len(),
        turns,
        "nothing was sent"
    );

    // Even if `ai_quick_ask_tab` is on, disabling AI hides the pill and disables Tab-to-AI.
    ui.with(|s| {
        s.backend.settings_mut().ai_enabled = false;
        s.backend.settings_mut().ai_quick_ask_tab = true;
    });
    assert!(!ui.has("quick-ai"), "AI disabled hides the pill");
    assert!(ui.key(Key::Tab));
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
}

#[test]
fn quick_ai_pill_and_tab_open_ai() {
    let mut ui = Ui::new();
    ui.with(|s| s.backend.settings_mut().ai_quick_ask_tab = true);
    assert!(
        ui.has("quick-ai"),
        "Launcher header shows the Quick AI pill"
    );
    ui.click("quick-ai");
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    assert!(!ui.has("quick-ai"), "pill is Launcher-only");

    let mut ui = Ui::new();
    ui.with(|s| {
        s.backend.settings_mut().ai_quick_ask_tab = true;
        s.set_query("今日の予定");
    });
    assert!(ui.key(Key::Tab));
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    // C# `AiConversation.Start` clears the previous conversation, then asks.
    assert_eq!(
        ui.state().backend.ai_turns().len(),
        1,
        "typed text is sent to AI as a fresh conversation"
    );
}

// ── Settings ─────────────────────────────────────────────────────────────────

#[test]
fn settings_navigation_history_and_click() {
    let mut ui = Ui::new();
    ui.ctrl(',');
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
    ui.click("set-cat-Clipboard");
    assert_eq!(ui.state().settings_tab, SettingsCategory::Clipboard);
    ui.click("set-cat-About");
    assert_eq!(ui.state().settings_tab, SettingsCategory::About);
    ui.click("settings-back");
    assert_eq!(ui.state().settings_tab, SettingsCategory::Clipboard);
    ui.click("settings-forward");
    assert_eq!(ui.state().settings_tab, SettingsCategory::About);
    ui.press(
        Key::Left,
        Mods {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(ui.state().settings_tab, SettingsCategory::Clipboard);
    ui.key(Key::Escape);
    assert_eq!(ui.state().active_window, FridayWindowKind::Palette);
}

#[test]
fn settings_search_finds_all_21_categories() {
    for cat in SettingsCategory::ALL {
        let title = catalog::info(cat).title;
        let hits = catalog::search(title);
        assert!(
            hits.iter()
                .any(|h| matches!(h, SearchHit::Category(c) if *c == cat)),
            "search({title}) should hit {cat:?}"
        );
    }
    assert!(
        catalog::search("コマンド")
            .iter()
            .any(|h| matches!(h, SearchHit::Category(SettingsCategory::Commands)))
    );
    assert!(
        // Full-width 「ｅｓｃ」 folds to the 「Esc キー」 row (the sign-in row is 「サインイン時に開く」 as
        // in C#, so it no longer carries "Windows").
        catalog::search("ｅｓｃ").iter().any(|h| matches!(
            h,
            SearchHit::Row {
                cat: SettingsCategory::General,
                ..
            }
        )),
        "width folding"
    );
    assert!(catalog::search("存在しない設定xyz").is_empty());

    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::Settings);
        s.settings_search.replace_text("クリップ");
    });
    assert!(ui.has_prefix("settings-result-") > 0);
    ui.click("settings-result-0");
    assert_eq!(ui.state().settings_tab, SettingsCategory::Clipboard);
    ui.with(|s| s.settings_search.replace_text("存在しない設定xyz"));
    assert!(ui.has("settings-search-empty"));
}

#[test]
fn theme_palette_and_surface_material_controls() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Settings));
    assert_eq!(ui.state().settings_tab, SettingsCategory::General);

    assert_eq!(ui.state().backend.settings().theme, ThemeMode::Dark);
    ui.with(|s| s.toggle_theme());
    assert_eq!(ui.state().backend.settings().theme, ThemeMode::Light);
    ui.with(|s| s.toggle_theme());

    let swatch = ui
        .rt
        .elements()
        .iter()
        .filter_map(|e| e.key.clone())
        .find(|k| k.ends_with("-dark-midnight"))
        .expect("Midnight swatch");
    ui.click(&swatch);
    assert_eq!(
        ui.state().backend.settings().dark_palette,
        DarkPalette::Midnight
    );

    // 背景マテリアル: segments mutate `surface_material`, steppers clamp to their ranges.
    assert!(catalog::search("アクリル").iter().any(|h| matches!(
        h,
        SearchHit::Row {
            cat: SettingsCategory::General,
            ..
        }
    )));
    let keys_ending = |ui: &Ui, suffix: &str| -> Vec<String> {
        ui.rt
            .elements()
            .iter()
            .filter_map(|e| e.key.clone())
            .filter(|k| k.ends_with(suffix))
            .collect()
    };
    let opaque = keys_ending(&ui, "-Opaque");
    assert_eq!(opaque.len(), 1, "one 不透明 segment: {opaque:?}");
    ui.click(&opaque[0]);
    assert_eq!(
        ui.state().backend.settings().surface_material,
        SurfaceMaterial::Opaque
    );
    let acrylic = keys_ending(&ui, "-Acrylic");
    assert_eq!(acrylic.len(), 1, "one アクリル segment: {acrylic:?}");
    ui.click(&acrylic[0]);
    assert_eq!(
        ui.state().backend.settings().surface_material,
        SurfaceMaterial::Acrylic
    );

    // Two steppers on 一般: アクリルの濃さ first, 輝度バランス second.
    let plus = keys_ending(&ui, "-plus");
    let minus = keys_ending(&ui, "-minus");
    assert_eq!((plus.len(), minus.len()), (2, 2), "{plus:?} {minus:?}");
    let o = ui.state().backend.settings().acrylic_opacity;
    ui.click(&plus[0]);
    assert!((ui.state().backend.settings().acrylic_opacity - (o + 5.0)).abs() < 0.01);
    ui.with(|s| s.step_acrylic(AcrylicParam::Opacity, 1000.0));
    assert_eq!(
        ui.state().backend.settings().acrylic_opacity,
        90.0,
        "max 90%"
    );
    ui.with(|s| s.step_acrylic(AcrylicParam::Opacity, -1000.0));
    assert_eq!(
        ui.state().backend.settings().acrylic_opacity,
        20.0,
        "min 20%"
    );
    ui.click(&minus[1]);
    assert!((ui.state().backend.settings().acrylic_luminosity - 77.0).abs() < 0.01);
    ui.with(|s| s.step_acrylic(AcrylicParam::Luminosity, -1000.0));
    assert_eq!(
        ui.state().backend.settings().acrylic_luminosity,
        40.0,
        "min 40%"
    );
    ui.with(|s| s.step_acrylic(AcrylicParam::Luminosity, 1000.0));
    assert_eq!(
        ui.state().backend.settings().acrylic_luminosity,
        100.0,
        "max 100%"
    );
}

// ── Conditional surfaces: every branch renders at least once ────────────────

#[test]
fn conditional_palette_surfaces_render() {
    use friday_core::models::{ConfirmDialog, ItemId};

    let mut ui = Ui::new();

    // Launcher: Getting Started, No Results, calc / color cards, share-disconnected banner.
    ui.with(|s| {
        s.simulate_empty_getting_started = true;
        s.refresh_results();
    });
    ui.settle();
    assert!(
        ui.has("hint-search") && ui.has("hint-calc"),
        "getting started"
    );
    ui.with(|s| {
        s.simulate_empty_getting_started = false;
        s.set_query("qqqqzzzzxxxx");
        s.refresh_results();
    });
    assert!(ui.has("empty-notice"), "no results");
    ui.with(|s| {
        s.set_query("1+2");
        s.refresh_results();
    });
    assert!(ui.has("calc-card"));
    ui.with(|s| {
        s.set_query("#ff0000");
        s.refresh_results();
    });
    assert!(ui.has("color-card"));
    ui.with(|s| {
        s.backend.set_simulate_share_disconnected(true);
        s.set_query("");
        s.refresh_results();
    });
    assert!(ui.has("share-warning"));
    ui.with(|s| s.backend.set_simulate_share_disconnected(false));

    // An argument chip becomes focused when a required value is missing on submit.
    ui.with(|s| {
        s.set_query("ポータル");
        s.refresh_results();
    });
    let idx = (0..ui.state().selectable_count())
        .find(|&i| {
            let mut probe = FridayUiState::new();
            probe.set_query("ポータル");
            probe.refresh_results();
            probe.select(i);
            probe.selected_item_id() == Some(ItemId::from("ql:portal"))
        })
        .expect("portal quicklink in results");
    ui.with(|s| s.select(idx));
    assert!(
        ui.has("arg-chip-0") || ui.has("arg-input-0"),
        "argument chip"
    );
    ui.key(Key::Enter);
    assert_eq!(ui.state().focused_arg, Some(0));
    assert!(ui.state().hud.is_none());

    // Confirm dialog swallows keys; Esc closes it.
    ui.with(|s| {
        s.confirm_dialog = Some(ConfirmDialog {
            title: "削除しますか？".into(),
            message: "元に戻せません".into(),
            confirm_label: "削除".into(),
            cancel_label: "キャンセル".into(),
            destructive: true,
            default_confirm: false,
            pending_action_id: "delete".into(),
            pending_target_id: ItemId::from("x"),
        })
    });
    assert!(ui.has("confirm-dialog") && ui.has("dlg-confirm") && ui.has("dlg-cancel"));
    ui.key(Key::Down);
    assert!(ui.state().confirm_dialog.is_some());
    ui.key(Key::Escape);
    assert!(ui.state().confirm_dialog.is_none());

    // File search skeleton.
    ui.mode(PaletteMode::FileSearch);
    ui.with(|s| {
        s.backend.set_simulate_content_loading(true);
        s.refresh_results();
    });
    assert!(ui.has("skel-0") && ui.has("skel-8"), "9 skeleton rows");
    ui.with(|s| {
        s.backend.set_simulate_content_loading(false);
        s.refresh_results();
    });

    // Clipboard Quick Look + filter.
    ui.mode(PaletteMode::Clipboard);
    ui.ctrl('y');
    assert!(ui.has("quick-look"));
    ui.key(Key::Escape);
    ui.ctrl('p');
    assert!(ui.has("filter-dropdown") && ui.has("filter-opt-0"));
    ui.key(Key::Escape);

    // Snippets with a choice argument (会議室) → choice dropdown when the argument is focused.
    ui.mode(PaletteMode::Snippets);
    let mtg = ui
        .state()
        .snippet_items
        .iter()
        .position(|x| x.id == ItemId::from("snip:mtg"))
        .expect("snip:mtg");
    ui.with(|s| s.select(mtg));
    let choice_arg = ui
        .state()
        .active_arg_choices
        .iter()
        .position(|c| !c.is_empty())
        .expect("argument with choices");
    ui.with(|s| s.focused_arg = Some(choice_arg));
    assert!(ui.has("arg-choices") && ui.has("arg-choice-0"));

    // AI pane: C# has no send-confirmation block (MainWindow.Ai*.cs); a typed follow-up is sent
    // with Enter straight away.
    ui.mode(PaletteMode::Ai);
    ui.with(|s| {
        s.set_query("要約して");
        s.refresh_results();
    });
    assert!(!ui.has("ai-confirm") && !ui.has("ai-send"));
}

#[test]
fn conditional_window_surfaces_render() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    ui.ctrl('f');
    assert!(ui.state().note_find_open && ui.has("note-find-input"));
    ui.with(|s| s.note_find_query.replace_text("a"));
    assert!(ui.has("note-find-bar"));
    ui.key(Key::Escape);
    assert!(!ui.state().note_find_open);
    ui.click("note-browse");
    assert!(ui.has("note-switcher") && ui.has("note-item-0"));
    if ui.state().backend.notes().len() > 1 {
        ui.click("note-item-1");
        assert_eq!(ui.state().active_note_idx, 1);
    }
}

fn palette_root_h(ui: &Ui) -> f32 {
    ui.rect("palette-root")[3]
}

/// One poll-driven animation frame at frame-clock `now`, as `friday-app`'s `on_poll` runs it.
/// A poll's commit is unprompted, which Rune applies as an instant one (layout lands at once).
fn anim_frame(ui: &mut Ui, now: f64) -> f32 {
    ui.rt.update(|s, tx| {
        s.step_animations(now, tx);
        tx.instant();
    });
    ui.frame();
    palette_root_h(ui)
}

#[test]
fn compact_expansion_springs_open_on_typing_and_collapses_at_once_on_clear() {
    use crate::tokens::dim;
    let mut ui = Ui::new();
    ui.with(|s| s.backend.settings_mut().window_mode = WindowMode::Compact);
    ui.settle();
    // Un-stepped views (headless scenes) render the target directly.
    assert_eq!(palette_root_h(&ui), dim::PANEL_COMPACT_HEIGHT);

    // First live frame seeds the spring from what is on screen; at rest it asks for nothing.
    assert_eq!(anim_frame(&mut ui, 10.0), dim::PANEL_COMPACT_HEIGHT);
    assert!(ui.state().expansion_spring.is_settled());

    // Typing a character (an instant commit in Rune) expands through the spring.
    ui.with(|s| {
        s.query.replace_text("見".to_owned());
        s.refresh_results();
    });
    assert!(!ui.state().is_compact());
    // Idle time since the last motion is never integrated: the clock restarts on this frame.
    assert_eq!(anim_frame(&mut ui, 12.0), dim::PANEL_COMPACT_HEIGHT);
    let mid = anim_frame(&mut ui, 12.08);
    assert!(
        mid > dim::PANEL_COMPACT_HEIGHT + 1.0 && mid < dim::PANEL_HEIGHT - 1.0,
        "intermediate height at 80 ms, got {mid}"
    );
    assert!(ui.has("palette-body-clip"), "body mounts while opening");
    assert_eq!(
        ui.state().desired_window_size(),
        (
            dim::PANEL_WIDTH,
            dim::PANEL_HEIGHT + dim::SPRING_OVERSHOOT_HEADROOM
        ),
        "window reserves transparent overshoot headroom while the spring is in flight"
    );
    let mut now = 12.08;
    let mut max_h = mid;
    while now < 12.8 {
        now += 1.0 / 60.0;
        max_h = max_h.max(anim_frame(&mut ui, now));
    }
    assert!(
        max_h > dim::PANEL_HEIGHT + 4.0
            && max_h <= dim::PANEL_HEIGHT + dim::SPRING_OVERSHOOT_HEADROOM,
        "expanding spring visibly overshoots past 475 within headroom, got {max_h}"
    );
    assert_eq!(palette_root_h(&ui), dim::PANEL_HEIGHT);
    assert!(ui.state().expansion_spring.is_settled());
    assert_eq!(
        ui.state().desired_window_size(),
        (dim::PANEL_WIDTH, dim::PANEL_HEIGHT),
        "window trims overshoot headroom once settled"
    );
    assert!(!ui.has("palette-body-veil"), "veil lifts once open");

    // Clearing the query collapses at once: C# `UpdateShape` animates only the expansion
    // (`ResizeToPanel(animate: !collapsed && AppWindow.IsVisible)`).
    ui.with(|s| {
        s.query.replace_text(String::new());
        s.refresh_results();
    });
    assert!(ui.state().is_compact());
    assert_eq!(anim_frame(&mut ui, 20.0), dim::PANEL_COMPACT_HEIGHT);
    assert!(ui.state().expansion_spring.is_settled());
    assert!(!ui.has("palette-footer"));
    assert_eq!(
        ui.state().desired_window_size(),
        (dim::PANEL_WIDTH, dim::PANEL_COMPACT_HEIGHT),
        "window shrinks cleanly to 64px in Compact rest state"
    );
}

#[test]
fn either_motion_preference_enables_reduction() {
    let mut ui = Ui::new();
    for (system, app, expected) in [
        (false, false, false),
        (true, false, true),
        (true, true, true),
        (false, true, true),
        (false, false, false),
    ] {
        ui.rt.set_system_reduced_motion(system);
        ui.with(|s| s.backend.settings_mut().reduced_motion = app);
        assert_eq!(
            ui.state().reduced_motion(),
            expected,
            "OS={system}, app={app}"
        );
    }
}

#[test]
fn reduced_motion_lands_the_palette_height_at_once() {
    use crate::tokens::dim;
    let mut ui = Ui::new();
    ui.with(|s| {
        s.backend.settings_mut().reduced_motion = true;
        s.backend.settings_mut().window_mode = WindowMode::Compact;
    });
    anim_frame(&mut ui, 1.0);
    ui.with(|s| {
        s.query.replace_text("a".to_owned());
        s.refresh_results();
    });
    assert_eq!(anim_frame(&mut ui, 1.01), dim::PANEL_HEIGHT);
    assert!(ui.state().expansion_spring.is_settled());
}

#[test]
fn down_and_escape_drive_the_spring_both_ways() {
    use crate::tokens::dim;
    let mut ui = Ui::new();
    ui.with(|s| s.backend.settings_mut().window_mode = WindowMode::Compact);
    anim_frame(&mut ui, 1.0);
    ui.key(Key::Down);
    assert!(!ui.state().is_compact());
    anim_frame(&mut ui, 2.0);
    let opening = anim_frame(&mut ui, 2.08);
    assert!(opening > dim::PANEL_COMPACT_HEIGHT && opening < dim::PANEL_HEIGHT);
    for i in 1..=60 {
        anim_frame(&mut ui, 2.08 + f64::from(i) / 60.0);
    }
    assert_eq!(palette_root_h(&ui), dim::PANEL_HEIGHT);

    // C# `PaletteEscape`: Esc on the empty root hides and keeps the state (the forced expansion
    // included) until Pop to Root clears it.
    ui.key(Key::Escape);
    assert!(ui.state().hide_requested);
    assert!(!ui.state().is_compact(), "hiding keeps the expansion");
    ui.with(|s| {
        s.hide_requested = false;
        s.pop_to_root();
    });
    assert!(ui.state().is_compact(), "Pop to Root collapses it");
    // C# collapses without the spring.
    assert_eq!(anim_frame(&mut ui, 4.0), dim::PANEL_COMPACT_HEIGHT);
}

#[test]
fn a_shape_change_while_hidden_is_in_place_on_the_next_show() {
    use crate::tokens::dim;
    let mut ui = Ui::new();
    ui.with(|s| s.backend.settings_mut().window_mode = WindowMode::Compact);
    anim_frame(&mut ui, 1.0);
    ui.with(|s| s.query.replace_text("a".to_owned()));
    for i in 0..=60 {
        anim_frame(&mut ui, 2.0 + f64::from(i) / 60.0);
    }
    assert_eq!(palette_root_h(&ui), dim::PANEL_HEIGHT);

    // Hidden with the query, then reset (Pop to Root timeout / Esc that resets): the bar is
    // 64 px on the first shown frame, no spring from 475 and no 475 px window in flight.
    ui.with(|s| {
        s.window_visible = false;
        s.pop_to_root();
    });
    ui.with(|s| {
        s.land_palette_shape();
        s.window_visible = true;
    });
    assert!(ui.state().expansion_spring.is_settled());
    assert_eq!(
        ui.state().desired_window_size(),
        (dim::PANEL_WIDTH, dim::PANEL_COMPACT_HEIGHT)
    );
    assert_eq!(anim_frame(&mut ui, 5.0), dim::PANEL_COMPACT_HEIGHT);

    // The other way: a screen opened while hidden (a mode hotkey) is full height at once.
    ui.with(|s| {
        s.window_visible = false;
        s.navigate_to(PaletteMode::Clipboard, false);
        s.land_palette_shape();
        s.window_visible = true;
    });
    assert_eq!(
        ui.state().desired_window_size(),
        (dim::PANEL_WIDTH, dim::PANEL_HEIGHT)
    );
    assert_eq!(anim_frame(&mut ui, 6.0), dim::PANEL_HEIGHT);
}

#[test]
fn surface_label_is_plain_acrylic_everywhere() {
    use friday_core::settings::SurfaceMaterial;
    // Built from parts so this file never matches itself.
    let forbidden = concat!("アクリル", "＋", "ぼかし");
    let sources: [(&str, &str); 22] = [
        ("lib.rs", include_str!("lib.rs")),
        ("glass.rs", include_str!("glass.rs")),
        ("glyphs.rs", include_str!("glyphs.rs")),
        ("keycap.rs", include_str!("keycap.rs")),
        ("keys.rs", include_str!("keys.rs")),
        ("motion.rs", include_str!("motion.rs")),
        ("state.rs", include_str!("state.rs")),
        ("tests.rs", include_str!("tests.rs")),
        ("tokens.rs", include_str!("tokens.rs")),
        ("widgets.rs", include_str!("widgets.rs")),
        ("palette/mod.rs", include_str!("palette/mod.rs")),
        ("palette/modes.rs", include_str!("palette/modes.rs")),
        ("palette/overlays.rs", include_str!("palette/overlays.rs")),
        ("palette/rows.rs", include_str!("palette/rows.rs")),
        ("palette/split.rs", include_str!("palette/split.rs")),
        (
            "settings_view/catalog.rs",
            include_str!("settings_view/catalog.rs"),
        ),
        (
            "settings_view/controls.rs",
            include_str!("settings_view/controls.rs"),
        ),
        ("settings_view/mod.rs", include_str!("settings_view/mod.rs")),
        (
            "settings_view/pages.rs",
            include_str!("settings_view/pages.rs"),
        ),
        ("windows_view/mod.rs", include_str!("windows_view/mod.rs")),
        (
            "windows_view/notes.rs",
            include_str!("windows_view/notes.rs"),
        ),
        (
            "windows_view/switcher.rs",
            include_str!("windows_view/switcher.rs"),
        ),
    ];
    for (name, src) in sources {
        assert!(!src.contains(forbidden), "{name} still says {forbidden}");
    }
    assert_eq!(SurfaceMaterial::Acrylic.label(), "アクリル");

    // The HUD reads the plain label too. (The left menu is C#'s 3 items only, no status.)
    let mut ui = Ui::new();
    ui.with(|s| {
        s.toggle_surface_material();
        s.toggle_surface_material();
    });
    assert_eq!(
        ui.state().hud.as_ref().map(|h| h.message.as_str()),
        Some("背景: アクリル")
    );
}

#[test]
fn switching_windows_never_replays_the_palette_spring() {
    use crate::tokens::dim;
    let mut ui = Ui::new();
    ui.with(|s| s.backend.settings_mut().window_mode = WindowMode::Compact);
    anim_frame(&mut ui, 1.0);
    ui.with(|s| s.open_window(FridayWindowKind::Settings));
    for i in 0..5 {
        let now = 2.0 + f64::from(i) / 60.0;
        ui.rt.update(|s, tx| {
            s.step_animations(now, tx);
            tx.instant();
        });
        ui.frame();
    }
    assert!(ui.state().expansion_spring.is_settled());
    // The key handler and the same-frame follow-up poll commit together, as in the live app.
    ui.rt.update(|s, tx| {
        s.open_window(FridayWindowKind::Palette);
        s.step_animations(3.0, tx);
    });
    ui.frame();
    assert!(ui.state().is_compact());
    assert_eq!(palette_root_h(&ui), dim::PANEL_COMPACT_HEIGHT);
    assert_eq!(anim_frame(&mut ui, 3.02), dim::PANEL_COMPACT_HEIGHT);
    assert!(ui.state().expansion_spring.is_settled());
}

#[test]
fn glass_popovers_enter_without_an_isolating_fade() {
    let opacity = |ui: &Ui, key: &str| {
        let e = ui
            .rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("no element keyed {key}"));
        (e.opacity, e.layer_opacity)
    };
    let mut ui = Ui::new();
    ui.with(|s| {
        s.set_query("見積");
        s.selected = 1;
        s.refresh_results();
    });
    ui.settle();
    // Ctrl+K is an input-caused (animated) commit: check the very first frame.
    ui.ctrl('k');
    assert!(ui.state().popover_open);
    assert_eq!(opacity(&ui, "action-popover"), (1.0, 1.0));

    ui.key(Key::Escape);
    ui.settle();
    ui.with(|s| {
        s.push_mode(PaletteMode::FileSearch);
        s.selected = 3;
        s.refresh_preview();
    });
    ui.settle();
    ui.ctrl('y');
    assert!(ui.state().quick_look_open);
    assert_eq!(opacity(&ui, "quick-look"), (1.0, 1.0));
}

#[test]
fn every_show_requeries_and_selects_the_top_row() {
    // C# `ShowPalette` → `RunQueryAsync()` (keepSelection: false), also on a restored state.
    let mut ui = Ui::new();
    ui.with(|s| {
        s.refresh_results();
        s.selected = s.selectable_count().saturating_sub(1).min(2);
    });
    ui.with(|s| s.requery_on_show());
    assert_eq!(ui.state().selected, 0, "Launcher: back to the first row");

    ui.mode(PaletteMode::Clipboard);
    let landing = friday_core::palette::clipboard_landing_index(
        &ui.state().clipboard_items,
        &ui.state().query.text,
    );
    ui.with(|s| s.selected = s.clipboard_items.len().saturating_sub(1));
    ui.with(|s| s.requery_on_show());
    assert_eq!(
        ui.state().selected,
        landing,
        "Clipboard: back to the landing row"
    );
}

#[test]
fn window_boards_wear_a_thinner_veil_than_the_palette() {
    use crate::widgets::acrylic_scrim_alpha;
    let alpha = |ui: &Ui, key: &str| {
        ui.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.fill.a)
            .unwrap_or_else(|| panic!("{key}"))
    };
    let mut ui = Ui::new();
    ui.rt
        .set_window_backdrop_supported(rune::WindowBackdrop::Acrylic, true);
    for (window, root) in [
        (FridayWindowKind::Notes, "notes-root"),
        (FridayWindowKind::WindowSwitcher, "switcher-root"),
    ] {
        ui.with(|s| s.open_window(window));
        ui.settle();
        let standard = acrylic_scrim_alpha(52.0, true);
        let got = alpha(&ui, root);
        if window == FridayWindowKind::Notes {
            assert!((got - standard).abs() < 0.01, "{root}: {got} vs {standard}");
        } else {
            assert!(
                got < standard * 0.6 && got > 0.2,
                "{root}: airy veil {got} vs standard {standard}"
            );
        }
    }
}

/// Left edges line up down the palette (header glyph, row icon, menu button; query and titles).
#[test]
fn header_rows_and_footer_share_their_left_edges() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.set_query("見積");
        s.refresh_results();
    });
    ui.settle();
    let row = ui.rect("launcher-rows");
    let input = ui.rect("search-input");
    let menu = ui.rect("footer-menu-btn");
    let icon_centre = row[0] + 8.0 + 12.0;
    assert!(
        (input[0] - (row[0] + 8.0 + 24.0 + 10.0)).abs() < 0.5,
        "{input:?} {row:?}"
    );
    assert!(
        (menu[0] + menu[2] / 2.0 - icon_centre).abs() < 0.5,
        "{menu:?} {row:?}"
    );
}

/// In a narrow window the format bar takes two rows; the heading menu opens above both.
#[test]
fn notes_heading_menu_clears_the_wrapped_format_bar() {
    for size in [(750.0, 475.0), (420.0, 475.0)] {
        crate::rune_compat::ensure_runtime_hooks();
        let rt = Runtime::new(FridayUiState::new(), root_view, size, Env::new(true, 1.0));
        let mut ui = Ui { rt, t: 0.0 };
        ui.frame();
        ui.with(|s| {
            s.open_window(FridayWindowKind::Notes);
            s.note_toolbar_open = true;
            s.note_heading_open = true;
        });
        ui.settle();
        let menu = ui.rect("note-heading-menu");
        let bar = ui.rect("notes-format-bar");
        assert!(
            menu[1] + menu[3] <= bar[1],
            "{size:?}: {menu:?} over {bar:?}"
        );
    }
}

/// The header's back button climbs one level at a time and is gone at the root.
#[test]
fn header_back_button_climbs_out_of_folders_and_screens() {
    let mut ui = Ui::new();
    ui.settle();
    assert!(!ui.has("header-back") && !ui.has("footer-mode"), "root");
    ui.with(|s| {
        s.push_mode(PaletteMode::FileSearch);
        let folder = s
            .search_page
            .items
            .iter()
            .position(|i| i.kind == friday_core::models::ItemKind::Folder)
            .expect("a folder row");
        s.select(folder);
        s.enter_selected_folder();
    });
    ui.settle();
    assert!(ui.state().folder_drilldown.is_some());
    ui.click("header-back");
    ui.settle();
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert!(
        ui.state().folder_drilldown.is_none(),
        "left the folder only"
    );
    assert!(ui.has("footer-mode"));
    ui.click("header-back");
    ui.settle();
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert!(!ui.has("header-back"));
}

#[test]
fn notes_buttons_are_concentric_with_the_format_bar() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::Notes);
        s.note_toolbar_open = true;
    });
    ui.settle();
    let radius = |ui: &Ui, key: &str| {
        ui.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.radius)
            .unwrap_or_else(|| panic!("{key}"))
    };
    // Bar 10 - inset 4 = the 6 px control radius, shared with the header buttons.
    assert_eq!(radius(&ui, "notes-format-bar-glass"), 10.0);
    for key in ["note-new", "note-browse", "note-folder", "note-close"] {
        assert_eq!(radius(&ui, key), 6.0, "{key}");
    }
    for key in [
        "note-format",
        "fmt-heading",
        "fmt-bold",
        "fmt-quote",
        "fmt-list",
    ] {
        assert_eq!(radius(&ui, key), 6.0, "{key} (format bar)");
    }
}

/// The format toggle is the pivot the format bar opens and closes around: wherever the glass pill's
/// edges are mid-spring, `note-format` itself never moves on screen, opening, closing, or turning
/// back halfway, in a wide window (one row) and in a narrow one (the bar wraps to two rows and
/// grows upward).
#[test]
fn note_format_toggle_holds_its_axis_while_the_format_bar_opens_and_closes() {
    // `Runtime::frame` takes the frame's duration; `Ui::frame` passes a growing clock, which lands
    // every spring at once, so the frames below step 60 Hz themselves.
    const DT: f64 = 1.0 / 60.0;
    for (w, h) in [(750.0, 475.0), (420.0, 475.0)] {
        crate::rune_compat::ensure_runtime_hooks();
        let mut rt = Runtime::new(FridayUiState::new(), root_view, (w, h), Env::new(true, 1.0));
        rt.frame(0.0);
        let mut ui = Ui { rt, t: 0.0 };
        ui.with(|s| s.open_window(FridayWindowKind::Notes));
        ui.settle();
        let rest = ui.rect("note-format");
        // (end state, frames before toggling back halfway, if at all)
        for (open, turn_back) in [(true, None), (false, None), (false, Some(8))] {
            let bar_from = ui.rect("notes-format-bar");
            ui.rt.update(|s, tx| s.toggle_note_toolbar(tx));
            ui.rt.frame(DT);
            let bar_to = ui
                .rt
                .elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("notes-format-bar"))
                .map(|e| e.target)
                .unwrap();
            let (mut worst, mut moved) = (0.0_f32, false);
            for frame in 0..60 {
                if turn_back == Some(frame) {
                    ui.rt.update(|s, tx| s.toggle_note_toolbar(tx));
                }
                let r = ui.rect("note-format");
                worst = worst
                    .max((r[0] - rest[0]).abs())
                    .max((r[1] - rest[1]).abs());
                let bar = ui.rect("notes-format-bar");
                let (lo, hi) = (bar_from[2].min(bar_to[2]), bar_from[2].max(bar_to[2]));
                moved |= bar[2] > lo + 1.0 && bar[2] < hi - 1.0;
                ui.rt.frame(DT);
            }
            let label = format!("{w}x{h} open={open} turn_back={turn_back:?}");
            assert_eq!(ui.state().note_toolbar_open, open, "{label}");
            assert!(
                moved,
                "{label}: the format bar springs ({bar_from:?} -> {bar_to:?})"
            );
            assert!(
                worst < 0.5,
                "{label}: note-format drifted {worst} pt from {rest:?}"
            );
            if open {
                assert_eq!(
                    ui.rect("notes-format-bar")[3] > 60.0,
                    w < 455.0,
                    "{w}: only the narrow window wraps the format bar to two rows"
                );
            }
        }
    }
}
