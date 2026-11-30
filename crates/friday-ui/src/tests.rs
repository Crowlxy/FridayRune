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
        (PaletteMode::Tasks, "tasks-hint"),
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
        (FridayWindowKind::TileLauncher, "tiles-root"),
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
    assert_eq!(SettingsCategory::ALL.len(), 21);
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
    assert_eq!(ui.has_prefix("wm-cmd-"), 9);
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
    assert!(ui.has("notes-format-bar") && ui.has("fmt-h1"));
    let before = ui.state().note_editor.text.len();
    ui.click("fmt-task");
    assert!(ui.state().note_editor.text.len() > before && ui.state().note_dirty);

    ui.with(|s| s.open_window(FridayWindowKind::TileLauncher));
    for k in [
        "tiles-lockup",
        "tiles-pin",
        "tile-tab-add",
        "tile-grid",
        "tile-size-Standard",
    ] {
        assert!(ui.has(k), "tiles: {k}");
    }
    ui.click("tiles-pin");
    assert!(ui.state().tile_pinned);
    let tabs = ui.state().backend.tile_tabs.len();
    ui.click("tile-tab-add");
    assert_eq!(ui.state().backend.tile_tabs.len(), tabs + 1);
    ui.click("tile-size-Large");
    assert_eq!(
        ui.state().current_tile_tab().map(|t| t.size),
        Some(friday_core::models::TileSize::Large)
    );

    ui.with(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    assert!(ui.has("switch-card-0") && ui.has("switcher-page") && ui.has("switcher-footer"));
    ui.key(Key::Right);
    assert_eq!(ui.state().switcher_selected, 1);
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
    ui.with(|s| s.backend.settings.window_mode = friday_core::settings::WindowMode::Compact);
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
    assert!(ui.has("clip-shortcut-0"));
    ui.ctrl('2');
    assert_eq!(ui.state().selected, 1);
    assert!(ui.state().hud.is_some(), "paste reports a HUD");
}

#[test]
fn tasks_space_and_ctrl_d() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Tasks);
    let first = ui.state().task_items.first().cloned().expect("mock tasks");
    assert!(ui.has("task-check-0"));
    assert!(
        ui.key(Key::Text(" ".into())),
        "Space on an empty query toggles the task"
    );
    let now = ui
        .state()
        .backend
        .tasks
        .iter()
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
    assert!(ui.has("left-menu-settings"));
    ui.click("left-menu-tiles");
    assert_eq!(ui.state().active_window, FridayWindowKind::TileLauncher);

    ui.with(|s| s.open_window(FridayWindowKind::Palette));
    ui.with(|s| s.toggle_left_menu());
    assert_eq!(
        ui.state().backend.settings.surface_material,
        SurfaceMaterial::Acrylic
    );
    ui.click("left-menu-surface");
    assert_eq!(
        ui.state().backend.settings.surface_material,
        SurfaceMaterial::Opaque
    );
    assert!(ui.state().hud.is_some(), "toggle confirms with a HUD");
    ui.with(|s| s.toggle_left_menu());
    ui.click("left-menu-surface");
    assert_eq!(
        ui.state().backend.settings.surface_material,
        SurfaceMaterial::Acrylic
    );
}

// ── Surfaces: Windows 11 Acrylic vs Opaque, frosted popovers ─────────────────

#[test]
fn acrylic_and_opaque_surfaces_on_every_translucent_window() {
    let mut ui = Ui::new();
    for window in [
        FridayWindowKind::Palette,
        FridayWindowKind::Notes,
        FridayWindowKind::TileLauncher,
        FridayWindowKind::WindowSwitcher,
    ] {
        ui.with(|s| {
            s.open_window(window);
            s.backend.settings.surface_material = SurfaceMaterial::Acrylic;
        });
        ui.settle();
        assert_eq!(
            ui.material_count(),
            1,
            "{window:?}: Acrylic requests one native system material"
        );
        ui.with(|s| s.backend.settings.surface_material = SurfaceMaterial::Opaque);
        ui.settle();
        assert_eq!(
            ui.material_count(),
            0,
            "{window:?}: Opaque draws the solid surface without a material"
        );
    }

    // Settings is always opaque, whatever the palette uses.
    ui.with(|s| {
        s.backend.settings.surface_material = SurfaceMaterial::Acrylic;
        s.open_window(FridayWindowKind::Settings);
    });
    ui.settle();
    assert_eq!(
        ui.material_count(),
        0,
        "Settings never blurs behind the window"
    );

    // Compact mode keeps the Acrylic surface on the 64px bar.
    ui.with(|s| {
        s.open_window(FridayWindowKind::Palette);
        s.backend.settings.window_mode = WindowMode::Compact;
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
    ui.with(|s| s.backend.settings.surface_material = SurfaceMaterial::Opaque);
    ui.settle();
    assert!((root_alpha(&ui) - 1.0).abs() < 1e-4);
}

#[test]
fn popovers_use_frosted_backdrop_blur() {
    use crate::widgets::POPOVER_BLUR;
    let mut ui = Ui::new();
    ui.with(|s| {
        s.set_query("見積");
        s.selected = 1;
        s.refresh_results();
        s.open_popover();
    });
    ui.settle();
    assert_eq!(ui.backdrop_blur("action-popover"), POPOVER_BLUR);

    ui.with(|s| {
        s.popover_open = false;
        s.toggle_left_menu();
    });
    ui.settle();
    assert_eq!(ui.backdrop_blur("left-menu"), POPOVER_BLUR);
    assert!(ui.has("left-menu-surface"));
}

#[test]
fn quick_ai_pill_and_tab_open_ai() {
    let mut ui = Ui::new();
    assert!(
        ui.has("quick-ai"),
        "Launcher header shows the Quick AI pill"
    );
    ui.click("quick-ai");
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    assert!(!ui.has("quick-ai"), "pill is Launcher-only");

    let mut ui = Ui::new();
    let before = ui.state().backend.ai_turns.len();
    ui.with(|s| s.set_query("今日の予定"));
    assert!(ui.key(Key::Tab));
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    assert_eq!(
        ui.state().backend.ai_turns.len(),
        before + 1,
        "typed text is sent to AI"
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
        catalog::search("ｗｉｎｄｏｗｓ").iter().any(|h| matches!(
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

    assert_eq!(ui.state().backend.settings.theme, ThemeMode::Dark);
    ui.with(|s| s.toggle_theme());
    assert_eq!(ui.state().backend.settings.theme, ThemeMode::Light);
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
        ui.state().backend.settings.dark_palette,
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
        ui.state().backend.settings.surface_material,
        SurfaceMaterial::Opaque
    );
    let acrylic = keys_ending(&ui, "-Acrylic");
    assert_eq!(acrylic.len(), 1, "one アクリル segment: {acrylic:?}");
    ui.click(&acrylic[0]);
    assert_eq!(
        ui.state().backend.settings.surface_material,
        SurfaceMaterial::Acrylic
    );

    // Two steppers on 一般: アクリルの濃さ first, 輝度バランス second.
    let plus = keys_ending(&ui, "-plus");
    let minus = keys_ending(&ui, "-minus");
    assert_eq!((plus.len(), minus.len()), (2, 2), "{plus:?} {minus:?}");
    let o = ui.state().backend.settings.acrylic_opacity;
    ui.click(&plus[0]);
    assert!((ui.state().backend.settings.acrylic_opacity - (o + 5.0)).abs() < 0.01);
    ui.with(|s| s.step_acrylic(AcrylicParam::Opacity, 1000.0));
    assert_eq!(ui.state().backend.settings.acrylic_opacity, 90.0, "max 90%");
    ui.with(|s| s.step_acrylic(AcrylicParam::Opacity, -1000.0));
    assert_eq!(ui.state().backend.settings.acrylic_opacity, 20.0, "min 20%");
    ui.click(&minus[1]);
    assert!((ui.state().backend.settings.acrylic_luminosity - 77.0).abs() < 0.01);
    ui.with(|s| s.step_acrylic(AcrylicParam::Luminosity, -1000.0));
    assert_eq!(
        ui.state().backend.settings.acrylic_luminosity,
        40.0,
        "min 40%"
    );
    ui.with(|s| s.step_acrylic(AcrylicParam::Luminosity, 1000.0));
    assert_eq!(
        ui.state().backend.settings.acrylic_luminosity,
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
        s.backend.simulate_share_disconnected = true;
        s.set_query("");
        s.refresh_results();
    });
    assert!(ui.has("share-warning"));
    ui.with(|s| s.backend.simulate_share_disconnected = false);

    // Inline arguments on an item that takes them, then the required-argument error on submit.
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
    assert!(ui.state().args_attempted);

    // Confirm dialog swallows keys; Esc closes it.
    ui.with(|s| {
        s.confirm_dialog = Some(ConfirmDialog {
            title: "削除しますか？".into(),
            message: "元に戻せません".into(),
            confirm_label: "削除".into(),
            cancel_label: "キャンセル".into(),
            destructive: true,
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
        s.backend.simulate_content_loading = true;
        s.refresh_results();
    });
    assert!(ui.has("skel-0") && ui.has("skel-8"), "9 skeleton rows");
    ui.with(|s| {
        s.backend.simulate_content_loading = false;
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

    // AI pane send confirmation.
    ui.mode(PaletteMode::Ai);
    ui.with(|s| {
        s.set_query("要約して");
        s.refresh_results();
    });
    assert!(ui.has("ai-confirm") && ui.has("ai-send"));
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
    if ui.state().backend.notes.len() > 1 {
        ui.click("note-item-1");
        assert_eq!(ui.state().active_note_idx, 1);
    }

    ui.with(|s| s.open_window(FridayWindowKind::TileLauncher));
    ui.ctrl('f');
    assert!(ui.state().tile_search_open && ui.has("tile-search-input"));
    assert!(ui.has_prefix("tile-result-") > 0);
    ui.with(|s| s.tile_search.replace_text("存在しないタイル"));
    assert!(ui.has("tile-search-empty"));
    ui.key(Key::Escape);
    assert!(!ui.state().tile_search_open);
    ui.with(|s| s.tile_hovered_slot = Some(0));
    assert!(ui.has("tiles-lockup"));
}
