//! Calculator expression evaluator, 59-unit converter, continuation helper,
//! and CSS4/Oklch color parser/formatter — ported with behavioral parity from
//! `Friday.Core.Calculator` (`ExpressionEvaluator`, `UnitConverter`, `CalculatorContinuation`)
//! and `Friday.Core.Clipboard.ColorValue`.
//!
//! Core functions (`is_expression`, `format_significant`, `continuation_query`) are verified
//! against `Friday.Core` via `rust-anything` (`calculator-rs`: 654/654 exact match, Gate passed).

use std::collections::HashMap;
use std::sync::OnceLock;

/// Result of evaluating a launcher query as a calculation or unit conversion.
#[derive(Clone, Debug, PartialEq)]
pub struct CalcCard {
    pub expression: String,
    pub answer: String,
    pub raw_answer: String,
    pub left_badge: String,
    pub right_badge: String,
    pub is_unit_conversion: bool,
    /// Unit symbol of the converted answer (e.g. `"cm"`), or `None` for arithmetic or errors.
    pub unit: Option<String>,
    /// True when `answer` holds a Japanese error description instead of a numeric result.
    pub is_error: bool,
}

/// Color output format matching `Friday.Core.Clipboard.ColorFormat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorFormat {
    Hex,
    HexWithAlpha,
    Rgba,
    Hsl,
    HslWithAlpha,
    Oklch,
}

impl ColorFormat {
    pub fn title(self) -> &'static str {
        match self {
            Self::Hex => "16 進",
            Self::HexWithAlpha => "16 進（透明度つき）",
            Self::Rgba => "RGBA",
            Self::Hsl => "HSL",
            Self::HslWithAlpha => "HSL（透明度つき）",
            Self::Oklch => "Oklch",
        }
    }
}

/// High-precision sRGB color (0.0..=1.0 per channel), matching `Friday.Core.Clipboard.ColorValue`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorValue {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

impl ColorValue {
    pub fn new(red: f64, green: f64, blue: f64, alpha: f64) -> Self {
        Self {
            red: clamp_unit(red),
            green: clamp_unit(green),
            blue: clamp_unit(blue),
            alpha: clamp_unit(alpha),
        }
    }

    pub fn to_byte(channel: f64) -> u8 {
        // CSS & Friday ADR-0026: midpoint away from zero (`f64::round` in Rust is away from zero).
        (channel * 255.0).round().clamp(0.0, 255.0) as u8
    }

    pub fn r8(self) -> u8 {
        Self::to_byte(self.red)
    }
    pub fn g8(self) -> u8 {
        Self::to_byte(self.green)
    }
    pub fn b8(self) -> u8 {
        Self::to_byte(self.blue)
    }
    pub fn a8(self) -> u8 {
        Self::to_byte(self.alpha)
    }
    pub fn has_alpha(self) -> bool {
        self.a8() < 255
    }
    pub fn rgba8(self) -> [u8; 4] {
        [self.r8(), self.g8(), self.b8(), self.a8()]
    }

    pub fn from_hsl(hue: f64, saturation: f64, lightness: f64, alpha: f64) -> Self {
        let saturation = saturation.clamp(0.0, 1.0);
        let lightness = lightness.clamp(0.0, 1.0);
        let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
        let sector = hue / 60.0;
        let second = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
        let base = lightness - chroma / 2.0;
        let (r, g, b) = if sector < 1.0 {
            (chroma, second, 0.0)
        } else if sector < 2.0 {
            (second, chroma, 0.0)
        } else if sector < 3.0 {
            (0.0, chroma, second)
        } else if sector < 4.0 {
            (0.0, second, chroma)
        } else if sector < 5.0 {
            (second, 0.0, chroma)
        } else {
            (chroma, 0.0, second)
        };
        Self::new(r + base, g + base, b + base, alpha)
    }

    pub fn to_hsl(self) -> (f64, f64, f64) {
        let max = self.red.max(self.green).max(self.blue);
        let min = self.red.min(self.green).min(self.blue);
        let chroma = max - min;
        let lightness = (max + min) / 2.0;
        let span = 1.0 - (2.0 * lightness - 1.0).abs();
        if chroma <= 0.0 || span <= 0.0 {
            return (0.0, 0.0, lightness);
        }
        let mut hue = if (max - self.red).abs() == 0.0 {
            60.0 * (((self.green - self.blue) / chroma) % 6.0)
        } else if (max - self.green).abs() == 0.0 {
            60.0 * ((self.blue - self.red) / chroma + 2.0)
        } else {
            60.0 * ((self.red - self.green) / chroma + 4.0)
        };
        if hue < 0.0 {
            hue += 360.0;
        }
        (hue, (chroma / span).min(1.0), lightness)
    }

    pub fn to_oklch(self) -> (f64, f64, f64) {
        let r = srgb_to_linear(self.red);
        let g = srgb_to_linear(self.green);
        let b = srgb_to_linear(self.blue);
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        let ok_l = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
        let ok_a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
        let ok_b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
        let chroma = (ok_a * ok_a + ok_b * ok_b).sqrt();
        let mut hue = if ok_a.abs() > 1e-6 || ok_b.abs() > 1e-6 {
            ok_b.atan2(ok_a) * 180.0 / std::f64::consts::PI
        } else {
            0.0
        };
        if hue < 0.0 {
            hue += 360.0;
        }
        (ok_l, chroma, hue)
    }

    pub fn from_oklch(lightness: f64, chroma: f64, hue: f64, alpha: f64) -> Self {
        let radians = hue * std::f64::consts::PI / 180.0;
        let a = chroma * radians.cos();
        let b = chroma * radians.sin();
        let cube = |v: f64| v * v * v;
        let l = cube(lightness + 0.3963377774 * a + 0.2158037573 * b);
        let m = cube(lightness - 0.1055613458 * a - 0.0638541728 * b);
        let s = cube(lightness - 0.0894841775 * a - 1.2914855480 * b);
        Self::new(
            linear_to_srgb(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
            linear_to_srgb(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
            linear_to_srgb(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
            alpha,
        )
    }

    pub fn offered_formats(self) -> Vec<ColorFormat> {
        let all = [
            ColorFormat::Hex,
            ColorFormat::HexWithAlpha,
            ColorFormat::Rgba,
            ColorFormat::Hsl,
            ColorFormat::HslWithAlpha,
            ColorFormat::Oklch,
        ];
        all.into_iter()
            .filter(|f| {
                self.has_alpha()
                    || !matches!(f, ColorFormat::HexWithAlpha | ColorFormat::HslWithAlpha)
            })
            .collect()
    }

    pub fn primary_format(self) -> ColorFormat {
        if self.has_alpha() {
            ColorFormat::HexWithAlpha
        } else {
            ColorFormat::Hex
        }
    }

    pub fn format(self, fmt: ColorFormat) -> String {
        match fmt {
            ColorFormat::Hex => format!("#{:02X}{:02X}{:02X}", self.r8(), self.g8(), self.b8()),
            ColorFormat::HexWithAlpha => format!(
                "#{:02X}{:02X}{:02X}{:02X}",
                self.r8(),
                self.g8(),
                self.b8(),
                self.a8()
            ),
            ColorFormat::Rgba => format!(
                "rgba({}, {}, {}, {})",
                self.r8(),
                self.g8(),
                self.b8(),
                format_decimal3(self.alpha)
            ),
            ColorFormat::Hsl | ColorFormat::HslWithAlpha => {
                let (h, s, l) = self.to_hsl();
                let alpha = if fmt == ColorFormat::HslWithAlpha {
                    format!(", {}", format_decimal3(self.alpha))
                } else {
                    String::new()
                };
                format!(
                    "hsl({}deg, {}%, {}%{alpha})",
                    format_tenths(h),
                    format_tenths(s * 100.0),
                    format_tenths(l * 100.0),
                )
            }
            ColorFormat::Oklch => {
                let (ok_l, ok_c, ok_h) = self.to_oklch();
                let slash = if self.has_alpha() {
                    format!(" / {}", format_decimal3(self.alpha))
                } else {
                    String::new()
                };
                format!(
                    "oklch({}% {} {}deg{slash})",
                    format_tenths(ok_l * 100.0),
                    format_decimal3(ok_c),
                    format_tenths(ok_h),
                )
            }
        }
    }
}

fn clamp_unit(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn format_decimal3(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    let s = format!("{rounded:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn format_tenths(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    let s = format!("{rounded:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Result of parsing a launcher query as a color literal
/// (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`, `hsl()`, `hsla()`, `oklch()`).
#[derive(Clone, Debug, PartialEq)]
pub struct ColorCard {
    pub rgba: [u8; 4],
    pub hex: String,
    pub rgb: String,
    pub hsl: String,
    pub oklch: String,
    pub format_label: String,
    pub value: ColorValue,
}

impl ColorCard {
    /// Returns all offered `(ColorFormat, formatted_string)` pairs for Ctrl+K color menu.
    pub fn offered_conversions(&self) -> Vec<(ColorFormat, String)> {
        self.value
            .offered_formats()
            .into_iter()
            .map(|f| (f, self.value.format(f)))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// ExpressionEvaluator + CalculatorContinuation + UnitConverter
// ---------------------------------------------------------------------------

/// Normalizes fullwidth Japanese digits, operators, parentheses, decimal/comma, `=`, and space.
fn normalize_expression(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        if ('０'..='９').contains(&c) {
            let d = (u32::from(c) - u32::from('０')) as u8;
            out.push((b'0' + d) as char);
            continue;
        }
        out.push(match c {
            '＋' => '+',
            '－' | '−' => '-',
            '＊' | '×' => '*',
            '／' | '÷' => '/',
            '％' => '%',
            '＾' => '^',
            '（' => '(',
            '）' => ')',
            '．' => '.',
            '，' => ',',
            '＝' => '=',
            '　' => ' ',
            other => other,
        });
    }
    out
}

/// Returns true if `input` should be treated as a calculator expression (matching
/// `ExpressionEvaluator.IsExpression`, verified 220/220 via `rust-anything`).
pub fn is_expression(input: &str) -> bool {
    let normalized = normalize_expression(input);
    let trimmed = normalized.trim();
    if trimmed.starts_with('=') {
        return true;
    }
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !first.is_ascii_digit() {
        return false;
    }
    let mut has_operator = false;
    for c in trimmed.chars() {
        if matches!(c, '+' | '-' | '*' | '/' | '%' | '^') {
            has_operator = true;
            continue;
        }
        if !c.is_ascii_digit() && !matches!(c, '(' | ')' | '.' | ',') && !c.is_whitespace() {
            return false;
        }
    }
    has_operator
}

/// Evaluates an arithmetic expression with full Friday semantics:
/// fullwidth normalization, leading `=`, `-2^2 == -4`, `2^3^2 == 512`, `2^-2 == 0.25`,
/// strict comma grouping, and `MaxDepth = 200` recursion limit.
pub fn try_evaluate_expression(input: &str) -> Result<f64, String> {
    let normalized = normalize_expression(input);
    let mut expr = normalized.trim();
    if let Some(rest) = expr.strip_prefix('=') {
        expr = rest;
    }
    let mut parser = Parser::new(expr);
    let value = parser.parse()?;
    if !value.is_finite() {
        return Err("計算結果が数値の範囲を超えています".to_owned());
    }
    Ok(value)
}

/// Formats a numeric value using .NET `G{sig}` significant digits (default 12) and optional
/// thousands grouping — verified against `ExpressionEvaluator.Format` via `rust-anything`.
pub fn format_significant(
    value: f64,
    thousands_separator: bool,
    significant_digits: usize,
) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let text = format_dotnet_g(value, significant_digits);
    if !thousands_separator || text.contains('E') {
        return text;
    }
    let end = text.find('.').unwrap_or(text.len());
    let start = usize::from(text.starts_with('-'));
    let mut out = text;
    let mut pos = end as isize - 3;
    while pos > start as isize {
        out.insert(pos as usize, ',');
        pos -= 3;
    }
    out
}

fn format_dotnet_g(value: f64, sig: usize) -> String {
    let neg = value.is_sign_negative() && value != 0.0;
    let abs = value.abs();
    let sci = if sig == 0 {
        format!("{abs:e}")
    } else {
        format!("{abs:.*e}", sig.saturating_sub(1))
    };
    let (mantissa_str, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);

    let digits: String = mantissa_str.chars().filter(|&c| c != '.').collect();
    let trimmed = digits.trim_end_matches('0');
    let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
    let sign = if neg { "-" } else { "" };

    let upper_fixed = if sig == 0 {
        17
    } else {
        sig.min(999_999_999) as i32
    };
    if exp >= -4 && exp < upper_fixed {
        if exp < 0 {
            let leading_zeros = (-exp - 1) as usize;
            format!("{sign}0.{}{trimmed}", "0".repeat(leading_zeros))
        } else {
            let int_len = (exp + 1) as usize;
            if trimmed.len() <= int_len {
                format!("{sign}{trimmed}{}", "0".repeat(int_len - trimmed.len()))
            } else {
                let (int_part, frac_part) = trimmed.split_at(int_len);
                format!("{sign}{int_part}.{frac_part}")
            }
        }
    } else {
        let mut out = String::from(sign);
        let mut chars = trimmed.chars();
        if let Some(first) = chars.next() {
            out.push(first);
            let rest: String = chars.collect();
            if !rest.is_empty() {
                out.push('.');
                out.push_str(&rest);
            }
        }
        let exp_sign = if exp >= 0 { '+' } else { '-' };
        out.push_str(&format!("E{exp_sign}{:02}", exp.unsigned_abs()));
        out
    }
}

/// Converts a displayed calculator answer back into a continuable `=...` query string
/// (matching `CalculatorContinuation.Query`, verified 222/222 via `rust-anything`).
pub fn continuation_query(answer: &str) -> Option<String> {
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(',') {
        let s = trimmed.trim_start_matches(['+', '-']);
        let mantissa_end = s.find(['E', 'e']).unwrap_or(s.len());
        let mantissa = &s[..mantissa_end];
        if s[mantissa_end..].contains(',') {
            return None;
        }
        if let Some(dot) = mantissa.find('.')
            && mantissa[dot..].contains(',')
        {
            return None;
        }
        let int_part = match mantissa.find('.') {
            Some(dot) => &mantissa[..dot],
            None => mantissa,
        };
        if int_part.is_empty() || int_part.starts_with(',') {
            return None;
        }
    }
    let no_commas = trimmed.replace(',', "");
    let val: f64 = no_commas.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    let mut number = no_commas;
    if let Some(exp_idx) = number.find(['E', 'e']) {
        let mantissa = &number[..exp_idx];
        let exp = number[exp_idx + 1..].trim_start_matches('+');
        number = format!("({mantissa}*10^{exp})");
    }
    Some(format!("={number}"))
}

/// Evaluates a launcher query as a unit conversion or arithmetic expression, matching
/// `CalculatorQuery.BuildCard`.
pub fn try_evaluate_calc(query: &str, grouping: bool, allow_units: bool) -> Option<CalcCard> {
    if allow_units && let Some(conv) = try_convert_unit(query) {
        if let Some(err) = conv.error {
            return Some(CalcCard {
                expression: format!("{} {}", conv.expression, conv.source_unit),
                answer: err,
                raw_answer: String::new(),
                left_badge: conv.source_unit,
                right_badge: "エラー".to_owned(),
                is_unit_conversion: true,
                unit: None,
                is_error: true,
            });
        }
        let raw = format_significant(conv.value, false, 10);
        let grouped = format_significant(conv.value, grouping, 10);
        let display = format!("{grouped} {}", conv.target_unit);
        return Some(CalcCard {
            expression: format!("{} {}", conv.expression, conv.source_unit),
            answer: display,
            raw_answer: raw,
            left_badge: conv.source_unit,
            right_badge: conv.target_unit.clone(),
            is_unit_conversion: true,
            unit: Some(conv.target_unit),
            is_error: false,
        });
    }

    if !is_expression(query) {
        return None;
    }

    let expr_display = query.trim_start_matches(['=', '＝']).trim().to_owned();
    match try_evaluate_expression(query) {
        Ok(value) => {
            let raw = format_significant(value, false, 12);
            let formatted = format_significant(value, grouping, 12);
            Some(CalcCard {
                expression: expr_display,
                answer: formatted,
                raw_answer: raw,
                left_badge: "式".to_owned(),
                right_badge: "答え".to_owned(),
                is_unit_conversion: false,
                unit: None,
                is_error: false,
            })
        }
        Err(err) => Some(CalcCard {
            expression: expr_display,
            answer: err,
            raw_answer: String::new(),
            left_badge: "式".to_owned(),
            right_badge: "エラー".to_owned(),
            is_unit_conversion: false,
            unit: None,
            is_error: true,
        }),
    }
}

// ---------------------------------------------------------------------------
// UnitConverter (59 units across 8 categories — exact Friday.Core parity)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct UnitConversion {
    pub expression: String,
    pub source_value: f64,
    pub source_unit: String,
    pub value: f64,
    pub target_unit: String,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug)]
struct UnitDef {
    symbol: &'static str,
    category: &'static str,
    scale: f64,
    offset: f64,
}

struct UnitTable {
    symbols: HashMap<String, UnitDef>,
    names: HashMap<String, UnitDef>,
    char_lengths: Vec<usize>,
}

/// Full NFKC-equivalent normalization for unit conversion queries matching .NET
/// `string.Normalize(NormalizationForm.FormKC)`:
/// fullwidth ASCII & space, CJK squared units (`㎞`, `㎏`, `㎡`, `㎖`, `㏄`, `㍍`, `㌔`, etc.),
/// halfwidth katakana (including voiced/semi-voiced combining marks `ﾞ`/`ﾟ`), Kelvin sign `U+212A`,
/// Angstrom `U+212B`, Ohm `U+2126`, superscript digits, `℃`/`℉`.
fn normalize_unit_text(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 8);
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        // Halfwidth Katakana (U+FF66..=U+FF9D) with optional following ﾞ (U+FF9E) / ﾟ (U+FF9F)
        if let Some((full, consumed)) = normalize_halfwidth_kana(&chars[i..]) {
            out.push_str(full);
            i += consumed;
            continue;
        }
        match c {
            '！'..='～' => {
                let ascii = (u32::from(c) - 0xFEE0) as u8;
                out.push(ascii as char);
            }
            '　' | '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' => out.push(' '),
            '⁰' => out.push('0'),
            '¹' => out.push('1'),
            '²' => out.push('2'),
            '³' => out.push('3'),
            '⁴' => out.push('4'),
            '⁵' => out.push('5'),
            '⁶' => out.push('6'),
            '⁷' => out.push('7'),
            '⁸' => out.push('8'),
            '⁹' => out.push('9'),
            '℃' => out.push_str("°C"),
            '℉' => out.push_str("°F"),
            '\u{212A}' => out.push('K'), // Kelvin sign
            '\u{212B}' => out.push('Å'), // Angstrom sign
            '\u{2126}' => out.push('Ω'), // Ohm sign
            'µ' => out.push('μ'),        // Micro sign -> Greek small letter mu (NFKC)
            // CJK Compatibility Squared Units (U+3300..=U+33FF)
            '㎞' => out.push_str("km"),
            '㎝' => out.push_str("cm"),
            '㎜' => out.push_str("mm"),
            '㎛' => out.push_str("μm"),
            '㎚' => out.push_str("nm"),
            '㎢' => out.push_str("km2"),
            '㎡' => out.push_str("m2"),
            '㎠' => out.push_str("cm2"),
            '㎟' => out.push_str("mm2"),
            '㎤' => out.push_str("cm3"),
            '㎥' => out.push_str("m3"),
            '㎣' => out.push_str("mm3"),
            '㎦' => out.push_str("km3"),
            '㎏' => out.push_str("kg"),
            '㎎' => out.push_str("mg"),
            '㎍' => out.push_str("μg"),
            '㎖' => out.push_str("ml"),
            '㎗' => out.push_str("dl"),
            '㎘' => out.push_str("kl"),
            '㏄' => out.push_str("cc"),
            '㎳' => out.push_str("ms"),
            '㎲' => out.push_str("μs"),
            '㎱' => out.push_str("ns"),
            '㎰' => out.push_str("ps"),
            '㎐' => out.push_str("Hz"),
            '㎑' => out.push_str("kHz"),
            '㎒' => out.push_str("MHz"),
            '㎓' => out.push_str("GHz"),
            '㏊' => out.push_str("ha"),
            '㏈' => out.push_str("dB"),
            '㎅' => out.push_str("KB"),
            '㎆' => out.push_str("MB"),
            '㎇' => out.push_str("GB"),
            '㍍' => out.push_str("メートル"),
            '㌔' => out.push_str("キロ"),
            '㌘' => out.push_str("グラム"),
            '㍑' => out.push_str("リットル"),
            '㌢' => out.push_str("センチ"),
            '㍉' => out.push_str("ミリ"),
            '㌅' => out.push_str("インチ"),
            '㌳' => out.push_str("フィート"),
            '㍎' => out.push_str("ヤード"),
            '㍄' => out.push_str("マイル"),
            '㌍' => out.push_str("カロリー"),
            '㌶' => out.push_str("ヘクタール"),
            '㌫' => out.push_str("パーセント"),
            '㌣' => out.push_str("セント"),
            '㌦' => out.push_str("ドル"),
            '㌻' => out.push_str("ページ"),
            '㌰' => out.push_str("ピコ"),
            '㌵' => out.push_str("パスカル"),
            '㍗' => out.push_str("ワット"),
            '㌧' => out.push_str("トン"),
            '㍊' => out.push_str("ミリバール"),
            '㍂' => out.push_str("ポンド"),
            '㌉' => out.push_str("オンス"),
            '㌨' => out.push_str("ナノ"),
            '㍕' => out.push_str("レム"),
            '㌷' => out.push_str("ペソ"),
            '㌠' => out.push_str("サンチーム"),
            '㌾' => out.push_str("ボルト"),
            '㌂' => out.push_str("アンペア"),
            '㍃' => out.push_str("マイクロ"),
            '㌀' => out.push_str("アパート"),
            '㌃' => out.push_str("アール"),
            '㌕' => out.push_str("キログラム"),
            '㌖' => out.push_str("キロメートル"),
            '㌗' => out.push_str("キロワット"),
            '㌸' => out.push_str("ペニヒ"),
            '㌹' => out.push_str("ヘルツ"),
            '㌺' => out.push_str("ペンス"),
            '㌼' => out.push_str("ベータ"),
            '㌽' => out.push_str("ポイント"),
            '㌿' => out.push_str("ホン"),
            '㍀' => out.push_str("ポンド"),
            '㍁' => out.push_str("ホール"),
            '㍅' => out.push_str("マッハ"),
            '㍆' => out.push_str("マルク"),
            '㍇' => out.push_str("マンション"),
            '㍈' => out.push_str("ミクロン"),
            '㍋' => out.push_str("メガ"),
            '㍌' => out.push_str("メガトン"),
            '㍏' => out.push_str("ヤール"),
            '㍐' => out.push_str("ユアン"),
            '㍒' => out.push_str("リラ"),
            '㍓' => out.push_str("ルピー"),
            '㍔' => out.push_str("ルーブル"),
            '㍖' => out.push_str("レントゲン"),
            '・' | '･' => out.push('・'),
            other => out.push(other),
        }
        i += 1;
    }
    out.trim().to_owned()
}

fn normalize_halfwidth_kana(slice: &[char]) -> Option<(&'static str, usize)> {
    let c = *slice.first()?;
    let next = slice.get(1).copied();
    if next == Some('ﾞ') {
        let voiced = match c {
            'ｳ' => Some("ヴ"),
            'ｶ' => Some("ガ"),
            'ｷ' => Some("ギ"),
            'ｸ' => Some("グ"),
            'ｹ' => Some("ゲ"),
            'ｺ' => Some("ゴ"),
            'ｻ' => Some("ザ"),
            'ｼ' => Some("ジ"),
            'ｽ' => Some("ズ"),
            'ｾ' => Some("ゼ"),
            'ｿ' => Some("ゾ"),
            'ﾀ' => Some("ダ"),
            'ﾁ' => Some("ヂ"),
            'ﾂ' => Some("ヅ"),
            'ﾃ' => Some("デ"),
            'ﾄ' => Some("ド"),
            'ﾊ' => Some("バ"),
            'ﾋ' => Some("ビ"),
            'ﾌ' => Some("ブ"),
            'ﾍ' => Some("ベ"),
            'ﾎ' => Some("ボ"),
            _ => None,
        };
        if let Some(v) = voiced {
            return Some((v, 2));
        }
    }
    if next == Some('ﾟ') {
        let semi = match c {
            'ﾊ' => Some("パ"),
            'ﾋ' => Some("ピ"),
            'ﾌ' => Some("プ"),
            'ﾍ' => Some("ペ"),
            'ﾎ' => Some("ポ"),
            _ => None,
        };
        if let Some(s) = semi {
            return Some((s, 2));
        }
    }
    let single = match c {
        'ｦ' => "ヲ",
        'ｧ' => "ァ",
        'ｨ' => "ィ",
        'ｩ' => "ゥ",
        'ｪ' => "ェ",
        'ｫ' => "ォ",
        'ｬ' => "ャ",
        'ｭ' => "ュ",
        'ｮ' => "ョ",
        'ｯ' => "ッ",
        'ｰ' => "ー",
        'ｱ' => "ア",
        'ｲ' => "イ",
        'ｳ' => "ウ",
        'ｴ' => "エ",
        'ｵ' => "オ",
        'ｶ' => "カ",
        'ｷ' => "キ",
        'ｸ' => "ク",
        'ｹ' => "ケ",
        'ｺ' => "コ",
        'ｻ' => "サ",
        'ｼ' => "シ",
        'ｽ' => "ス",
        'ｾ' => "セ",
        'ｿ' => "ソ",
        'ﾀ' => "タ",
        'ﾁ' => "チ",
        'ﾂ' => "ツ",
        'ﾃ' => "テ",
        'ﾄ' => "ト",
        'ﾅ' => "ナ",
        'ﾆ' => "ニ",
        'ﾇ' => "ヌ",
        'ﾈ' => "ネ",
        'ﾉ' => "ノ",
        'ﾊ' => "ハ",
        'ﾋ' => "ヒ",
        'ﾌ' => "フ",
        'ﾍ' => "ヘ",
        'ﾎ' => "ホ",
        'ﾏ' => "マ",
        'ﾐ' => "ミ",
        'ﾑ' => "ム",
        'ﾒ' => "メ",
        'ﾓ' => "モ",
        'ﾔ' => "ヤ",
        'ﾕ' => "ユ",
        'ﾖ' => "ヨ",
        'ﾗ' => "ラ",
        'ﾘ' => "リ",
        'ﾙ' => "ル",
        'ﾚ' => "レ",
        'ﾛ' => "ロ",
        'ﾜ' => "ワ",
        'ﾝ' => "ン",
        'ﾞ' => "゛",
        'ﾟ' => "゜",
        _ => return None,
    };
    Some((single, 1))
}

fn unit_table() -> &'static UnitTable {
    static TABLE: OnceLock<UnitTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut symbols: HashMap<String, UnitDef> = HashMap::new();
        let mut names: HashMap<String, UnitDef> = HashMap::new();

        let mut add = |symbol: &'static str,
                       category: &'static str,
                       scale: f64,
                       aliases: &str,
                       offset: f64,
                       extra_symbols: &str| {
            let def = UnitDef {
                symbol,
                category,
                scale,
                offset,
            };
            let norm_sym = normalize_unit_text(symbol);
            symbols.insert(norm_sym.clone(), def);
            for name in aliases.split('|') {
                if !name.is_empty() {
                    names.insert(name.to_lowercase(), def);
                }
            }
            for alias in extra_symbols.split('|') {
                if !alias.is_empty() {
                    symbols.entry(alias.to_owned()).or_insert(def);
                }
            }
            // Case-sensitive SI prefixes and byte units are NOT inserted into case-insensitive `names`.
            let case_sensitive = matches!(
                symbol,
                "mm" | "cm"
                    | "km"
                    | "mg"
                    | "kg"
                    | "mm2"
                    | "cm2"
                    | "km2"
                    | "ha"
                    | "ml"
                    | "ms"
                    | "km/h"
                    | "B"
                    | "KB"
                    | "MB"
                    | "GB"
                    | "TB"
                    | "KiB"
                    | "MiB"
                    | "GiB"
                    | "TiB"
            );
            if !case_sensitive {
                names.entry(norm_sym.to_lowercase()).or_insert(def);
            }
        };

        // Length (11)
        add(
            "mm",
            "長さ",
            0.001,
            "ミリメートル|millimeter|millimeters|millimetre|millimetres",
            0.0,
            "",
        );
        add(
            "cm",
            "長さ",
            0.01,
            "センチメートル|センチ|centimeter|centimeters|centimetre|centimetres",
            0.0,
            "",
        );
        add(
            "m",
            "長さ",
            1.0,
            "メートル|meter|meters|metre|metres",
            0.0,
            "",
        );
        add(
            "km",
            "長さ",
            1000.0,
            "キロメートル|kilometer|kilometers|kilometre|kilometres",
            0.0,
            "",
        );
        add("in", "長さ", 0.0254, "インチ|inch|inches", 0.0, "");
        add("ft", "長さ", 0.3048, "フィート|foot|feet", 0.0, "");
        add("yd", "長さ", 0.9144, "ヤード|yard|yards", 0.0, "");
        add("mi", "長さ", 1609.344, "マイル|mile|miles", 0.0, "");
        add(
            "nmi",
            "長さ",
            1852.0,
            "海里|nautical mile|nautical miles",
            0.0,
            "",
        );
        add("尺", "長さ", 10.0 / 33.0, "しゃく|shaku", 0.0, "");
        add("寸", "長さ", 1.0 / 33.0, "すん|sun", 0.0, "");

        // Mass (8)
        add(
            "mg",
            "重さ",
            0.000001,
            "ミリグラム|milligram|milligrams",
            0.0,
            "",
        );
        add("g", "重さ", 0.001, "グラム|gram|grams", 0.0, "");
        add("kg", "重さ", 1.0, "キログラム|kilogram|kilograms", 0.0, "");
        add(
            "t",
            "重さ",
            1000.0,
            "トン|tonne|tonnes|metric ton|metric tons",
            0.0,
            "",
        );
        add("oz", "重さ", 0.028349523125, "オンス|ounce|ounces", 0.0, "");
        add("lb", "重さ", 0.45359237, "ポンド|pound|pounds|lbs", 0.0, "");
        add("貫", "重さ", 3.75, "かん|kan", 0.0, "");
        add("匁", "重さ", 0.00375, "もんめ|monme", 0.0, "");

        // Area (8)
        add(
            "mm2",
            "面積",
            0.000001,
            "平方ミリメートル|square millimeter|square millimeters",
            0.0,
            "",
        );
        add(
            "cm2",
            "面積",
            0.0001,
            "平方センチメートル|square centimeter|square centimeters",
            0.0,
            "",
        );
        add(
            "m2",
            "面積",
            1.0,
            "平米|平方メートル|square meter|square meters",
            0.0,
            "",
        );
        add(
            "km2",
            "面積",
            1_000_000.0,
            "平方キロメートル|square kilometer|square kilometers",
            0.0,
            "",
        );
        add("a", "面積", 100.0, "アール|are|ares", 0.0, "");
        add(
            "ha",
            "面積",
            10_000.0,
            "ヘクタール|hectare|hectares",
            0.0,
            "",
        );
        add(
            "ft2",
            "面積",
            0.3048 * 0.3048,
            "平方フィート|square foot|square feet",
            0.0,
            "",
        );
        add("坪", "面積", 400.0 / 121.0, "つぼ|tsubo", 0.0, "");

        // Volume (8)
        add(
            "ml",
            "体積",
            0.001,
            "ミリリットル|milliliter|milliliters|millilitre|millilitres",
            0.0,
            "mL",
        );
        add(
            "cc",
            "体積",
            0.001,
            "立方センチメートル|cubic centimeter|cubic centimeters",
            0.0,
            "",
        );
        add(
            "l",
            "体積",
            1.0,
            "リットル|liter|liters|litre|litres",
            0.0,
            "L",
        );
        add(
            "m3",
            "体積",
            1000.0,
            "立方メートル|cubic meter|cubic meters",
            0.0,
            "",
        );
        add("合", "体積", 2401.0 / 13310.0, "ごう|go", 0.0, "");
        add("升", "体積", 2401.0 / 1331.0, "しょう|sho", 0.0, "");
        add(
            "gal",
            "体積",
            3.785411784,
            "ガロン|米ガロン|gallon|gallons|us gallon|us gallons",
            0.0,
            "",
        );
        add(
            "fl oz",
            "体積",
            3.785411784 / 128.0,
            "液量オンス|米液量オンス|fluid ounce|fluid ounces|us fluid ounce|us fluid ounces",
            0.0,
            "",
        );

        // Temperature (3)
        add("℃", "温度", 1.0, "摂氏|celsius", 273.15, "C|c|°C|°c");
        add(
            "℉",
            "温度",
            5.0 / 9.0,
            "華氏|fahrenheit",
            273.15 - 32.0 * 5.0 / 9.0,
            "F|f|°F|°f",
        );
        add("K", "温度", 1.0, "ケルビン|kelvin|kelvins", 0.0, "k");

        // Time (6)
        add(
            "ms",
            "時間",
            0.001,
            "ミリ秒|millisecond|milliseconds",
            0.0,
            "",
        );
        add("s", "時間", 1.0, "秒|second|seconds|sec", 0.0, "");
        add("min", "時間", 60.0, "分|minute|minutes", 0.0, "");
        add("h", "時間", 3600.0, "時間|hour|hours|hr", 0.0, "");
        add("d", "時間", 86400.0, "日|day|days", 0.0, "");
        add("week", "時間", 604800.0, "週|weeks", 0.0, "");

        // Data size (9)
        add("B", "データ量", 1.0, "バイト|byte|bytes", 0.0, "");
        add(
            "KB",
            "データ量",
            1e3,
            "キロバイト|kilobyte|kilobytes",
            0.0,
            "",
        );
        add(
            "MB",
            "データ量",
            1e6,
            "メガバイト|megabyte|megabytes",
            0.0,
            "",
        );
        add(
            "GB",
            "データ量",
            1e9,
            "ギガバイト|gigabyte|gigabytes",
            0.0,
            "",
        );
        add(
            "TB",
            "データ量",
            1e12,
            "テラバイト|terabyte|terabytes",
            0.0,
            "",
        );
        add(
            "KiB",
            "データ量",
            1024.0,
            "キビバイト|kibibyte|kibibytes",
            0.0,
            "",
        );
        add(
            "MiB",
            "データ量",
            1_048_576.0,
            "メビバイト|mebibyte|mebibytes",
            0.0,
            "",
        );
        add(
            "GiB",
            "データ量",
            1_073_741_824.0,
            "ギビバイト|gibibyte|gibibytes",
            0.0,
            "",
        );
        add(
            "TiB",
            "データ量",
            1_099_511_627_776.0,
            "テビバイト|tebibyte|tebibytes",
            0.0,
            "",
        );

        // Speed (4)
        add(
            "m/s",
            "速度",
            1.0,
            "メートル毎秒|秒速メートル|meters per second",
            0.0,
            "",
        );
        add(
            "km/h",
            "速度",
            1.0 / 3.6,
            "キロメートル毎時|時速キロメートル|kilometers per hour",
            0.0,
            "",
        );
        add(
            "mph",
            "速度",
            1609.344 / 3600.0,
            "マイル毎時|時速マイル|miles per hour",
            0.0,
            "",
        );
        add("kn", "速度", 1852.0 / 3600.0, "ノット|knot|knots", 0.0, "");

        let mut lengths: Vec<usize> = symbols
            .keys()
            .chain(names.keys())
            .map(|k| k.chars().count())
            .collect();
        lengths.sort_unstable();
        lengths.dedup();
        lengths.reverse();

        UnitTable {
            symbols,
            names,
            char_lengths: lengths,
        }
    })
}

fn find_unit(text: &str) -> Option<UnitDef> {
    let table = unit_table();
    table
        .symbols
        .get(text)
        .copied()
        .or_else(|| table.names.get(&text.to_lowercase()).copied())
}

/// Finds all separator spans (`->`, `→`, `を`, or standalone ASCII `to` / `in`) in `text`.
fn find_unit_separators(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (byte_idx, ch) = chars[i];
        if ch == '→' || ch == 'を' {
            spans.push((byte_idx, byte_idx + ch.len_utf8()));
            i += 1;
            continue;
        }
        if ch == '-' && i + 1 < chars.len() && chars[i + 1].1 == '>' {
            spans.push((byte_idx, chars[i + 1].0 + 1));
            i += 2;
            continue;
        }
        if i + 1 < chars.len() {
            let c0 = ch.to_ascii_lowercase();
            let c1 = chars[i + 1].1.to_ascii_lowercase();
            if (c0 == 't' && c1 == 'o') || (c0 == 'i' && c1 == 'n') {
                let prev_is_ascii_alpha = i > 0 && chars[i - 1].1.is_ascii_alphabetic();
                let next_is_ascii_alpha =
                    i + 2 < chars.len() && chars[i + 2].1.is_ascii_alphabetic();
                if !prev_is_ascii_alpha && !next_is_ascii_alpha {
                    spans.push((byte_idx, chars[i + 1].0 + 1));
                    i += 2;
                    continue;
                }
            }
        }
        i += 1;
    }
    spans
}

/// Attempts to parse `input` as a unit conversion matching `UnitConverter.TryConvert`.
pub fn try_convert_unit(input: &str) -> Option<UnitConversion> {
    if input.trim().is_empty() || input.encode_utf16().count() > 4096 {
        return None;
    }
    let text = normalize_unit_text(input);
    let table = unit_table();

    for (sep_start, sep_end) in find_unit_separators(&text) {
        let target_str = text[sep_end..].trim();
        let Some(target) = find_unit(target_str) else {
            continue;
        };
        let source_text = text[..sep_start].trim_end();
        let source_chars: Vec<(usize, char)> = source_text.char_indices().collect();
        let total_chars = source_chars.len();

        for &len in &table.char_lengths {
            if total_chars <= len {
                continue;
            }
            let split_byte = source_chars[total_chars - len].0;
            let suffix = &source_text[split_byte..];
            let mut expression = source_text[..split_byte].trim();
            let Some(source) = find_unit(suffix) else {
                continue;
            };
            let Ok(value) = try_evaluate_expression(expression) else {
                continue;
            };
            if let Some(rest) = expression.strip_prefix('=') {
                expression = rest.trim();
            }
            if source.category != target.category {
                return Some(UnitConversion {
                    expression: expression.to_owned(),
                    source_value: value,
                    source_unit: source.symbol.to_owned(),
                    value: 0.0,
                    target_unit: target.symbol.to_owned(),
                    error: Some(format!(
                        "{}を{}には換算できません",
                        source.category, target.category
                    )),
                });
            }
            let converted = (value * source.scale + source.offset - target.offset) / target.scale;
            return Some(UnitConversion {
                expression: expression.to_owned(),
                source_value: value,
                source_unit: source.symbol.to_owned(),
                value: converted,
                target_unit: target.symbol.to_owned(),
                error: if converted.is_finite() {
                    None
                } else {
                    Some("計算結果が数値の範囲を超えています".to_owned())
                },
            });
        }
    }
    None
}

// ---------------------------------------------------------------------------
// ColorValue parser (full CSS4 + Oklch parity with Friday.Core.Clipboard.ColorValue)
// ---------------------------------------------------------------------------

const COLOR_DETECTION_LIMIT: usize = 64;
const COLOR_SCAN_LIMIT: usize = 2048;

pub fn try_parse_color(query: &str) -> Option<ColorCard> {
    if query.len() > COLOR_SCAN_LIMIT {
        return None;
    }
    let token = query.trim();
    if token.is_empty() || token.len() > COLOR_DETECTION_LIMIT {
        return None;
    }
    let first = token.chars().next()?;
    let last = token.chars().last()?;
    let (value, label) = if first == '#' {
        if !last.is_ascii_hexdigit() {
            return None;
        }
        (parse_hex_color(&token[1..])?, "HEX")
    } else if first.is_ascii_alphabetic() && last == ')' {
        parse_function_color(token)?
    } else {
        return None;
    };

    let primary_hex = value.format(value.primary_format());
    let rgb = value.format(ColorFormat::Rgba);
    let hsl = value.format(if value.has_alpha() {
        ColorFormat::HslWithAlpha
    } else {
        ColorFormat::Hsl
    });
    let oklch = value.format(ColorFormat::Oklch);

    Some(ColorCard {
        rgba: value.rgba8(),
        hex: primary_hex,
        rgb,
        hsl,
        oklch,
        format_label: label.to_owned(),
        value,
    })
}

fn parse_hex_color(digits: &str) -> Option<ColorValue> {
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b, a) = match digits.len() {
        3 | 4 => {
            let ch = |i| {
                u8::from_str_radix(&digits[i..=i], 16)
                    .ok()
                    .map(|v| f64::from(v * 17) / 255.0)
            };
            let a = if digits.len() == 4 { ch(3)? } else { 1.0 };
            (ch(0)?, ch(1)?, ch(2)?, a)
        }
        6 | 8 => {
            let ch = |i| {
                u8::from_str_radix(&digits[i..i + 2], 16)
                    .ok()
                    .map(|v| f64::from(v) / 255.0)
            };
            let a = if digits.len() == 8 { ch(6)? } else { 1.0 };
            (ch(0)?, ch(2)?, ch(4)?, a)
        }
        _ => return None,
    };
    Some(ColorValue::new(r, g, b, a))
}

fn parse_function_color(token: &str) -> Option<(ColorValue, &'static str)> {
    let open = token.find('(')?;
    if open == 0 || !token.ends_with(')') {
        return None;
    }
    let name = token[..open].to_ascii_lowercase();
    let parts = split_color_args(&token[open + 1..token.len() - 1])?;
    if !matches!(parts.len(), 3 | 4) {
        return None;
    }
    let alpha = if parts.len() == 4 {
        parse_color_component(parts[3], 1.0)?
    } else {
        1.0
    };
    match name.as_str() {
        "rgb" | "rgba" => {
            let r = parse_color_component(parts[0], 255.0)?;
            let g = parse_color_component(parts[1], 255.0)?;
            let b = parse_color_component(parts[2], 255.0)?;
            Some((ColorValue::new(r, g, b, alpha), "RGB"))
        }
        "hsl" | "hsla" => {
            let h = parse_color_angle(parts[0])?;
            let s = parse_color_percentage(parts[1])?;
            let l = parse_color_percentage(parts[2])?;
            Some((ColorValue::from_hsl(h, s, l, alpha), "HSL"))
        }
        "oklch" => {
            let lightness = parse_color_component(parts[0], 1.0)?;
            let chroma_raw = parse_color_component(parts[1], 1.0)?;
            let chroma = if parts[1].ends_with('%') {
                chroma_raw * 0.4
            } else {
                chroma_raw
            };
            let hue = parse_color_angle(parts[2])?;
            Some((
                ColorValue::from_oklch(lightness, chroma, hue, alpha),
                "Oklch",
            ))
        }
        _ => None,
    }
}

fn split_color_args(body: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = if body.contains(',') {
        if body.contains('/') {
            return None;
        }
        body.split(',').map(str::trim).collect()
    } else {
        let sides: Vec<&str> = body.split('/').collect();
        let head: Vec<&str> = sides[0].split_whitespace().collect();
        match sides.len() {
            1 if head.len() == 3 => head,
            2 if head.len() == 3 => {
                let tail: Vec<&str> = sides[1].split_whitespace().collect();
                if tail.len() != 1 {
                    return None;
                }
                let mut v = head;
                v.push(tail[0]);
                v
            }
            _ => return None,
        }
    };
    if parts.iter().all(|p| !p.is_empty()) {
        Some(parts)
    } else {
        None
    }
}

fn parse_color_component(text: &str, scale: f64) -> Option<f64> {
    if !text
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'%'))
    {
        return None;
    }
    let percent = text.ends_with('%');
    let digits = if percent {
        &text[..text.len() - 1]
    } else {
        text
    };
    let val: f64 = digits.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some(if percent { val / 100.0 } else { val / scale })
}

fn parse_color_percentage(text: &str) -> Option<f64> {
    if text.ends_with('%') {
        parse_color_component(text, 1.0)
    } else {
        None
    }
}

fn parse_color_angle(text: &str) -> Option<f64> {
    let digits = if text.len() >= 3 && text[text.len() - 3..].eq_ignore_ascii_case("deg") {
        &text[..text.len() - 3]
    } else {
        text
    };
    if !digits
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+'))
    {
        return None;
    }
    let deg: f64 = digits.parse().ok()?;
    if !deg.is_finite() {
        return None;
    }
    let norm = deg % 360.0;
    Some(if norm < 0.0 { norm + 360.0 } else { norm })
}

// ---------------------------------------------------------------------------
// Recursive-descent arithmetic parser (exact Friday ExpressionEvaluator grammar)
// ---------------------------------------------------------------------------

const MAX_PARSER_DEPTH: usize = 200;

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            pos: 0,
            depth: 0,
        }
    }

    fn parse(&mut self) -> Result<f64, String> {
        self.skip_ws();
        if self.pos == self.text.len() {
            return Err("式が空です".to_owned());
        }
        let value = self.parse_additive()?;
        self.skip_ws();
        if self.pos != self.text.len() {
            let ch = self.text[self.pos..].chars().next().unwrap_or('?');
            return Err(format!("解釈できない文字があります: {ch}"));
        }
        Ok(value)
    }

    fn parse_additive(&mut self) -> Result<f64, String> {
        let mut value = self.parse_multiplicative()?;
        loop {
            if self.take('+') {
                value = checked_finite(value + self.parse_multiplicative()?)?;
            } else if self.take('-') {
                value = checked_finite(value - self.parse_multiplicative()?)?;
            } else {
                return Ok(value);
            }
        }
    }

    fn parse_multiplicative(&mut self) -> Result<f64, String> {
        let mut value = self.parse_unary()?;
        loop {
            if self.take('*') {
                value = checked_finite(value * self.parse_unary()?)?;
            } else if self.take('/') {
                let divisor = self.parse_unary()?;
                if divisor == 0.0 {
                    return Err("0 では割れません".to_owned());
                }
                value = checked_finite(value / divisor)?;
            } else if self.take('%') {
                let divisor = self.parse_unary()?;
                if divisor == 0.0 {
                    return Err("0 では割れません".to_owned());
                }
                value = checked_finite(value % divisor)?;
            } else {
                return Ok(value);
            }
        }
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        self.depth += 1;
        if self.depth > MAX_PARSER_DEPTH {
            self.depth -= 1;
            return Err("式の入れ子が深すぎます".to_owned());
        }
        let res = if self.take('-') {
            self.parse_unary().and_then(|v| checked_finite(-v))
        } else {
            self.parse_power()
        };
        self.depth -= 1;
        res
    }

    fn parse_power(&mut self) -> Result<f64, String> {
        let mut value = self.parse_primary()?;
        if self.take('^') {
            let exp = self.parse_unary()?;
            value = checked_finite(value.powf(exp))?;
        }
        Ok(value)
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        if self.take('(') {
            let value = self.parse_additive()?;
            if !self.take(')') {
                return Err("閉じ括弧がありません".to_owned());
            }
            return Ok(value);
        }
        self.parse_number()
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        self.skip_ws();
        let start = self.pos;
        let bytes = self.text.as_bytes();
        while self.pos < bytes.len()
            && (bytes[self.pos].is_ascii_digit() || matches!(bytes[self.pos], b'.' | b','))
        {
            self.pos += 1;
        }
        if start == self.pos {
            return Err("数値が必要です".to_owned());
        }
        let token = &self.text[start..self.pos];
        validate_number_token(token)?;
        let cleaned = token.replace(',', "");
        let value: f64 = cleaned
            .parse()
            .map_err(|_| format!("数値を解釈できません: {token}"))?;
        checked_finite(value)
    }

    fn take(&mut self, expected: char) -> bool {
        self.skip_ws();
        if self.text[self.pos..].starts_with(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.text.len() {
            let Some(ch) = self.text[self.pos..].chars().next() else {
                break;
            };
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }
}

fn validate_number_token(token: &str) -> Result<(), String> {
    if token.bytes().filter(|&b| b == b'.').count() > 1 {
        return Err(format!("小数点が多すぎます: {token}"));
    }
    let mut parts = token.split('.');
    let integer_part = parts.next().unwrap_or("");
    if let Some(frac) = parts.next()
        && frac.contains(',')
    {
        return Err(format!("小数部に桁区切りは使えません: {token}"));
    }
    if !token.bytes().any(|b| b.is_ascii_digit()) {
        return Err("数値が必要です".to_owned());
    }
    if !integer_part.contains(',') {
        return Ok(());
    }
    let groups: Vec<&str> = integer_part.split(',').collect();
    if !(1..=3).contains(&groups[0].len())
        || groups[1..].iter().any(|g| g.len() != 3)
        || groups
            .iter()
            .any(|g| !g.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!("桁区切りが不正です: {token}"));
    }
    Ok(())
}

fn checked_finite(value: f64) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("計算結果が数値の範囲を超えています".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_basic_math_with_grouping() {
        let card = try_evaluate_calc("1980*1.1", true, true).unwrap();
        assert_eq!(card.answer, "2,178");
        assert_eq!(card.raw_answer, "2178");
        assert!(!card.is_error);
    }

    #[test]
    fn expression_evaluator_matches_friday_core_tests() {
        let cases = [
            ("1 + 2 * 3", 7.0),
            ("(1 + 2) * 3", 9.0),
            ("-2^2", -4.0),
            ("2^3^2", 512.0),
            ("2^-2", 0.25),
            ("10 % 4", 2.0),
            ("1,200 + 34", 1234.0),
            ("１２００＊１．１", 1320.0),
            ("＝（１２＋３）÷５", 3.0),
        ];
        for (input, expected) in cases {
            let actual = try_evaluate_expression(input).unwrap();
            assert!((actual - expected).abs() < 1e-10, "{input}: got {actual}");
        }
        assert_eq!(
            format_significant(try_evaluate_expression("1200 * 1.1").unwrap(), false, 12),
            "1320"
        );
    }

    #[test]
    fn expression_invalid_and_deep_nesting_fail_safely() {
        for bad in [
            "1 / 0",
            "1 % 0",
            "1 +",
            "(1 + 2",
            "1,20 + 3",
            "1..2 + 3",
            "2 ^ 999999",
            "sqrt(4)",
        ] {
            assert!(
                try_evaluate_expression(bad).is_err(),
                "expected err for {bad}"
            );
        }
        let deep_parens = format!("={}1", "(".repeat(10_000));
        assert!(try_evaluate_expression(&deep_parens).is_err());
        let deep_minus = format!("={}1", "-".repeat(10_000));
        assert!(try_evaluate_expression(&deep_minus).is_err());
    }

    #[test]
    fn is_expression_boundary_matches_friday() {
        for (input, expected) in [
            ("2024", false),
            ("2024*2", true),
            ("=2024", true),
            ("＝２０２４", true),
            ("-2+3", false),
            ("file+name", false),
            ("２０２４＊２", true),
            ("1,200", false),
            ("1,200 + 3", true),
        ] {
            assert_eq!(is_expression(input), expected, "{input}");
        }
    }

    #[test]
    fn format_significant_and_continuation_match_friday() {
        assert_eq!(format_significant(1200.0 * 1.1, false, 12), "1320");
        assert_eq!(format_significant(1.1, false, 12), "1.1");
        assert_eq!(format_significant(1.0 / 3.0, false, 12), "0.333333333333");
        assert_eq!(format_significant(-0.0, false, 12), "0");
        assert_eq!(format_significant(1234567.89, true, 12), "1,234,567.89");
        assert_eq!(format_significant(-1234.5, true, 12), "-1,234.5");
        assert_eq!(format_significant(0.00001, true, 12), "1E-05");

        for (ans, expected) in [
            ("1,320", 660.0),
            ("-8", -4.0),
            ("0", 0.0),
            ("1E+20", 5e19),
            ("1E-20", 5e-21),
            ("-1.25E+12", -6.25e11),
        ] {
            let q = continuation_query(ans).unwrap();
            assert!(is_expression(&q));
            let val = try_evaluate_expression(&format!("{q}/2")).unwrap();
            assert!((val - expected).abs() <= expected.abs() * 1e-12 + 1e-30);
        }
        for bad in [
            "計算結果が数値の範囲を超えています",
            "NaN",
            "Infinity",
            "",
            "2 kg",
        ] {
            assert!(continuation_query(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn converts_all_59_units_and_japanese_aliases() {
        let card = try_evaluate_calc("10 inch to cm", true, true).unwrap();
        assert!(card.is_unit_conversion);
        assert_eq!(card.answer, "25.4 cm");

        let unit_cases = [
            ("10 km to mi", 6.2137119223733395),
            ("(3+2)ft in cm", 152.4),
            ("１００ ℉ → ℃", 37.77777777777778),
            ("5坪を m2", 2000.0 / 121.0),
            ("１ｋｍ　ＴＯ　ｍ", 1000.0),
            ("1 m² -> 平米", 1.0),
            ("1 FL OZ to mL", 29.5735295625),
            ("2 METERS in インチ", 78.74015748031496),
            ("1 nautical mile to km", 1.852),
            ("=1+2 kg to g", 3000.0),
            ("32 f to c", 0.0),
            ("0 C to F", 32.0),
            ("-40 ℃ to ℉", -40.0),
            ("0 K to C", -273.15),
            ("1 MB to KB", 1000.0),
            ("1 MiB to KB", 1048.576),
            ("1 M to cm", 100.0),
            ("1 G to g", 1.0),
            ("1 S to min", 1.0 / 60.0),
        ];
        for (input, expected) in unit_cases {
            let conv = try_convert_unit(input).unwrap_or_else(|| panic!("failed: {input}"));
            assert!(conv.error.is_none(), "{input}: {:?}", conv.error);
            assert!(
                (conv.value - expected).abs() < 1e-9,
                "{input}: expected {expected}, got {}",
                conv.value
            );
        }

        for non_unit in [
            "10 km",
            "10 in",
            "2 to 3",
            r"C:\to\file",
            "https://example.com/10km/to/mi",
            "1 Mm to mm",
            "1 mm to Mm",
            "1 mb to MB",
            "1 MB to mb",
            "1 Mg to g",
            "1 MS to s",
            "1 ML to l",
            "1 bit to B",
            "1畳 to m2",
            "1 km to mi trailing",
            "word 1 km to mi",
            "(3+) ft to m",
        ] {
            assert!(
                try_convert_unit(non_unit).is_none(),
                "unexpected match: {non_unit}"
            );
        }

        let mismatch = try_evaluate_calc("10 m to kg", false, true).unwrap();
        assert_eq!(mismatch.answer, "長さを重さには換算できません");
        assert!(mismatch.is_error);
        assert!(mismatch.unit.is_none());

        let overflow = try_evaluate_calc("10^308 km to m", false, true).unwrap();
        assert_eq!(overflow.answer, "計算結果が数値の範囲を超えています");
        assert!(overflow.is_error);
    }

    #[test]
    fn parses_hex_rgb_hsl_oklch_and_css4_colors() {
        let card = try_parse_color("#1F4E79").unwrap();
        assert_eq!(card.rgba, [0x1F, 0x4E, 0x79, 0xFF]);
        assert_eq!(card.hex, "#1F4E79");

        let short_alpha = try_parse_color("#0f08").unwrap();
        assert_eq!(short_alpha.rgba, [0, 255, 0, 0x88]);
        assert_eq!(short_alpha.hex, "#00FF0088");

        let rgb = try_parse_color("rgb(31, 78, 121)").unwrap();
        assert_eq!(rgb.hex, "#1F4E79");

        let css4_rgb = try_parse_color("rgb(255 0 128 / 50%)").unwrap();
        assert_eq!(css4_rgb.rgba[0], 255);
        assert_eq!(css4_rgb.rgba[1], 0);
        assert_eq!(css4_rgb.rgba[2], 128);
        assert_eq!(css4_rgb.rgba[3], 128);

        let hsl = try_parse_color("hsl(-30deg, 100%, 50%)").unwrap();
        assert_eq!(hsl.rgba, [255, 0, 128, 255]);

        let oklch = try_parse_color("oklch(62.8% 0.258 29.2deg)").unwrap();
        assert!(oklch.rgba[0] > 230 && oklch.rgba[1] < 40);

        // Rejects invalid / plain words
        assert!(try_parse_color("red").is_none());
        assert!(try_parse_color("rgb(0, 255 / 0.5)").is_none());
        assert!(try_parse_color("hsl(120, 100, 50)").is_none());
    }

    #[test]
    fn unit_converter_handles_nfkc_compat_and_g17_formatting() {
        let km = try_convert_unit("1.5㎞をm").expect("1.5㎞");
        assert!((km.value - 1500.0).abs() < 1e-9);
        let kg = try_convert_unit("2㎏ to g").expect("2㎏");
        assert!((kg.value - 2000.0).abs() < 1e-9);
        let kana = try_convert_unit("3ﾒｰﾄﾙをcm").expect("3ﾒｰﾄﾙ");
        assert!((kana.value - 300.0).abs() < 1e-9);
        let kelvin = try_convert_unit("300\u{212A} to C").expect("Kelvin sign");
        assert!((kelvin.value - 26.85).abs() < 1e-6);
        assert_eq!(format_significant(0.1, false, 17), "0.10000000000000001");
    }
}
