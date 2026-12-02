use std::path::Path;

use friday_core::models::NoteDocument;
use friday_core::note_title::{NoteInlineKind, note_inlines};
use friday_search::text::{find_all, fold_unit};

use super::*;

impl FridayUiState {
    pub fn set_notes_folder(&mut self, folder: String) {
        if self.backend.settings().notes_folder != folder {
            self.backend.settings_mut().notes_folder = folder;
            self.notify_settings_changed();
        }
    }

    pub fn save_notes_inbox(&mut self) {
        let title = self.notes_inbox_edit.text.trim();
        if let Ok(valid) = friday_core::notes::validate_title(title)
            && valid != self.backend.settings().notes_task_inbox
        {
            self.backend.settings_mut().notes_task_inbox = valid.to_owned();
            self.notify_settings_changed();
        }
    }

    pub(super) fn load_note_index(&mut self, index: usize) {
        self.active_note_idx = index;
        let note = self.backend.notes().get(index);
        self.note_active_id = note.map(|n| n.id.clone());
        self.note_original = note.map(|n| n.body.clone()).unwrap_or_default();
        self.note_editor = TextEdit::new(self.note_original.clone());
        self.note_dirty = false;
        self.note_save_due = None;
        self.note_find_open = false;
    }

    pub fn restore_notes(&mut self, filename: Option<&str>, tx: &mut Tx) {
        self.refresh_notes_list();
        let index = self.backend.notes().iter().position(|note| {
            Path::new(&note.id)
                .file_name()
                .and_then(|name| name.to_str())
                .zip(filename)
                .is_some_and(|(name, wanted)| name.eq_ignore_ascii_case(wanted))
        });
        self.load_note_index(index.unwrap_or(0));
        self.focus_note_editor(tx);
    }

    pub fn active_note_filename(&self) -> Option<String> {
        Path::new(self.note_active_id.as_deref()?)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }

    pub fn has_active_note(&self) -> bool {
        self.note_active_id.is_some()
    }

    pub fn focus_note_editor(&self, tx: &mut Tx) {
        tx.focus(
            if self.has_active_note() {
                "note-editor"
            } else {
                "note-new"
            },
            false,
        );
    }

    pub fn switch_note(&mut self, idx: usize) {
        let id = self.backend.notes().get(idx).map(|note| note.id.clone());
        if self.commit_note()
            && let Some(id) = id
        {
            self.select_note_id(&id);
            self.note_switcher_open = false;
            self.note_rename = None;
        }
    }

    fn select_note_id(&mut self, id: &str) {
        if let Some(index) = self.backend.notes().iter().position(|note| note.id == id) {
            if self.note_active_id.as_deref() != Some(id)
                || self.note_original != self.backend.notes()[index].body
            {
                self.load_note_index(index);
            } else {
                self.active_note_idx = index;
            }
        }
    }

    pub fn mark_note_edited(&mut self, tx: &mut Tx) {
        self.note_dirty = self.note_editor.text != self.note_original;
        self.note_save_due = self.note_dirty.then(|| tx.clock() + 0.300);
        if let Some(due) = self.note_save_due {
            tx.wake_at(due);
        }
    }

    pub fn note_source_changed(&mut self, tx: &mut Tx) {
        let caret = self.note_editor.focus;
        if self.backend.settings().notes_render_markdown
            && let Some(before) = self.note_editor.text.get(..caret)
            && before
                .rsplit('\n')
                .next()
                .is_some_and(|line| line.trim_start_matches([' ', '\t']) == "[] ")
        {
            self.note_editor.set_selection(caret - 3, caret);
            self.note_editor.insert("- [ ] ");
        }
        self.mark_note_edited(tx);
    }

    pub fn note_toolbar_available(&self) -> bool {
        let settings = self.backend.settings();
        settings.notes_render_markdown && settings.notes_show_formatting_bar
    }

    pub fn toggle_note_toolbar(&mut self, tx: &mut Tx) {
        if self.has_active_note() && self.note_toolbar_available() {
            self.note_toolbar_open = !self.note_toolbar_open;
            self.note_heading_open = false;
            self.focus_note_editor(tx);
        }
    }

    pub fn choose_note_heading(&mut self, level: u8, tx: &mut Tx) {
        self.note_heading_open = false;
        if self.apply_note_format(NoteFormat::Heading(level)) {
            self.mark_note_edited(tx);
        }
        self.focus_note_editor(tx);
    }

    pub fn note_heading_level(&self) -> u8 {
        let line = &self.note_editor.text[self.note_line_start()..];
        let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
            hashes.min(3) as u8
        } else {
            0
        }
    }

    pub fn note_format_active(&self, format: NoteFormat) -> bool {
        let source = &self.note_editor.text;
        let (start, end) = self.note_editor.range();
        let line = &source[self.note_line_start()..];
        if let NoteFormat::Prefix(prefix) = format {
            let line = line.trim_start_matches([' ', '\t']);
            return match prefix {
                "- " => line.starts_with(prefix) && !line.starts_with("- ["),
                "- [ ] " => {
                    line.starts_with(prefix)
                        || line.starts_with("- [x] ")
                        || line.starts_with("- [X] ")
                }
                "1. " => line
                    .find(". ")
                    .is_some_and(|i| i != 0 && line[..i].bytes().all(|b| b.is_ascii_digit())),
                _ => line.starts_with(prefix),
            };
        }
        if format == NoteFormat::CodeBlock {
            return note_fence_at(source, self.note_line_start()).is_some();
        }
        let offset = self.note_line_start();
        note_inlines(line.split('\n').next().unwrap_or_default())
            .iter()
            .any(|item| {
                inline_matches(format, item.kind)
                    && offset + item.outer.start <= start
                    && end <= offset + item.outer.end
            })
    }

    pub(super) fn apply_note_inline(&mut self, format: NoteFormat) -> bool {
        let ed = &mut self.note_editor;
        let (start, end) = ed.range();
        let source = &ed.text;
        if source[start..end].contains('\n') {
            return false;
        }
        let offset = source[..start].rfind('\n').map_or(0, |i| i + 1);
        let line = source[offset..].split('\n').next().unwrap_or_default();
        if note_fence_at(source, offset).is_some() {
            return false;
        }
        let marker = match format {
            NoteFormat::Bold => "**",
            NoteFormat::Italic => "*",
            NoteFormat::Strike => "~~",
            NoteFormat::Code => "`",
            NoteFormat::Link => "",
            _ => return false,
        };
        if let Some(item) = note_inlines(line).into_iter().rfind(|item| {
            inline_matches(format, item.kind)
                && offset + item.outer.start <= start
                && end <= offset + item.outer.end
        }) {
            let base = offset + item.outer.start;
            let content_at = offset + item.content.start;
            let content = &line[item.content];
            let retained = if item.kind == NoteInlineKind::BoldItalic {
                let width = 3 - marker.len();
                &line[item.outer.start..item.outer.start + width]
            } else {
                ""
            };
            let map = |pos: usize| {
                base + retained.len() + pos.saturating_sub(content_at).min(content.len())
            };
            let (a, b) = if format == NoteFormat::Link {
                (base, base + content.len())
            } else {
                (map(start), map(end))
            };
            let replacement = format!("{retained}{content}{retained}");
            ed.set_selection(base, offset + item.outer.end);
            ed.insert(&replacement);
            ed.set_selection(a, b);
        } else if format == NoteFormat::Link {
            let replacement = format!("[{}]()", &source[start..end]);
            ed.insert(&replacement);
            ed.set_caret(if start == end { start + 1 } else { end + 3 });
        } else {
            let selection = &source[start..end];
            let trimmed = selection.trim();
            if trimmed.is_empty() {
                let run = marker.as_bytes()[0];
                let left = source[offset..start]
                    .bytes()
                    .rev()
                    .take_while(|&ch| ch == run)
                    .count();
                let right = source[start..offset + line.len()]
                    .bytes()
                    .take_while(|&ch| ch == run)
                    .count();
                if left == right && (left == marker.len() || (run == b'*' && left == 3)) {
                    ed.set_selection(start - marker.len(), start + marker.len());
                    ed.insert("");
                } else {
                    ed.set_caret(start);
                    ed.insert(&marker.repeat(2));
                    ed.set_caret(start + marker.len());
                }
            } else {
                let a = start + selection.len() - selection.trim_start().len();
                let b = a + trimmed.len();
                let replacement = format!("{marker}{trimmed}{marker}");
                ed.set_selection(a, b);
                ed.insert(&replacement);
                ed.set_selection(a + marker.len(), b + marker.len());
            }
        }
        self.note_dirty = true;
        true
    }

    fn note_line_start(&self) -> usize {
        self.note_editor.text[..self.note_editor.range().0]
            .rfind('\n')
            .map_or(0, |i| i + 1)
    }

    pub(super) fn toggle_note_prefix(&mut self, prefix: &'static str) {
        let (start, end) = self.note_editor.range();
        let line_start = self.note_line_start();
        let line = &self.note_editor.text[line_start..];
        let unindented = line.trim_start_matches([' ', '\t']);
        let at = line_start + line.len() - unindented.len();
        let old = if unindented.starts_with("- [ ] ")
            || unindented.starts_with("- [x] ")
            || unindented.starts_with("- [X] ")
        {
            6
        } else if unindented.starts_with("- ") || unindented.starts_with("> ") {
            2
        } else {
            let digits = unindented
                .bytes()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if digits > 0 && unindented[digits..].starts_with(". ") {
                digits + 2
            } else {
                0
            }
        };
        let new = if self.note_format_active(NoteFormat::Prefix(prefix)) {
            ""
        } else {
            prefix
        };
        self.note_editor.set_selection(at, at + old);
        self.note_editor.insert(new);
        let shift = |pos: usize| {
            if pos < at {
                pos
            } else {
                at + (pos - at).saturating_sub(old) + new.len()
            }
        };
        self.note_editor.set_selection(shift(start), shift(end));
    }

    pub fn note_editor_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.has_active_note() || self.note_editor.is_composing() || ev.mods.alt {
            return false;
        }
        let (start, end) = self.note_editor.range();
        let line_start = self.note_line_start();
        let source = &self.note_editor.text;
        let line = &source[line_start..start];
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let markdown = self.backend.settings().notes_render_markdown;
        let ctrl = ev.mods.ctrl || ev.mods.cmd;
        match ev.key {
            rune::Key::Tab if !ctrl => {
                if ev.mods.shift {
                    let drop = if line.starts_with('\t') {
                        1
                    } else {
                        indent.min(4)
                    };
                    if markdown && drop != 0 {
                        self.note_editor
                            .set_selection(line_start, line_start + drop);
                        self.note_editor.insert("");
                        self.note_editor.set_selection(start - drop, end - drop);
                    }
                } else {
                    self.note_editor.insert("\t");
                }
            }
            rune::Key::Enter if ctrl => {
                if markdown
                    && let Some(at) = source[line_start..].find('[')
                    && let Some(state) = source.as_bytes().get(line_start + at + 1)
                    && matches!(state, b' ' | b'x' | b'X')
                    && source.as_bytes().get(line_start + at + 2) == Some(&b']')
                {
                    let state = if *state == b' ' { "x" } else { " " };
                    self.note_editor
                        .set_selection(line_start + at + 1, line_start + at + 2);
                    self.note_editor.insert(state);
                    self.note_editor.set_selection(start, end);
                }
            }
            rune::Key::Enter => {
                if markdown && !ev.mods.shift && start == end {
                    let line_content = &line[indent..];
                    let continued = note_line_continuation(line_content);
                    if let Some((old, prefix)) = continued {
                        if line_content[old..].trim().is_empty() {
                            self.note_editor.set_selection(line_start, start);
                            self.note_editor.insert("");
                        } else {
                            self.note_editor
                                .insert(&format!("\n{}{prefix}", &line[..indent]));
                        }
                    } else {
                        self.note_editor.insert("\n");
                    }
                } else {
                    self.note_editor.insert("\n");
                }
            }
            _ => return false,
        }
        self.mark_note_edited(tx);
        true
    }

    pub fn run_note_action(&mut self, action: NoteOpenAction, tx: &mut Tx) {
        match action {
            NoteOpenAction::Create => self.new_note(),
            NoteOpenAction::Search => {
                self.open_note_switcher(tx);
                return;
            }
            NoteOpenAction::Task { id, line } => {
                if self.commit_note() {
                    self.refresh_notes_list();
                    self.select_note_id(&id);
                    if let Some(line) = line {
                        let at = if line == 0 {
                            0
                        } else {
                            self.note_editor
                                .text
                                .match_indices('\n')
                                .nth(line - 1)
                                .map_or(self.note_editor.text.len(), |(i, _)| i + 1)
                        };
                        self.note_editor.set_caret(at);
                    }
                }
            }
        }
        self.focus_note_editor(tx);
    }

    pub fn commit_note(&mut self) -> bool {
        self.note_save_due = None;
        let Some(id) = self.note_active_id.clone() else {
            return true;
        };
        if self.note_editor.text == self.note_original {
            self.note_dirty = false;
            return true;
        }
        match self
            .backend
            .save_note_edit(&id, &self.note_original, &self.note_editor.text)
        {
            Ok((saved, notice)) => {
                self.note_original.clone_from(&self.note_editor.text);
                self.note_active_id = Some(saved.clone());
                self.select_note_id(&saved);
                self.note_dirty = false;
                if let Some(notice) = notice {
                    self.set_note_notice(notice, false);
                }
                if self.note_switcher_open {
                    self.update_note_rows();
                }
                true
            }
            Err(error) => {
                self.note_dirty = true;
                self.set_note_notice(error, true);
                false
            }
        }
    }

    pub fn poll_notes(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.active_window != FridayWindowKind::Notes {
            return false;
        }
        let mut changed = false;
        if self.note_save_due.is_some_and(|due| now >= due) && !self.note_editor.is_composing() {
            self.commit_note();
            changed = true;
        }
        if self.note_search_due.is_some_and(|due| now >= due) {
            self.note_search_due = None;
            if self.note_switcher_open {
                self.update_note_rows();
                tx.scroll_into_view(format!("note-item-{}", self.note_switcher_selected));
                changed = true;
            }
        }
        if self.hud.is_some() {
            let due = *self.note_notice_due.get_or_insert_with(|| {
                tx.wake_at(now + 4.0);
                now + 4.0
            });
            if now >= due {
                self.hud = None;
                self.note_notice_due = None;
                changed = true;
            }
        }
        changed
    }

    fn set_note_notice(&mut self, message: impl Into<String>, is_error: bool) {
        self.hud = Some(HudNotice {
            message: message.into(),
            is_error,
        });
        self.note_notice_due = None;
    }

    pub fn new_note(&mut self) {
        if self.note_editor.is_composing() || !self.commit_note() {
            return;
        }
        match self.backend.create_note() {
            Ok(id) => {
                self.select_note_id(&id);
                self.note_switcher_open = false;
                self.note_heading_open = false;
                self.note_rename = None;
            }
            Err(error) => self.set_note_notice(error, true),
        }
    }

    pub fn close_notes(&mut self) {
        if self.commit_note() {
            self.note_switcher_open = false;
            self.note_find_open = false;
            self.note_heading_open = false;
            self.note_rename = None;
            self.note_trash = None;
            self.hide_requested = true;
            self.active_window = FridayWindowKind::Palette;
        }
    }

    pub fn refresh_notes_list(&mut self) {
        if let Err(error) = self.backend.refresh_notes() {
            self.set_note_notice(error, true);
            return;
        }
        self.sync_note_buffer();
    }

    pub(super) fn sync_note_buffer(&mut self) {
        if self.note_dirty
            || self.note_editor.is_composing()
            || self.note_editor.text != self.note_original
        {
            return;
        }
        if let Some(id) = self.note_active_id.clone()
            && self.backend.notes().iter().any(|note| note.id == id)
        {
            self.select_note_id(&id);
        } else {
            self.load_note_index(0);
        }
        if self.note_switcher_open {
            self.update_note_rows();
        }
    }

    pub fn open_note_switcher(&mut self, tx: &mut Tx) {
        self.commit_note();
        self.refresh_notes_list();
        self.note_switcher_open = true;
        self.note_heading_open = false;
        self.note_rename = None;
        self.note_switcher_hovered = None;
        self.note_switcher_query.clear();
        self.note_search_due = None;
        self.update_note_rows();
        tx.focus("note-switcher-input", false);
        tx.scroll_into_view(format!("note-item-{}", self.note_switcher_selected));
    }

    pub fn close_note_switcher(&mut self, tx: &mut Tx) {
        self.note_switcher_open = false;
        self.note_rename = None;
        self.note_search_due = None;
        self.focus_note_editor(tx);
    }

    pub fn schedule_note_search(&mut self, tx: &mut Tx) {
        if self.note_switcher_query.text.trim().is_empty() {
            self.note_search_due = None;
            self.update_note_rows();
        } else {
            let due = tx.clock() + 0.120;
            self.note_search_due = Some(due);
            tx.wake_at(due);
        }
    }

    fn update_note_rows(&mut self) {
        self.note_switcher_hovered = None;
        let terms: Vec<_> = self
            .note_switcher_query
            .text
            .split_whitespace()
            .map(|term| {
                let units: Vec<_> = term.encode_utf16().collect();
                let folded: Vec<_> = units.iter().copied().map(fold_unit).collect();
                (units, folded)
            })
            .collect();
        let notes = self.backend.notes();
        if terms.is_empty() {
            self.note_switcher_rows = (0..notes.len()).collect();
        } else {
            let mut results: Vec<_> = notes
                .iter()
                .enumerate()
                .filter_map(|(i, note)| note_score(note, &terms).map(|score| (score, i)))
                .collect();
            results.sort_unstable_by_key(|&(score, index)| (std::cmp::Reverse(score), index));
            self.note_switcher_rows = results
                .into_iter()
                .take(200)
                .map(|(_, index)| index)
                .collect();
        }
        self.note_switcher_selected = self
            .note_switcher_rows
            .iter()
            .position(|&index| index == self.active_note_idx)
            .unwrap_or(0);
    }

    pub fn note_row_index(&self, row: usize) -> Option<usize> {
        if self.note_switcher_rows.is_empty() && self.note_switcher_query.text.trim().is_empty() {
            return self.backend.notes().get(row).map(|_| row);
        }
        self.note_switcher_rows.get(row).copied()
    }

    pub fn begin_note_rename(&mut self, row: usize, tx: &mut Tx) {
        let Some(note) = self
            .note_row_index(row)
            .and_then(|index| self.backend.notes().get(index))
        else {
            return;
        };
        let mut edit = TextEdit::new(note.title.clone());
        edit.set_selection(0, edit.text.len());
        self.note_rename = Some((note.id.clone(), edit));
        self.note_switcher_selected = row;
        tx.focus("note-rename-input", false);
    }

    pub fn finish_note_rename(&mut self, commit: bool, tx: &mut Tx) {
        let Some((id, edit)) = self.note_rename.take() else {
            return;
        };
        if commit && self.commit_note() {
            match self.backend.rename_note(&id, &edit.text) {
                Ok(renamed) => {
                    if self.note_active_id.as_deref() == Some(&id) {
                        self.note_active_id = Some(renamed.clone());
                        self.select_note_id(&renamed);
                    }
                    self.refresh_notes_list();
                }
                Err(error) => self.set_note_notice(error, true),
            }
        }
        tx.focus("note-switcher-input", false);
    }

    pub fn confirm_note_trash(&mut self, row: usize, tx: &mut Tx) {
        let id = self
            .note_row_index(row)
            .and_then(|i| self.backend.notes().get(i))
            .map(|note| note.id.clone());
        if self.note_trash.is_none()
            && self.commit_note()
            && let Some(id) = id
        {
            self.note_switcher_selected = row;
            self.note_trash = Some(id);
            self.note_switcher_open = false;
            self.note_rename = None;
            tx.focus("note-trash-confirm", false);
        }
    }

    pub fn finish_note_trash(&mut self, confirmed: bool, tx: &mut Tx) {
        let Some(id) = self.note_trash.take() else {
            return;
        };
        self.note_switcher_open = true;
        if confirmed {
            let successor = [
                self.note_switcher_selected + 1,
                self.note_switcher_selected.saturating_sub(1),
            ]
            .into_iter()
            .filter_map(|row| self.note_row_index(row))
            .filter_map(|i| self.backend.notes().get(i))
            .find(|n| n.id != id)
            .map(|n| n.id.clone());
            match self.backend.trash_note(&id) {
                Ok(()) => {
                    if self.note_active_id.as_deref() == Some(&id) {
                        self.load_note_index(0);
                        if let Some(successor) = successor {
                            self.select_note_id(&successor);
                        }
                    }
                    self.update_note_rows();
                    self.note_switcher_open = !self.backend.notes().is_empty();
                }
                Err(error) => self.set_note_notice(error, true),
            }
        }
        if self.note_switcher_open {
            tx.focus("note-switcher-input", false);
        } else {
            self.focus_note_editor(tx);
        }
    }

    pub fn open_note_find(&mut self, tx: &mut Tx) {
        if !self.has_active_note() {
            return;
        }
        self.note_switcher_open = false;
        self.note_heading_open = false;
        self.note_find_anchor = self.note_editor.range().0;
        let selected = self.note_editor.selected();
        if !selected.is_empty() && !selected.contains('\n') {
            self.note_find_query.replace_text(selected.to_owned());
        }
        self.note_find_open = true;
        self.note_find_query
            .set_selection(0, self.note_find_query.text.len());
        self.select_note_find(self.note_find_anchor, true, false);
        tx.focus("note-find-input", false);
    }

    pub fn close_note_find(&mut self, tx: &mut Tx) {
        self.note_find_open = false;
        self.focus_note_editor(tx);
    }

    pub fn note_find_query_changed(&mut self) {
        self.select_note_find(self.note_find_anchor, true, false);
    }

    pub fn step_note_find(&mut self, forward: bool) {
        let (start, end) = self.note_editor.range();
        self.select_note_find(
            if forward { end.max(start + 1) } else { start },
            forward,
            true,
        );
    }

    fn select_note_find(&mut self, anchor: usize, forward: bool, keep_anchor: bool) {
        let matches = note_matches(&self.note_editor.text, &self.note_find_query.text);
        let found = if forward {
            matches
                .iter()
                .find(|&&(start, _)| start >= anchor)
                .or(matches.first())
        } else {
            matches
                .iter()
                .rfind(|&&(start, _)| start < anchor)
                .or(matches.last())
        };
        if let Some(&(start, end)) = found {
            self.note_editor.set_selection(start, end);
            if keep_anchor {
                self.note_find_anchor = start;
            }
        }
    }

    pub fn note_find_label(&self) -> String {
        if self.note_find_query.text.is_empty() {
            return String::new();
        }
        let matches = note_matches(&self.note_editor.text, &self.note_find_query.text);
        if matches.is_empty() {
            return "なし".into();
        }
        let total = matches.len();
        let more = if total == 1000 { "+" } else { "" };
        match matches
            .iter()
            .position(|&range| range == self.note_editor.range())
        {
            Some(current) => format!("{} / {total}{more}", current + 1),
            None => format!("{total}{more} 件"),
        }
    }
}

fn note_line_continuation(line: &str) -> Option<(usize, String)> {
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ ", "> "] {
        if line.starts_with(marker) {
            let next = if marker.len() == 6 { "- [ ] " } else { marker };
            return Some((marker.len(), next.to_owned()));
        }
    }
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && line[digits..].starts_with(". ")
        && let Ok(number) = line[..digits].parse::<u32>()
    {
        return Some((digits + 2, format!("{}. ", number.saturating_add(1))));
    }
    None
}

fn inline_matches(format: NoteFormat, kind: NoteInlineKind) -> bool {
    matches!(
        (format, kind),
        (
            NoteFormat::Bold,
            NoteInlineKind::Bold | NoteInlineKind::BoldItalic
        ) | (
            NoteFormat::Italic,
            NoteInlineKind::Italic | NoteInlineKind::BoldItalic
        ) | (NoteFormat::Strike, NoteInlineKind::Strike)
            | (NoteFormat::Code, NoteInlineKind::Code)
            | (NoteFormat::Link, NoteInlineKind::Link)
    )
}

fn note_fence_at(source: &str, at: usize) -> Option<(usize, usize, usize, usize)> {
    let mut open = None;
    let mut offset = 0;
    for raw in source.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let trim = line.trim_start_matches(' ');
        let first = trim.as_bytes().first().copied().unwrap_or_default();
        if line.len() - trim.len() <= 3 && matches!(first, b'`' | b'~') {
            let count = trim.bytes().take_while(|&byte| byte == first).count();
            if let Some((start, body, marker, width)) = open {
                if marker == first && count >= width && trim[count..].trim().is_empty() {
                    if start <= at && at < offset + raw.len() {
                        return Some((start, body, offset, offset + raw.len()));
                    }
                    open = None;
                }
            } else if count >= 3 {
                if offset > at {
                    return None;
                }
                open = Some((offset, offset + raw.len(), first, count));
            }
        }
        offset += raw.len();
    }
    open.map(|(start, body, _, _)| (start, body, source.len(), source.len()))
}

fn note_matches(source: &str, query: &str) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    let mut units = Vec::new();
    for (start, ch) in source.char_indices() {
        let mut buffer = [0; 2];
        for &unit in ch.encode_utf16(&mut buffer).iter() {
            bytes.push(start);
            units.push(unit);
        }
    }
    bytes.push(source.len());
    let query: Vec<_> = query.encode_utf16().collect();
    find_all(&units, &query, 1000)
        .into_iter()
        .map(|(start, len)| (bytes[start as usize], bytes[(start + len) as usize]))
        .collect()
}

fn note_score(note: &NoteDocument, terms: &[(Vec<u16>, Vec<u16>)]) -> Option<i32> {
    let title: Vec<_> = note.display_title().encode_utf16().collect();
    let folded: Vec<_> = title.iter().copied().map(fold_unit).collect();
    let mut body = None;
    let mut matched_title = 0;
    let mut total = 0;
    for (term, folded_term) in terms {
        if let Some(score) = fuzzy_note_title(&title, &folded, folded_term) {
            matched_title += 1;
            total += score;
        } else {
            let body: &Vec<u16> = body.get_or_insert_with(|| note.body.encode_utf16().collect());
            if find_all(body, term, 1).is_empty() {
                return None;
            }
        }
    }
    Some(
        total
            + if matched_title == terms.len() {
                2_000_000
            } else if matched_title != 0 {
                1_000_000
            } else {
                0
            },
    )
}

fn fuzzy_note_title(title: &[u16], folded: &[u16], term: &[u16]) -> Option<i32> {
    let mut from = 0;
    let mut score = 0;
    for &unit in term {
        let distance = folded[from..]
            .iter()
            .position(|&candidate| candidate == unit)?;
        let found = from + distance;
        score += 10;
        if from > 0 && distance == 0 {
            score += 15
        }
        if found == 0
            || !char::from_u32(u32::from(title[found - 1])).is_some_and(char::is_alphanumeric)
        {
            score += 20;
        }
        score -= distance.min(10) as i32;
        from = found + 1;
    }
    Some(score - (title.len() - term.len()).min(20) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_uses_original_utf8_ranges_for_folded_kana_and_astral_text() {
        assert_eq!(note_matches("😀ｶﾞ　が G", "ガ"), [(4, 10), (13, 16)]);
        assert_eq!(note_matches("　abc　", " "), [(0, 3), (6, 9)]);
        assert_eq!(note_matches("😀😀", "😀"), [(0, 4), (4, 8)]);
    }
}
