//! Tile Launcher grid sizing, window placement, keyboard navigation, pointer-leave auto-hide,
//! and target naming — ported from C# Friday (`TileGridSizing.cs`, `TileWindow.Sizing.cs`,
//! `TileTarget.cs`, `TileNavigation.cs`, `PointerLeave.cs`) and gated against 1,718 recorded
//! C# cases via `rust-anything`.

use crate::models::TileSize;
use crate::placement::{ScreenPoint, ScreenRect};

/// Exact layout tokens from C# Friday `Ui/Theme.xaml` (§10 Tile Launcher).
pub const TILE_TITLEBAR_HEIGHT_DIP: f64 = 32.0;
pub const TILE_TAB_HEIGHT_DIP: f64 = 30.0;
pub const TILE_BOARD_GAP_DIP: f64 = 4.0;
pub const TILE_BOARD_PADDING_X_DIP: f64 = 8.0;
pub const TILE_BOARD_PADDING_BOTTOM_DIP: f64 = 8.0;
/// Total non-grid horizontal chrome in DIP: left + right board padding (`8 + 8 = 16`).
pub const TILE_CHROME_WIDTH_DIP: f64 = TILE_BOARD_PADDING_X_DIP * 2.0;
/// Total non-grid vertical chrome in DIP: titlebar (32) + tab strip (30) + gap (4) + bottom padding (8) = 74.
pub const TILE_CHROME_HEIGHT_DIP: f64 = TILE_TITLEBAR_HEIGHT_DIP
    + TILE_TAB_HEIGHT_DIP
    + TILE_BOARD_GAP_DIP
    + TILE_BOARD_PADDING_BOTTOM_DIP;

/// Minimum and maximum columns/rows shown by the Tile Launcher window (`Theme.xaml` / `TilePage`).
pub const TILE_MIN_COLUMNS: i32 = 4;
pub const TILE_MIN_ROWS: i32 = 2;
pub const TILE_MAX_COLUMNS: i32 = 20;
pub const TILE_MAX_ROWS: i32 = 20;

/// Grace duration in milliseconds before hiding after the pointer leaves the window (ADR-0171).
pub const POINTER_LEAVE_GRACE_MS: i64 = 150;

/// Tracks two isolated Ctrl press/release pairs, without retaining ordinary keys.
#[derive(Default)]
pub struct ControlDoubleTap {
    held: u8,
    modifiers: std::collections::HashSet<u16>,
    alone: bool,
    first_up: Option<i64>,
    down_at: i64,
}

impl ControlDoubleTap {
    pub fn interrupt(&mut self) {
        self.alone = false;
        self.first_up = None;
    }

    pub fn key(
        &mut self,
        key: u16,
        down: bool,
        now_ms: i64,
        physical: Option<&dyn Fn(u16) -> bool>,
    ) -> bool {
        const TAP_MS: i64 = 400;
        let bit = match key {
            0xA2 => 1,
            0xA3 => 2,
            _ => {
                if matches!(key, 0x10 | 0x12 | 0xA0 | 0xA1 | 0xA4 | 0xA5 | 0x5B | 0x5C) {
                    if down {
                        self.modifiers.insert(key);
                    } else {
                        self.modifiers.remove(&key);
                    }
                }
                self.interrupt();
                return false;
            }
        };
        if down {
            if let Some(physical) = physical {
                for (key, bit) in [(0xA2, 1), (0xA3, 2)] {
                    if self.held & bit != 0 && !physical(key) {
                        self.held &= !bit;
                    }
                }
                self.modifiers.retain(|&key| physical(key));
            }
            if self.held & bit == 0 {
                self.alone = self.held == 0 && self.modifiers.is_empty();
                self.held |= bit;
                self.down_at = now_ms;
            }
            return false;
        }
        if self.held & bit == 0 {
            return false;
        }
        self.held &= !bit;
        if !self.alone
            || self.held != 0
            || !(0..=TAP_MS).contains(&now_ms.saturating_sub(self.down_at))
        {
            self.first_up = None;
            return false;
        }
        self.alone = false;
        if self
            .first_up
            .take()
            .is_some_and(|first| (0..=TAP_MS).contains(&self.down_at.saturating_sub(first)))
        {
            true
        } else {
            self.first_up = Some(now_ms);
            false
        }
    }
}

const LAUNCHER_EXTENSIONS: &[&str] = &[".lnk", ".exe", ".url", ".appref-ms", ".bat", ".cmd"];

/// Exact port of `TileGridSizing.FitCount`: maximum whole cells that fit in `available` physical px.
#[must_use]
pub fn fit_count(
    available: i32,
    tile: f64,
    gap: f64,
    chrome: f64,
    scale: f64,
    maximum: i32,
) -> i32 {
    let max_clamped = maximum.max(1);
    let raw = ((f64::from(available) - chrome) / scale + gap) / (tile + gap);
    (raw.floor() as i32).clamp(1, max_clamped)
}

/// Exact port of `TileGridSizing.Extent`: physical outer size (px) for `count` whole cells.
#[must_use]
pub fn extent(count: i32, tile: f64, gap: f64, chrome: f64, scale: f64) -> i32 {
    let raw = (f64::from(count) * tile + f64::from(count.wrapping_sub(1)) * gap) * scale + chrome;
    raw.round_ties_even() as i32
}

/// Exact port of `TileGridSizing.Count`: nearest whole cell count for `proposed` physical px.
#[must_use]
pub fn count(
    proposed: i32,
    tile: f64,
    gap: f64,
    chrome: f64,
    scale: f64,
    minimum: i32,
    maximum: i32,
) -> i32 {
    let (lo, hi) = if minimum <= maximum {
        (minimum, maximum)
    } else {
        (maximum, minimum)
    };
    let raw = ((f64::from(proposed) - chrome) / scale + gap) / (tile + gap);
    (raw.round() as i32).clamp(lo, hi)
}

/// Exact port of `TileGridSizing.Snap`: snaps `proposed` physical px to a whole-cell outer size.
#[must_use]
pub fn snap(
    proposed: i32,
    tile: f64,
    gap: f64,
    chrome: f64,
    scale: f64,
    minimum: i32,
    maximum: i32,
) -> i32 {
    let c = count(proposed, tile, gap, chrome, scale, minimum, maximum);
    extent(c, tile, gap, chrome, scale)
}

/// Resolved physical placement and logical DIP dimensions for the Tile Launcher window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileWindowLayout {
    /// Physical left coordinate on the virtual desktop (px).
    pub left_px: i32,
    /// Physical top coordinate on the virtual desktop (px).
    pub top_px: i32,
    /// Physical outer width (px).
    pub width_px: i32,
    /// Physical outer height (px).
    pub height_px: i32,
    /// Logical width in DIPs (`width_px / scale`).
    pub width_dip: f32,
    /// Logical height in DIPs (`height_px / scale`).
    pub height_dip: f32,
    /// Visible column count (clamped to `[min(4, max_cols), max_cols]`).
    pub display_columns: usize,
    /// Visible row count (clamped to `[min(2, max_rows), max_rows]`).
    pub display_rows: usize,
    /// Maximum whole columns that fit inside the monitor work area.
    pub max_columns: usize,
    /// Maximum whole rows that fit inside the monitor work area.
    pub max_rows: usize,
}

/// Computes the exact Tile Launcher window size and screen origin for a tab on a monitor work area.
///
/// Mirrors C# `TileWindow.FitInitialGrid` (`TileWindow.Sizing.cs`) and `TileWindow.ShowBoard`
/// (`TileWindow.xaml.cs` lines 273–282):
/// - Sizes tightly to the active tab's grid (`columns × rows` at `tile_size`, minimum 4×2 when
///   screen space allows, maximum 20×20 clamped to the monitor work area).
/// - When `at_cursor` is true and `cursor` is provided, centers the window on `cursor` and clamps
///   strictly inside `work_area`. Otherwise centers the window in `work_area`.
#[must_use]
pub fn compute_tile_window_layout(
    columns: usize,
    rows: usize,
    tile_size: TileSize,
    work_area: ScreenRect,
    scale: f64,
    at_cursor: bool,
    cursor: Option<ScreenPoint>,
) -> TileWindowLayout {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (tile_w, tile_h) = tile_size.cell_dims();
    let tile_w = f64::from(tile_w);
    let tile_h = f64::from(tile_h);
    let chrome_w = TILE_CHROME_WIDTH_DIP * scale;
    let chrome_h = TILE_CHROME_HEIGHT_DIP * scale;

    let area_x = work_area.x.round() as i32;
    let area_y = work_area.y.round() as i32;
    let area_w = (work_area.width.round() as i32).max(1);
    let area_h = (work_area.height.round() as i32).max(1);

    let max_cols = fit_count(
        area_w,
        tile_w,
        TILE_BOARD_GAP_DIP,
        chrome_w,
        scale,
        TILE_MAX_COLUMNS,
    );
    let max_rows = fit_count(
        area_h,
        tile_h,
        TILE_BOARD_GAP_DIP,
        chrome_h,
        scale,
        TILE_MAX_ROWS,
    );

    let min_cols = TILE_MIN_COLUMNS.min(max_cols);
    let min_rows = TILE_MIN_ROWS.min(max_rows);

    let disp_cols = (columns.clamp(1, TILE_MAX_COLUMNS as usize) as i32).clamp(min_cols, max_cols);
    let disp_rows = (rows.clamp(1, TILE_MAX_ROWS as usize) as i32).clamp(min_rows, max_rows);

    let width_px = extent(disp_cols, tile_w, TILE_BOARD_GAP_DIP, chrome_w, scale)
        .min(area_w)
        .max(1);
    let height_px = extent(disp_rows, tile_h, TILE_BOARD_GAP_DIP, chrome_h, scale)
        .min(area_h)
        .max(1);

    let (left_px, top_px) = if at_cursor && let Some(pt) = cursor {
        let cx = pt.x.round() as i32;
        let cy = pt.y.round() as i32;
        let max_left = area_x.max(area_x + area_w - width_px);
        let max_top = area_y.max(area_y + area_h - height_px);
        (
            (cx - width_px / 2).clamp(area_x, max_left),
            (cy - height_px / 2).clamp(area_y, max_top),
        )
    } else {
        (
            area_x + (area_w - width_px) / 2,
            area_y + (area_h - height_px) / 2,
        )
    };

    TileWindowLayout {
        left_px,
        top_px,
        width_px,
        height_px,
        width_dip: (f64::from(width_px) / scale).round() as f32,
        height_dip: (f64::from(height_px) / scale).round() as f32,
        display_columns: disp_cols as usize,
        display_rows: disp_rows as usize,
        max_columns: max_cols as usize,
        max_rows: max_rows as usize,
    }
}

/// Computes the exact logical DIP window size `(width, height)` for a tab at 100% scale
/// (used by headless rendering and initial spec sizing when no monitor query is available).
#[must_use]
pub fn tile_window_dip_size(columns: usize, rows: usize, tile_size: TileSize) -> (f32, f32) {
    let cols = (columns.clamp(1, TILE_MAX_COLUMNS as usize) as i32).max(TILE_MIN_COLUMNS);
    let rows = (rows.clamp(1, TILE_MAX_ROWS as usize) as i32).max(TILE_MIN_ROWS);
    let (tile_w, tile_h) = tile_size.cell_dims();
    let w = extent(
        cols,
        f64::from(tile_w),
        TILE_BOARD_GAP_DIP,
        TILE_CHROME_WIDTH_DIP,
        1.0,
    );
    let h = extent(
        rows,
        f64::from(tile_h),
        TILE_BOARD_GAP_DIP,
        TILE_CHROME_HEIGHT_DIP,
        1.0,
    );
    (w as f32, h as f32)
}

/// Nearest whole-cell grid for an interactive resize on this monitor.
#[must_use]
pub fn tile_grid_for_extent(
    width: i32,
    height: i32,
    size: TileSize,
    bounds: TileWindowLayout,
    scale: f64,
) -> (usize, usize) {
    let (cell_w, cell_h) = size.cell_dims();
    let cols = bounds.max_columns as i32;
    let rows = bounds.max_rows as i32;
    (
        count(
            width,
            f64::from(cell_w),
            TILE_BOARD_GAP_DIP,
            TILE_CHROME_WIDTH_DIP * scale,
            scale,
            TILE_MIN_COLUMNS.min(cols),
            cols,
        ) as usize,
        count(
            height,
            f64::from(cell_h),
            TILE_BOARD_GAP_DIP,
            TILE_CHROME_HEIGHT_DIP * scale,
            scale,
            TILE_MIN_ROWS.min(rows),
            rows,
        ) as usize,
    )
}

/// Keeps tiles inside the new grid in place and moves overflow into the first free cells.
pub fn compact_tile_slots<T: Clone>(
    slots: &[Option<T>],
    old_columns: usize,
    columns: usize,
    rows: usize,
) -> (usize, usize, Vec<Option<T>>) {
    let old_columns = old_columns.max(1);
    let mut columns = columns.clamp(1, TILE_MAX_COLUMNS as usize);
    let mut rows = rows.clamp(1, TILE_MAX_ROWS as usize);
    let mut occupied = slots
        .iter()
        .enumerate()
        .filter_map(|(i, item)| item.as_ref().map(|item| (i, item)));
    let count = occupied.clone().count();
    if columns * rows < count {
        rows = count.div_ceil(columns).min(TILE_MAX_ROWS as usize);
        columns = columns.max(count.div_ceil(rows));
    }
    let mut next = vec![None; columns * rows];
    let mut outside = Vec::new();
    for (i, item) in &mut occupied {
        let (row, col) = (i / old_columns, i % old_columns);
        if row < rows && col < columns {
            next[row * columns + col] = Some(item.clone());
        } else {
            outside.push(item);
        }
    }
    for (cell, item) in next.iter_mut().filter(|cell| cell.is_none()).zip(outside) {
        *cell = Some(item.clone());
    }
    (columns, rows, next)
}

/// Inserts all items into free cells in reading order from the drop position, wrapping once.
pub fn add_tile_slots<T>(slots: &mut [Option<T>], start: usize, entries: Vec<T>) -> bool {
    if start >= slots.len() {
        return false;
    }
    let empty: Vec<_> = (start..slots.len())
        .chain(0..start)
        .filter(|&i| slots[i].is_none())
        .take(entries.len())
        .collect();
    if empty.len() != entries.len() {
        return false;
    }
    for (i, entry) in empty.into_iter().zip(entries) {
        slots[i] = Some(entry);
    }
    true
}

/// Arrow direction for grid navigation (exact port of C# `TileDirection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Exact port of `TileNavigation.Next`: moves one cell without wrapping across row/column edges.
#[must_use]
pub fn tile_nav_next(
    index: usize,
    direction: TileDirection,
    columns: usize,
    count: usize,
) -> Option<usize> {
    if columns == 0 || index >= count {
        return None;
    }
    let target = match direction {
        TileDirection::Left => (!index.is_multiple_of(columns)).then(|| index - 1)?,
        TileDirection::Right => (index % columns + 1 < columns).then(|| index + 1)?,
        TileDirection::Up => index.checked_sub(columns)?,
        TileDirection::Down => index.checked_add(columns)?,
    };
    (target < count).then_some(target)
}

/// Exact port of `PointerLeave` (ADR-0161 / ADR-0171): hides only after the cursor has entered
/// the window at least once and then stayed outside unblocked for `POINTER_LEAVE_GRACE_MS` (150ms).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerLeaveTracker {
    entered: bool,
    outside_since_ms: Option<i64>,
}

impl PointerLeaveTracker {
    /// Resets tracking whenever the window is shown.
    pub fn reset(&mut self) {
        self.entered = false;
        self.outside_since_ms = None;
    }

    /// Updates state at `now_ms`. Returns `true` when the window should hide.
    pub fn update(&mut self, now_ms: i64, inside: bool, blocked: bool) -> bool {
        if inside {
            self.entered = true;
            self.outside_since_ms = None;
            return false;
        }
        if !self.entered || blocked {
            self.outside_since_ms = None;
            return false;
        }
        let since = *self.outside_since_ms.get_or_insert(now_ms);
        now_ms.saturating_sub(since) >= POINTER_LEAVE_GRACE_MS
    }
}

/// Parses an absolute `http` or `https` URL and returns its lowercase host (matching .NET `Uri`).
fn parse_http_host(input: &str) -> Option<String> {
    let s = input.trim_matches(|c: char| c.is_whitespace() || c.is_control());
    let (scheme, rest) = s.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let after_slashes = rest.strip_prefix("//")?;
    let auth_end = after_slashes
        .find(['/', '?', '#', '\\'])
        .unwrap_or(after_slashes.len());
    let authority = &after_slashes[..auth_end];
    if authority.is_empty() {
        return None;
    }
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    if host_port.is_empty() {
        return None;
    }
    let host = if host_port.starts_with('[') {
        let close = host_port.find(']')?;
        let after = &host_port[close + 1..];
        if !after.is_empty() {
            let port_str = after.strip_prefix(':')?;
            if !port_str.is_empty() && port_str.parse::<u16>().is_err() {
                return None;
            }
        }
        &host_port[..=close]
    } else if let Some((h, port_str)) = host_port.rsplit_once(':') {
        if !port_str.is_empty() && port_str.parse::<u16>().is_err() {
            return None;
        }
        h
    } else {
        host_port
    };
    if host.is_empty()
        || host.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    '<' | '>' | '"' | '{' | '}' | '|' | '^' | '`' | '%' | '\\'
                )
        })
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Exact port of `TileTarget.IsWeb`.
#[must_use]
pub fn is_web_target(target: &str) -> bool {
    parse_http_host(target).is_some()
}

/// Exact port of `TileTarget.IsUnc`.
#[must_use]
pub fn is_unc_target(path: &str) -> bool {
    path.starts_with(r"\\")
}

/// `Path.IsPathFullyQualified` (Windows): `\\x`, `\\?x`-style rooted paths, or `X:\` / `X:/`.
fn is_path_fully_qualified(path: &str) -> bool {
    let sep = |c: char| matches!(c, '\\' | '/');
    let mut chars = path.chars();
    let (Some(c0), Some(c1)) = (chars.next(), chars.next()) else {
        return false;
    };
    if sep(c0) {
        return c1 == '?' || sep(c1);
    }
    c0.is_ascii_alphabetic() && c1 == ':' && chars.next().is_some_and(sep)
}

/// Exact port of `TileBoard.IsSupportedPath`: not blank, fully qualified, and not a `\\?\` / `\\.\`
/// device path (an ordinal prefix test, no trimming).
#[must_use]
pub fn is_supported_tile_path(path: &str) -> bool {
    !path.trim().is_empty()
        && is_path_fully_qualified(path)
        && !path.starts_with(r"\\?\")
        && !path.starts_with(r"\\.\")
}

/// Exact port of `TileBoard.IsSupportedTarget`: a supported path, or an `http` / `https` URL
/// without whitespace or control characters.
#[must_use]
pub fn is_supported_tile_target(target: &str) -> bool {
    is_supported_tile_path(target)
        || (!target.trim().is_empty()
            && target
                .chars()
                .all(|c| !c.is_whitespace() && !c.is_control())
            && is_web_target(target))
}

/// Width of each nav/add button (`ToolbarNavButton`, 28px) in the tile tab strip.
pub const TILE_TAB_NAV_WIDTH_DIP: f32 = 28.0;

/// Computes the visible tab slice `(start, end, overflowing)` for a tab strip of `available_width`
/// DIP given each tab's natural width (`widths`) and separator width (`sep_w`).
///
/// Mirrors C# `TileWindow.UpdateTabScroll` (ADR-0163):
/// - When all tabs plus the right `+` button fit inside `available_width`, returns `(0, n, false)`.
/// - Otherwise reserves both `<` (left) and `>`/`+` (right) button widths (`2 × 28px`) so the
///   strip never shifts sideways while paging, and shows as many consecutive tabs as fit starting
///   at `offset` (always at least 1 tab; pulls `start` backward if scrolled past the tail).
#[must_use]
pub fn tile_tab_visible_range(
    widths: &[f32],
    available_width: f32,
    offset: usize,
    sep_w: f32,
) -> (usize, usize, bool) {
    let n = widths.len();
    if n == 0 {
        return (0, 0, false);
    }
    let total_tabs: f32 = widths.iter().sum::<f32>() + sep_w * n.saturating_sub(1) as f32;
    if total_tabs + TILE_TAB_NAV_WIDTH_DIP <= available_width + 1.0 {
        return (0, n, false);
    }
    let budget = (available_width - TILE_TAB_NAV_WIDTH_DIP * 2.0).max(46.0);
    let mut start = offset.min(n - 1);
    let mut used = widths[start];
    let mut end = start + 1;
    while end < n && used + sep_w + widths[end] <= budget + 0.5 {
        used += sep_w + widths[end];
        end += 1;
    }
    while start > 0 && end == n && used + sep_w + widths[start - 1] <= budget + 0.5 {
        start -= 1;
        used += sep_w + widths[start];
    }
    (start, end, true)
}

/// Adjusts tab scroll `offset` so `active` lies inside the visible tab window computed by
/// [`tile_tab_visible_range`].
#[must_use]
pub fn tile_tab_ensure_visible(
    widths: &[f32],
    available_width: f32,
    offset: usize,
    active: usize,
    sep_w: f32,
) -> usize {
    let n = widths.len();
    if n == 0 {
        return 0;
    }
    let active = active.min(n - 1);
    let (start, end, overflowing) = tile_tab_visible_range(widths, available_width, offset, sep_w);
    if !overflowing {
        return 0;
    }
    if active < start {
        return active;
    }
    if active < end {
        return start;
    }
    let budget = (available_width - TILE_TAB_NAV_WIDTH_DIP * 2.0).max(46.0);
    let mut new_start = active;
    let mut used = widths[active];
    while new_start > 0 && used + sep_w + widths[new_start - 1] <= budget + 0.5 {
        new_start -= 1;
        used += sep_w + widths[new_start];
    }
    new_start
}

/// Exact port of `TileTarget.DefaultName` (strips `www.` from URLs, strips launcher extensions
/// `.lnk`/`.exe`/`.url`/`.appref-ms`/`.bat`/`.cmd` from non-folders, handles UNC share roots).
#[must_use]
pub fn default_tile_name(target: &str, folder: bool) -> String {
    let trimmed = target.trim();
    if let Some(host) = parse_http_host(trimmed) {
        if host
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
        {
            return host[4..].to_owned();
        }
        return host;
    }
    let without_tail = trimmed.trim_end_matches(['\\', '/']);
    let mut name = windows_file_name(without_tail);
    if name.is_empty() && without_tail.starts_with(r"\\") {
        let idx = without_tail.rfind(['\\', '/']).map_or(0, |i| i + 1);
        name = &without_tail[idx..];
    }
    if !folder {
        let ext = dotnet_extension(name);
        if LAUNCHER_EXTENSIONS
            .iter()
            .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        {
            name = &name[..name.len() - ext.len()];
        }
    }
    if name.trim().is_empty() {
        trimmed.to_owned()
    } else {
        name.to_owned()
    }
}

fn windows_file_name(path: &str) -> &str {
    if path.is_empty() {
        return "";
    }
    if let Some(rest) = path.strip_prefix(r"\\").or_else(|| path.strip_prefix("//"))
        && rest.matches(['\\', '/']).count() <= 1
    {
        return "";
    }
    let bytes = path.as_bytes();
    let start_after_sep = path.rfind(['\\', '/']).map_or(0, |i| i + 1);
    if start_after_sep == 0 && bytes.len() >= 2 && bytes[1] == b':' {
        return &path[2..];
    }
    &path[start_after_sep..]
}

fn dotnet_extension(name: &str) -> &str {
    let Some(dot) = name.rfind('.') else {
        return "";
    };
    if dot + 1 >= name.len() {
        return "";
    }
    &name[dot..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_5x3_standard_grid_window_matches_old_friday() {
        let area = ScreenRect::new(0.0, 0.0, 1920.0, 1040.0);
        let layout = compute_tile_window_layout(5, 3, TileSize::Standard, area, 1.0, false, None);
        // 5 * 80 + 4 * 4 + 16 = 432 px; 3 * 72 + 2 * 4 + 74 = 298 px
        assert_eq!((layout.width_px, layout.height_px), (432, 298));
        assert_eq!((layout.width_dip, layout.height_dip), (432.0, 298.0));
        assert_eq!(layout.left_px, (1920 - 432) / 2);
        assert_eq!(layout.top_px, (1040 - 298) / 2);
    }

    #[test]
    fn high_dpi_and_cursor_clamping_keep_window_inside_work_area() {
        let area = ScreenRect::new(1920.0, 0.0, 1920.0, 1032.0);
        let layout = compute_tile_window_layout(
            5,
            3,
            TileSize::Standard,
            area,
            1.25,
            true,
            Some(ScreenPoint::new(3830.0, 1020.0)),
        );
        // 432 * 1.25 = 540 px; 298 * 1.25 = 372.5 -> round_ties_even = 372 px
        assert_eq!((layout.width_px, layout.height_px), (540, 372));
        assert_eq!(layout.left_px, 1920 + 1920 - 540);
        assert_eq!(layout.top_px, 1032 - 372);
    }

    #[test]
    fn tiny_grid_keeps_minimum_4x2_and_large_grid_clamps_to_work_area() {
        let area = ScreenRect::new(0.0, 0.0, 1024.0, 720.0);
        let tiny = compute_tile_window_layout(2, 1, TileSize::Small, area, 1.0, false, None);
        assert_eq!((tiny.display_columns, tiny.display_rows), (4, 2));
        assert_eq!((tiny.width_px, tiny.height_px), (284, 198));

        let huge = compute_tile_window_layout(20, 20, TileSize::Large, area, 1.0, false, None);
        assert!(huge.width_px <= 1024);
        assert!(huge.height_px <= 720);
        assert_eq!(huge.display_columns, huge.max_columns);
        assert_eq!(huge.display_rows, huge.max_rows);
    }

    #[test]
    fn navigation_stops_at_grid_edges() {
        // 5 columns × 3 rows = 15 cells
        assert_eq!(tile_nav_next(0, TileDirection::Left, 5, 15), None);
        assert_eq!(tile_nav_next(0, TileDirection::Up, 5, 15), None);
        assert_eq!(tile_nav_next(4, TileDirection::Right, 5, 15), None);
        assert_eq!(tile_nav_next(5, TileDirection::Left, 5, 15), None);
        assert_eq!(tile_nav_next(10, TileDirection::Down, 5, 15), None);
        assert_eq!(tile_nav_next(0, TileDirection::Right, 5, 15), Some(1));
        assert_eq!(tile_nav_next(0, TileDirection::Down, 5, 15), Some(5));
        assert_eq!(tile_nav_next(6, TileDirection::Up, 5, 15), Some(1));
        assert_eq!(tile_nav_next(6, TileDirection::Left, 5, 15), Some(5));
    }

    #[test]
    fn pointer_leave_requires_entry_then_grace_and_respects_blocked() {
        let mut p = PointerLeaveTracker::default();
        // Outside before ever entering -> never hides
        assert!(!p.update(0, false, false));
        assert!(!p.update(500, false, false));
        // Enters window
        assert!(!p.update(600, true, false));
        // Leaves window: grace starts at 700
        assert!(!p.update(700, false, false));
        assert!(!p.update(849, false, false));
        // Blocked resets grace timer
        assert!(!p.update(850, false, true));
        assert!(!p.update(900, false, false));
        assert!(!p.update(1049, false, false));
        assert!(p.update(1050, false, false));
        // Reset clears entry
        p.reset();
        assert!(!p.update(2000, false, false));
    }

    #[test]
    fn target_naming_matches_csharp_rules() {
        assert!(is_web_target("https://www.example.com/a"));
        assert!(!is_web_target(r"C:\Windows\notepad.exe"));
        assert!(is_unc_target(r"\\server\share"));
        assert_eq!(
            default_tile_name("https://www.github.com/org", false),
            "github.com"
        );
        assert_eq!(default_tile_name(r"C:\Users\me\App.lnk", false), "App");
        assert_eq!(
            default_tile_name(r"C:\Docs\sheet.xlsx", false),
            "sheet.xlsx"
        );
        assert_eq!(default_tile_name(r"\\server\share\", true), "share");
    }
}
