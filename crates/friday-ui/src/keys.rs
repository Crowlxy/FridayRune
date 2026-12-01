//! Keyboard routing for every Friday surface.
//!
//! On Windows, Ctrl+letter / digit / punctuation arrives as `Key::Command(c)` (rune-edit), so
//! shortcuts go through [`command_char`], never a bare `Key::Text` comparison.

use friday_core::models::{FridayWindowKind, HudNotice, PaletteMode};
use friday_core::navigation::{
    EscapeContext, EscapeOutcome, evaluate_empty_backspace, evaluate_escape,
};
use rune::{Key, KeyEvent, Tx};

use crate::palette::overlays::LEFT_MENU_ITEMS;
use crate::state::FridayUiState;

/// The character of a Ctrl/Cmd chord (`Ctrl+K` → `'k'`), in either form Rune delivers it.
pub fn command_char(ev: &KeyEvent) -> Option<char> {
    match &ev.key {
        Key::Command(c) => Some(c.to_ascii_lowercase()),
        Key::Text(t) if (ev.mods.ctrl || ev.mods.cmd) && !ev.mods.alt => {
            let mut chars = t.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c.to_ascii_lowercase()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn plain_text(ev: &KeyEvent) -> Option<&str> {
    match &ev.key {
        Key::Text(t) if !ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt => Some(t.as_str()),
        _ => None,
    }
}

pub fn handle_key(s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let cmd = command_char(ev);

    // Global: Ctrl+, toggles Settings; Alt+1..5 switches preview windows.
    if cmd == Some(',') {
        let target = if s.active_window == FridayWindowKind::Settings {
            FridayWindowKind::Palette
        } else {
            FridayWindowKind::Settings
        };
        s.open_window(target);
        return true;
    }
    if ev.mods.alt
        && !ev.mods.ctrl
        && let Key::Text(t) = &ev.key
    {
        let target = match t.as_str() {
            "1" => Some(FridayWindowKind::Palette),
            "2" => Some(FridayWindowKind::Settings),
            "3" => Some(FridayWindowKind::Notes),
            "4" => Some(FridayWindowKind::TileLauncher),
            "5" => Some(FridayWindowKind::WindowSwitcher),
            _ => None,
        };
        if let Some(w) = target {
            s.open_window(w);
            return true;
        }
    }

    match s.active_window {
        FridayWindowKind::Palette => palette_key(s, ev, cmd, tx),
        FridayWindowKind::Settings => settings_key(s, ev, cmd, tx),
        FridayWindowKind::Notes => notes_key(s, ev, cmd, tx),
        FridayWindowKind::TileLauncher => tiles_key(s, ev, cmd, tx),
        FridayWindowKind::WindowSwitcher => switcher_key(s, ev),
    }
}

fn escape_context(s: &FridayUiState) -> EscapeContext {
    EscapeContext {
        dialog_open: s.confirm_dialog.is_some(),
        popover_open: s.popover_open,
        quick_look_open: s.quick_look_open,
        in_arguments: s.focused_arg.is_some(),
        query_non_empty: !s.query.text.is_empty(),
        in_folder_drilldown: s.folder_drilldown.is_some(),
        mode: s.mode,
        is_ime_composing: s.query.is_composing(),
    }
}

fn palette_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    // Modal dialog swallows everything (Cancel is the default button).
    if let Some(dlg) = s.confirm_dialog.clone() {
        match ev.key {
            Key::Escape => s.confirm_dialog = None,
            Key::Enter => s.run_action(&dlg.pending_action_id, &dlg.pending_target_id, true),
            _ => {}
        }
        return true;
    }
    if ev.key != Key::Escape {
        s.hud = None;
    }

    match cmd {
        Some('k') => {
            if s.popover_open {
                s.popover_open = false;
            } else {
                s.open_popover();
            }
            return true;
        }
        Some('y') if matches!(s.mode, PaletteMode::FileSearch | PaletteMode::Clipboard) => {
            s.popover_open = false;
            s.quick_look_open = !s.quick_look_open;
            return true;
        }
        Some('p') if matches!(s.mode, PaletteMode::FileSearch | PaletteMode::Clipboard) => {
            s.toggle_filter_menu();
            return true;
        }
        Some('d') if s.mode == PaletteMode::Tasks => {
            s.toggle_show_completed();
            return true;
        }
        Some(c @ '0'..='9') if s.mode == PaletteMode::Clipboard => {
            let idx = if c == '0' {
                9
            } else {
                c as usize - '1' as usize
            };
            s.paste_clipboard_index(idx);
            return true;
        }
        _ => {}
    }
    if ev.mods.shift && ev.key == Key::Escape && s.mode != PaletteMode::Launcher {
        s.push_mode(PaletteMode::Launcher);
        return true;
    }

    // Ctrl+K popover: typing filters, arrows move, Enter runs.
    if s.popover_open {
        let actions = s.filtered_popover_actions();
        let n = actions.len();
        match &ev.key {
            Key::Escape => s.popover_open = false,
            Key::Down if n > 0 => s.popover_selected = (s.popover_selected + 1) % n,
            Key::Up if n > 0 => s.popover_selected = (s.popover_selected + n - 1) % n,
            Key::Enter => {
                if let Some(act) = actions.get(s.popover_selected)
                    && let Some(id) = s.selected_item_id()
                {
                    s.run_action(&act.id, &id, false);
                }
            }
            Key::Backspace => {
                let mut t = s.popover_filter.text.clone();
                t.pop();
                s.popover_filter.replace_text(t);
                s.popover_selected = 0;
            }
            _ => {
                if let Some(t) = plain_text(ev) {
                    s.popover_filter.insert(t);
                    s.popover_selected = 0;
                } else {
                    return false;
                }
            }
        }
        return true;
    }

    // Type filter dropdown (Ctrl+P).
    if s.filter_menu_open {
        let n = s.filter_option_count().max(1);
        match ev.key {
            Key::Escape => s.filter_menu_open = false,
            Key::Down => s.filter_menu_selected = (s.filter_menu_selected + 1) % n,
            Key::Up => s.filter_menu_selected = (s.filter_menu_selected + n - 1) % n,
            Key::Enter => s.apply_filter_index(s.filter_menu_selected),
            _ => return false,
        }
        return true;
    }

    // Left 2-line menu.
    if s.left_menu_open {
        let n = LEFT_MENU_ITEMS.len();
        match ev.key {
            Key::Escape => s.left_menu_open = false,
            Key::Down => s.left_menu_selected = (s.left_menu_selected + 1) % n,
            Key::Up => s.left_menu_selected = (s.left_menu_selected + n - 1) % n,
            Key::Enter => crate::palette::overlays::run_left_menu_item(s, s.left_menu_selected),
            _ => return false,
        }
        return true;
    }

    // Inline arguments: Tab / Shift+Tab cycle search → arg0 → … → search.
    if ev.key == Key::Tab && !s.active_args.is_empty() {
        let n = s.active_args.len();
        let next = match (s.focused_arg, ev.mods.shift) {
            (None, false) => Some(0),
            (None, true) => Some(n - 1),
            (Some(i), false) => (i + 1 < n).then_some(i + 1),
            (Some(i), true) => i.checked_sub(1),
        };
        s.focused_arg = next;
        match next {
            Some(i) => tx.focus(format!("arg-input-{i}"), false),
            None => tx.focus("search-input", false),
        }
        return true;
    }
    // Choice arguments: ↑↓ walk the choices of the focused argument.
    if let Some(i) = s.focused_arg
        && let Some(choices) = s
            .active_arg_choices
            .get(i)
            .filter(|c| !c.is_empty())
            .cloned()
        && matches!(ev.key, Key::Up | Key::Down)
    {
        let cur = s
            .active_args
            .get(i)
            .and_then(|(_, e)| choices.iter().position(|c| *c == e.text));
        let n = choices.len();
        let next = match (cur, &ev.key) {
            (None, Key::Down) => 0,
            (None, _) => n - 1,
            (Some(c), Key::Down) => (c + 1) % n,
            (Some(c), _) => (c + n - 1) % n,
        };
        if let Some((_, e)) = s.active_args.get_mut(i) {
            e.replace_text(choices[next].clone());
        }
        return true;
    }

    // Typed path (`C:\Users\…`, `\\server\…`): Tab on a folder completes the path into it.
    if ev.key == Key::Tab
        && !ev.mods.shift
        && !ev.mods.ctrl
        && matches!(s.mode, PaletteMode::Launcher | PaletteMode::FileSearch)
        && s.complete_path_query()
    {
        reveal_selection(s, tx);
        return true;
    }

    // Folder drill-in (Tab on a folder row in File Search).
    if ev.key == Key::Tab && !ev.mods.shift && s.mode == PaletteMode::FileSearch {
        if let Some(item) = s.selected_search_item()
            && item.kind == friday_core::models::ItemKind::Folder
        {
            let name = item.title.clone();
            s.enter_folder(&name);
        }
        return true;
    }

    // Quick AI (Launcher header pill): Tab hands the typed text to AI. Arguments use Tab above.
    if ev.key == Key::Tab && !ev.mods.shift && !ev.mods.ctrl && s.mode == PaletteMode::Launcher {
        s.ask_ai_from_launcher();
        return true;
    }

    // Tasks: Space toggles the selected checkbox while the query is empty.
    if s.mode == PaletteMode::Tasks && s.query.text.is_empty() && plain_text(ev) == Some(" ") {
        s.toggle_task_at(s.selected);
        return true;
    }

    let count = s.selectable_count();
    // Home / End move the caret while there is text; with Ctrl, or an empty field, they jump
    // the list like PageUp / PageDown always do (a single-line field has no pages).
    let list_jump = ev.mods.ctrl || ev.mods.cmd || s.query.text.is_empty();
    match ev.key {
        Key::Down if s.is_compact() => {
            s.manually_expanded = true;
            true
        }
        // Clamped, not wrapped (Friday `MainWindow.Palette.MoveSelection`).
        Key::Down => move_selection(s, tx, s.selected + 1),
        Key::Up => move_selection(s, tx, s.selected.saturating_sub(1)),
        Key::PageDown if !s.is_compact() => move_selection(s, tx, s.selected + PAGE_ROWS),
        Key::PageUp if !s.is_compact() => {
            move_selection(s, tx, s.selected.saturating_sub(PAGE_ROWS))
        }
        Key::Home if list_jump && !s.is_compact() && count > 0 => move_selection(s, tx, 0),
        Key::End if list_jump && !s.is_compact() && count > 0 => move_selection(s, tx, count - 1),
        Key::Enter => {
            s.activate_selected();
            true
        }
        // Esc stops an in-flight AI answer first; a typed follow-up is still cleared before that.
        Key::Escape if s.mode == PaletteMode::Ai && s.query.text.is_empty() && s.ai_in_flight() => {
            s.stop_ai();
            true
        }
        Key::Escape => {
            match evaluate_escape(&escape_context(s)) {
                EscapeOutcome::CloseDialog => s.confirm_dialog = None,
                EscapeOutcome::ClosePopover => s.popover_open = false,
                EscapeOutcome::ExitQuickLook => s.quick_look_open = false,
                EscapeOutcome::LeaveArguments => {
                    s.focused_arg = None;
                    tx.focus("search-input", false);
                }
                EscapeOutcome::ClearQuery => {
                    s.query.clear();
                    s.refresh_results();
                }
                EscapeOutcome::LeaveFolder => s.leave_folder(),
                EscapeOutcome::PopMode => s.push_mode(PaletteMode::Launcher),
                EscapeOutcome::HidePalette => {
                    s.manually_expanded = false;
                    s.hide_requested = true;
                    s.hud = None;
                }
                EscapeOutcome::NoOp => {}
            }
            true
        }
        Key::Backspace if s.focused_arg.is_none() && s.query.text.is_empty() => {
            match evaluate_empty_backspace(&escape_context(s)) {
                EscapeOutcome::LeaveFolder => {
                    s.leave_folder();
                    true
                }
                EscapeOutcome::PopMode => {
                    s.push_mode(PaletteMode::Launcher);
                    true
                }
                _ => false,
            }
        }
        Key::Backspace => {
            // Empty argument field: Backspace climbs back to the search field.
            if let Some(i) = s.focused_arg
                && s.active_args.get(i).is_some_and(|(_, e)| e.text.is_empty())
            {
                s.focused_arg = None;
                tx.focus("search-input", false);
                return true;
            }
            false
        }
        _ => false,
    }
}

/// Rows PageUp / PageDown step: one viewport of 38pt rows in the 369pt body, less one row
/// kept for context (as a Windows list view pages).
pub const PAGE_ROWS: usize = 8;

/// Moves the palette selection to `target` (clamped to the list) and scrolls its row into view.
fn move_selection(s: &mut FridayUiState, tx: &mut Tx, target: usize) -> bool {
    let count = s.selectable_count();
    if count == 0 {
        return true;
    }
    let target = target.min(count - 1);
    if target != s.selected {
        s.select(target);
    }
    reveal_selection(s, tx);
    true
}

/// Keeps the selected palette row on screen after keyboard navigation (Friday's list follows
/// the selection). The first row scrolls the list to its top so the section header above it
/// shows too; any other row scrolls just far enough. Works for `virtual_rows` (File Search)
/// whether or not the row is mounted.
pub fn reveal_selection(s: &FridayUiState, tx: &mut Tx) {
    let Some((list, row)) = s.selected_row_key() else {
        return;
    };
    if s.selected == 0 {
        tx.scroll_to_y(list, 0.0);
    } else {
        tx.scroll_into_view_in(list, row);
    }
}

fn settings_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    if s.recording_hotkey {
        if ev.key == Key::Escape {
            s.recording_hotkey = false;
            return true;
        }
        let key_name = match &ev.key {
            Key::Command(c) => Some(c.to_ascii_uppercase().to_string()),
            Key::Text(t) if t == " " => Some("Space".to_owned()),
            Key::Text(t) => Some(t.to_uppercase()),
            Key::Function(n) => Some(format!("F{n}")),
            _ => None,
        };
        let has_mod = ev.mods.ctrl || ev.mods.alt || ev.mods.logo || ev.mods.cmd;
        if let Some(k) = key_name
            && has_mod
        {
            let mut parts = Vec::new();
            if ev.mods.ctrl || ev.mods.cmd {
                parts.push("Ctrl".to_owned());
            }
            if ev.mods.alt {
                parts.push("Alt".to_owned());
            }
            if ev.mods.shift {
                parts.push("Shift".to_owned());
            }
            if ev.mods.logo {
                parts.push("Win".to_owned());
            }
            parts.push(k);
            s.backend.settings_mut().palette_hotkey = parts.join("+");
            s.notify_settings_changed();
            s.recording_hotkey = false;
        }
        return true;
    }
    if cmd == Some('f') {
        tx.focus("settings-search", false);
        return true;
    }
    if ev.mods.alt {
        match ev.key {
            Key::Left => {
                s.settings_back();
                return true;
            }
            Key::Right => {
                s.settings_forward();
                return true;
            }
            _ => {}
        }
    }
    if ev.key == Key::Escape {
        if s.folder_input_open {
            s.toggle_folder_input();
        } else if !s.settings_search.text.is_empty() {
            s.settings_search.clear();
        } else {
            s.open_window(FridayWindowKind::Palette);
        }
        return true;
    }
    false
}

fn notes_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    match cmd {
        Some('f') => {
            s.note_find_open = !s.note_find_open;
            if s.note_find_open {
                tx.focus("note-find-input", false);
            }
            return true;
        }
        Some('n') => {
            s.new_note();
            return true;
        }
        Some('p') => {
            s.note_switcher_open = !s.note_switcher_open;
            return true;
        }
        Some('s') => {
            s.commit_note();
            s.hud = Some(HudNotice {
                message: "ノートを保存しました".into(),
                is_error: false,
            });
            return true;
        }
        _ => {}
    }
    if ev.key == Key::Escape {
        if s.note_switcher_open {
            s.note_switcher_open = false;
        } else if s.note_find_open {
            s.note_find_open = false;
        } else {
            s.commit_note();
            s.open_window(FridayWindowKind::Palette);
        }
        return true;
    }
    false
}

fn tiles_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    if cmd == Some('f') {
        s.tile_search_open = !s.tile_search_open;
        if s.tile_search_open {
            tx.focus("tile-search-input", false);
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.tile_search_open {
            s.tile_search_open = false;
            s.tile_search.clear();
        } else {
            s.open_window(FridayWindowKind::Palette);
        }
        return true;
    }
    if s.tile_search_open {
        return false;
    }
    let Some((cols, rows)) = s.current_tile_tab().map(|t| (t.columns, t.rows)) else {
        return false;
    };
    let total = cols * rows;
    let cur = s.selected_tile_slot.min(total.saturating_sub(1));
    let next = match ev.key {
        Key::Right => (cur + 1) % total,
        Key::Left => (cur + total - 1) % total,
        Key::Down => (cur + cols) % total,
        Key::Up => (cur + total - cols % total) % total,
        Key::Enter => {
            s.activate_tile(cur);
            return true;
        }
        Key::Tab => {
            let n = s.backend.tile_tabs().len().max(1);
            let t = if ev.mods.shift {
                (s.active_tile_tab + n - 1) % n
            } else {
                (s.active_tile_tab + 1) % n
            };
            s.select_tile_tab(t);
            return true;
        }
        _ => return false,
    };
    s.selected_tile_slot = next;
    true
}

/// Alt+Tab-style grid: 3 cards per row in the 750px window.
pub const SWITCHER_COLUMNS: usize = 3;

fn switcher_key(s: &mut FridayUiState, ev: &KeyEvent) -> bool {
    let n = s.backend.switcher_windows().len();
    if n == 0 {
        return false;
    }
    let cur = s.switcher_selected.min(n - 1);
    s.switcher_selected = match ev.key {
        Key::Tab if ev.mods.shift => (cur + n - 1) % n,
        Key::Tab | Key::Right => (cur + 1) % n,
        Key::Left => (cur + n - 1) % n,
        Key::Down => (cur + SWITCHER_COLUMNS).min(n - 1),
        Key::Up => cur.saturating_sub(SWITCHER_COLUMNS),
        Key::Enter => {
            let win = s.backend.switcher_windows()[cur].clone();
            s.open_window(FridayWindowKind::Palette);
            if win.id.starts_with("hwnd:") {
                s.run_action("open", &friday_core::models::ItemId(win.id), false);
                s.hide_requested = true;
            } else {
                s.hud = Some(HudNotice {
                    message: format!("「{}」へ切り替えました", win.title),
                    is_error: false,
                });
            }
            return true;
        }
        Key::Escape => {
            s.open_window(FridayWindowKind::Palette);
            return true;
        }
        _ => return false,
    };
    true
}
