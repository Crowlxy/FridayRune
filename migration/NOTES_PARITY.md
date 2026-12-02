# Notes (メモ) parity with the WinUI Friday

Source of truth: `Friday.App/NotesWindow.xaml(.cs)`, `NotesWindow.Find.cs`, `SettingsWindow.Notes.cs`,
`Friday.App/Ui/NoteEditor*.cs`, `Friday.Core/Notes/*`, ADR-0037/0043–0046/0051–0059/0141/0178/0187, and the Notes section of `docs/settings.md`.

Status legend: **fixed** (implemented, with verification listed below), **different** (the current Rune behavior and its reason are recorded).

## 1. Window

| # | Gap (C# behaviour) | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 1.1 | Min size 440×180, first open 560×400 clamped to 90 % of the work area, centred on the cursor's monitor | `NotesWindow.xaml.cs:213-263`, `NoteWindowSize.cs` | `notes_window.rs` (`restore_bounds`, spec) | fixed |
| 1.2 | Saved bounds reused only if w/h ≥ min/2 and the 52 px top band is inside a work area with ≥104 px visible | `NotesWindow.xaml.cs:243-277` | `notes_window.rs` | fixed (largest overlap with the title band, no fallback monitor) |
| 1.3 | Bounds, last note and formatting-bar state in `%LOCALAPPDATA%\Friday\notes-window.json` (same JSON keys) | `NotesWindowState.cs` | `friday-core/src/notes.rs`, `notes_window.rs` | fixed (same camelCase keys, unit test) |
| 1.4 | Always on top, no minimise/maximise, no OS close button; own × (tertiary ink) | `NotesWindow.xaml:56`, `.cs:218-228` | `notes_window.rs` spec, `windows_view/notes.rs` | fixed |
| 1.5 | Hotkey toggles: hide when shown and foreground, else show; hide returns focus to the previous app | `.cs:389-434` | `notes_window.rs::open` | fixed (live check) |
| 1.6 | Native window title = note title ("Notes" when empty) | `.cs:707-712` | `notes_window.rs` | fixed |

## 2. Layout and look

| # | Gap | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 2.1 | Title bar 52 px, centred title (inset 120), right capsule (新しいノート / ノートを選ぶ / フォルダを開く) + separate × | `NotesWindow.xaml:22-59` | `windows_view/notes.rs::notes_view` | fixed (snapshot) |
| 2.2 | No "< パレット" back link, no "保存済み Ctrl S" footer (old Rust) | `NotesWindow.xaml` | `windows_view/notes.rs` | fixed (snapshot) |
| 2.3 | Footer: `N 文字` (N0 grouping) left, formatting bar capsule right; bar wraps to 2 rows when narrow; without bar only the count, centred, 28 px | `.cs:1047-1070` | `footer()` | fixed (snapshot; count 13 px trailing ink) |
| 2.4 | Empty state: motion face, 「ノートはありません」, 「新しいノート」 button | `NotesWindow.xaml:64-72` | `empty_editor()` | fixed (the three eye poses and hold timing from `meh-blink.json`; reduced motion holds the open pose) |
| 2.5 | Theme brushes: note text, inline code fill, find highlight, heading sizes | `Ui/Theme.xaml` | `markdown_spans()` | fixed (C# brush values in `note_text`/`code_fill`/`find_highlight`, headings 26/22/17) |
| 2.6 | Transient notice (4 s) bottom-centre | `NotesWindow.xaml:256-270`, `.cs:801` | `poll_notes`, hud | fixed |

## 3. Notes list (ノートを選ぶ, Ctrl+P)

| # | Gap | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 3.1 | 300 px popup below the title bar, search field, rows 36 px, empty texts 「ノートはありません」/「一致するノートはありません」 | `NotesWindow.xaml:171-224`, `.cs:1262-1378` | `note_switcher()` | fixed, with a difference: the popup is clamped inside the window (the Rune overlay shifts up and scrolls inside short windows) |
| 3.2 | Order: modified desc, then ja-JP title compare | `NoteTitle.Compare` | `storage::read_notes` | fixed |
| 3.3 | Search: 120 ms debounce, fuzzy title + literal folded body per term, bands 2M/1M, limit 200 | `NoteSearch.cs` | `state/notes.rs::note_score` | fixed |
| 3.4 | Up/Down/Enter/Esc, F2 rename, Shift+Delete trash, Ctrl+N, Ctrl+P/W close | `.cs:1551-1610` | `keys.rs::notes_key` | fixed (UI tests) |
| 3.5 | Row hover/selection shows rename + trash buttons | `.cs:1466-1527` | `note_row()` | fixed |
| 3.6 | Rename validation + collision numbering (「名前 2」) | `NotesRepository.Rename/Claim/ValidateTitle` | `friday-core/src/notes.rs`, `storage::claim_note` | fixed (unit tests) |
| 3.7 | Trash confirm dialog 「「X」をごみ箱へ移しますか？」/「ごみ箱から元に戻せます。」, Enter confirms, Esc cancels; next row opens | `.cs:1684-1773` | `trash_dialog()`, `finish_note_trash` | fixed (snapshot `notes-trash`) |
| 3.8 | Automatic sort is the only ordering, with no pin command or note-row context menu | `.cs:1392-1527` | `note_row()` | fixed |

## 4. Storage and saving

| # | Gap | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 4.1 | Autosave 300 ms after the last edit; save before switch/create/rename/trash/hide | `.cs:34,718-799` | `mark_note_edited`, `commit_note` | fixed (UI tests) |
| 4.2 | Reuse an empty unnamed note on 新しいノート; names 「無題」「無題 2」… | `CreateOrReuseEmpty`, `Claim` | `backend::create_note` | fixed |
| 4.3 | Changed outside → save aside as 「X (Friday)」 with the notice | `Save`, `AfterSave` | `save_note_edit` | fixed (mtime and size, plus a content check for writes with identical file stamps) |
| 4.4 | Read: strip BOM, CRLF/CR → LF; write UTF-8 without BOM, LF | `Load`, `WriteInPlace` | `storage::read_note` | fixed; write is atomic (temp + rename) instead of the C# in-place truncate, so a crash cannot leave a half-written note |
| 4.5 | Non-UTF-8 `.md` is listed; opening it shows 「X」は UTF-8 ではないため開けません。 | `Load` | `storage::read_notes` | fixed (the row can be selected, renamed or recycled and an open failure keeps the previous editor buffer intact) |
| 4.6 | Folder setting: empty = `%APPDATA%\Friday\notes`, env vars expanded, relative to roaming dir | `ResolveFolder` | `storage::notes_dir` | fixed |
| 4.7 | Hidden/system/reparse and dot files skipped, only `*.md` | `List` | `storage::read_notes` | fixed |
| 4.8 | Unnamed notes show their first visible line (Markdown stripped, 120 chars) as title | `NoteTitle.FirstLine` | `note_title.rs` | fixed |

## 5. Find in note (Ctrl+F)

| # | Gap | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 5.1 | 280×34 bar top-right, 「ノートの中を検索…」, count 「2 / 5」「なし」「N 件」, `+` at 1000 | `NotesWindow.Find.cs` | `find_bar()`, `note_find_label` | fixed (snapshot `notes-find`) |
| 5.2 | One-line selection seeds the query; search from the caret; Enter / Shift+Enter wrap and reveal the match; Esc closes to the editor | `NotesWindow.Find.cs` | `open_note_find`, `step_note_find` | fixed (UI tests) |
| 5.3 | Case / width / kana folding | `NoteFind`, `TextMatch` | `note_matches` | fixed |

## 6. Editor keys and Markdown helpers

| # | Gap | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 6.1 | Window keys: Ctrl+N/P/O/W/F, Ctrl+Alt+T, Esc chain, F6 cycle | `.cs:814-946` | `keys.rs::notes_key` | fixed (UI tests) |
| 6.2 | Format keys: Ctrl+B/I/E/K, Ctrl+Shift+X/B/7/8/9, Ctrl+Alt+C/1/2/3/0 (no Ctrl+Shift+H) | `NoteEditor.cs:611-626` | `keys.rs` | fixed (Ctrl+Shift+H removed; UI test) |
| 6.3 | Enter continues lists/quotes (keeps bullet char and delimiter), empty item exits, renumbers | `NoteEditing.Return` | `note_editor_key` | fixed (rust-anything port of `NoteEditing`, gate 13815/13815; UI test) |
| 6.4 | Tab / Shift+Tab indent list items by 4 spaces; plain Tab inserts `\t` | `NoteEditing.Indent` | `note_editor_key` | fixed (same port; UI test) |
| 6.5 | Backspace at list/quote content start outdents or removes the marker | `NoteEditing.Backspace` | — | fixed (same port; UI test) |
| 6.6 | Ctrl+Enter toggles tasks and adds/removes `✅ yyyy-MM-dd`; non-task lines become tasks | `NoteEditing.ToggleTask` | `note_editor_key` | fixed (same port, local date; UI test) |
| 6.7 | `[] ` / `[ ] ` at paragraph start → `- [ ] ` | `NoteEditing.AutoTask` | `note_source_changed` | fixed (same port; UI test) |
| 6.8 | `@明日 ` → `📅 yyyy-MM-dd ` (and before Enter) | `NoteEditing.AutoDate/ExpandDate`, `NoteDates` | — | fixed (same port incl. `NoteDates`; UI test) |
| 6.9 | Paste URL over a one-line selection → `[sel](url)` | `NoteEditing.PasteUrl` | — | fixed (same port, Rune paste hook; UI test) |
| 6.10 | Undo / redo (Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y) | `NoteEditor.cs:531-549` | Rune `TextEdit` | fixed (Rune `TextEdit` undo groups; each helper edit is one undo step) |
| 6.11 | Formatting bar: heading menu (見出し 1-3 / 本文 with Ctrl+Alt keycaps), lit buttons = format is on | `.cs:991-1258` | `footer()`, `heading_menu()` | fixed (lit state from the ported `LineFormatting`) |
| 6.12 | Live Markdown rendering (hidden markers, drawn bullets/checkboxes, code blocks) | `Ui/NoteEditor.cs` | `markdown_spans()` | different: Rune styles headings, links and inline code and paints full-width code backgrounds and quote bars. List/task markers stay as editable text, and Ctrl+Enter toggles tasks. The current field uses one editable source run. Checkbox clicks and opening links from the body would require separate hit regions mapped back to source ranges. |

## 7. Settings and entry points

| # | Gap | C# ref | Rust ref | Status |
|---|---|---|---|---|
| 7.1 | Settings: enable, folder (pick / reset / open), hotkeys (open / create / search / tasks), task inbox validation, render Markdown, show formatting bar (dimmed when render is off) | `SettingsWindow.Notes.cs` | `settings_view/catalog.rs` | fixed |
| 7.2 | Launcher commands and hotkeys open / create / search notes and open Tasks | `NoteCommands.cs` | `main.rs`, `build_manual_catalog()` | fixed |
| 7.3 | 「タスクを追加」 takes 「内容」 and appends to the configured Markdown inbox with date expansion | `NoteCommands.cs`, `NoteTasks.Append` | `submit_arguments()`, `add_note_task()`, `append_task()` | fixed for the inbox operation. Confirmation uses the palette HUD, while WinUI closes the palette and uses a separate toast. |
| 7.4 | Disabled Notes hides launcher commands, makes settings options inert, and skips loading the note folder | `NotesSettings`, `UpdateNotesEnabledState` | `RealBackend::start_inner`, `replace_notes_root()`, `rows_section()` | fixed |

## 8. Other interaction differences

- The WinUI editor and search boxes rely on the platform text context menu. Rune supplies Cut, Copy, Paste and Select All through its native field menu. Note rows use their rename and recycle buttons.
- WinUI creates a background job for repository reads, saves and search. Rust works against the shared in-memory note list and writes through the backend on the UI thread, which can pause on slow storage. Autosave has the same 300 ms idle delay. A save failure keeps the Rust window open and the buffer available for retry. WinUI can hide and continue the save in the background.

## Verification

- `cargo fmt --all -- --check` and `cargo clippy --workspace --lib --bins --tests -- -D warnings` passed with the documented MinGW PATH.
- `rust-anything gate tmp/notes-edit-port/reference/rust/noteediting-rs` passed 13,815/13,815 exact C# comparisons. `rust-anything gate tmp/notes-port/reference/rust/notefilerules-rs` passed 422/422 exact comparisons.
- `cargo test --workspace` passed (all crates, 0 failed) and clippy/fmt stayed clean after the last change.
- Fresh-profile run with the debug exe, a private `FRIDAY_DATA_DIR` and a `settings.json` holding only the launcher hotkey (no `notes` section): Settings → Notes shows the page inert; flipping the toggle enabled Notes and persisted `notes.enabled = true`; recording the open and create hotkeys registered both live (`Notes … -> OK` in `friday-hotkeys.log`, no restart); the open hotkey showed the empty window (「ノートはありません」); a note typed there autosaved as `無題.md`; Ctrl+N created `無題 2.md`; Ctrl+P search for "alpha" listed the first note and Enter opened it; hiding wrote `notes-window.json`.
- Observation (Rust only; the WinUI focus target on an empty folder was not verified): `focus_note_editor` focuses 「新しいノート」 when no note is active, so the first Space typed on a freshly opened empty Notes window activates that button and the following characters land in the new note. C# `ShowEmpty` sets no focus and WinUI's default focus target was not checked. If it differs, this is a **different** row.
- Screenshots re-taken for `notes`, `notes-toolbar` and `notes-find` at 560×400 after the last UI change (the inner text input no longer sets `min_h(0)`; the scroll container `notes-body` still does). Live check with an 80-line note at 560×400 and the 440×180 minimum: the body scrolls and the `N 文字` footer with the formatting button stays on screen.
