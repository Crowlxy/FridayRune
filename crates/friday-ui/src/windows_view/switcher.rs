//! Window switcher session and its adaptive thumbnail board.

use std::time::{Duration, Instant};

use friday_core::models::{ItemId, ItemKind, SwitcherWindowItem};
use friday_core::window_layout::{
    WorkArea, window_switch_index_of_number, window_switch_number_key, window_switch_step,
};
use friday_core::window_switch::{
    FOOTER_HEIGHT, FlowLayout, HEADER_HEIGHT, PAD_X, PAD_Y, TITLE_HEIGHT, flow,
};
use rune::{Cx, El, Shortcut, SurfaceFit, TextStyle, Tx, col, el, row, text, text_input};

use super::surface_window_airy;
use crate::glass::{Glass, glass_layer, glass_surface};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::palette::rows::os_icon;
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};
use crate::widgets::glyph;

const RING_OFFSET: f32 = 9.0;
pub const WINDOW_THUMB_TRACE: &str = "window-thumbnail";

fn exe_paths_equal(a: &str, b: &str) -> bool {
    fn uppercase_char(c: char) -> char {
        let mut uppercase = c.to_uppercase();
        let first = uppercase.next().unwrap_or(c);
        if uppercase.next().is_none() && c.is_ascii() == first.is_ascii() {
            first
        } else {
            c
        }
    }

    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .map(uppercase_char)
        .eq(b.chars().map(uppercase_char))
}

#[cfg(test)]
#[test]
fn exe_path_comparison_ignores_case_without_expanding_characters() {
    assert!(exe_paths_equal(
        r"C:\Apps\EDITOR.exe",
        r"c:\apps\editor.EXE"
    ));
    assert!(exe_paths_equal(r"C:\Straße.exe", r"c:\straße.EXE"));
    assert!(exe_paths_equal(r"C:\Ångström.exe", r"c:\ångström.EXE"));
    assert!(!exe_paths_equal(r"C:\Straße.exe", r"c:\STRASSE.exe"));
    assert!(!exe_paths_equal(r"C:\ı.exe", r"c:\I.exe"));
    assert!(!exe_paths_equal(r"C:\ſ.exe", r"c:\S.exe"));
}

#[derive(Default)]
pub struct SwitcherSession {
    pub query: rune::TextEdit,
    pub searching: bool,
    pub holding: bool,
    pub shortcut: Option<Shortcut>,
    pub monitor: isize,
    pub work_area: Option<WorkArea>,
    pub last_window_size: Option<(f32, f32)>,
    pub native_previews: Option<Vec<isize>>,
    last_query: String,
    monitor_only: bool,
    app: Option<String>,
    reload_at: Option<Instant>,
    /// Where the pointer last was over a card; `None` until it reports once.
    pointer: Option<(f32, f32)>,
}

impl FridayUiState {
    pub fn switcher_matches(&self) -> Vec<&SwitcherWindowItem> {
        self.switcher_matches_query(&self.switcher.query.text)
    }

    fn switcher_matches_query(&self, query: &str) -> Vec<&SwitcherWindowItem> {
        let session = &self.switcher;
        let query: Vec<_> = query.trim().encode_utf16().collect();
        self.backend
            .switcher_windows()
            .iter()
            .filter(|w| {
                !w.title.trim().is_empty()
                    && (!session.monitor_only || w.monitor == session.monitor)
                    && session.app.as_ref().is_none_or(|app| {
                        w.exe_path
                            .as_ref()
                            .is_some_and(|path| exe_paths_equal(path, app))
                    })
                    && (query.is_empty()
                        || [&w.title, &w.app_name].iter().any(|value| {
                            let title: Vec<_> = value.encode_utf16().collect();
                            !friday_search::text::find_all(&title, &query, 1).is_empty()
                        }))
            })
            .take(200)
            .collect()
    }

    pub fn switcher_land(&mut self, same_app: bool, foreground: isize) {
        if same_app {
            let id = format!("hwnd:{foreground}");
            let all = self.backend.switcher_windows();
            self.switcher.app = all
                .iter()
                .find(|w| w.id == id)
                .or_else(|| all.first())
                .and_then(|w| w.exe_path.clone());
        }
        let wins = self.switcher_matches();
        self.switcher_selected = usize::from(wins.len() > 1 && !wins[0].minimized);
    }

    pub fn switcher_move(&mut self, delta: isize) {
        self.switcher_selected =
            window_switch_step(self.switcher_selected, delta, self.switcher_matches().len());
    }

    pub fn switcher_set_query(&mut self, query: String) {
        self.switcher.last_query.clone_from(&query);
        self.switcher.query = rune::TextEdit::new(query);
        self.switcher_selected = 0;
    }

    /// Only a pointer that really moves picks a card. The window opens (and resizes while
    /// filtering) under a resting mouse, which reports a position without anyone touching it.
    fn switcher_pointer(&mut self, idx: usize, at: (f32, f32)) -> bool {
        let moved = self.switcher.pointer.replace(at).is_some_and(|p| p != at);
        let picks = moved && self.switcher_selected != idx;
        if picks {
            self.switcher_selected = idx;
        }
        picks
    }

    fn switcher_input_changed(&mut self) {
        self.switcher.pointer = None;
        let query = &self.switcher.query.text;
        if self.switcher.last_query.is_empty()
            && query.len() == 1
            && let Some(index) = window_switch_index_of_number(
                query.as_bytes()[0] as char,
                self.switcher_matches_query("").len(),
            )
        {
            self.switcher.query.clear();
            self.switcher_selected = index;
            if !self.switcher.holding {
                self.activate_switcher_window(index);
            }
            return;
        }
        if self.switcher.holding && query.len() > self.switcher.last_query.len() {
            self.switcher.query = rune::TextEdit::new(self.switcher.last_query.clone());
            return;
        }
        self.switcher.last_query.clone_from(query);
        self.switcher_selected = 0;
    }

    pub fn switcher_release(&mut self) {
        self.switcher.holding = false;
        if self.switcher.query.text.is_empty() {
            self.activate_switcher_window(self.switcher_selected);
        }
    }

    pub fn switcher_toggle_filter(&mut self, monitor: bool) {
        self.switcher.pointer = None;
        let wins = self.switcher_matches();
        let id = wins.get(self.switcher_selected).map(|w| w.id.clone());
        if monitor {
            self.switcher.monitor_only = !self.switcher.monitor_only;
        } else {
            self.switcher.app = if self.switcher.app.is_some() {
                None
            } else {
                wins.get(self.switcher_selected)
                    .and_then(|w| w.exe_path.clone())
            };
        }
        self.switcher_selected = id
            .and_then(|id| self.switcher_matches().iter().position(|w| w.id == id))
            .unwrap_or(0);
    }

    pub fn switcher_close_selected(&mut self) {
        let Some(id) = self
            .switcher_matches()
            .get(self.switcher_selected)
            .map(|w| ItemId(w.id.clone()))
        else {
            return;
        };
        self.backend.execute("close-window", &id, true);
        self.switcher.reload_at = Some(Instant::now() + Duration::from_millis(300));
    }

    pub fn switcher_reload_delay(&mut self, now: Instant) -> Option<Duration> {
        let deadline = self.switcher.reload_at?;
        if deadline > now {
            return Some(deadline - now);
        }
        self.switcher.reload_at = None;
        self.backend.refresh_switcher_windows();
        self.switcher_selected = self
            .switcher_selected
            .min(self.switcher_matches().len().saturating_sub(1));
        Some(Duration::ZERO)
    }

    fn switcher_header_height(&self) -> f64 {
        let s = &self.switcher;
        if !s.query.text.is_empty() || s.searching || s.monitor_only || s.app.is_some() {
            HEADER_HEIGHT
        } else {
            0.0
        }
    }

    fn switcher_hold_hint(&self) -> bool {
        self.switcher.holding && self.switcher.query.text.is_empty()
    }

    fn switcher_work_size(&self) -> (f64, f64) {
        self.switcher.work_area.map_or((1280.0, 720.0), |area| {
            let scale = f64::from(area.dpi) / 96.0;
            (
                f64::from(area.bounds.width()) / scale,
                f64::from(area.bounds.height()) / scale,
            )
        })
    }

    pub fn switcher_layout(&self, wins: &[&SwitcherWindowItem]) -> FlowLayout {
        let (w, h) = self.switcher_work_size();
        let aspects: Vec<_> = wins.iter().map(|window| window.aspect()).collect();
        flow(
            &aspects,
            (w * 0.84).round_ties_even() - 2.0 * PAD_X,
            h * 0.85 - HEADER_HEIGHT - FOOTER_HEIGHT - 2.0 * PAD_Y,
        )
    }

    pub fn switcher_size(&self) -> (f32, f32) {
        let width = (self.switcher_work_size().0 * 0.84).round_ties_even();
        let wins = self.switcher_matches();
        let header = self.switcher_header_height();
        let height = if wins.is_empty() {
            header + 110.0
        } else {
            let layout = self.switcher_layout(&wins);
            let footer = if layout.page_count > 1 || self.switcher_hold_hint() {
                FOOTER_HEIGHT
            } else {
                0.0
            };
            header + footer + (layout.content_height + 2.0 * PAD_Y).max(344.0)
        };
        (width as f32, height as f32)
    }

    pub fn switcher_position(&self, size: (f32, f32)) -> Option<(i32, i32)> {
        let area = self.switcher.work_area?;
        let scale = f64::from(area.dpi) / 96.0;
        let w = (f64::from(size.0) * scale).round_ties_even() as i32;
        let h = (f64::from(size.1) * scale).round_ties_even() as i32;
        Some((
            area.bounds.left + (area.bounds.width() - w) / 2,
            area.bounds.top + (area.bounds.height() - h) / 2,
        ))
    }

    pub fn switcher_thumbnail_slots(&self) -> Vec<(isize, [f64; 4])> {
        let windows = self.switcher_matches();
        let layout = self.switcher_layout(&windows);
        let page = layout
            .slots
            .get(self.switcher_selected)
            .map_or(0, |slot| slot.page);
        let scale = self
            .switcher
            .work_area
            .map_or(1.0, |area| f64::from(area.dpi) / 96.0);
        let top = ((344.0 - layout.content_height) / 2.0).max(PAD_Y)
            + self.switcher_header_height()
            + TITLE_HEIGHT;
        windows
            .iter()
            .zip(&layout.slots)
            .filter_map(|(window, slot)| {
                if slot.page != page {
                    return None;
                }
                let hwnd = window.id.strip_prefix("hwnd:")?.parse::<isize>().ok()?;
                Some((
                    hwnd,
                    [
                        (PAD_X + slot.x) * scale,
                        (top + slot.y) * scale,
                        slot.width * scale,
                        layout.thumb_height * scale,
                    ],
                ))
            })
            .collect()
    }
}

pub fn switcher_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let wins = s.switcher_matches();
    let selected = s.switcher_selected.min(wins.len().saturating_sub(1));
    let layout = s.switcher_layout(&wins);
    let page = layout.slots.get(selected).map_or(0, |slot| slot.page);
    let header_height = s.switcher_header_height() as f32;
    let hidden = header_height == 0.0;
    let mut field = row()
        .key("switcher-query-field")
        .grow(1.0)
        .min_w(0.0)
        .h(if hidden { 0.0 } else { dim::TILE_FIELD_HEIGHT })
        .px(dim::TILE_FIELD_INSET)
        .gap(6.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL)
        .continuous_corners()
        .opacity(if hidden { 0.0 } else { 1.0 });
    if !hidden {
        field = field
            .child(glass_layer(
                "switcher-query-glass",
                Glass::Regular,
                dim::RADIUS_CONTROL,
                t,
                0.03,
            ))
            .child(glyph(glyphs::SEARCH, 13.0, t.text_tertiary));
    }
    let field = field.child(
        text_input(&s.switcher.query, TextStyle::new(13.0, 400.0).lh(18.0))
            .key("switcher-query")
            .label("ウィンドウを絞り込む")
            .placeholder("入力して絞り込み（題名・アプリ名）", t.text_tertiary)
            .grow(1.0)
            .min_w(0.0)
            .h(if hidden { 0.0 } else { 18.0 })
            .color(t.text_primary)
            .autofocus()
            .single_line()
            .on_edit(|s: &mut FridayUiState| &mut s.switcher.query)
            .on_input_key(|s: &mut FridayUiState, ev, tx| s.handle_key(ev, tx))
            .on_input_change(|s: &mut FridayUiState, tx| {
                s.switcher_input_changed();
                tx.wake_after(Duration::ZERO);
            }),
    );
    let mut header = row()
        .key("switcher-header")
        .w_full()
        .h(header_height)
        .px(PAD_X as f32)
        .gap(8.0)
        .center_y()
        .child(field);
    if s.switcher.monitor_only {
        header = header.child(chip("このモニターだけ ✕", true, t));
    }
    if s.switcher.app.is_some() {
        header = header.child(chip("このアプリだけ ✕", false, t));
    }

    let mut grid = el()
        .key("switcher-grid")
        .role("listbox")
        .label("ウィンドウ")
        .w_full()
        .grow(1.0)
        .min_h(0.0);
    if wins.is_empty() {
        let message = if s.backend.switcher_windows().is_empty() {
            "開いているウィンドウはありません"
        } else {
            "一致するウィンドウはありません"
        };
        grid = grid.child(
            text(message)
                .key("switcher-empty")
                .pin(Some(PAD_X as f32), Some(48.0), None, None)
                // A plain C# TextBlock: 14 px, regular weight.
                .font(TextStyle::new(14.0, 400.0).lh(20.0))
                .color(t.text_secondary),
        );
    }
    let y = ((344.0 - layout.content_height) / 2.0).max(PAD_Y) as f32;
    for (idx, (slot, window)) in layout.slots.iter().zip(wins.iter()).enumerate() {
        if slot.page != page {
            continue;
        }
        grid = grid.child(
            card(
                s,
                idx,
                window,
                idx == selected,
                layout.thumb_height as f32,
                t,
            )
            .w(slot.width as f32)
            .pin(
                Some(PAD_X as f32 + slot.x as f32),
                Some(y + slot.y as f32),
                None,
                None,
            ),
        );
    }
    if let Some(slot) = layout.slots.get(selected) {
        grid = grid.child(
            el().key("switcher-selection-ring")
                .size(
                    slot.width as f32 + 2.0 * RING_OFFSET,
                    (TITLE_HEIGHT + layout.thumb_height) as f32 + 2.0 * RING_OFFSET,
                )
                .pin(
                    Some(PAD_X as f32 + slot.x as f32 - RING_OFFSET),
                    Some(y + slot.y as f32 - RING_OFFSET),
                    None,
                    None,
                )
                // Concentric with the 8 px card it frames: inner radius + gap = outer radius.
                .radius(dim::RADIUS_CONTROL + RING_OFFSET)
                .continuous_corners()
                .border(1.5, t.neutral_accent),
        );
    }

    let mut content = col()
        .key("switcher-content")
        .w_full()
        .h_full()
        .child(header)
        .child(grid);
    if !wins.is_empty() && (layout.page_count > 1 || s.switcher_hold_hint()) {
        let mut hint = if layout.page_count > 1 {
            format!("{} / {}", selected + 1, wins.len())
        } else {
            String::new()
        };
        if s.switcher_hold_hint() {
            if !hint.is_empty() {
                hint.push('　');
            }
            hint.push_str("離すと切り替え　文字か Space で絞り込み");
        }
        content = content.child(
            el().key("switcher-footer")
                .w_full()
                .h(FOOTER_HEIGHT as f32)
                .center()
                .child(glass_surface(
                    el().key("switcher-footer-pill"),
                    "switcher-footer-glass",
                    Glass::Regular,
                    12.0,
                    t,
                    0.0,
                    row().px(12.0).py(4.0).center_y().child(
                        text(hint)
                            .key("switcher-page")
                            .font(typo::row_subtitle())
                            .color(t.text_primary),
                    ),
                )),
        );
    }
    surface_window_airy("switcher-root", "ウィンドウ切り替え", s, t, content)
}

fn chip(label: &str, monitor: bool, t: &FridayTheme) -> El {
    let key = if monitor {
        "switcher-chip-monitor"
    } else {
        "switcher-chip-app"
    };
    glass_surface(
        el().key(key)
            .role("button")
            .label(label)
            .h(dim::TILE_FIELD_HEIGHT)
            .on_press(move |s: &mut FridayUiState| s.switcher_toggle_filter(monitor)),
        format!("{key}-glass"),
        Glass::Regular,
        dim::RADIUS_CONTROL,
        t,
        0.04,
        row()
            .h_full()
            .px(10.0)
            .center()
            .hover(t.row_hover)
            .child(text(label).font(typo::row_subtitle()).color(t.text_primary)),
    )
}

fn card(
    s: &FridayUiState,
    idx: usize,
    window: &SwitcherWindowItem,
    selected: bool,
    thumb_height: f32,
    t: &FridayTheme,
) -> El {
    let pixels = window
        .exe_path
        .as_deref()
        .and_then(|path| s.resolve_icon_pixels(ItemKind::Application, path, 32.0));
    let app_icon = |size: f32| match &pixels {
        Some(pixels) => os_icon(pixels, size),
        None => el()
            .size(size, size)
            .radius(size / 4.0)
            .fill(tile_tone_color(window.tone))
            .center()
            .child(glyph(glyphs::APPLICATION, size * 0.75, fixed::TILE_GLYPH)),
    };
    let mut band = row()
        .w_full()
        .h(TITLE_HEIGHT as f32)
        .pl(12.0)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .child(app_icon(16.0))
        .child(
            text(window.title.as_str())
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::row_title())
                .color(if window.minimized {
                    t.text_secondary
                } else {
                    t.text_primary
                }),
        );
    if s.switcher.query.text.is_empty()
        && let Some(badge) = window_switch_number_key(idx)
    {
        band = band.child(keycap(&badge.to_string(), KeycapKind::Standard, t));
    }

    let mut thumb = el()
        .key(format!("switch-thumb-{idx}"))
        .w_full()
        .h(thumb_height)
        .center();
    let native_preview = window
        .id
        .strip_prefix("hwnd:")
        .and_then(|id| id.parse::<isize>().ok())
        .is_some_and(|hwnd| {
            s.switcher
                .native_previews
                .as_ref()
                .is_some_and(|active| active.contains(&hwnd))
        });
    if native_preview {
        // DWM paints into the reserved rectangle in the native window.
    } else if s.switcher.native_previews.is_none()
        && let Some((pixels, _, _)) = s.window_thumbnail_pixels(&window.id)
    {
        thumb = thumb.child(
            el().trace_name(WINDOW_THUMB_TRACE)
                .w_full()
                .h_full()
                .pixels_fit(&pixels, SurfaceFit::Fit),
        );
    } else {
        thumb = thumb.child(app_icon(32.0));
    }

    // Content-layer cards stay on calm translucent surfaces (never Liquid Glass —
    // `liquid-glass.md › Where the material belongs` & DEC-0035). Selection is communicated by
    // the concentric 17 px ring and a subtle surface lift without remounting the card subtree.
    el().key(format!("switch-card-{idx}"))
        .role("option")
        .label(window.title.as_str())
        .help(if window.minimized {
            format!("{}\n{}・最小化", window.title, window.app_name)
        } else {
            format!("{}\n{}", window.title, window.app_name)
        })
        .checked(selected)
        .w_full()
        .radius(dim::RADIUS_CONTROL)
        .continuous_corners()
        .clip_rounded(dim::RADIUS_CONTROL)
        .fill(if selected { t.selection } else { t.card_fill })
        .border(1.0, t.card_stroke)
        .on_pointer_move_local(move |s: &mut FridayUiState, p, tx| {
            if !s.switcher_pointer(idx, (p.window_x, p.window_y)) {
                tx.live_only();
            }
        })
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
            s.activate_switcher_window(idx);
            tx.wake_after(Duration::ZERO);
        })
        .child(col().w_full().child(band).child(thumb))
}
