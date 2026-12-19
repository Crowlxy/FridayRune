//! Lightweight, zero-dependency zoom & pan state and controls for Friday's image previews
//! (Clipboard image preview, File Search image preview, and Quick Look `Ctrl+Y`).

use rune::{Anim, Color, Cursor, El, MagnifyEvent, Phase, Spring, WheelEvent, col, el, row, text};

use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, raised_stroke, typo};

/// Minimum allowed zoom scale (fit-to-stage).
pub const MIN_SCALE: f32 = 1.0;
/// Maximum allowed zoom scale.
pub const MAX_SCALE: f32 = 6.0;
/// Threshold above `MIN_SCALE` considered zoomed in for UI/HUD/pan behavior.
pub const ZOOMED_THRESHOLD: f32 = 1.01;
/// Multiplicative step applied by the `+` / `-` HUD buttons.
pub const BUTTON_ZOOM_STEP: f32 = 1.25;
/// Per-notch wheel zoom factor (matches Chromium / Rune `MagnifyEvent` curve).
pub const WHEEL_ZOOM_FACTOR: f32 = 1.2;
/// Target scale when double-clicking an unzoomed image.
pub const DOUBLE_PRESS_SCALE: f32 = 2.0;
/// Snaps scale to `MIN_SCALE` when within this epsilon to avoid floating-point drift.
const RESET_EPSILON: f32 = 1e-3;
/// Pixel-delta divisor converting trackpad pixel scroll (`dy`) into an exponential zoom step.
const PIXEL_ZOOM_DIVISOR: f32 = 200.0;
/// Fallback stage sizes used before a pointer drag reports the exact laid-out viewport rect.
pub const SMALL_STAGE_FALLBACK: (f32, f32) = (430.0, 242.0);
pub const LARGE_STAGE_FALLBACK: (f32, f32) = (722.0, 406.0);

const ZOOM_SPRING: Spring = Spring::new(0.18, 0.0);

/// Interactive zoom & pan state shared by the active preview image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageZoomState {
    /// Current zoom factor, always clamped to `MIN_SCALE..=MAX_SCALE`.
    pub scale: f32,
    /// Horizontal pan offset in logical viewport points.
    pub pan_x: f32,
    /// Vertical pan offset in logical viewport points.
    pub pan_y: f32,
    /// Whether the user is actively dragging to pan the zoomed image.
    pub dragging: bool,
    /// Last pointer position in viewport coordinates during an active drag.
    pub last_pointer: Option<(f32, f32)>,
    /// Stable identifier of the preview image (`IconBitmap::id`, or `0` when none).
    /// Changing this resets zoom and pan automatically.
    pub target_key: u64,
    /// Last observed viewport width in logical points (`0.0` if not yet measured).
    pub viewport_w: f32,
    /// Last observed viewport height in logical points (`0.0` if not yet measured).
    pub viewport_h: f32,
}

impl Default for ImageZoomState {
    fn default() -> Self {
        Self::new(0)
    }
}

impl ImageZoomState {
    /// Creates a reset zoom state bound to `target_key`.
    pub const fn new(target_key: u64) -> Self {
        Self {
            scale: MIN_SCALE,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            last_pointer: None,
            target_key,
            viewport_w: 0.0,
            viewport_h: 0.0,
        }
    }

    /// Returns the view-time state for `target_key`, yielding a clean reset copy if the preview
    /// image changed without going through `refresh_preview`.
    pub fn effective_for(&self, target_key: u64) -> Self {
        if self.target_key == target_key {
            *self
        } else {
            Self::new(target_key)
        }
    }

    /// Binds to `target_key`, resetting zoom and pan whenever the preview image changes.
    pub fn sync_target(&mut self, target_key: u64) {
        if self.target_key != target_key {
            self.target_key = target_key;
            self.reset();
        }
    }

    /// Resets zoom to `1.0` and clears pan and drag state.
    pub fn reset(&mut self) {
        self.scale = MIN_SCALE;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.dragging = false;
        self.last_pointer = None;
    }

    /// Whether the image is meaningfully zoomed past fit-to-stage.
    pub fn is_zoomed(&self) -> bool {
        self.scale > ZOOMED_THRESHOLD
    }

    /// Human-readable zoom percentage rounded to the nearest whole percent (e.g. `"125%"`).
    pub fn percent_label(&self) -> String {
        format!("{}%", (self.scale * 100.0).round() as u32)
    }

    /// Records a measured viewport size when finite and positive.
    pub fn set_viewport(&mut self, w: f32, h: f32) {
        if w.is_finite() && w > 0.0 && h.is_finite() && h > 0.0 {
            self.viewport_w = w;
            self.viewport_h = h;
        }
    }

    fn resolve_viewport(&self, fallback: (f32, f32)) -> (f32, f32) {
        if self.viewport_w > 0.0 && self.viewport_h > 0.0 {
            (self.viewport_w, self.viewport_h)
        } else {
            fallback
        }
    }

    /// Maximum allowed `(abs_pan_x, abs_pan_y)` so the zoomed image never pulls inside the stage.
    pub fn pan_bounds(scale: f32, viewport_w: f32, viewport_h: f32) -> (f32, f32) {
        let s = if scale.is_finite() {
            scale.clamp(MIN_SCALE, MAX_SCALE)
        } else {
            MIN_SCALE
        };
        if s <= MIN_SCALE + RESET_EPSILON || viewport_w <= 0.0 || viewport_h <= 0.0 {
            return (0.0, 0.0);
        }
        let max_x = (viewport_w * (s - 1.0) * 0.5).max(0.0);
        let max_y = (viewport_h * (s - 1.0) * 0.5).max(0.0);
        (max_x, max_y)
    }

    /// Clamps `pan_x` / `pan_y` to the stage bounds for the current scale.
    pub fn clamp_pan(&mut self, fallback: (f32, f32)) {
        if !self.scale.is_finite() || self.scale <= MIN_SCALE + RESET_EPSILON {
            self.reset();
            return;
        }
        let (vw, vh) = self.resolve_viewport(fallback);
        let (max_x, max_y) = Self::pan_bounds(self.scale, vw, vh);
        self.pan_x = if self.pan_x.is_finite() {
            self.pan_x.clamp(-max_x, max_x)
        } else {
            0.0
        };
        self.pan_y = if self.pan_y.is_finite() {
            self.pan_y.clamp(-max_y, max_y)
        } else {
            0.0
        };
    }

    /// Applies a multiplicative zoom factor anchored around viewport point `(focal_x, focal_y)`.
    pub fn zoom_by_factor_at(
        &mut self,
        factor: f32,
        focal_x: f32,
        focal_y: f32,
        fallback: (f32, f32),
    ) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let old_scale = if self.scale.is_finite() {
            self.scale.clamp(MIN_SCALE, MAX_SCALE)
        } else {
            MIN_SCALE
        };
        let mut new_scale = (old_scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        if new_scale <= MIN_SCALE + RESET_EPSILON {
            self.reset();
            return;
        }
        if (new_scale - old_scale).abs() < f32::EPSILON {
            return;
        }
        let (vw, vh) = self.resolve_viewport(fallback);
        if vw > 0.0 && vh > 0.0 && focal_x.is_finite() && focal_y.is_finite() {
            let cx = vw * 0.5;
            let cy = vh * 0.5;
            let ratio = new_scale / old_scale;
            self.pan_x = (focal_x - cx) - (focal_x - cx - self.pan_x) * ratio;
            self.pan_y = (focal_y - cy) - (focal_y - cy - self.pan_y) * ratio;
        } else {
            let ratio = new_scale / old_scale;
            self.pan_x *= ratio;
            self.pan_y *= ratio;
        }
        // Keep exact upper bound cleanly representable.
        if (new_scale - MAX_SCALE).abs() <= RESET_EPSILON {
            new_scale = MAX_SCALE;
        }
        self.scale = new_scale;
        self.clamp_pan(fallback);
    }

    /// Zooms around the viewport center by a multiplicative factor.
    pub fn zoom_by_factor_center(&mut self, factor: f32, fallback: (f32, f32)) {
        let (vw, vh) = self.resolve_viewport(fallback);
        self.zoom_by_factor_at(factor, vw * 0.5, vh * 0.5, fallback);
    }

    /// Steps zoom in by one button increment.
    pub fn zoom_in(&mut self, fallback: (f32, f32)) {
        self.zoom_by_factor_center(BUTTON_ZOOM_STEP, fallback);
    }

    /// Steps zoom out by one button increment.
    pub fn zoom_out(&mut self, fallback: (f32, f32)) {
        self.zoom_by_factor_center(1.0 / BUTTON_ZOOM_STEP, fallback);
    }

    /// Toggles between fit-to-stage (`1.0x`) and `DOUBLE_PRESS_SCALE` on double-click.
    pub fn toggle_double_press(&mut self, focal_x: f32, focal_y: f32, fallback: (f32, f32)) {
        if self.is_zoomed() {
            self.reset();
        } else {
            self.zoom_by_factor_at(DOUBLE_PRESS_SCALE / self.scale, focal_x, focal_y, fallback);
        }
    }

    /// Updates drag pan state from a pointer drag event in viewport coordinates.
    pub fn handle_drag(
        &mut self,
        phase: Phase,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fallback: (f32, f32),
    ) {
        self.set_viewport(w, h);
        match phase {
            Phase::Down => {
                if self.is_zoomed() && x.is_finite() && y.is_finite() {
                    self.dragging = true;
                    self.last_pointer = Some((x, y));
                } else {
                    self.dragging = false;
                    self.last_pointer = None;
                }
            }
            Phase::Move => {
                if !self.dragging || !self.is_zoomed() {
                    return;
                }
                if let Some((lx, ly)) = self.last_pointer
                    && x.is_finite()
                    && y.is_finite()
                {
                    self.pan_x += x - lx;
                    self.pan_y += y - ly;
                    self.last_pointer = Some((x, y));
                    self.clamp_pan(fallback);
                }
            }
            Phase::Up => {
                self.dragging = false;
                self.last_pointer = None;
            }
        }
    }
}

/// Converts a Rune `WheelEvent` into a multiplicative zoom factor (`None` for zero delta).
pub fn wheel_zoom_factor(ev: &WheelEvent) -> Option<f32> {
    let factor = if let Some(ticks) = ev.ticks {
        if !ticks.is_finite() || ticks == 0.0 {
            return None;
        }
        WHEEL_ZOOM_FACTOR.powf(ticks)
    } else {
        let dy = ev.unrouted_dy.unwrap_or(ev.dy);
        if !dy.is_finite() || dy == 0.0 {
            return None;
        }
        (dy / PIXEL_ZOOM_DIVISOR).exp()
    };
    (factor.is_finite() && factor > 0.0).then_some(factor)
}

/// Converts a Rune `MagnifyEvent` (pinch or Ctrl+wheel) into a multiplicative zoom factor.
pub fn magnify_zoom_factor(ev: &MagnifyEvent) -> Option<f32> {
    let factor = if let Some(ticks) = ev.ticks {
        if !ticks.is_finite() || ticks == 0.0 {
            return None;
        }
        WHEEL_ZOOM_FACTOR.powf(ticks)
    } else {
        if !ev.delta.is_finite() || ev.delta == 0.0 {
            return None;
        }
        (1.0 + ev.delta).max(0.1)
    };
    (factor.is_finite() && factor > 0.0).then_some(factor)
}

/// Wraps the decoded image element in an unscaled, clip-ready interactive zoom & pan viewport.
pub fn zoom_viewport(
    picture: El,
    target_key: u64,
    zoom: &ImageZoomState,
    large: bool,
) -> El {
    let fallback = if large {
        LARGE_STAGE_FALLBACK
    } else {
        SMALL_STAGE_FALLBACK
    };
    let zoomed = zoom.is_zoomed();
    let img_pad = if large || zoomed { 0.0 } else { 8.0 };

    let transformed = el()
        .key("preview-image-pan")
        .w_full()
        .h_full()
        .offset(zoom.pan_x, zoom.pan_y)
        .offset_motion(if zoom.dragging {
            Anim::INSTANT
        } else {
            ZOOM_SPRING.into()
        })
        .child(
            el().key("preview-image-scale")
                .w_full()
                .h_full()
                .padding(img_pad)
                .center()
                .scale(zoom.scale)
                .scale_motion(if zoom.dragging {
                    Anim::INSTANT
                } else {
                    ZOOM_SPRING.into()
                })
                .child(picture),
        );

    let mut viewport = col()
        .key("preview-image-viewport")
        .w_full()
        .h_full()
        .center()
        .on_wheel(move |s: &mut FridayUiState, ev: WheelEvent, tx| {
            let Some(factor) = wheel_zoom_factor(&ev) else {
                return false;
            };
            s.image_zoom.sync_target(target_key);
            // In the split preview pane at 100%, let wheel-down scroll to the info table below.
            if !large && !ev.mods.ctrl && !s.image_zoom.is_zoomed() && factor < 1.0 {
                return false;
            }
            s.image_zoom
                .zoom_by_factor_at(factor, ev.x, ev.y, fallback);
            if ev.precise || ev.touch {
                tx.instant();
            }
            true
        })
        .on_magnify(move |s: &mut FridayUiState, ev: MagnifyEvent, tx| {
            let Some(factor) = magnify_zoom_factor(&ev) else {
                return false;
            };
            s.image_zoom.sync_target(target_key);
            s.image_zoom
                .zoom_by_factor_at(factor, ev.x, ev.y, fallback);
            if !ev.wheel {
                tx.instant();
            }
            true
        })
        .on_drag(move |s: &mut FridayUiState, d, _tx| {
            s.image_zoom.sync_target(target_key);
            s.image_zoom
                .handle_drag(d.phase, d.x, d.y, d.w, d.h, fallback);
        })
        .on_double_press(move |s: &mut FridayUiState| {
            s.image_zoom.sync_target(target_key);
            let (vw, vh) = s.image_zoom.resolve_viewport(fallback);
            s.image_zoom.toggle_double_press(vw * 0.5, vh * 0.5, fallback);
        })
        .child(transformed);

    if zoom.dragging {
        viewport = viewport.cursor(Cursor::Grabbing);
    } else if zoomed {
        viewport = viewport.cursor(Cursor::Grab);
    }
    viewport
}

/// Compact floating zoom HUD pill (`-` / `100%` / `+`) styled with `FridayTheme` tokens.
/// Visible in Quick Look (`large == true`) or whenever the preview image is zoomed in.
pub fn zoom_hud_pill(target_key: u64, zoom: &ImageZoomState, t: &FridayTheme, large: bool) -> El {
    let fallback = if large {
        LARGE_STAGE_FALLBACK
    } else {
        SMALL_STAGE_FALLBACK
    };
    let can_zoom_out = zoom.scale > MIN_SCALE + RESET_EPSILON;
    let can_zoom_in = zoom.scale < MAX_SCALE - RESET_EPSILON;

    let step_btn = |key: &'static str,
                    glyph_text: &'static str,
                    label: &'static str,
                    enabled: bool,
                    on_click: Box<dyn Fn(&mut FridayUiState)>| {
        let mut btn = el()
            .key(key)
            .role("button")
            .label(label)
            .w(22.0)
            .h(20.0)
            .radius(dim::RADIUS_KEYCAP)
            .center()
            .child(
                text(glyph_text)
                    .font(typo::badge())
                    .color(if enabled {
                        t.text_primary
                    } else {
                        t.text_tertiary
                    }),
            );
        if enabled {
            btn = btn
                .cursor(Cursor::Pointer)
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| {
                    on_click(s);
                });
        }
        btn
    };

    let zoom_out = step_btn(
        "image-zoom-out",
        "−",
        "縮小",
        can_zoom_out,
        Box::new(move |s: &mut FridayUiState| {
            s.image_zoom.sync_target(target_key);
            s.image_zoom.zoom_out(fallback);
        }),
    );

    let pct_label = zoom.percent_label();
    let mut reset_btn = el()
        .key("image-zoom-reset")
        .role("button")
        .label("拡大率をリセット")
        .min_w(40.0)
        .h(20.0)
        .px(5.0)
        .radius(dim::RADIUS_KEYCAP)
        .center()
        .help("100% にリセット")
        .child(
            text(pct_label)
                .font(typo::badge())
                .color(if can_zoom_out {
                    t.text_primary
                } else {
                    t.text_secondary
                }),
        );
    if can_zoom_out {
        reset_btn = reset_btn
            .cursor(Cursor::Pointer)
            .hover(t.row_hover)
            .on_press(move |s: &mut FridayUiState| {
                s.image_zoom.sync_target(target_key);
                s.image_zoom.reset();
            });
    }

    let zoom_in = step_btn(
        "image-zoom-in",
        "+",
        "拡大",
        can_zoom_in,
        Box::new(move |s: &mut FridayUiState| {
            s.image_zoom.sync_target(target_key);
            s.image_zoom.zoom_in(fallback);
        }),
    );

    let bg = t.surface_solid.alpha(if t.dark { 0.88 } else { 0.92 });
    let shadow_color = Color::BLACK.alpha(if t.dark { 0.35 } else { 0.12 });
    row()
        .key("image-zoom-hud")
        .h(26.0)
        .px(3.0)
        .gap(1.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL)
        .continuous_corners()
        .fill(bg)
        .border(1.0, raised_stroke(t))
        .shadow(2.0, 8.0, shadow_color)
        .child(zoom_out)
        .child(reset_btn)
        .child(zoom_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: (f32, f32) = (400.0, 200.0);

    #[test]
    fn zoom_clamps_to_min_and_max() {
        let mut z = ImageZoomState::new(1);
        z.set_viewport(VP.0, VP.1);

        z.zoom_by_factor_center(100.0, VP);
        assert_eq!(z.scale, MAX_SCALE);
        assert!(z.is_zoomed());
        assert_eq!(z.percent_label(), "600%");

        z.zoom_by_factor_center(0.01, VP);
        assert_eq!(z.scale, MIN_SCALE);
        assert!(!z.is_zoomed());
        assert_eq!((z.pan_x, z.pan_y), (0.0, 0.0));
        assert_eq!(z.percent_label(), "100%");
    }

    #[test]
    fn pan_clamps_to_stage_bounds_and_resets_at_one() {
        let mut z = ImageZoomState::new(42);
        z.set_viewport(VP.0, VP.1);

        // Unzoomed drag must not pan or enter dragging state.
        z.handle_drag(Phase::Down, 100.0, 100.0, VP.0, VP.1, VP);
        assert!(!z.dragging);
        z.handle_drag(Phase::Move, 200.0, 150.0, VP.0, VP.1, VP);
        assert_eq!((z.pan_x, z.pan_y), (0.0, 0.0));

        // Zoom to 2x: max pan is half the extra size = (200, 100).
        z.zoom_by_factor_center(2.0, VP);
        assert!((z.scale - 2.0).abs() < 1e-4);
        assert_eq!(ImageZoomState::pan_bounds(2.0, VP.0, VP.1), (200.0, 100.0));

        z.handle_drag(Phase::Down, 100.0, 100.0, VP.0, VP.1, VP);
        assert!(z.dragging);
        z.handle_drag(Phase::Move, 500.0, -500.0, VP.0, VP.1, VP);
        assert_eq!(z.pan_x, 200.0);
        assert_eq!(z.pan_y, -100.0);
        z.handle_drag(Phase::Up, 500.0, -500.0, VP.0, VP.1, VP);
        assert!(!z.dragging);
        assert_eq!(z.last_pointer, None);

        // Zooming back to 1.0 resets pan cleanly to (0, 0).
        z.zoom_by_factor_center(0.5, VP);
        assert_eq!(z.scale, MIN_SCALE);
        assert_eq!((z.pan_x, z.pan_y), (0.0, 0.0));
    }

    #[test]
    fn target_change_auto_resets_zoom_and_pan() {
        let mut z = ImageZoomState::new(7);
        z.set_viewport(VP.0, VP.1);
        z.zoom_by_factor_center(3.0, VP);
        z.pan_x = 120.0;
        z.pan_y = -40.0;
        z.dragging = true;
        z.last_pointer = Some((50.0, 60.0));

        // Same target keeps zoom/pan intact.
        z.sync_target(7);
        assert_eq!(z.scale, 3.0);
        assert_eq!((z.pan_x, z.pan_y), (120.0, -40.0));

        // View-time helper returns clean default for a different target without mutation.
        let other = z.effective_for(8);
        assert_eq!(other.scale, MIN_SCALE);
        assert_eq!((other.pan_x, other.pan_y), (0.0, 0.0));
        assert_eq!(other.target_key, 8);

        // Different target resets in place.
        z.sync_target(8);
        assert_eq!(z.target_key, 8);
        assert_eq!(z.scale, MIN_SCALE);
        assert_eq!((z.pan_x, z.pan_y), (0.0, 0.0));
        assert!(!z.dragging);
        assert_eq!(z.last_pointer, None);
    }

    #[test]
    fn focal_zoom_anchors_pointer_position() {
        let mut z = ImageZoomState::new(1);
        z.set_viewport(VP.0, VP.1);
        // Zoom 2x around the right quarter (x = 300, center = 200 -> offset +100).
        // Keeping image point under x=300 fixed shifts pan_x to 100 - 100*2 = -100.
        z.zoom_by_factor_at(2.0, 300.0, 100.0, VP);
        assert!((z.scale - 2.0).abs() < 1e-4);
        assert!((z.pan_x + 100.0).abs() < 1e-3);
        assert!(z.pan_y.abs() < 1e-3);
    }
}
