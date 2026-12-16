//! Keyboard routing for every Friday surface.
//!
//! On Windows, Ctrl+letter / digit / punctuation arrives as `Key::Command(c)` (rune-edit), so
//! shortcuts go through [`command_char`], never a bare `Key::Text` comparison.

use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::navigation::{
    EscapeContext, EscapeOutcome, evaluate_empty_backspace, evaluate_escape,
};
use friday_core::tile_sizing::{TileDirection, tile_nav_next};
use friday_core::window_layout::window_switch_index_of_number;
use rune::{Key, KeyEvent, PhysicalKeyCode, Tx};

use crate::palette::overlays::LEFT_MENU_ITEMS;
use crate::state::{FridayUiState, NoteFormat, TileDialog};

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

    if s.active_window == FridayWindowKind::WindowSwitcher {
        return switcher_key(s, ev, cmd, tx);
    }

    // The shortcut recorder owns every chord, Ctrl+, and Alt+1..5 included.
    if s.active_window == FridayWindowKind::Settings && s.recording_hotkey {
        return settings_key(s, ev, cmd, tx);
    }

    // Tile Launcher: Ctrl+, opens Settings on its own category.
    if cmd == Some(',') && s.active_window == FridayWindowKind::TileLauncher {
        s.open_tile_settings();
        return true;
    }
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
        FridayWindowKind::WindowSwitcher => unreachable!("handled before palette shortcuts"),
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
        is_root: s.nav.is_root(),
        escape_behavior: s.backend.settings().escape_key_behavior,
        is_ime_composing: s.query.is_composing(),
    }
}

fn palette_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    // Modal dialog swallows everything (Enter follows `dlg.default_confirm`; Esc cancels).
    if let Some(dlg) = s.confirm_dialog.clone() {
        match ev.key {
            Key::Escape => s.confirm_dialog = None,
            Key::Enter => {
                if dlg.default_confirm {
                    s.run_action(&dlg.pending_action_id, &dlg.pending_target_id, true);
                } else {
                    s.confirm_dialog = None;
                }
            }
            _ => {}
        }
        return true;
    }
    if ev.key != Key::Escape {
        s.clear_hud();
    }

    // Shift+Esc: straight back to the Launcher root from any depth (Friday `PaletteEscape`).
    if ev.mods.shift && ev.key == Key::Escape {
        s.return_to_root();
        tx.focus("search-input", false);
        return true;
    }

    let ctrl = ev.mods.ctrl || ev.mods.cmd;
    // AI Actions list / confirmation (C# `HandleAiActionKey`, ahead of the conversation keys).
    if !ctrl && !ev.mods.alt && !ev.mods.shift && !s.popover_open && s.handle_ai_action_key(&ev.key)
    {
        return true;
    }
    // Compact 64px bar (ADR-0105): rows are hidden, so block list/action/item keys and only let
    // Down expand, Esc hide, and typing edit the search box.
    if s.is_compact() && !s.left_menu_open {
        match ev.key {
            // C# `ExpandFromCompact`: expand and select the first row. Esc / Backspace / ← fall
            // through to the normal ladder (`HandleCollapsedKey` returns false for them).
            Key::Down => {
                s.manually_expanded = true;
                s.selected = 0;
                return true;
            }
            Key::Up | Key::Enter | Key::Tab | Key::Right => {
                return true;
            }
            _ => {}
        }
        // C# `Root_KeyDown` swallows Ctrl+K on the bar; Ctrl+Shift+C / F act on no row there.
        // Ctrl+E still edits the selected row (`HandleLauncherActionKey` has no shape check).
        if cmd == Some('k') || (ev.mods.shift && matches!(cmd, Some('c') | Some('f'))) {
            return true;
        }
    }

    // C# `Root_PreviewKeyDown` (MainWindow.Palette.cs:848): in Quick Look on a `content:` hit,
    // Enter / Shift+Enter step to the next / previous match instead of opening the file.
    // The key is taken even with no match to step to (C# sets `e.Handled` either way).
    if ev.key == Key::Enter
        && !ctrl
        && !ev.mods.alt
        && s.quick_look_open
        && !s.popover_open
        && friday_core::file_search::content_query(&s.query.text).is_some()
    {
        if let friday_core::models::PreviewContent::Text {
            matches,
            active_match,
            ..
        } = &mut s.preview.content
            && !matches.is_empty()
        {
            let n = matches.len();
            *active_match = if ev.mods.shift {
                (*active_match + n - 1) % n
            } else {
                (*active_match + 1) % n
            };
        }
        return true;
    }

    // Clipboard Alt+Enter: paste keeping the palette open (C# `MainWindow.Palette.cs:891`).
    if ev.key == Key::Enter
        && ev.mods.alt
        && !ctrl
        && !s.popover_open
        && s.mode == PaletteMode::Clipboard
    {
        if let Some(id) = s.selected_item_id() {
            s.run_action("paste-keep-open", &id, false);
        }
        return true;
    }

    match cmd {
        // Ctrl+Shift+C: copy the selected item's path/URI (works even while popover is open).
        Some('c')
            if ev.mods.shift
                && matches!(s.mode, PaletteMode::Launcher | PaletteMode::FileSearch) =>
        {
            s.popover_open = false;
            run_shortcut_action(s, &["Ctrl", "Shift", "C"], &["copy-path", "copy_path"]);
            return true;
        }
        // Ctrl+C: copy the selected row as its copy action does, unless the search / an argument
        // field has selected text (that is a normal text copy and Rune's field handles it).
        Some('c')
            if !ev.mods.shift
                && !ev.mods.alt
                && !text_field_has_selection(s)
                && copy_selected_item(s, tx) =>
        {
            return true;
        }
        // Ctrl+Shift+F: toggle favorite on the selected Launcher/File item (C# `MainWindow.Palette.cs:952`).
        Some('f')
            if ev.mods.shift
                && matches!(s.mode, PaletteMode::Launcher | PaletteMode::FileSearch) =>
        {
            s.popover_open = false;
            run_shortcut_action(s, &["Ctrl", "Shift", "F"], &["favorite"]);
            return true;
        }
        Some('e')
            if !ev.mods.shift
                && !ev.mods.alt
                && matches!(s.mode, PaletteMode::Launcher | PaletteMode::Snippets) =>
        {
            if let Some(id) = s.selected_item_id()
                && s.run_action("edit-launcher-item", &id, false)
            {
                return true;
            }
        }
        // Ctrl+.: pin / unpin the selected clip.
        Some('.') if s.mode == PaletteMode::Clipboard => {
            s.popover_open = false;
            run_shortcut_action(s, &["Ctrl", "."], &["pin"]);
            return true;
        }
        _ => {}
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
        Some('y') if s.has_file_preview() || s.mode == PaletteMode::Clipboard => {
            s.popover_open = false;
            s.quick_look_open = !s.quick_look_open;
            return true;
        }
        Some('p') if matches!(s.mode, PaletteMode::FileSearch | PaletteMode::Clipboard) => {
            s.toggle_filter_menu();
            return true;
        }
        Some('d') if s.mode == PaletteMode::Tasks => {
            s.popover_open = false;
            s.toggle_show_completed();
            return true;
        }
        // Ctrl+1…9, 0: paste pinned clip 1…10 (Friday `ClipboardRules` number slots).
        Some(c @ '0'..='9') if s.mode == PaletteMode::Clipboard => {
            let slot = if c == '0' {
                9
            } else {
                c as usize - '1' as usize
            };
            s.paste_pinned_slot(slot);
            return true;
        }
        _ => {}
    }

    // Ctrl+K popover: typing filters, arrows clamp (no wrap), Esc clears filter first, Tab swallowed.
    if s.popover_open {
        let actions = s.filtered_popover_actions();
        let n = actions.len();
        match &ev.key {
            Key::Escape => {
                if !s.popover_filter.text.is_empty() {
                    s.popover_filter.clear();
                    s.popover_selected = 0;
                } else {
                    s.popover_open = false;
                }
            }
            Key::Down if n > 0 => s.popover_selected = (s.popover_selected + 1).min(n - 1),
            Key::Up if n > 0 => s.popover_selected = s.popover_selected.saturating_sub(1),
            Key::Tab => {}
            Key::Enter => {
                if let Some(act) = actions.get(s.popover_selected)
                    && let Some(id) = s.selected_item_id()
                {
                    s.run_action(&act.id, &id, false);
                    s.apply_pending_focus(tx);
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

    // Type filter dropdown (Ctrl+P): arrows clamp, Tab swallowed.
    if s.filter_menu_open {
        let n = s.filter_option_count().max(1);
        match ev.key {
            Key::Escape => s.filter_menu_open = false,
            Key::Down => s.filter_menu_selected = (s.filter_menu_selected + 1).min(n - 1),
            Key::Up => s.filter_menu_selected = s.filter_menu_selected.saturating_sub(1),
            Key::Tab => {}
            Key::Enter => s.apply_filter_index(s.filter_menu_selected),
            _ => return false,
        }
        return true;
    }

    // Left 2-line app menu: arrows clamp, Tab swallowed.
    if s.left_menu_open {
        let n = LEFT_MENU_ITEMS.len().max(1);
        match ev.key {
            Key::Escape => s.left_menu_open = false,
            Key::Down => s.left_menu_selected = (s.left_menu_selected + 1).min(n - 1),
            Key::Up => s.left_menu_selected = s.left_menu_selected.saturating_sub(1),
            Key::Tab => {}
            Key::Enter => crate::palette::overlays::run_left_menu_item(s, s.left_menu_selected),
            _ => return false,
        }
        return true;
    }

    // Ctrl+Enter: the alternate action (reveal / copy only / continue calculation / paste AI answer).
    // Ctrl+Shift+Enter is the same outside Clipboard and the calculator card: C# `QueryBox_KeyDown`
    // only asks `IsCtrlDown()` (Palette.cs:709).
    if ev.key == Key::Enter
        && ctrl
        && !ev.mods.alt
        && (!ev.mods.shift
            || (s.mode != PaletteMode::Clipboard && s.selected_calc_card().is_none()))
    {
        s.activate_alternate_tx(tx);
        return true;
    }
    // Clipboard Ctrl+Shift+Enter: paste as plain text (C# `ClipboardActions`).
    if ev.key == Key::Enter
        && ctrl
        && ev.mods.shift
        && !ev.mods.alt
        && s.mode == PaletteMode::Clipboard
    {
        if let Some(id) = s.selected_item_id()
            && let Some(action) =
                s.clipboard_chord_action(&id, friday_core::settings::ClipboardChord::CtrlShiftEnter)
        {
            s.run_action(action, &id, false);
        }
        return true;
    }
    // Ctrl+Shift+Enter on the calculator card: copy 「式 = 答え」 and stay open
    // (C# `HandleLauncherActionKey`, which does not look at errors).
    if ev.key == Key::Enter
        && ctrl
        && ev.mods.shift
        && !ev.mods.alt
        && s.selected_calc_card().is_some()
    {
        let target = friday_core::models::ItemId::from("calc:current");
        s.run_action(crate::state::CALC_COPY_EXPRESSION, &target, false);
        return true;
    }

    // Clipboard Ctrl+Shift+Delete: confirm, then clear every unpinned entry.
    if ev.key == Key::Delete
        && ctrl
        && ev.mods.shift
        && !ev.mods.alt
        && s.mode == PaletteMode::Clipboard
    {
        s.request_clear_clipboard_history();
        return true;
    }

    // Ctrl+Delete (without Shift): move to the trash (FileSearch) / delete clip (Clipboard).
    if ev.key == Key::Delete
        && ctrl
        && !ev.mods.shift
        && !ev.mods.alt
        && matches!(s.mode, PaletteMode::FileSearch | PaletteMode::Clipboard)
    {
        run_shortcut_action(
            s,
            &["Ctrl", "Del"],
            &["trash", "delete-clip", "delete_clip"],
        );
        return true;
    }

    // Inline arguments: Tab / Shift+Tab cycle search → arg0 → … → search.
    let edge = s
        .focused_arg
        .and_then(|i| s.active_args.get(i))
        .filter(|(_, edit)| {
            !ctrl
                && !ev.mods.alt
                && !ev.mods.shift
                && !edit.is_composing()
                && edit.anchor == edit.focus
        })
        .and_then(|(_, edit)| match ev.key {
            Key::Left if edit.focus == 0 => Some(true),
            Key::Right if edit.focus == edit.text.len() => Some(false),
            _ => None,
        });
    if (ev.key == Key::Tab || edge.is_some()) && !s.active_args.is_empty() {
        let n = s.active_args.len();
        let next = match (s.focused_arg, edge.unwrap_or(ev.mods.shift)) {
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
    if ev.key == Key::Tab && s.mode == PaletteMode::FileSearch {
        if ev.mods.shift {
            // Shift+Tab climbs back out one level (Friday ADR-0019).
            if s.folder_drilldown.is_some() {
                s.leave_folder();
            }
        } else {
            s.enter_selected_folder();
        }
        return true;
    }
    // Launcher: Tab on a folder row opens it in File Search (Friday `TryEnterFolder`).
    if ev.key == Key::Tab
        && !ev.mods.shift
        && !ev.mods.ctrl
        && !ev.mods.alt
        && s.mode == PaletteMode::Launcher
        && !s.query.is_composing()
        && s.selected_folder_path().is_some()
    {
        s.enter_selected_folder();
        return true;
    }

    // → at the end of the query (no selection): enters first inline arg, opens task note, or enters folder;
    // ← at start climbs out of folder. Anywhere else both keys move the caret as usual.
    let plain_arrow = !ev.mods.ctrl && !ev.mods.shift && !ev.mods.alt && !ev.mods.cmd;
    let caret = (s.query.anchor == s.query.focus).then_some(s.query.focus);
    if plain_arrow && s.focused_arg.is_none() && !s.query.is_composing() {
        if ev.key == Key::Right && caret == Some(s.query.text.len()) {
            if !s.active_args.is_empty() {
                s.focused_arg = Some(0);
                tx.focus("arg-input-0", false);
                return true;
            }
            if s.mode == PaletteMode::Tasks {
                s.open_task_note(s.selected);
                return true;
            }
            if matches!(s.mode, PaletteMode::Launcher | PaletteMode::FileSearch)
                && s.selected_folder_path().is_some()
            {
                return s.enter_selected_folder();
            }
        }
        if ev.key == Key::Left
            && caret == Some(0)
            && matches!(s.mode, PaletteMode::Launcher | PaletteMode::FileSearch)
            && s.folder_drilldown.is_some()
        {
            s.leave_folder();
            return true;
        }
    }

    // Tasks: Tab opens the selected task's source note.
    if ev.key == Key::Tab && !ev.mods.shift && s.mode == PaletteMode::Tasks {
        s.open_task_note(s.selected);
        return true;
    }

    // Quick AI (Launcher header pill, user-approved DEC-0005): Tab hands the typed text to AI.
    // Not in C# (there plain Tab with nothing to enter is swallowed). Arguments use Tab above.
    if ev.key == Key::Tab
        && !ev.mods.shift
        && !ctrl
        && s.mode == PaletteMode::Launcher
        && !s.is_content_search()
        && s.quick_ai_tab_enabled()
    {
        s.ask_ai_from_launcher();
        return true;
    }

    // Swallow remaining plain Tab inside the palette so focus never leaks to footer buttons (C# `MainWindow.Palette.cs:733`).
    if ev.key == Key::Tab && !ctrl && !ev.mods.alt {
        return true;
    }

    // AI screen: ↑↓ scroll the conversation; Esc stops in-flight generation first (C#
    // `QueryBox_KeyDown`, which has no PageUp / PageDown case).
    if s.mode == PaletteMode::Ai {
        match ev.key {
            Key::Down => {
                tx.scroll_page("ai-pane", 1);
                return true;
            }
            Key::Up => {
                tx.scroll_page("ai-pane", -1);
                return true;
            }
            Key::Escape if s.ai_in_flight() => {
                s.stop_ai();
                return true;
            }
            _ => {}
        }
    }

    // PageUp / PageDown / Home / End are not list keys: C# `QueryBox_KeyDown` has no case for
    // them, so they stay with the search field (caret) and the selection never moves.
    match ev.key {
        Key::Down if s.is_compact() => {
            s.manually_expanded = true;
            s.selected = 0;
            true
        }
        // Clamped, not wrapped (Friday `MainWindow.Palette.MoveSelection`).
        Key::Down => move_selection(s, tx, s.selected + 1),
        Key::Up => move_selection(s, tx, s.selected.saturating_sub(1)),
        Key::Enter => {
            s.activate_selected_tx(tx);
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
                    // C#: clearing the text is a text change, which selects row 0.
                    s.query.clear();
                    s.selected = 0;
                    s.refresh_results();
                }
                EscapeOutcome::LeaveFolder => s.leave_folder(),
                EscapeOutcome::PopMode => {
                    s.pop_mode();
                    reveal_selection(s, tx);
                }
                EscapeOutcome::ReturnToRoot => {
                    s.return_to_root();
                    tx.focus("search-input", false);
                }
                EscapeOutcome::HidePalette => {
                    // C# PaletteEscape: hide preserves state (including `manually_expanded`) for `popToRootSeconds`.
                    s.hide_requested = true;
                    s.clear_hud();
                }
                EscapeOutcome::HidePaletteAndReset => {
                    s.pop_to_root();
                    s.hide_requested = true;
                    s.clear_hud();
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
                    s.pop_mode();
                    reveal_selection(s, tx);
                    true
                }
                EscapeOutcome::ReturnToRoot => {
                    s.return_to_root();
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

/// Whether the search box, an inline argument or the Ctrl+K filter has selected text, or is
/// composing: Ctrl+C then belongs to the text field.
fn text_field_has_selection(s: &FridayUiState) -> bool {
    let busy = |e: &rune::TextEdit| e.is_composing() || !e.selected().is_empty();
    busy(&s.query) || busy(&s.popover_filter) || s.active_args.iter().any(|(_, e)| busy(e))
}

/// Ctrl+C on a list row: runs the same copy action the Ctrl+K menu offers for it. Clipboard clips
/// (text / image / file) and Snippets copy like Ctrl+Enter; File Search copies the file itself;
/// the calculator and color cards copy their result. Returns `false` (key left alone) when the
/// row has no copy action or a Ctrl+K / filter menu is open.
fn copy_selected_item(s: &mut FridayUiState, tx: &mut Tx) -> bool {
    if s.popover_open || s.filter_menu_open || s.left_menu_open {
        return false;
    }
    match s.mode {
        PaletteMode::Clipboard => {
            let Some(id) = s.selected_item_id() else {
                return false;
            };
            // Not the Enter-chord action: Ctrl+C always copies, whatever the default action is.
            s.run_action("copy-text", &id, false);
            true
        }
        PaletteMode::Snippets => {
            if s.selected_item_id().is_none() {
                return false;
            }
            s.activate_alternate_tx(tx);
            true
        }
        PaletteMode::FileSearch => run_shortcut_action(s, &["Ctrl", "C"], &["copy-file"]),
        PaletteMode::Launcher => {
            if s.selected_calc_card().is_some() {
                let target = friday_core::models::ItemId::from("calc:current");
                return s.run_action(crate::state::CALC_COPY, &target, false);
            }
            if s.selected_color_card().is_some() {
                let primary = s
                    .card_actions()
                    .and_then(|actions| {
                        actions
                            .into_iter()
                            .find(|a| a.shortcut.iter().any(|k| k == "↵"))
                    })
                    .map(|a| a.id);
                let target = friday_core::models::ItemId::from("color:current");
                return match primary {
                    Some(id) => s.run_action(&id, &target, false),
                    None => false,
                };
            }
            // Other Launcher rows (apps, commands, …) keep Ctrl+Shift+C for their path.
            run_shortcut_action(s, &["Ctrl", "C"], &["copy-file"])
        }
        _ => false,
    }
}

/// Runs the selected item's action bound to `keys` in its Ctrl+K list (backends spell ids
/// differently: `copy-path` / `copy_path`), else the first listed action among `fallbacks`.
/// Nothing runs when the item offers neither (e.g. `trash` for a file that no longer exists).
fn run_shortcut_action(s: &mut FridayUiState, keys: &[&str], fallbacks: &[&str]) -> bool {
    let Some(id) = s.selected_item_id() else {
        return false;
    };
    let actions = s
        .card_actions()
        .unwrap_or_else(|| s.backend.actions_for(s.mode, &id));
    let norm = |k: &str| match k {
        "↵" | "Enter" => "enter".to_owned(),
        "Delete" => "del".to_owned(),
        other => other.to_lowercase(),
    };
    let bound = actions.iter().find(|a| {
        a.shortcut.len() == keys.len()
            && a.shortcut.iter().zip(keys).all(|(a, b)| norm(a) == norm(b))
    });
    let action = bound
        .or_else(|| actions.iter().find(|a| fallbacks.contains(&a.id.as_str())))
        .map(|a| a.id.clone());
    match action {
        Some(action) => s.run_action(&action, &id, false),
        None => false,
    }
}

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
    if s.window_cycle_menu_open && ev.key == Key::Escape {
        s.window_cycle_menu_open = false;
        return true;
    }
    if s.recording_hotkey {
        match ev.key {
            // Esc cancels; the saved chord stays.
            Key::Escape => {
                s.cancel_hotkey_recording();
                return true;
            }
            // Ctrl / Alt / Shift / Win alone: the live preview shows what is held so far.
            Key::Modifier { .. } => {
                s.hotkey_held_mods = ev.mods;
                return true;
            }
            // Backspace / Delete with nothing held: 解除 (unbind), as recorders do.
            Key::Backspace | Key::Delete
                if !(ev.mods.ctrl || ev.mods.alt || ev.mods.shift || ev.mods.logo) =>
            {
                let target = s.hotkey_target;
                s.clear_hotkey(target);
                return true;
            }
            _ => {}
        }
        let key_name = match &ev.key {
            Key::Command(c) => Some(c.to_ascii_uppercase().to_string()),
            Key::Text(t) if t == " " => Some("Space".to_owned()),
            Key::Text(t) => Some(t.to_uppercase()),
            Key::Function(n) => Some(format!("F{n}")),
            Key::Left => Some("Left".into()),
            Key::Right => Some("Right".into()),
            Key::Up => Some("Up".into()),
            Key::Down => Some("Down".into()),
            Key::Home => Some("Home".into()),
            Key::End => Some("End".into()),
            Key::PageUp => Some("PageUp".into()),
            Key::PageDown => Some("PageDown".into()),
            Key::Enter => Some("Enter".into()),
            Key::Tab => Some("Tab".into()),
            Key::Backspace => Some("Backspace".into()),
            Key::Delete => Some("Delete".into()),
            _ => None,
        };
        let window_hotkey = matches!(
            s.hotkey_target,
            crate::state::HotkeyTarget::Switcher
                | crate::state::HotkeyTarget::SwitcherApp
                | crate::state::HotkeyTarget::WindowCommand(_)
        );
        let has_mod = ev.mods.ctrl
            || ev.mods.alt
            || ev.mods.logo
            || ev.mods.cmd
            || (ev.mods.shift && window_hotkey);
        if let Some(k) = key_name
            && (has_mod || matches!(ev.key, Key::Function(_)))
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
            let target = s.hotkey_target;
            s.assign_hotkey(target, &parts.join("+"));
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
        if s.settings_form.is_some() {
            s.settings_form = None;
        } else if s.folder_input_open {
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
    if s.note_editor.is_composing()
        || s.note_find_query.is_composing()
        || s.note_switcher_query.is_composing()
        || s.note_rename
            .as_ref()
            .is_some_and(|(_, edit)| edit.is_composing())
    {
        return false;
    }
    if s.note_trash.is_some() {
        match ev.key {
            Key::Escape => s.finish_note_trash(false, tx),
            Key::Enter => s.finish_note_trash(tx.focused() != Some("note-trash-cancel"), tx),
            Key::Tab => return false,
            _ => {}
        }
        return true;
    }
    let ctrl = ev.mods.ctrl || ev.mods.cmd;
    let shift = ev.mods.shift;
    let alt = ev.mods.alt;
    let cmd = cmd.or_else(|| {
        ctrl.then(|| tx.key_base())
            .flatten()
            .map(|c| c.to_ascii_lowercase())
    });
    if s.note_heading_open {
        match ev.key {
            Key::Escape => {
                s.note_heading_open = false;
                s.focus_note_editor(tx);
                return true;
            }
            Key::Up | Key::Down => {
                s.note_heading_selected = if ev.key == Key::Up {
                    s.note_heading_selected.saturating_sub(1)
                } else {
                    (s.note_heading_selected + 1).min(3)
                };
                tx.focus(format!("fmt-heading-{}", s.note_heading_selected), true);
                return true;
            }
            Key::Enter => {
                s.choose_note_heading([1, 2, 3, 0][s.note_heading_selected], tx);
                return true;
            }
            _ => {}
        }
    }
    if s.note_switcher_open {
        if s.note_rename.is_some() {
            match ev.key {
                Key::Escape | Key::Enter => {
                    s.finish_note_rename(ev.key == Key::Enter, tx);
                    return true;
                }
                _ if cmd == Some('w') && !alt && !shift => {
                    s.close_note_switcher(tx);
                    return true;
                }
                _ => return false,
            }
        }
        let row = s.note_switcher_selected;
        match ev.key {
            Key::Up | Key::Down => {
                let next = if ev.key == Key::Up {
                    row.saturating_sub(1)
                } else {
                    row + 1
                };
                if s.note_row_index(next).is_some() {
                    s.note_switcher_selected = next;
                    tx.scroll_into_view(format!("note-item-{next}"));
                }
                return true;
            }
            Key::Enter => {
                if let Some(index) = s.note_row_index(row) {
                    s.switch_note(index);
                    s.focus_note_editor(tx);
                }
                return true;
            }
            Key::Function(2) => {
                s.begin_note_rename(row, tx);
                return true;
            }
            Key::Delete if shift => {
                s.confirm_note_trash(row, tx);
                return true;
            }
            Key::Escape => {
                s.close_note_switcher(tx);
                return true;
            }
            _ if !alt && !shift && matches!(cmd, Some('p' | 'w')) => {
                s.close_note_switcher(tx);
                return true;
            }
            _ => {}
        }
    }
    if s.note_find_open && (tx.focused() == Some("note-find-input") || ev.key == Key::Escape) {
        match ev.key {
            Key::Enter => {
                s.step_note_find(!shift, tx);
                return true;
            }
            Key::Escape => {
                s.close_note_find(tx);
                return true;
            }
            _ => {}
        }
    }
    if ev.key == Key::Escape {
        s.close_notes();
        tx.request_poll();
        return true;
    }
    if ev.key == Key::Function(6) && !ctrl && !alt {
        s.note_heading_open = false;
        let title = tx.focus_within("notes-toolbar");
        let format = tx.focus_within("notes-format-bar");
        let bar = s.has_active_note() && s.note_toolbar_available();
        if (!shift && title || shift && !title && !format) && bar {
            tx.focus("note-format", true);
        } else if (!shift && !title && !format) || (shift && (format || !title && !bar)) {
            tx.focus("note-new", true);
        } else {
            s.focus_note_editor(tx);
        }
        return true;
    }
    match (cmd, shift, alt) {
        (Some('n'), false, false) => {
            s.new_note();
            s.focus_note_editor(tx);
            return true;
        }
        (Some('p'), false, false) => {
            s.open_note_switcher(tx);
            return true;
        }
        (Some('o'), false, false) => {
            s.open_notes_folder();
            return true;
        }
        (Some('w'), false, false) => {
            s.close_notes();
            tx.request_poll();
            return true;
        }
        (Some('f'), false, false) => {
            s.open_note_find(tx);
            return true;
        }
        (Some('t'), false, true) => {
            s.toggle_note_toolbar(tx);
            return true;
        }
        _ => {}
    }
    if s.note_switcher_open || tx.focused().is_some_and(|key| key != "note-editor") {
        return false;
    }
    let format = match (cmd, shift, alt) {
        (Some('b'), false, false) => Some(NoteFormat::Bold),
        (Some('i'), false, false) => Some(NoteFormat::Italic),
        (Some('e'), false, false) => Some(NoteFormat::Code),
        (Some('k'), false, false) => Some(NoteFormat::Link),
        (Some('x'), true, false) => Some(NoteFormat::Strike),
        (Some('c'), false, true) => Some(NoteFormat::CodeBlock),
        (Some('b'), true, false) => Some(NoteFormat::Prefix("> ")),
        (Some('7' | '&'), true, false) => Some(NoteFormat::Prefix("1. ")),
        (Some('8' | '*'), true, false) => Some(NoteFormat::Prefix("- ")),
        (Some('9' | '('), true, false) => Some(NoteFormat::Prefix("- [ ] ")),
        (Some(key @ '0'..='3'), false, true) => Some(NoteFormat::Heading(key as u8 - b'0')),
        _ => None,
    };
    if let Some(format) = format {
        if s.apply_note_format(format) {
            s.mark_note_edited(tx);
        }
        return true;
    }
    s.note_editor_key(ev, tx)
}

/// Tile Launcher keys (C# `TileWindow.OnKeyDown` / `SearchBox_KeyDown`): a dialog owns the keyboard
/// (Esc cancels, Enter confirms the default action), an open menu owns it too (Esc closes only the
/// menu), then Ctrl+, / Ctrl+F / Esc, Delete on a tile and the four arrows (any modifiers; they
/// stop at the grid's edges, `TileNavigation.Next`). Enter / Space click the selected tile.
fn tiles_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    // The add / edit form and the tab rename own the keyboard: Esc closes them, Enter submits
    // through the fields' own `on_submit`, everything else types.
    if s.tile_editor.is_some() {
        if ev.key == Key::Escape {
            s.tile_editor = None;
            s.tile_dialog_error = None;
            return true;
        }
        return false;
    }
    if s.tile_tab_rename.is_some() {
        if ev.key == Key::Escape {
            s.cancel_tile_tab_rename();
            return true;
        }
        return false;
    }
    // In-window dialogs are modal: nothing reaches the grid or tabs behind them.
    if let Some(dialog) = s.tile_dialog {
        match (dialog, &ev.key) {
            (_, Key::Escape) => s.cancel_tile_dialog(),
            // Destructive confirmations default to キャンセル: Enter never deletes.
            (
                TileDialog::ConfirmDeleteTile { .. } | TileDialog::ConfirmCloseTab { .. },
                Key::Enter,
            ) => {
                s.cancel_tile_dialog();
            }
            // The fields' `Submitted += Dialog.Confirm`: Enter applies / moves.
            (TileDialog::GridSize, Key::Enter) => {
                s.apply_tile_grid();
            }
            (TileDialog::MoveTile { .. }, Key::Enter) => {
                s.apply_tile_move();
            }
            (TileDialog::MoveTile { slot, target, open }, Key::Up | Key::Down) => {
                let cells = s
                    .current_tile_tab()
                    .map_or(0, |t| (t.columns * t.rows).max(t.slots.len()));
                let next = if ev.key == Key::Down {
                    (target + 1).min(cells.saturating_sub(1))
                } else {
                    target.saturating_sub(1)
                };
                s.tile_dialog = Some(TileDialog::MoveTile {
                    slot,
                    target: next,
                    open,
                });
            }
            (TileDialog::GridSize, Key::Left) => {
                s.step_tile_grid(-1, 0);
            }
            (TileDialog::GridSize, Key::Right) => {
                s.step_tile_grid(1, 0);
            }
            (TileDialog::GridSize, Key::Up) => {
                s.step_tile_grid(0, -1);
            }
            (TileDialog::GridSize, Key::Down) => {
                s.step_tile_grid(0, 1);
            }
            _ => {}
        }
        return true;
    }
    // A menu owns the keys while it is open; Esc closes only the menu (C# `IsMenuOpen`).
    if s.tile_context.is_some() || s.tile_tab_context.is_some() || s.tile_menu_open {
        if ev.key == Key::Escape {
            s.tile_context = None;
            s.tile_tab_context = None;
            s.tile_menu_open = false;
            s.tile_context_sub = false;
        }
        return true;
    }
    // Ctrl+F opens the search again even while it is open (C# `OpenSearch`: empty field, focus).
    if cmd == Some('f') {
        s.open_tile_search();
        tx.focus("tile-search-input", false);
        return true;
    }
    if ev.key == Key::Escape {
        // Esc ends the search first, then hides the window.
        // C# `OnKeyDown`: the window only hides (it does not bring up the palette).
        if s.tile_search_open {
            // C# `CloseSearch(focusTile: true)` -> `FocusFirstTile`: the first registered tile (or
            // the first cell) takes the focus, programmatically (no ring).
            s.close_tile_search();
            s.selected_tile_slot = s
                .current_tile_tab()
                .and_then(|t| t.slots.iter().position(Option::is_some))
                .unwrap_or(0);
            s.tile_keyboard_focus = false;
            tx.blur();
        } else {
            s.hide_requested = true;
        }
        return true;
    }
    // C# `SearchBox_KeyDown` runs only while the field has the focus; a clicked tile keeps its
    // arrows and Enter.
    if s.tile_search_open && tx.focused().is_none_or(|k| k == "tile-search-input") {
        // C# `SearchBox_KeyDown`: Up / Down move the highlighted hit, Enter opens it (the tab does
        // not change) and Ctrl+Enter jumps to its tile instead.
        let hits = crate::windows_view::tiles::tile_search_hits(s);
        match ev.key {
            Key::Up | Key::Down => {
                let delta = if ev.key == Key::Down { 1 } else { -1 };
                s.move_tile_search_selection(delta, hits.len());
                // C# `ScrollIntoView` (TileWindow.xaml.cs:1583): the hit stays on screen.
                let sel = s.tile_search_selection(hits.len());
                tx.scroll_into_view_in("tile-search-results", format!("tile-result-{sel}"));
                return true;
            }
            Key::Enter => {
                if let Some(&(tab, slot)) = hits.get(s.tile_search_selection(hits.len())) {
                    if ev.mods.ctrl || ev.mods.cmd {
                        s.jump_to_tile(tab, slot);
                    } else {
                        s.close_tile_search();
                        crate::windows_view::tiles::open_tile_from_search(s, tab, slot);
                    }
                }
                return true;
            }
            _ => return false,
        }
    }
    // A focused tab is an item of C#'s single-selection `Pages` ListView: ← / → / Home / End move
    // the selection (and the focus) along the tabs, stopping at the ends.
    if let Some(tab) = tx
        .focused()
        .and_then(|k| k.strip_prefix("tile-tab-")?.parse::<usize>().ok())
    {
        let last = s.backend.tile_tabs().len().saturating_sub(1);
        let next = match ev.key {
            Key::Left => tab.saturating_sub(1),
            Key::Right => (tab + 1).min(last),
            Key::Home => 0,
            Key::End => last,
            _ => return false,
        };
        if next != s.active_tile_tab {
            s.select_tile_tab(next);
        }
        // One focus visual at a time: the tab's ring replaces the grid's.
        s.tile_keyboard_focus = false;
        tx.focus(format!("tile-tab-{next}"), true);
        return true;
    }
    let Some((cols, rows)) = s.current_tile_tab().map(|t| (t.columns, t.rows)) else {
        return false;
    };
    let total = cols * rows;
    if total == 0 {
        return false;
    }
    // C# `OnKeyDown` handles these keys only while a tile has the focus. Rune hands the window
    // a key first when nothing is focused (the tiles are then driven by `selected_tile_slot`);
    // with another control focused (⋯, a tab, the pin) the key stays that control's.
    if tx.focused().is_some_and(|k| {
        k.strip_prefix("tile-")
            .is_none_or(|n| n.parse::<usize>().is_err())
    }) {
        return false;
    }
    let cur = s.selected_tile_slot.min(total.saturating_sub(1));
    // Delete asks first (Cancel is the default button); only while a tile has the focus.
    if ev.key == Key::Delete {
        s.request_delete_tile(cur);
        return true;
    }
    let direction = match ev.key {
        Key::Left => Some(TileDirection::Left),
        Key::Right => Some(TileDirection::Right),
        Key::Up => Some(TileDirection::Up),
        Key::Down => Some(TileDirection::Down),
        _ => None,
    };
    if let Some(direction) = direction {
        if let Some(next) = tile_nav_next(cur, direction, cols, total) {
            s.selected_tile_slot = next;
        }
        // C# `next.Focus(FocusState.Keyboard)`: the ring shows from now on.
        s.tile_keyboard_focus = true;
        return true;
    }
    // Enter / Space on a tile is its click (C# `TileButton.Click` -> `OpenAsync`): the window hides
    // after a launch unless Ctrl is held.
    let space = matches!(&ev.key, Key::Text(t) if t == " ") && !ev.mods.ctrl && !ev.mods.cmd;
    if ev.key == Key::Enter || space {
        s.ctrl_held |= ev.mods.ctrl || ev.mods.cmd;
        crate::windows_view::tiles::activate_tile_and_maybe_hide(s, cur);
        return true;
    }
    false
}

fn switcher_key(s: &mut FridayUiState, ev: &KeyEvent, cmd: Option<char>, tx: &mut Tx) -> bool {
    if s.switcher.query.is_composing() {
        return false;
    }
    let logical_key = match &ev.key {
        Key::Command(c) => Some(c.to_ascii_lowercase().to_string()),
        Key::Text(text) => Some(text.to_ascii_lowercase()),
        Key::Function(n) => Some(format!("f{n}")),
        _ => None,
    };
    let physical = tx.physical_key();
    let is_shortcut_key = s.switcher.shortcut.as_ref().is_some_and(|shortcut| {
        physical == Some(shortcut.physical_key())
            || (physical.is_none()
                && shortcut.to_string().rsplit('+').next() == logical_key.as_deref())
    });
    let empty = s.switcher.query.text.is_empty();
    let holding = s.switcher.holding;
    // A Windows Alt-code can arrive as a text event with no key or modifiers.
    let typed_key =
        physical.is_some() || ev.mods.ctrl || ev.mods.alt || ev.mods.shift || ev.mods.logo;
    let single_char = |key: &str| {
        let mut chars = key.chars();
        chars.next().filter(|_| chars.next().is_none())
    };
    let base = tx
        .key_base()
        .or_else(|| (physical == Some(PhysicalKeyCode::Space)).then_some(' '))
        .or_else(|| logical_key.as_deref().and_then(single_char));
    let plain = !ev.mods.ctrl
        || (holding
            && s.switcher
                .shortcut
                .as_ref()
                .is_some_and(|key| key.modifiers().ctrl));
    if plain && let Some(ch) = base {
        if empty && ch.is_ascii_digit() {
            if let Some(idx) = window_switch_index_of_number(ch, s.switcher_matches().len()) {
                s.switcher_selected = idx;
                if !holding {
                    s.activate_switcher_window(idx);
                }
                return true;
            }
            if holding {
                return true;
            }
        }
        if holding && typed_key && ch == ' ' {
            s.switcher.holding = false;
            s.switcher.searching = true;
            tx.wake_after(std::time::Duration::ZERO);
            return true;
        }
        if holding && typed_key && !is_shortcut_key && ch.is_ascii_alphanumeric() {
            let ch = if ev.mods.shift {
                ch.to_ascii_uppercase()
            } else {
                ch.to_ascii_lowercase()
            };
            let value = format!("{}{ch}", s.switcher.query.text);
            s.switcher_set_query(value);
            return true;
        }
    }
    match ev.key {
        Key::Tab if ev.mods.shift => s.switcher_move(-1),
        Key::Tab | Key::Right => s.switcher_move(1),
        Key::Left => s.switcher_move(-1),
        Key::Down | Key::Up => {
            let wins = s.switcher_matches();
            let delta = if ev.key == Key::Up { -1 } else { 1 };
            if let Some(idx) = s
                .switcher_layout(&wins)
                .nearest_in_row(s.switcher_selected, delta)
            {
                s.switcher_selected = idx;
            }
        }
        Key::Enter => {
            s.activate_switcher_window(s.switcher_selected);
        }
        Key::Escape => {
            if empty {
                s.dismiss_switcher();
            } else {
                s.switcher_set_query(String::new());
            }
        }
        Key::Delete if empty => {
            s.switcher_close_selected();
            tx.wake_after(std::time::Duration::from_millis(300));
        }
        _ => match cmd {
            Some('m') => s.switcher_toggle_filter(true),
            Some('a') => s.switcher_toggle_filter(false),
            Some('w') => {
                s.switcher_close_selected();
                tx.wake_after(std::time::Duration::from_millis(300));
            }
            _ if ev.mods.shift && is_shortcut_key => s.switcher_move(-1),
            _ => return holding && matches!(ev.key, Key::Text(_) | Key::Command(_)),
        },
    }
    true
}
