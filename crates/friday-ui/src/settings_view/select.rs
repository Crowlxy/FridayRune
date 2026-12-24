//! Settings dropdown: the closed trigger ([`select`]) and the listbox that opens under it
//! ([`select_overlay`]). State, options and keys live in `state::select`.

use rune::{Align, El, KeyEvent, ScrollSpec, Side, Tx, col, el, row, text};

use super::controls::check_mark;
use crate::glass::{Glass, glass_surface};
use crate::glyphs;
use crate::state::{FridayUiState, SelectId, SelectOption};
use crate::tokens::{FridayTheme, dim, raised_fill, raised_stroke, typo};
use crate::widgets::glyph;

/// Closed dropdown: the value in effect and a chevron. `label` names the setting it edits.
pub fn select(s: &FridayUiState, key: &str, id: SelectId, label: &str, t: &FridayTheme) -> El {
    let value = s.select_label(&id);
    let open = s
        .settings_select
        .as_ref()
        .is_some_and(|open| open.trigger == key);
    let (trigger, name) = (key.to_owned(), label.to_owned());
    row()
        .key(key.to_owned())
        .role("combobox")
        .label(format!("{label}: {value}"))
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .max_w(260.0)
        .pl(10.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL_FIELD)
        .continuous_corners()
        .fill(raised_fill(t))
        .border(1.0, if open { t.outline } else { raised_stroke(t) })
        .hover(t.row_hover)
        .no_window_drag()
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
            s.toggle_select(id.clone(), &trigger, &name, tx);
        })
        .child(
            text(value)
                .shrink()
                .min_w(0.0)
                .truncate()
                .font(typo::row_subtitle())
                .color(t.text_primary),
        )
        .child(glyph(glyphs::CHEVRON_DOWN, 12.0, t.text_secondary))
}

const OPTION_HEIGHT: f32 = 30.0;
const LIST_MAX_HEIGHT: f32 = 320.0;

/// Wide enough for the longest entry on one line, within limits (longer ones truncate).
fn list_width(options: &[SelectOption]) -> f32 {
    let widest = options
        .iter()
        .map(|o| {
            o.label
                .chars()
                .map(|c| if c.is_ascii() { 7.5 } else { 13.0 })
                .sum::<f32>()
        })
        .fold(0.0, f32::max);
    (widest + 58.0).clamp(148.0, 340.0)
}

/// The open dropdown, for the window root: a press outside closes it, and the list flips or
/// shrinks to stay in the window. Empty while none is open.
pub fn select_overlay(s: &FridayUiState, t: &FridayTheme) -> Vec<El> {
    let Some(open) = &s.settings_select else {
        return Vec::new();
    };
    let mut list = col()
        .key("settings-select-list")
        .w_full()
        .shrink()
        .min_h(0.0)
        .max_h(LIST_MAX_HEIGHT)
        .padding(dim::POPOVER_INSET)
        .scroll(ScrollSpec::default());
    for (i, option) in open.options.iter().enumerate() {
        let mut line = row()
            .key(open.option_key(i))
            .role("option")
            .label(option.label.as_str())
            .checked(option.selected)
            .focusable(false)
            .w_full()
            .h(OPTION_HEIGHT)
            .pl(8.0)
            .pr(10.0)
            .gap(8.0)
            .center_y()
            .radius(dim::RADIUS_POPOVER_ROW)
            .continuous_corners()
            .hover(t.row_hover)
            .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                s.choose_select(i);
                s.apply_pending_focus(tx);
            });
        if i == open.active {
            line = line.fill(t.selection);
        }
        let mark = if option.selected {
            check_mark(13.0, t.text_primary)
        } else {
            el()
        };
        list = list.child(
            line.child(el().size(14.0, 14.0).center().child(mark))
                .child(
                    text(option.label.as_str())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .font(typo::row_subtitle())
                        .color(t.text_primary),
                ),
        );
    }
    let backdrop = el()
        .key("settings-select-backdrop")
        .w_full()
        .h_full()
        .anchored_backdrop(open.trigger.as_str())
        .no_window_drag()
        .on_background_press(|s: &mut FridayUiState| s.settings_select = None);
    let popover = glass_surface(
        col()
            .key("settings-select")
            .role("listbox")
            .label(open.label.as_str())
            .w(list_width(&open.options))
            .no_window_drag()
            .anchored_fit(open.trigger.as_str(), Side::Bottom, Align::End, 4.0)
            .key_layer(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| s.select_key(ev, tx)),
        "settings-select-glass",
        Glass::Menu,
        dim::RADIUS_POPOVER,
        t,
        0.0,
        col().w_full().shrink().min_h(0.0).child(list),
    );
    vec![backdrop, popover]
}
