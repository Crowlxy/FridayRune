//! Palette screen placement, snap-to-center/home, and per-display position persistence model
//! (ported 1:1 from Friday's `PalettePlacement.cs` / ADR-0012 & ADR-0145).
//!
//! Pure coordinate math with zero I/O. Coordinates are physical screen pixels (Y downward) unless
//! noted otherwise; `PalettePosition` stores DIP offsets relative to each monitor's work area so
//! positions survive DPI changes and multi-monitor layout shifts cleanly.

use serde::{Deserialize, Serialize};

/// A point in screen coordinates (Y downward).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPoint {
    pub x: f64,
    pub y: f64,
}

impl ScreenPoint {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// A rectangle in screen coordinates (Y downward).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ScreenRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }
}

/// Vertical snap positions that exist along the horizontal center line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteHeightSnap {
    /// Default home position (18% down from top of work area). Dropping here clears the saved
    /// position override so the palette returns to default placement.
    Home,
    /// Vertically centered in the monitor's work area.
    Center,
}

/// Result of drag snapping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteSnap {
    pub anchor: ScreenPoint,
    pub centered_x: bool,
    pub height: Option<PaletteHeightSnap>,
}

/// Saved per-display palette position (`%LOCALAPPDATA%\Friday\palette-positions.json`).
/// Offsets are DIPs relative to the display's work area top-left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PalettePosition {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub centered: bool,
}

/// Default top margin fraction for the Palette home position (18% from top, matching
/// Tinycast / Raycast / Friday ADR-0012).
pub const PALETTE_TOP_MARGIN_FRACTION: f64 = 0.18;

/// Drag slop (DIP) before a press becomes a drag.
pub const DRAG_SLOP_DIP: f64 = 3.0;

/// Snap attraction distance (DIP). Breaking out of center snap requires 2× this distance.
pub const SNAP_DISTANCE_DIP: f64 = 8.0;

/// Minimum visible header width & height (DIP) inside the work area required to restore a stored
/// position; otherwise we safely fall back to Home so the window can never get stranded off-screen.
pub const MINIMUM_VISIBLE_DIP: f64 = 44.0;

/// Maximum pointer speed (DIP/s) that allows entering a new snap line.
pub const MAX_SNAP_ENTRY_SPEED_DIP_S: f64 = 600.0;

/// Computes the default Palette home anchor: horizontally centered, `top_margin_fraction` down
/// from the work area top (default 0.18). If `expanded_height > 0`, lifts the top edge if needed
/// so the expanded panel never clips past the bottom of the work area (never above `work_area.y`).
pub fn palette_home(
    work_area: ScreenRect,
    width: f64,
    top_margin_fraction: f64,
    expanded_height: f64,
) -> ScreenPoint {
    let mut top = work_area.y + (work_area.height * top_margin_fraction).floor();
    if expanded_height > 0.0 {
        top = top
            .min(work_area.bottom() - expanded_height)
            .max(work_area.y);
    }
    let left = work_area.x + ((work_area.width - width) / 2.0).floor();
    ScreenPoint::new(left, top)
}

/// Vertically centered Y anchor inside `work_area`.
pub fn center_y(work_area: ScreenRect, height: f64) -> f64 {
    work_area.y + ((work_area.height - height) / 2.0).floor()
}

/// Relative offset from `work_area` top-left.
pub fn offset_in_work_area(anchor: ScreenPoint, work_area: ScreenRect) -> ScreenPoint {
    ScreenPoint::new(anchor.x - work_area.x, anchor.y - work_area.y)
}

/// Absolute anchor from relative offset inside `work_area`.
pub fn anchor_in_work_area(offset: ScreenPoint, work_area: ScreenRect) -> ScreenPoint {
    ScreenPoint::new(work_area.x + offset.x, work_area.y + offset.y)
}

/// Returns `true` if at least `minimum_visible` × `minimum_visible` of the graspable header region
/// lies inside `work_area`.
pub fn is_restorable(
    stored: ScreenPoint,
    graspable_width: f64,
    graspable_height: f64,
    work_area: ScreenRect,
    minimum_visible: f64,
) -> bool {
    let visible_w = (stored.x + graspable_width).min(work_area.right()) - stored.x.max(work_area.x);
    let visible_h =
        (stored.y + graspable_height).min(work_area.bottom()) - stored.y.max(work_area.y);
    visible_w >= minimum_visible && visible_h >= minimum_visible
}

/// Evaluates magnetic center/home snap during palette drag (matching `PalettePlacement.Snap`).
pub fn snap_palette(
    anchor: ScreenPoint,
    home: ScreenPoint,
    work_area: ScreenRect,
    panel_height: f64,
    distance: f64,
    previous: Option<PaletteSnap>,
    speed_dip_s: f64,
) -> PaletteSnap {
    let was_centered = previous.is_some_and(|p| p.centered_x);
    let allows_entry = speed_dip_s <= MAX_SNAP_ENTRY_SPEED_DIP_S;
    let threshold = distance * if was_centered { 2.0 } else { 1.0 };
    if (anchor.x - home.x).abs() > threshold || !(was_centered || allows_entry) {
        return PaletteSnap {
            anchor,
            centered_x: false,
            height: None,
        };
    }
    let cy = center_y(work_area, panel_height);
    let d_home = (anchor.y - home.y).abs();
    let d_center = (anchor.y - cy).abs();
    let candidate = if d_home <= distance && d_home <= d_center {
        Some(PaletteHeightSnap::Home)
    } else if d_center <= distance {
        Some(PaletteHeightSnap::Center)
    } else {
        None
    };
    let prev_height = previous.and_then(|p| p.height);
    let height = if allows_entry || candidate == prev_height {
        candidate
    } else {
        None
    };
    let y = match height {
        Some(PaletteHeightSnap::Home) => home.y,
        Some(PaletteHeightSnap::Center) => cy,
        None => anchor.y,
    };
    PaletteSnap {
        anchor: ScreenPoint::new(home.x, y),
        centered_x: true,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_places_palette_centered_horizontally_and_18_percent_from_top() {
        let area = ScreenRect::new(0.0, 0.0, 1920.0, 1040.0);
        let p = palette_home(area, 750.0, PALETTE_TOP_MARGIN_FRACTION, 475.0);
        assert_eq!(p.x, 585.0);
        assert_eq!(p.y, (1040.0 * 0.18_f64).floor());
    }

    #[test]
    fn home_lifts_palette_when_expanded_height_would_clip_short_screen() {
        let area = ScreenRect::new(0.0, 0.0, 1280.0, 520.0);
        let p = palette_home(area, 750.0, PALETTE_TOP_MARGIN_FRACTION, 475.0);
        assert_eq!(p.x, 265.0);
        assert_eq!(p.y, 45.0);
    }

    #[test]
    fn is_restorable_rejects_offscreen_headers() {
        let area = ScreenRect::new(0.0, 0.0, 1920.0, 1040.0);
        assert!(is_restorable(
            ScreenPoint::new(500.0, 200.0),
            750.0,
            56.0,
            area,
            44.0
        ));
        assert!(!is_restorable(
            ScreenPoint::new(1900.0, 200.0),
            750.0,
            56.0,
            area,
            44.0
        ));
        assert!(!is_restorable(
            ScreenPoint::new(500.0, -30.0),
            750.0,
            56.0,
            area,
            44.0
        ));
    }

    #[test]
    fn snap_sticks_to_home_and_center_with_hysteresis() {
        let area = ScreenRect::new(0.0, 0.0, 1920.0, 1040.0);
        let home = palette_home(area, 750.0, PALETTE_TOP_MARGIN_FRACTION, 475.0);
        let s1 = snap_palette(
            ScreenPoint::new(home.x + 5.0, home.y + 4.0),
            home,
            area,
            475.0,
            8.0,
            None,
            100.0,
        );
        assert!(s1.centered_x);
        assert_eq!(s1.height, Some(PaletteHeightSnap::Home));
        assert_eq!(s1.anchor, home);

        // Moving 12px away stays centered due to 2x hysteresis (16px).
        let s2 = snap_palette(
            ScreenPoint::new(home.x + 12.0, home.y + 40.0),
            home,
            area,
            475.0,
            8.0,
            Some(s1),
            100.0,
        );
        assert!(s2.centered_x);
        assert_eq!(s2.height, None);
    }
}
