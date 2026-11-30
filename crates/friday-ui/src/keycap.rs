//! Unified Keycap component (`DESIGN.md` §6 Keycap parity).

use rune::{El, LineCap, Path, Shape, TextStyle, canvas, el, row, text};

use crate::tokens::{FridayTheme, dim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeycapKind {
    Standard, // 18px
    Field,    // 16px
    Hero,     // 22px
    Hint,     // 15px
}

pub fn keycap(label: &str, kind: KeycapKind, t: &FridayTheme) -> El {
    let (h, pad_x, radius, font_sz) = match kind {
        KeycapKind::Standard => (18.0, 5.0, dim::RADIUS_KEYCAP, 11.0),
        KeycapKind::Field => (16.0, 4.0, 3.0, 11.0),
        KeycapKind::Hero => (22.0, 7.0, 4.0, 13.0),
        KeycapKind::Hint => (15.0, 4.0, 3.0, 10.0),
    };
    let is_single = label.chars().count() == 1;
    let mut box_el = el()
        .h(h)
        .min_w(h)
        .radius(radius)
        .fill(t.keycap_bg)
        .center();
    if !is_single {
        box_el = box_el.px(pad_x);
    }

    let content = if label == "↵" {
        // Draw crisp vector Return glyph matching DESIGN.md (rounded stroke, never blurred font glyph)
        let path = Path::new()
            .move_to([7.5, 1.5])
            .line_to([7.5, 5.5])
            .line_to([2.0, 5.5])
            .move_to([4.2, 3.3])
            .line_to([2.0, 5.5])
            .line_to([4.2, 7.7]);
        let shape = Shape::new()
            .view_box(9.0, 9.0)
            .stroke_path(&path, 1.2, LineCap::Round, t.text_secondary);
        canvas(shape).size(9.0, 9.0)
    } else {
        text(label)
            .font(TextStyle::new(font_sz, 500.0).lh(font_sz + 2.0))
            .color(t.text_secondary)
    };
    box_el.child(content)
}

pub fn keycap_row(keys: &[String], kind: KeycapKind, t: &FridayTheme) -> El {
    let mut r = row().gap(3.0).center_y();
    for k in keys {
        r = r.child(keycap(k, kind, t));
    }
    r
}
