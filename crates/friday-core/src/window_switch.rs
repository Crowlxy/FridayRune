//! Flow and placement for the Windows-style switcher.

pub const COMMAND_ID: &str = "friday:switch-windows";
pub const GAP: f64 = 26.0;
pub const PAD_X: f64 = 58.0;
pub const PAD_Y: f64 = 16.0;
pub const HEADER_HEIGHT: f64 = 52.0;
pub const FOOTER_HEIGHT: f64 = 30.0;
pub const TITLE_HEIGHT: f64 = 40.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CardSlot {
    pub page: usize,
    pub row: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
}

#[derive(Debug)]
pub struct FlowLayout {
    pub thumb_height: f64,
    pub page_count: usize,
    pub content_height: f64,
    pub slots: Vec<CardSlot>,
}

impl FlowLayout {
    pub fn nearest_in_row(&self, index: usize, delta: isize) -> Option<usize> {
        let from = self.slots.get(index)?;
        let row = from.row.checked_add_signed(delta)?;
        let center = from.x + from.width / 2.0;
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.page == from.page && slot.row == row)
            .min_by(|(_, a), (_, b)| {
                let distance = |s: &CardSlot| (s.x + s.width / 2.0 - center).abs();
                distance(a).total_cmp(&distance(b))
            })
            .map(|(idx, _)| idx)
    }
}

pub fn flow(aspects: &[f64], width: f64, height: f64) -> FlowLayout {
    let floor = arrange(aspects, width, height, 96.0);
    if floor.page_count > 1 {
        return floor;
    }
    (100..=188)
        .rev()
        .step_by(4)
        .map(|thumb| arrange(aspects, width, height, f64::from(thumb)))
        .find(|layout| layout.page_count == 1)
        .unwrap_or(floor)
}

fn arrange(aspects: &[f64], width: f64, height: f64, thumb: f64) -> FlowLayout {
    let card_height = TITLE_HEIGHT + thumb;
    let rows_per_page = (((height + GAP) / (card_height + GAP)) as usize).max(1);
    let widths: Vec<_> = aspects
        .iter()
        .map(|&aspect| {
            let aspect = if aspect > 0.0 { aspect } else { 1.6 };
            width.min((aspect.clamp(0.6, 1.9) * thumb).round_ties_even())
        })
        .collect();
    let mut slots = Vec::with_capacity(widths.len());
    let mut row_count = 0;
    let mut start = 0;
    while start < widths.len() {
        let mut end = start + 1;
        let mut used = widths[start];
        while end < widths.len() && used + GAP + widths[end] <= width {
            used += GAP + widths[end];
            end += 1;
        }
        let row = row_count % rows_per_page;
        let mut x = (width - used) / 2.0;
        for &width in &widths[start..end] {
            slots.push(CardSlot {
                page: row_count / rows_per_page,
                row,
                x,
                y: row as f64 * (card_height + GAP),
                width,
            });
            x += width + GAP;
        }
        row_count += 1;
        start = end;
    }
    let rows = row_count.clamp(1, rows_per_page);
    FlowLayout {
        thumb_height: thumb,
        page_count: row_count.div_ceil(rows_per_page).max(1),
        content_height: rows as f64 * card_height + (rows - 1) as f64 * GAP,
        slots,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_rows_and_pages_match_the_reference_dimensions() {
        let one = flow(&[1.6], 1500.0, 760.0);
        assert_eq!(one.thumb_height, 188.0);
        assert_eq!(one.slots[0].x, 599.5);
        assert_eq!(one.slots[0].width, 301.0);

        let many = flow(&[1.6; 28], 1497.0, 760.0);
        assert_eq!(many.page_count, 1);
        assert_eq!(many.thumb_height, 116.0);
        assert_eq!(many.nearest_in_row(0, 1), Some(7));

        let pages = flow(&[1.6; 28], 320.0, 200.0);
        assert_eq!(pages.thumb_height, 96.0);
        assert_eq!(pages.page_count, 28);
        assert_eq!(pages.nearest_in_row(0, 1), None);
    }
}
