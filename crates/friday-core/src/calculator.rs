//! Calculator expression evaluator, unit converter, and color card parser
//! for Friday's Launcher inline cards.

/// Result of evaluating a launcher query as a calculation or unit conversion.
#[derive(Clone, Debug, PartialEq)]
pub struct CalcCard {
    pub expression: String,
    pub answer: String,
    pub raw_answer: String,
    pub left_badge: String,
    pub right_badge: String,
    pub is_unit_conversion: bool,
}

/// Result of parsing a launcher query as a color literal (`#RRGGBB`, `#RRGGBBAA`, `rgb(...)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorCard {
    pub rgba: [u8; 4],
    pub hex: String,
    pub rgb: String,
    pub hsl: String,
    pub format_label: String,
}

pub fn try_evaluate_calc(query: &str, grouping: bool, allow_units: bool) -> Option<CalcCard> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    if allow_units && let Some(card) = try_unit_conversion(trimmed, grouping) {
        return Some(card);
    }

    // Only treat as math if it contains at least one operator and only math chars
    let has_op = trimmed
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '^' | '%' | '×' | '÷'));
    if !has_op {
        return None;
    }
    let normalized = trimmed.replace('×', "*").replace('÷', "/").replace(',', "");
    let value = eval_expr(&normalized)?;
    if !value.is_finite() {
        return None;
    }
    let raw = format_number(value, false);
    let formatted = format_number(value, grouping);
    Some(CalcCard {
        expression: trimmed.to_owned(),
        answer: formatted,
        raw_answer: raw,
        left_badge: "式".to_owned(),
        right_badge: "答え".to_owned(),
        is_unit_conversion: false,
    })
}

fn try_unit_conversion(s: &str, grouping: bool) -> Option<CalcCard> {
    let lower = s.to_ascii_lowercase();
    let (left, right) = lower
        .split_once(" to ")
        .or_else(|| lower.split_once(" in "))?;
    let left = left.trim();
    let target = right.trim();
    let num_end = left
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
        .unwrap_or(left.len());
    let val: f64 = left[..num_end].trim().parse().ok()?;
    let from = left[num_end..].trim();

    let (result, from_label, to_label) = match (from, target) {
        ("cm", "inch" | "in") => (val / 2.54, "cm", "inch"),
        ("inch" | "in", "cm") => (val * 2.54, "inch", "cm"),
        ("m", "ft") => (val * 3.280_839_9, "m", "ft"),
        ("ft", "m") => (val / 3.280_839_9, "ft", "m"),
        ("km", "mi" | "mile") => (val * 0.621_371_2, "km", "mi"),
        ("mi" | "mile", "km") => (val / 0.621_371_2, "mi", "km"),
        ("kg", "lb" | "lbs") => (val * 2.204_622_6, "kg", "lb"),
        ("lb" | "lbs", "kg") => (val / 2.204_622_6, "lb", "kg"),
        ("c" | "°c", "f" | "°f") => (val * 9.0 / 5.0 + 32.0, "°C", "°F"),
        ("f" | "°f", "c" | "°c") => ((val - 32.0) * 5.0 / 9.0, "°F", "°C"),
        ("px", "pt") => (val * 0.75, "px", "pt"),
        ("pt", "px") => (val / 0.75, "pt", "px"),
        ("gb", "mb") => (val * 1024.0, "GB", "MB"),
        ("mb", "gb") => (val / 1024.0, "MB", "GB"),
        _ => return None,
    };

    let raw = format_number(result, false);
    let formatted = format!("{} {to_label}", format_number(result, grouping));
    Some(CalcCard {
        expression: format!("{} {from_label}", format_number(val, grouping)),
        answer: formatted,
        raw_answer: raw,
        left_badge: from_label.to_owned(),
        right_badge: to_label.to_owned(),
        is_unit_conversion: true,
    })
}

pub fn try_parse_color(query: &str) -> Option<ColorCard> {
    let s = query.trim();
    if let Some(hex_body) = s.strip_prefix('#') {
        let (r, g, b, a) = match hex_body.len() {
            3 => {
                let d = |i| {
                    u8::from_str_radix(&hex_body[i..=i], 16)
                        .ok()
                        .map(|v| v * 17)
                };
                (d(0)?, d(1)?, d(2)?, 255)
            }
            6 => (
                u8::from_str_radix(&hex_body[0..2], 16).ok()?,
                u8::from_str_radix(&hex_body[2..4], 16).ok()?,
                u8::from_str_radix(&hex_body[4..6], 16).ok()?,
                255,
            ),
            8 => (
                u8::from_str_radix(&hex_body[0..2], 16).ok()?,
                u8::from_str_radix(&hex_body[2..4], 16).ok()?,
                u8::from_str_radix(&hex_body[4..6], 16).ok()?,
                u8::from_str_radix(&hex_body[6..8], 16).ok()?,
            ),
            _ => return None,
        };
        return Some(build_color_card([r, g, b, a], "HEX"));
    }
    None
}

fn build_color_card(rgba: [u8; 4], format_label: &str) -> ColorCard {
    let [r, g, b, a] = rgba;
    let hex = if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    };
    let rgb = if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgba({r}, {g}, {b}, {:.2})", f32::from(a) / 255.0)
    };
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let hsl = format!("hsl({h:.0}, {s:.0}%, {l:.0}%)");
    ColorCard {
        rgba,
        hex,
        rgb,
        hsl,
        format_label: format_label.to_owned(),
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-5 {
        return (0.0, 0.0, l * 100.0);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if (max - rf).abs() < 1e-5 {
        ((gf - bf) / d) % 6.0
    } else if (max - gf).abs() < 1e-5 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    } * 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    (h, s * 100.0, l * 100.0)
}

fn format_number(value: f64, grouping: bool) -> String {
    let rounded = (value * 1_000_000.0).round() / 1_000_000.0;
    let raw = if (rounded - rounded.trunc()).abs() < 1e-9 {
        format!("{:.0}", rounded)
    } else {
        let s = format!("{rounded:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    if !grouping {
        return raw;
    }
    let (sign, rest) = if let Some(r) = raw.strip_prefix('-') {
        ("-", r)
    } else {
        ("", raw.as_str())
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut out = String::new();
    let len = int_part.len();
    for (idx, ch) in int_part.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    match frac_part {
        Some(f) => format!("{sign}{out}.{f}"),
        None => format!("{sign}{out}"),
    }
}

// Simple recursive-descent arithmetic parser: + - * / % ^ and parentheses.
struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_add(&mut self) -> Option<f64> {
        let mut left = self.parse_mul()?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.pos += 1;
            let right = self.parse_mul()?;
            left = if op == b'+' {
                left + right
            } else {
                left - right
            };
        }
        Some(left)
    }

    fn parse_mul(&mut self) -> Option<f64> {
        let mut left = self.parse_pow()?;
        while let Some(op @ (b'*' | b'/' | b'%')) = self.peek() {
            self.pos += 1;
            let right = self.parse_pow()?;
            left = match op {
                b'*' => left * right,
                b'/' => left / right,
                _ => left % right,
            };
        }
        Some(left)
    }

    fn parse_pow(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_pow()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let val = self.parse_add()?;
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(val);
        }
        self.skip_ws();
        let start = self.pos;
        let mut has_dot = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() {
                self.pos += 1;
            } else if b == b'.' && !has_dot {
                has_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse()
            .ok()
    }
}

fn eval_expr(input: &str) -> Option<f64> {
    let mut p = Parser::new(input);
    let val = p.parse_add()?;
    p.skip_ws();
    (p.pos == p.bytes.len()).then_some(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_basic_math_with_grouping() {
        let card = try_evaluate_calc("1980*1.1", true, true).unwrap();
        assert_eq!(card.answer, "2,178");
        assert_eq!(card.raw_answer, "2178");
    }

    #[test]
    fn converts_units() {
        let card = try_evaluate_calc("10 inch to cm", true, true).unwrap();
        assert!(card.is_unit_conversion);
        assert_eq!(card.answer, "25.4 cm");
    }

    #[test]
    fn parses_hex_color() {
        let card = try_parse_color("#1F4E79").unwrap();
        assert_eq!(card.rgba, [0x1F, 0x4E, 0x79, 0xFF]);
        assert_eq!(card.hex, "#1F4E79");
    }
}
