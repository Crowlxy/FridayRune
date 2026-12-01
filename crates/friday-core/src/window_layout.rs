//! Pure window-management layout engine (all 33 Friday commands + size/display cycling +
//! DPI-scaled gaps + `WindowActionMemory`) and `WindowSwitch` navigation logic — ported with
//! exact parity from `Friday.Core.WindowManagement` and `Friday.Core.Navigation.WindowSwitch`.
//!
//! `WindowCommands::find` is verified 217/217 exact match via `rust-anything` (`windowmanagement-rs`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkArea {
    pub bounds: PixelRect,
    pub dpi: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleMode {
    Off,
    Sizes,
    Displays,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Place,
    Maximize,
    Minimize,
    Restore,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEdge {
    None,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowCommand {
    pub id: &'static str,
    pub short_id: &'static str,
    pub title: &'static str,
    pub group: &'static str,
    pub glyph: &'static str,
    pub is_partition: bool,
    pub is_repeatable: bool,
}

/// Complete catalog of all 33 Friday window management commands.
pub const ALL_WINDOW_COMMANDS: &[WindowCommand] = &[
    wc(
        "friday:window:left-half",
        "left-half",
        "左半分",
        "半分",
        "PanelLeft",
        true,
        true,
    ),
    wc(
        "friday:window:right-half",
        "right-half",
        "右半分",
        "半分",
        "PanelRight",
        true,
        true,
    ),
    wc(
        "friday:window:top-half",
        "top-half",
        "上半分",
        "半分",
        "SplitHorizontal",
        true,
        true,
    ),
    wc(
        "friday:window:bottom-half",
        "bottom-half",
        "下半分",
        "半分",
        "ArrowDown",
        true,
        true,
    ),
    wc(
        "friday:window:top-left-quarter",
        "top-left-quarter",
        "左上",
        "4 分の 1",
        "ArrowUpLeft",
        true,
        false,
    ),
    wc(
        "friday:window:top-right-quarter",
        "top-right-quarter",
        "右上",
        "4 分の 1",
        "ArrowUpRight",
        true,
        false,
    ),
    wc(
        "friday:window:bottom-left-quarter",
        "bottom-left-quarter",
        "左下",
        "4 分の 1",
        "ArrowDownLeft",
        true,
        false,
    ),
    wc(
        "friday:window:bottom-right-quarter",
        "bottom-right-quarter",
        "右下",
        "4 分の 1",
        "ArrowDownRight",
        true,
        false,
    ),
    wc(
        "friday:window:first-three-fourths",
        "first-three-fourths",
        "左 3/4",
        "4 分の 3",
        "PanelLeftExpand",
        true,
        false,
    ),
    wc(
        "friday:window:last-three-fourths",
        "last-three-fourths",
        "右 3/4",
        "4 分の 3",
        "PanelRightContract",
        true,
        false,
    ),
    wc(
        "friday:window:first-third",
        "first-third",
        "左 1/3",
        "3 分の 1",
        "SplitVertical",
        true,
        false,
    ),
    wc(
        "friday:window:center-third",
        "center-third",
        "中央 1/3",
        "3 分の 1",
        "CenterHorizontal",
        true,
        false,
    ),
    wc(
        "friday:window:last-third",
        "last-third",
        "右 1/3",
        "3 分の 1",
        "PanelRight",
        true,
        false,
    ),
    wc(
        "friday:window:first-two-thirds",
        "first-two-thirds",
        "左 2/3",
        "3 分の 1",
        "PanelLeftExpand",
        true,
        false,
    ),
    wc(
        "friday:window:last-two-thirds",
        "last-two-thirds",
        "右 2/3",
        "3 分の 1",
        "PanelRightContract",
        true,
        false,
    ),
    wc(
        "friday:window:maximize",
        "maximize",
        "最大化",
        "大きさ",
        "FullScreenMaximize",
        false,
        false,
    ),
    wc(
        "friday:window:almost-maximize",
        "almost-maximize",
        "ほぼ最大化",
        "大きさ",
        "ArrowMaximize",
        false,
        false,
    ),
    wc(
        "friday:window:reasonable-size",
        "reasonable-size",
        "ちょうどよい大きさ",
        "大きさ",
        "RectangleLandscape",
        false,
        false,
    ),
    wc(
        "friday:window:maximize-height",
        "maximize-height",
        "縦に最大化",
        "大きさ",
        "AutofitHeight",
        false,
        false,
    ),
    wc(
        "friday:window:maximize-width",
        "maximize-width",
        "横に最大化",
        "大きさ",
        "AutofitWidth",
        false,
        false,
    ),
    wc(
        "friday:window:center",
        "center",
        "中央へ",
        "大きさ",
        "CenterHorizontal",
        false,
        false,
    ),
    wc(
        "friday:window:center-half",
        "center-half",
        "中央に 1/2",
        "大きさ",
        "SplitVertical",
        true,
        false,
    ),
    wc(
        "friday:window:center-two-thirds",
        "center-two-thirds",
        "中央に 2/3",
        "大きさ",
        "CenterHorizontal",
        true,
        false,
    ),
    wc(
        "friday:window:make-larger",
        "make-larger",
        "大きくする",
        "大きさ",
        "ArrowMaximize",
        false,
        false,
    ),
    wc(
        "friday:window:make-smaller",
        "make-smaller",
        "小さくする",
        "大きさ",
        "ArrowMinimize",
        false,
        false,
    ),
    wc(
        "friday:window:restore",
        "restore",
        "元に戻す",
        "大きさ",
        "ArrowUndo",
        false,
        false,
    ),
    wc(
        "friday:window:minimize",
        "minimize",
        "最小化",
        "大きさ",
        "FullScreenMinimize",
        false,
        false,
    ),
    wc(
        "friday:window:move-left",
        "move-left",
        "左へ動かす",
        "移動",
        "ArrowLeft",
        false,
        false,
    ),
    wc(
        "friday:window:move-right",
        "move-right",
        "右へ動かす",
        "移動",
        "ArrowRight",
        false,
        false,
    ),
    wc(
        "friday:window:move-up",
        "move-up",
        "上へ動かす",
        "移動",
        "ArrowUp",
        false,
        false,
    ),
    wc(
        "friday:window:move-down",
        "move-down",
        "下へ動かす",
        "移動",
        "ArrowDown",
        false,
        false,
    ),
    wc(
        "friday:window:next-display",
        "next-display",
        "次のディスプレイへ",
        "移動",
        "ArrowNext",
        false,
        false,
    ),
    wc(
        "friday:window:previous-display",
        "previous-display",
        "前のディスプレイへ",
        "移動",
        "ArrowPrevious",
        false,
        false,
    ),
];

const fn wc(
    id: &'static str,
    short_id: &'static str,
    title: &'static str,
    group: &'static str,
    glyph: &'static str,
    is_partition: bool,
    is_repeatable: bool,
) -> WindowCommand {
    WindowCommand {
        id,
        short_id,
        title,
        group,
        glyph,
        is_partition,
        is_repeatable,
    }
}

/// Finds a window command by full `friday:window:*` ID, short ID, or legacy `win:*` alias.
pub fn find_window_command(id: &str) -> Option<&'static WindowCommand> {
    let canonical = match id {
        "win:left" => "friday:window:left-half",
        "win:right" => "friday:window:right-half",
        "win:top" => "friday:window:top-half",
        "win:bottom" => "friday:window:bottom-half",
        "win:max" => "friday:window:maximize",
        "win:center" => "friday:window:center",
        "win:thirds" => "friday:window:center-third",
        "win:next-display" => "friday:window:next-display",
        "win:restore" => "friday:window:restore",
        other => other,
    };
    ALL_WINDOW_COMMANDS
        .iter()
        .find(|c| c.id == canonical || c.short_id == canonical)
}

#[derive(Clone, Debug)]
pub struct WindowLayoutRequest<'a> {
    pub displays: &'a [WorkArea],
    pub visible_bounds: PixelRect,
    pub command_id: &'a str,
    pub gap_dip: i32,
    pub cycle: CycleMode,
    pub stage: i32,
    pub current_display_index: usize,
    pub last_partition_command_id: Option<&'a str>,
    pub origin_display_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowLayoutResult {
    pub bounds: PixelRect,
    pub display_index: usize,
    pub anchor: WindowEdge,
    pub resize: bool,
    pub action: WindowAction,
}

pub fn cycle_length(command_id: &str, mode: CycleMode, display_count: usize) -> usize {
    if !find_window_command(command_id).is_some_and(|c| c.is_repeatable) {
        return 1;
    }
    match mode {
        CycleMode::Sizes => 3,
        CycleMode::Displays if display_count > 1 => display_count.saturating_mul(2),
        _ => 1,
    }
}

/// Pure layout calculator matching `Friday.Core.WindowManagement.WindowLayout.Calculate`.
pub fn calculate_window_layout(
    req: &WindowLayoutRequest<'_>,
) -> Result<WindowLayoutResult, &'static str> {
    if req.displays.is_empty() {
        return Err("作業領域が必要です。");
    }
    let source = req.current_display_index.min(req.displays.len() - 1);
    let command = find_window_command(req.command_id).ok_or("未知のコマンドです。")?;
    let mut id = command.short_id;
    let original = req.visible_bounds;
    let source_area = req.displays[source].bounds;
    let mut target = source;
    let stage = req.stage.max(0) as usize;

    if matches!(id, "next-display" | "previous-display") && req.displays.len() > 1 {
        let mut ordered: Vec<usize> = (0..req.displays.len()).collect();
        ordered.sort_by_key(|&i| (req.displays[i].bounds.left, req.displays[i].bounds.top));
        let pos = ordered.iter().position(|&i| i == source).unwrap_or(0);
        let step = if id == "next-display" {
            1
        } else {
            req.displays.len() - 1
        };
        target = ordered[(pos + step) % req.displays.len()];
    } else if command.is_repeatable && req.cycle == CycleMode::Displays && req.displays.len() > 1 {
        let mut ordered: Vec<usize> = (0..req.displays.len()).collect();
        ordered.sort_by_key(|&i| (req.displays[i].bounds.left, req.displays[i].bounds.top));
        let origin = req
            .origin_display_index
            .unwrap_or(source)
            .min(req.displays.len() - 1);
        let pos = ordered.iter().position(|&i| i == origin).unwrap_or(0) as isize;
        let backwards = matches!(id, "left-half" | "top-half");
        let length = (req.displays.len() * 2) as isize;
        let base = pos * 2 + if backwards { 0 } else { 1 };
        let offset = if backwards {
            -(stage as isize)
        } else {
            stage as isize
        };
        let slot = (base + offset).rem_euclid(length) as usize;
        target = ordered[slot / 2];
        id = if matches!(id, "top-half" | "bottom-half") {
            if slot.is_multiple_of(2) {
                "top-half"
            } else {
                "bottom-half"
            }
        } else if slot.is_multiple_of(2) {
            "left-half"
        } else {
            "right-half"
        };
    }

    let work = req.displays[target].bounds;
    if work.width() <= 0 || work.height() <= 0 {
        return Err("作業領域の大きさが不正です。");
    }

    let dpi = req.displays[target].dpi.max(1);
    let raw_gap =
        (f64::from(req.gap_dip.clamp(0, 32)) * f64::from(dpi) / 96.0).round_ties_even() as i32;
    let gap = raw_gap.clamp(0, work.width().min(work.height()) / 4);
    let inner = PixelRect::new(
        work.left + gap,
        work.top + gap,
        work.right - gap,
        work.bottom - gap,
    );
    let current = fit_rect(original, inner, true);

    if matches!(id, "maximize" | "minimize" | "restore") {
        let action = match id {
            "maximize" => WindowAction::Maximize,
            "minimize" => WindowAction::Minimize,
            _ => WindowAction::Restore,
        };
        return Ok(WindowLayoutResult {
            bounds: current,
            display_index: source,
            anchor: WindowEdge::None,
            resize: false,
            action,
        });
    }

    if matches!(id, "next-display" | "previous-display") {
        if target == source {
            return Ok(WindowLayoutResult {
                bounds: current,
                display_index: source,
                anchor: WindowEdge::None,
                resize: false,
                action: WindowAction::None,
            });
        }
        if let Some(part_id) = req.last_partition_command_id
            && find_window_command(part_id).is_some_and(|c| c.is_partition)
        {
            let nested = WindowLayoutRequest {
                command_id: part_id,
                current_display_index: target,
                cycle: CycleMode::Off,
                stage: 0,
                last_partition_command_id: None,
                ..req.clone()
            };
            return calculate_window_layout(&nested);
        }
        let ratio_x =
            f64::from(original.left - source_area.left) / f64::from(source_area.width().max(1));
        let ratio_y =
            f64::from(original.top - source_area.top) / f64::from(source_area.height().max(1));
        let w = ((f64::from(original.width()) / f64::from(source_area.width().max(1)))
            * f64::from(work.width()))
        .round_ties_even() as i32;
        let h = ((f64::from(original.height()) / f64::from(source_area.height().max(1)))
            * f64::from(work.height()))
        .round_ties_even() as i32;
        let w = w.max(1);
        let h = h.max(1);
        let left = work.left + (ratio_x * f64::from(work.width())).round_ties_even() as i32;
        let top = work.top + (ratio_y * f64::from(work.height())).round_ties_even() as i32;
        return Ok(WindowLayoutResult {
            bounds: fit_rect(PixelRect::new(left, top, left + w, top + h), inner, true),
            display_index: target,
            anchor: WindowEdge::None,
            resize: true,
            action: WindowAction::Place,
        });
    }

    let section = |l: f64, t: f64, r: f64, b: f64| -> PixelRect {
        let left = work.left + (f64::from(work.width()) * l).round_ties_even() as i32;
        let top = work.top + (f64::from(work.height()) * t).round_ties_even() as i32;
        let right = work.left + (f64::from(work.width()) * r).round_ties_even() as i32;
        let bottom = work.top + (f64::from(work.height()) * b).round_ties_even() as i32;
        fit_rect(
            PixelRect::new(
                left + if l == 0.0 { gap } else { gap / 2 },
                top + if t == 0.0 { gap } else { gap / 2 },
                right - if r == 1.0 { gap } else { gap - gap / 2 },
                bottom - if b == 1.0 { gap } else { gap - gap / 2 },
            ),
            inner,
            true,
        )
    };

    let fraction = if req.cycle == CycleMode::Sizes && command.is_repeatable {
        match stage % 3 {
            1 => 1.0 / 3.0,
            2 => 2.0 / 3.0,
            _ => 0.5,
        }
    } else {
        0.5
    };

    let mut anchor = WindowEdge::None;
    let mut resize = true;
    let result = match id {
        "left-half" => {
            anchor = WindowEdge::Left;
            section(0.0, 0.0, fraction, 1.0)
        }
        "right-half" => {
            anchor = WindowEdge::Right;
            section(1.0 - fraction, 0.0, 1.0, 1.0)
        }
        "top-half" => {
            anchor = WindowEdge::Top;
            section(0.0, 0.0, 1.0, fraction)
        }
        "bottom-half" => {
            anchor = WindowEdge::Bottom;
            section(0.0, 1.0 - fraction, 1.0, 1.0)
        }
        "top-left-quarter" => {
            anchor = WindowEdge::Left;
            section(0.0, 0.0, 0.5, 0.5)
        }
        "top-right-quarter" => {
            anchor = WindowEdge::Right;
            section(0.5, 0.0, 1.0, 0.5)
        }
        "bottom-left-quarter" => {
            anchor = WindowEdge::Left;
            section(0.0, 0.5, 0.5, 1.0)
        }
        "bottom-right-quarter" => {
            anchor = WindowEdge::Right;
            section(0.5, 0.5, 1.0, 1.0)
        }
        "first-three-fourths" => {
            anchor = WindowEdge::Left;
            section(0.0, 0.0, 0.75, 1.0)
        }
        "last-three-fourths" => {
            anchor = WindowEdge::Right;
            section(0.25, 0.0, 1.0, 1.0)
        }
        "first-third" => {
            anchor = WindowEdge::Left;
            section(0.0, 0.0, 1.0 / 3.0, 1.0)
        }
        "center-third" => section(1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0),
        "last-third" => {
            anchor = WindowEdge::Right;
            section(2.0 / 3.0, 0.0, 1.0, 1.0)
        }
        "first-two-thirds" => {
            anchor = WindowEdge::Left;
            section(0.0, 0.0, 2.0 / 3.0, 1.0)
        }
        "last-two-thirds" => {
            anchor = WindowEdge::Right;
            section(1.0 / 3.0, 0.0, 1.0, 1.0)
        }
        "center-half" => section(0.25, 0.0, 0.75, 1.0),
        "center-two-thirds" => section(1.0 / 6.0, 0.0, 5.0 / 6.0, 1.0),
        "almost-maximize" => inner,
        "reasonable-size" => {
            let max_w = (1025.0 * f64::from(dpi) / 96.0).round_ties_even() as i32;
            let max_h = (900.0 * f64::from(dpi) / 96.0).round_ties_even() as i32;
            let w = ((f64::from(inner.width()) * 0.6).round_ties_even() as i32).min(max_w);
            let h = ((f64::from(inner.height()) * 0.6).round_ties_even() as i32).min(max_h);
            center_rect(inner, w, h)
        }
        "maximize-height" => {
            anchor = WindowEdge::Top;
            PixelRect::new(current.left, inner.top, current.right, inner.bottom)
        }
        "maximize-width" => {
            anchor = WindowEdge::Left;
            PixelRect::new(inner.left, current.top, inner.right, current.bottom)
        }
        "center" => {
            resize = false;
            center_rect(inner, current.width(), current.height())
        }
        "make-larger" | "make-smaller" => {
            let step_x = even_step(inner.width());
            let step_y = even_step(inner.height());
            let min_w = inner.width().min(
                ((200.0 * f64::from(dpi) / 96.0).round_ties_even() as i32)
                    .max((f64::from(inner.width()) * 0.15).round_ties_even() as i32),
            );
            let min_h = inner.height().min(
                ((150.0 * f64::from(dpi) / 96.0).round_ties_even() as i32)
                    .max((f64::from(inner.height()) * 0.15).round_ties_even() as i32),
            );
            let sign = if id == "make-larger" { 1 } else { -1 };
            let desired_w = (current.width() + sign * step_x).clamp(min_w.max(1), inner.width());
            let desired_h = (current.height() + sign * step_y).clamp(min_h.max(1), inner.height());
            if desired_w == current.width() && desired_h == current.height() {
                return Ok(WindowLayoutResult {
                    bounds: current,
                    display_index: source,
                    anchor,
                    resize: false,
                    action: WindowAction::None,
                });
            }
            let dw = (desired_w - current.width()) / 2;
            let dh = (desired_h - current.height()) / 2;
            fit_rect(
                PixelRect::new(
                    current.left - dw,
                    current.top - dh,
                    current.left + current.width() + dw,
                    current.top + current.height() + dh,
                ),
                inner,
                true,
            )
        }
        "move-left" | "move-right" | "move-up" | "move-down" => {
            let dx = ((f64::from(inner.width()) * 0.05).round_ties_even() as i32)
                * match id {
                    "move-left" => -1,
                    "move-right" => 1,
                    _ => 0,
                };
            let dy = ((f64::from(inner.height()) * 0.05).round_ties_even() as i32)
                * match id {
                    "move-up" => -1,
                    "move-down" => 1,
                    _ => 0,
                };
            resize = false;
            fit_rect(
                PixelRect::new(
                    current.left + dx,
                    current.top + dy,
                    current.right + dx,
                    current.bottom + dy,
                ),
                inner,
                true,
            )
        }
        _ => return Err("未知のコマンドです。"),
    };

    Ok(WindowLayoutResult {
        bounds: result,
        display_index: target,
        anchor,
        resize,
        action: if result == original {
            WindowAction::None
        } else {
            WindowAction::Place
        },
    })
}

fn even_step(extent: i32) -> i32 {
    (((f64::from(extent) * 0.05 / 2.0).round_ties_even() as i32) * 2).max(2)
}

fn center_rect(area: PixelRect, width: i32, height: i32) -> PixelRect {
    let w = width.clamp(1, area.width());
    let h = height.clamp(1, area.height());
    let left = area.left + (area.width() - w) / 2;
    let top = area.top + (area.height() - h) / 2;
    PixelRect::new(left, top, left + w, top + h)
}

fn fit_rect(rect: PixelRect, area: PixelRect, shrink: bool) -> PixelRect {
    let w = if shrink {
        rect.width().max(1).min(area.width())
    } else {
        rect.width()
    }
    .max(1);
    let h = if shrink {
        rect.height().max(1).min(area.height())
    } else {
        rect.height()
    }
    .max(1);
    let left = rect.left.clamp(area.left, area.right - w);
    let top = rect.top.clamp(area.top, area.bottom - h);
    PixelRect::new(left, top, left + w, top + h)
}

// ===========================================================================
// WindowSwitch helpers (parity with Friday.Core.Navigation.WindowSwitch)
// ===========================================================================

/// Wrapping step through window switcher cards (`WindowSwitch.Step`).
pub fn window_switch_step(index: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    (index as isize + delta).rem_euclid(count as isize) as usize
}

/// Number key label for switcher card index (`1`..=`9`, `0` for 10th).
pub fn window_switch_number_key(index: usize) -> Option<char> {
    match index {
        0..=8 => Some((b'1' + index as u8) as char),
        9 => Some('0'),
        _ => None,
    }
}

/// Card index targeted by pressing a digit key (`'1'`..=`'9'` -> 0..=8, `'0'` -> 9).
pub fn window_switch_index_of_number(key: char, count: usize) -> Option<usize> {
    let idx = match key {
        '1'..='9' => (key as u8 - b'1') as usize,
        '0' => 9,
        _ => return None,
    };
    (idx < count).then_some(idx)
}

impl From<crate::settings::WindowCycleMode> for CycleMode {
    fn from(mode: crate::settings::WindowCycleMode) -> Self {
        match mode {
            crate::settings::WindowCycleMode::Off => Self::Off,
            crate::settings::WindowCycleMode::Sizes => Self::Sizes,
            crate::settings::WindowCycleMode::Displays => Self::Displays,
        }
    }
}

/// Decision returned by [`WindowActionMemory::decide`] before executing a window snap command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowActionDecision {
    pub stage: i32,
    pub restore_bounds: PixelRect,
    pub can_restore: bool,
    pub origin_display_index: usize,
}

#[derive(Clone, Debug)]
struct MemoryEntry {
    restore_bounds: PixelRect,
    observed_bounds: PixelRect,
    command_id: String,
    display_index: usize,
    origin_display_index: usize,
    stage: i32,
    at: std::time::Instant,
    order: u64,
}

/// Per-window repeat-cycle stage and single-level restore bounds memory
/// (matching `Friday.Core.WindowManagement.WindowActionMemory<TKey>`).
#[derive(Clone, Debug)]
pub struct WindowActionMemory<K: Eq + std::hash::Hash> {
    entries: std::collections::HashMap<K, MemoryEntry>,
    cycle_timeout: Option<std::time::Duration>,
    order: u64,
}

impl<K: Eq + std::hash::Hash + Clone> Default for WindowActionMemory<K> {
    fn default() -> Self {
        Self::new(None)
    }
}

impl<K: Eq + std::hash::Hash + Clone> WindowActionMemory<K> {
    pub fn new(cycle_timeout: Option<std::time::Duration>) -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            cycle_timeout,
            order: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Computes the next cycle stage and restore frame for `key` at `now`.
    /// Resets stage and restore eligibility if the user moved/resized the window by more than 2px.
    pub fn decide(
        &self,
        key: &K,
        current_bounds: PixelRect,
        command_id: &str,
        display_index: usize,
        cycle_length: usize,
        now: std::time::Instant,
    ) -> WindowActionDecision {
        let Some(entry) = self.entries.get(key) else {
            return WindowActionDecision {
                stage: 0,
                restore_bounds: current_bounds,
                can_restore: false,
                origin_display_index: display_index,
            };
        };
        if Self::drifted(current_bounds, entry.observed_bounds) {
            return WindowActionDecision {
                stage: 0,
                restore_bounds: current_bounds,
                can_restore: false,
                origin_display_index: display_index,
            };
        }
        let within_timeout = self
            .cycle_timeout
            .is_none_or(|limit| now.saturating_duration_since(entry.at) <= limit);
        let repeat = entry.command_id == command_id
            && entry.display_index == display_index
            && cycle_length > 1
            && within_timeout;
        let next_stage = if repeat {
            (entry.stage + 1) % (cycle_length as i32)
        } else {
            0
        };
        WindowActionDecision {
            stage: next_stage,
            restore_bounds: entry.restore_bounds,
            can_restore: true,
            origin_display_index: if repeat {
                entry.origin_display_index
            } else {
                display_index
            },
        }
    }

    /// Last partition command executed for `key` (for `next-display` / `previous-display`
    /// partition preservation).
    pub fn last_partition_command(&self, key: &K, current_bounds: PixelRect) -> Option<&str> {
        let entry = self.entries.get(key)?;
        if Self::drifted(current_bounds, entry.observed_bounds) {
            return None;
        }
        find_window_command(&entry.command_id)
            .filter(|cmd| cmd.is_partition)
            .map(|cmd| cmd.id)
    }

    /// Commits the OS-observed visible bounds after moving a window. Evicts oldest entry past 64.
    pub fn commit(
        &mut self,
        key: K,
        observed_bounds: PixelRect,
        command_id: &str,
        display_index: usize,
        decision: WindowActionDecision,
        now: std::time::Instant,
    ) {
        self.order = self.order.wrapping_add(1);
        self.entries.insert(
            key,
            MemoryEntry {
                restore_bounds: decision.restore_bounds,
                observed_bounds,
                command_id: command_id.to_owned(),
                display_index,
                origin_display_index: decision.origin_display_index,
                stage: decision.stage,
                at: now,
                order: self.order,
            },
        );
        if self.entries.len() > 64
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.order)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
    }

    pub fn remove(&mut self, key: &K) {
        self.entries.remove(key);
    }

    pub fn prune(&mut self, mut is_window: impl FnMut(&K) -> bool) {
        self.entries.retain(|k, _| is_window(k));
    }

    fn drifted(a: PixelRect, b: PixelRect) -> bool {
        (i64::from(a.left) - i64::from(b.left)).abs() > 2
            || (i64::from(a.top) - i64::from(b.top)).abs() > 2
            || (i64::from(a.right) - i64::from(b.right)).abs() > 2
            || (i64::from(a.bottom) - i64::from(b.bottom)).abs() > 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINGLE: [WorkArea; 1] = [WorkArea {
        bounds: PixelRect::new(0, 0, 1920, 1080),
        dpi: 96,
    }];

    #[test]
    fn catalog_has_33_unique_commands() {
        assert_eq!(ALL_WINDOW_COMMANDS.len(), 33);
        let repeatable = ALL_WINDOW_COMMANDS
            .iter()
            .filter(|c| c.is_repeatable)
            .count();
        assert_eq!(repeatable, 4);
        assert!(find_window_command("friday:window:left-half").is_some());
        assert!(find_window_command("win:left").is_some());
    }

    #[test]
    fn adjacent_halves_share_rounded_boundary_and_gap() {
        let displays = [WorkArea {
            bounds: PixelRect::new(-1333, 0, 0, 777),
            dpi: 96,
        }];
        let req = |cmd, gap| WindowLayoutRequest {
            displays: &displays,
            visible_bounds: PixelRect::new(-1000, 100, -400, 500),
            command_id: cmd,
            gap_dip: gap,
            cycle: CycleMode::Off,
            stage: 0,
            current_display_index: 0,
            last_partition_command_id: None,
            origin_display_index: None,
        };
        let l0 = calculate_window_layout(&req("friday:window:left-half", 0)).unwrap();
        let r0 = calculate_window_layout(&req("friday:window:right-half", 0)).unwrap();
        assert_eq!(l0.bounds.right, r0.bounds.left);

        let l8 = calculate_window_layout(&req("friday:window:left-half", 8)).unwrap();
        let r8 = calculate_window_layout(&req("friday:window:right-half", 8)).unwrap();
        assert_eq!(r8.bounds.left - l8.bounds.right, 8);
        assert_eq!(l8.bounds.left, -1325);
        assert_eq!(r8.bounds.right, -8);
    }

    #[test]
    fn size_cycle_and_reasonable_size_and_move_match_friday() {
        let widths: Vec<i32> = (0..3)
            .map(|stage| {
                calculate_window_layout(&WindowLayoutRequest {
                    displays: &SINGLE,
                    visible_bounds: PixelRect::new(100, 100, 700, 500),
                    command_id: "friday:window:left-half",
                    gap_dip: 0,
                    cycle: CycleMode::Sizes,
                    stage,
                    current_display_index: 0,
                    last_partition_command_id: None,
                    origin_display_index: None,
                })
                .unwrap()
                .bounds
                .width()
            })
            .collect();
        assert_eq!(widths, vec![960, 640, 1280]);

        let hidpi = [WorkArea {
            bounds: PixelRect::new(0, 0, 4000, 3000),
            dpi: 144,
        }];
        let reasonable = calculate_window_layout(&WindowLayoutRequest {
            displays: &hidpi,
            visible_bounds: PixelRect::new(100, 100, 700, 500),
            command_id: "friday:window:reasonable-size",
            gap_dip: 0,
            cycle: CycleMode::Off,
            stage: 0,
            current_display_index: 0,
            last_partition_command_id: None,
            origin_display_index: None,
        })
        .unwrap();
        assert_eq!(reasonable.bounds.width(), 1538);
        assert_eq!(reasonable.bounds.height(), 1350);

        let start = PixelRect::new(500, 300, 1100, 700);
        let larger = calculate_window_layout(&WindowLayoutRequest {
            displays: &SINGLE,
            visible_bounds: start,
            command_id: "friday:window:make-larger",
            gap_dip: 0,
            cycle: CycleMode::Off,
            stage: 0,
            current_display_index: 0,
            last_partition_command_id: None,
            origin_display_index: None,
        })
        .unwrap();
        let smaller = calculate_window_layout(&WindowLayoutRequest {
            displays: &SINGLE,
            visible_bounds: larger.bounds,
            command_id: "friday:window:make-smaller",
            gap_dip: 0,
            cycle: CycleMode::Off,
            stage: 0,
            current_display_index: 0,
            last_partition_command_id: None,
            origin_display_index: None,
        })
        .unwrap();
        assert_eq!(smaller.bounds, start);

        let moved = calculate_window_layout(&WindowLayoutRequest {
            displays: &SINGLE,
            visible_bounds: PixelRect::new(400, 300, 800, 600),
            command_id: "friday:window:move-left",
            gap_dip: 0,
            cycle: CycleMode::Off,
            stage: 0,
            current_display_index: 0,
            last_partition_command_id: None,
            origin_display_index: None,
        })
        .unwrap();
        assert_eq!(moved.bounds.left, 304);
    }

    #[test]
    fn all_33_commands_stay_inside_work_area() {
        let areas = [
            WorkArea {
                bounds: PixelRect::new(-1600, 0, 0, 900),
                dpi: 120,
            },
            WorkArea {
                bounds: PixelRect::new(0, 0, 1920, 1080),
                dpi: 96,
            },
        ];
        for cmd in ALL_WINDOW_COMMANDS {
            for gap in [0, 8, 1000] {
                for cycle in [CycleMode::Off, CycleMode::Sizes, CycleMode::Displays] {
                    for stage in 0..4 {
                        let res = calculate_window_layout(&WindowLayoutRequest {
                            displays: &areas,
                            visible_bounds: PixelRect::new(-1200, 100, -400, 550),
                            command_id: cmd.id,
                            gap_dip: gap,
                            cycle,
                            stage,
                            current_display_index: 0,
                            last_partition_command_id: None,
                            origin_display_index: Some(0),
                        })
                        .unwrap();
                        let work = areas[res.display_index].bounds;
                        assert!(res.bounds.width() > 0 && res.bounds.height() > 0);
                        assert!(
                            res.bounds.left >= work.left
                                && res.bounds.top >= work.top
                                && res.bounds.right <= work.right
                                && res.bounds.bottom <= work.bottom,
                            "{}: {:?} outside {:?}",
                            cmd.id,
                            res.bounds,
                            work
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn window_switch_helpers_match_friday() {
        assert_eq!(window_switch_step(0, -1, 5), 4);
        assert_eq!(window_switch_step(4, 1, 5), 0);
        assert_eq!(window_switch_number_key(0), Some('1'));
        assert_eq!(window_switch_number_key(9), Some('0'));
        assert_eq!(window_switch_number_key(10), None);
        assert_eq!(window_switch_index_of_number('1', 5), Some(0));
        assert_eq!(window_switch_index_of_number('0', 10), Some(9));
        assert_eq!(window_switch_index_of_number('0', 5), None);
    }

    #[test]
    fn action_memory_cycles_and_resets_on_drift() {
        let mut mem = WindowActionMemory::new(Some(std::time::Duration::from_secs(5)));
        let t0 = std::time::Instant::now();
        let initial = PixelRect::new(100, 100, 900, 700);

        let d0 = mem.decide(&1isize, initial, "friday:window:left-half", 0, 3, t0);
        assert_eq!(d0.stage, 0);
        assert!(!d0.can_restore);
        let snapped0 = PixelRect::new(0, 0, 960, 1080);
        mem.commit(1, snapped0, "friday:window:left-half", 0, d0, t0);

        // Repeat within 2px tolerance -> advances to stage 1 and preserves restore_bounds
        let d1 = mem.decide(
            &1,
            PixelRect::new(1, 0, 961, 1080),
            "friday:window:left-half",
            0,
            3,
            t0 + std::time::Duration::from_secs(1),
        );
        assert_eq!(d1.stage, 1);
        assert!(d1.can_restore);
        assert_eq!(d1.restore_bounds, initial);

        // Drift > 2px -> resets stage to 0 and clears restore eligibility
        let moved = PixelRect::new(50, 0, 1010, 1080);
        let d_drift = mem.decide(&1, moved, "friday:window:left-half", 0, 3, t0);
        assert_eq!(d_drift.stage, 0);
        assert!(!d_drift.can_restore);
        assert_eq!(d_drift.restore_bounds, moved);
    }
}
