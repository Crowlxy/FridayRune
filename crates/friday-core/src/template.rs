//! Pure template engines for Quicklinks (`QuicklinkTemplate`, verified 1,020/1,020 via
//! `rust-anything`) and Snippets (`SnippetTemplate` — `{clipboard}`, `{selection}`, `{uuid}`,
//! `{date}`/`{time}`/`{datetime}`/`{day}` with offsets/formats/locales, `{argument}` with
//! defaults/options, nested `{snippet:...}` with cycle/depth/budget protection, `{cursor}`,
//! and all 6 pipe modifiers; ported from `Friday.Core.Snippets.SnippetTemplate` and verified
//! against `SnippetTemplateTests`).

use std::collections::{HashMap, HashSet};

// ===========================================================================
// QuicklinkTemplate (verified 1,020/1,020 exact match via rust-anything)
// ===========================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuicklinkArgument {
    pub name: String,
    pub default: Option<String>,
}

impl QuicklinkArgument {
    pub fn is_required(&self) -> bool {
        self.default.is_none()
    }

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            "引数"
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Debug)]
struct PlaceholderSpan {
    start: usize,
    end: usize,
    attrs_start: usize,
    attrs_end: usize,
}

fn find_quicklink_placeholders(template: &str) -> Vec<PlaceholderSpan> {
    let mut matches = Vec::new();
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        let rest = &template[i + 1..];
        let kw_len = if rest.starts_with("argument") {
            "argument".len()
        } else if rest.starts_with("query") {
            "query".len()
        } else {
            i += 1;
            continue;
        };
        let attrs_start = i + 1 + kw_len;
        let mut p = attrs_start;
        let mut attrs_end = attrs_start;
        let mut advance_one = true;
        loop {
            let ws_start = p;
            while p < template.len() {
                let Some(ch) = template[p..].chars().next() else {
                    break;
                };
                if ch.is_whitespace() {
                    p += ch.len_utf8();
                } else {
                    break;
                }
            }
            if p < template.len() && bytes[p] == b'}' {
                matches.push(PlaceholderSpan {
                    start: i,
                    end: p + 1,
                    attrs_start,
                    attrs_end,
                });
                i = p + 1;
                advance_one = false;
                break;
            }
            if p == ws_start {
                break;
            }
            let key_start = p;
            while p < template.len() && bytes[p].is_ascii_alphabetic() {
                p += 1;
            }
            if p == key_start || p + 1 >= template.len() || bytes[p] != b'=' || bytes[p + 1] != b'"'
            {
                break;
            }
            p += 2;
            let Some(close_quote) = template[p..].find('"') else {
                break;
            };
            p += close_quote + 1;
            attrs_end = p;
        }
        if advance_one {
            i += 1;
        }
    }
    matches
}

fn read_quicklink_attrs(attrs: &str) -> (String, Option<String>) {
    let mut name = String::new();
    let mut default: Option<String> = None;
    let bytes = attrs.as_bytes();
    let mut p = 0;
    while p < bytes.len() {
        if !bytes[p].is_ascii_alphabetic() {
            p += 1;
            continue;
        }
        let key_start = p;
        while p < bytes.len() && bytes[p].is_ascii_alphabetic() {
            p += 1;
        }
        if p + 1 < bytes.len() && bytes[p] == b'=' && bytes[p + 1] == b'"' {
            let key = &attrs[key_start..p];
            p += 2;
            if let Some(close) = attrs[p..].find('"') {
                let val = &attrs[p..p + close];
                match key {
                    "name" => name = val.trim().to_owned(),
                    "default" => default = Some(val.to_owned()),
                    _ => {}
                }
                p += close + 1;
            }
        }
    }
    (name, default)
}

/// RFC 3986 percent-encoding matching .NET `Uri.EscapeDataString`.
pub fn uri_escape_data_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn quicklink_has_arguments(template: &str) -> bool {
    !find_quicklink_placeholders(template).is_empty()
}

pub fn quicklink_arguments(template: &str) -> Vec<QuicklinkArgument> {
    let mut result: Vec<QuicklinkArgument> = Vec::new();
    for m in find_quicklink_placeholders(template) {
        let (name, default) = read_quicklink_attrs(&template[m.attrs_start..m.attrs_end]);
        if let Some(existing) = result.iter_mut().find(|a| a.name == name) {
            if existing.default.is_none() && default.is_some() {
                existing.default = default;
            }
        } else {
            result.push(QuicklinkArgument { name, default });
        }
    }
    result
}

pub fn quicklink_is_url_like(template: &str) -> bool {
    let spans = find_quicklink_placeholders(template);
    let mut bare = String::with_capacity(template.len());
    let mut cursor = 0;
    for m in spans {
        bare.push_str(&template[cursor..m.start]);
        bare.push('x');
        cursor = m.end;
    }
    bare.push_str(&template[cursor..]);
    let trimmed = bare.trim_start();
    let Some(colon) = trimmed.find(':') else {
        return false;
    };
    if colon < 2 {
        return false;
    }
    let scheme = &trimmed[..colon];
    let Some(first) = scheme.chars().next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    if !scheme
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    !scheme.eq_ignore_ascii_case("file")
}

pub fn quicklink_fill(template: &str, values: &HashMap<String, String>) -> String {
    let spans = find_quicklink_placeholders(template);
    if spans.is_empty() {
        return template.to_owned();
    }
    let encode = quicklink_is_url_like(template);
    let args = quicklink_arguments(template);
    let defaults: HashMap<&str, Option<&str>> = args
        .iter()
        .map(|a| (a.name.as_str(), a.default.as_deref()))
        .collect();
    let mut out = String::with_capacity(template.len());
    let mut cursor = 0;
    for m in spans {
        out.push_str(&template[cursor..m.start]);
        let (name, _) = read_quicklink_attrs(&template[m.attrs_start..m.attrs_end]);
        let given = values.get(&name).map(String::as_str);
        let value = match given {
            Some(v) if !v.is_empty() => v,
            _ => defaults.get(name.as_str()).copied().flatten().unwrap_or(""),
        };
        if encode {
            out.push_str(&uri_escape_data_string(value));
        } else {
            out.push_str(value);
        }
        cursor = m.end;
    }
    out.push_str(&template[cursor..]);
    out
}

pub fn quicklink_try_fill(
    template: &str,
    values: &HashMap<String, String>,
) -> Result<String, Vec<QuicklinkArgument>> {
    let missing: Vec<QuicklinkArgument> = quicklink_arguments(template)
        .into_iter()
        .filter(|a| a.is_required() && values.get(&a.name).map(String::is_empty).unwrap_or(true))
        .collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    Ok(quicklink_fill(template, values))
}

pub fn quicklink_fill_first(template: &str, value: &str) -> Result<String, Vec<QuicklinkArgument>> {
    let args = quicklink_arguments(template);
    if args.is_empty() {
        return Ok(template.to_owned());
    }
    let missing: Vec<QuicklinkArgument> = args
        .iter()
        .skip(1)
        .filter(|a| a.is_required())
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    let mut map = HashMap::new();
    map.insert(args[0].name.clone(), value.to_owned());
    Ok(quicklink_fill(template, &map))
}

// ===========================================================================
// SnippetTemplate (full Friday.Core.Snippets.SnippetTemplate parity)
// ===========================================================================

pub const SNIPPET_MAX_NESTING: usize = 5;
pub const SNIPPET_MAX_REFERENCES: usize = 1_000;

/// Minimal snippet record needed for template expansion and nested `{snippet:...}` resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetRef {
    pub id: String,
    pub name: String,
    pub text: String,
    pub keyword: Option<String>,
    pub enabled: bool,
    pub show_confirmation: bool,
    pub is_shared: bool,
}

impl SnippetRef {
    pub fn effective_keyword(&self) -> Option<&str> {
        let k = self.keyword.as_deref()?.trim();
        if k.is_empty() { None } else { Some(k) }
    }
}

/// Civil local date-time snapshot (no external time crate required in `friday-core`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalDateTime {
    /// Converts a Unix timestamp (seconds since 1970-01-01 00:00:00 UTC) plus `tz_offset_secs`
    /// into a civil `LocalDateTime`.
    pub fn from_unix_with_offset(unix_secs: i64, tz_offset_secs: i64) -> Self {
        let local = unix_secs.saturating_add(tz_offset_secs);
        let days = local.div_euclid(86_400);
        let secs_of_day = local.rem_euclid(86_400) as u32;
        let (year, month, day) = civil_from_days(days);
        let hour = (secs_of_day / 3600) as u8;
        let minute = ((secs_of_day % 3600) / 60) as u8;
        let second = (secs_of_day % 60) as u8;
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    /// 0 = Sunday, 1 = Monday, ..., 6 = Saturday.
    pub fn weekday_sun0(self) -> u8 {
        let days = days_from_civil(self.year, self.month, self.day);
        // 1970-01-01 was Thursday (4)
        (days + 4).rem_euclid(7) as u8
    }

    fn checked_add_offset(self, unit: char, amount: i64) -> Option<Self> {
        match unit {
            'm' | 'h' | 'd' => {
                let delta_secs = match unit {
                    'm' => amount.checked_mul(60)?,
                    'h' => amount.checked_mul(3600)?,
                    'd' => amount.checked_mul(86_400)?,
                    _ => unreachable!(),
                };
                let days = days_from_civil(self.year, self.month, self.day);
                let total_secs = days
                    .checked_mul(86_400)?
                    .checked_add(i64::from(self.hour) * 3600)?
                    .checked_add(i64::from(self.minute) * 60)?
                    .checked_add(i64::from(self.second))?
                    .checked_add(delta_secs)?;
                let res = Self::from_unix_with_offset(total_secs, 0);
                if (1..=9999).contains(&res.year) {
                    Some(res)
                } else {
                    None
                }
            }
            'M' => {
                let total_months = i64::from(self.year - 1)
                    .checked_mul(12)?
                    .checked_add(i64::from(self.month - 1))?
                    .checked_add(amount)?;
                let new_year = total_months.div_euclid(12) + 1;
                if !(1..=9999).contains(&new_year) {
                    return None;
                }
                let new_month = (total_months.rem_euclid(12) + 1) as u8;
                let max_day = days_in_month(new_year as i32, new_month);
                Some(Self {
                    year: new_year as i32,
                    month: new_month,
                    day: self.day.min(max_day),
                    ..self
                })
            }
            'y' => {
                let new_year = i64::from(self.year).checked_add(amount)?;
                if !(1..=9999).contains(&new_year) {
                    return None;
                }
                let max_day = days_in_month(new_year as i32, self.month);
                Some(Self {
                    year: new_year as i32,
                    day: self.day.min(max_day),
                    ..self
                })
            }
            _ => None,
        }
    }
}

/// Howard Hinnant's civil-from-days algorithm (exact Gregorian calendar).
fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year as i32, m as u8, d as u8)
}

/// Days since 1970-01-01 of the civil date `y-m-d` (proleptic Gregorian).
pub fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(m);
    let d = u64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Evaluation context for `snippet_expand`.
#[derive(Clone, Debug)]
pub struct SnippetContext {
    pub clipboard_history: Vec<String>,
    pub selection: String,
    pub now: LocalDateTime,
    /// Locale tag such as `"ja-JP"` or `"en-US"`.
    pub locale: String,
    /// Deterministic UUID override (used in tests); `None` generates a random-ish v4 UUID.
    pub fixed_uuid: Option<String>,
}

impl SnippetContext {
    pub fn empty() -> Self {
        Self {
            clipboard_history: Vec::new(),
            selection: String::new(),
            now: LocalDateTime::from_unix_with_offset(0, 0),
            locale: "ja-JP".to_owned(),
            fixed_uuid: Some(String::new()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetArgument {
    pub name: String,
    pub options: Vec<String>,
    pub default: Option<String>,
}

impl SnippetArgument {
    pub fn initial_value(&self) -> String {
        if let Some(d) = &self.default
            && self.options.iter().any(|o| o == d)
        {
            return d.clone();
        }
        self.options.first().cloned().unwrap_or_default()
    }

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            "引数"
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetExpansion {
    pub text: String,
    pub cursor_from_end: Option<usize>,
    pub missing_arguments: Vec<SnippetArgument>,
}

pub fn snippet_expand(
    snippet: &SnippetRef,
    library: &[SnippetRef],
    context: &SnippetContext,
    values: &HashMap<String, String>,
) -> SnippetExpansion {
    let ordered = sort_enabled_library(library);
    let mut output = SnippetOutput::default();
    let mut visiting = HashSet::new();
    visiting.insert(snippet.id.clone());
    render_snippet(
        &snippet.text,
        &ordered,
        context,
        values,
        0,
        &mut visiting,
        &mut output,
    );
    let cursor_from_end = output.cursor_byte.map(|idx| {
        use unicode_segmentation::UnicodeSegmentation;
        output.text[idx..].graphemes(true).count()
    });
    SnippetExpansion {
        text: output.text,
        cursor_from_end,
        missing_arguments: output.missing,
    }
}

pub fn snippet_arguments(snippet: &SnippetRef, library: &[SnippetRef]) -> Vec<SnippetArgument> {
    let ordered = sort_enabled_library(library);
    let mut output = SnippetOutput::default();
    let mut visiting = HashSet::new();
    visiting.insert(snippet.id.clone());
    let empty_ctx = SnippetContext::empty();
    let empty_vals = HashMap::new();
    render_snippet(
        &snippet.text,
        &ordered,
        &empty_ctx,
        &empty_vals,
        0,
        &mut visiting,
        &mut output,
    );
    output.arguments
}

pub fn snippet_uses_selection(snippet: &SnippetRef, library: &[SnippetRef]) -> bool {
    let ordered = sort_enabled_library(library);
    let mut visiting = HashSet::new();
    visiting.insert(snippet.id.clone());
    let mut budget = SNIPPET_MAX_REFERENCES;
    snippet_uses_pred(
        &snippet.text,
        &ordered,
        0,
        &mut visiting,
        &|p| matches!(p, Piece::Selection { .. }),
        &mut budget,
    )
}

pub fn snippet_uses_clipboard(snippet: &SnippetRef, library: &[SnippetRef]) -> bool {
    let ordered = sort_enabled_library(library);
    let mut visiting = HashSet::new();
    visiting.insert(snippet.id.clone());
    let mut budget = SNIPPET_MAX_REFERENCES;
    snippet_uses_pred(
        &snippet.text,
        &ordered,
        0,
        &mut visiting,
        &|p| matches!(p, Piece::Clipboard { .. }),
        &mut budget,
    )
}

fn sort_enabled_library(library: &[SnippetRef]) -> Vec<&SnippetRef> {
    let mut ordered: Vec<&SnippetRef> = library.iter().filter(|s| s.enabled).collect();
    ordered.sort_by(|a, b| a.is_shared.cmp(&b.is_shared).then_with(|| a.id.cmp(&b.id)));
    ordered
}

#[derive(Default)]
struct SnippetOutput {
    text: String,
    cursor_byte: Option<usize>,
    missing: Vec<SnippetArgument>,
    arguments: Vec<SnippetArgument>,
    references: usize,
}

impl SnippetOutput {
    fn add_missing(&mut self, arg: SnippetArgument) {
        if !self.missing.iter().any(|a| a.name == arg.name) {
            self.missing.push(arg);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ClockKind {
    Date,
    Time,
    DateTime,
    Day,
}

enum Piece {
    Literal(String),
    CursorMark,
    Reference {
        key: String,
        source: String,
    },
    Argument {
        name: String,
        options: Vec<String>,
        default: Option<String>,
        source: String,
        modifiers: Vec<String>,
    },
    Clipboard {
        offset: usize,
        modifiers: Vec<String>,
    },
    Selection {
        modifiers: Vec<String>,
    },
    Uuid {
        modifiers: Vec<String>,
    },
    Clock {
        kind: ClockKind,
        offsets: Vec<(char, i64)>,
        format: Option<String>,
        locale: Option<String>,
        source: String,
        modifiers: Vec<String>,
    },
}

fn render_snippet(
    template: &str,
    library: &[&SnippetRef],
    context: &SnippetContext,
    values: &HashMap<String, String>,
    depth: usize,
    visiting: &mut HashSet<String>,
    output: &mut SnippetOutput,
) {
    for piece in parse_snippet_pieces(template) {
        match piece {
            Piece::Literal(text) => output.text.push_str(&text),
            Piece::CursorMark => {
                if output.cursor_byte.is_none() {
                    output.cursor_byte = Some(output.text.len());
                }
            }
            Piece::Reference { key, source } => {
                let target =
                    if depth < SNIPPET_MAX_NESTING && output.references < SNIPPET_MAX_REFERENCES {
                        resolve_snippet_ref(&key, library)
                    } else {
                        None
                    };
                match target {
                    Some(t) if !visiting.contains(&t.id) => {
                        output.references += 1;
                        visiting.insert(t.id.clone());
                        render_snippet(
                            &t.text,
                            library,
                            context,
                            values,
                            depth + 1,
                            visiting,
                            output,
                        );
                        visiting.remove(&t.id);
                    }
                    _ => output.text.push_str(&source),
                }
            }
            Piece::Argument {
                name,
                options,
                default,
                source,
                modifiers,
            } => {
                let def = SnippetArgument {
                    name: name.clone(),
                    options: options.clone(),
                    default: default.clone(),
                };
                if default.is_none() || !options.is_empty() {
                    if let Some(prev) = output.arguments.iter_mut().find(|a| a.name == name) {
                        if prev.options.is_empty() && !options.is_empty() {
                            *prev = def.clone();
                        }
                    } else {
                        output.arguments.push(def.clone());
                    }
                }
                let given = values.get(&name);
                let mut val: Option<String> = match given {
                    Some(g) if !g.is_empty() => Some(g.clone()),
                    Some(_) => default.clone().or_else(|| Some(String::new())),
                    None => default.clone(),
                };
                if !options.is_empty() {
                    let candidate = match given {
                        Some(g) => g.clone(),
                        None => def.initial_value(),
                    };
                    if options.iter().any(|o| o == &candidate) {
                        val = Some(candidate);
                    } else {
                        val = None;
                    }
                }
                match val {
                    None => {
                        output.text.push_str(&source);
                        output.add_missing(def);
                    }
                    Some(v) => output.text.push_str(&apply_modifiers(&v, &modifiers)),
                }
            }
            Piece::Clipboard { offset, modifiers } => {
                let raw = context
                    .clipboard_history
                    .get(offset)
                    .map(String::as_str)
                    .unwrap_or("");
                output.text.push_str(&apply_modifiers(raw, &modifiers));
            }
            Piece::Selection { modifiers } => {
                output
                    .text
                    .push_str(&apply_modifiers(&context.selection, &modifiers));
            }
            Piece::Uuid { modifiers } => {
                let raw = context.fixed_uuid.clone().unwrap_or_else(generate_uuid_v4);
                output.text.push_str(&apply_modifiers(&raw, &modifiers));
            }
            Piece::Clock {
                kind,
                offsets,
                format,
                locale,
                source,
                modifiers,
            } => {
                if let Some(evaluated) = eval_clock(
                    kind,
                    &offsets,
                    format.as_deref(),
                    locale.as_deref().unwrap_or(&context.locale),
                    context.now,
                ) {
                    output
                        .text
                        .push_str(&apply_modifiers(&evaluated, &modifiers));
                } else {
                    output.text.push_str(&source);
                }
            }
        }
    }
}

fn snippet_uses_pred(
    template: &str,
    library: &[&SnippetRef],
    depth: usize,
    visiting: &mut HashSet<String>,
    pred: &dyn Fn(&Piece) -> bool,
    budget: &mut usize,
) -> bool {
    for piece in parse_snippet_pieces(template) {
        if pred(&piece) {
            return true;
        }
        if let Piece::Reference { key, .. } = piece
            && depth < SNIPPET_MAX_NESTING
            && *budget > 0
            && let Some(target) = resolve_snippet_ref(&key, library)
            && !visiting.contains(&target.id)
        {
            *budget -= 1;
            visiting.insert(target.id.clone());
            let found = snippet_uses_pred(&target.text, library, depth + 1, visiting, pred, budget);
            visiting.remove(&target.id);
            if found {
                return true;
            }
        }
    }
    false
}

fn resolve_snippet_ref<'a>(key: &str, library: &[&'a SnippetRef]) -> Option<&'a SnippetRef> {
    library
        .iter()
        .copied()
        .find(|s| !s.is_shared && s.name.trim().eq_ignore_ascii_case(key))
        .or_else(|| {
            library.iter().copied().find(|s| {
                !s.is_shared
                    && s.effective_keyword()
                        .is_some_and(|k| k.eq_ignore_ascii_case(key))
            })
        })
        .or_else(|| {
            library
                .iter()
                .copied()
                .find(|s| s.name.trim().eq_ignore_ascii_case(key))
        })
        .or_else(|| {
            library.iter().copied().find(|s| {
                s.effective_keyword()
                    .is_some_and(|k| k.eq_ignore_ascii_case(key))
            })
        })
}

fn generate_uuid_v4() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let a = splitmix64(nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let b = splitmix64(a ^ 0xBF58_476D_1CE4_E5B9);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn is_valid_locale_tag(locale: &str) -> bool {
    let lower = locale.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "ja" | "ja-jp"
            | "en"
            | "en-us"
            | "en-gb"
            | "en-au"
            | "en-ca"
            | "de"
            | "de-de"
            | "fr"
            | "fr-fr"
            | "es"
            | "es-es"
            | "zh-cn"
            | "zh-tw"
            | "ko"
            | "ko-kr"
    )
}

fn eval_clock(
    kind: ClockKind,
    offsets: &[(char, i64)],
    custom_format: Option<&str>,
    locale: &str,
    mut dt: LocalDateTime,
) -> Option<String> {
    for &(unit, amount) in offsets {
        dt = dt.checked_add_offset(unit, amount)?;
    }
    let is_ja = locale.to_ascii_lowercase().starts_with("ja");
    let default_fmt = match kind {
        ClockKind::Date => {
            if is_ja {
                "yyyy/MM/dd"
            } else {
                "M/d/yyyy"
            }
        }
        ClockKind::Time => {
            if is_ja {
                "H:mm"
            } else {
                "h:mm tt"
            }
        }
        ClockKind::DateTime => {
            if is_ja {
                "yyyy/MM/dd H:mm"
            } else {
                "M/d/yyyy h:mm tt"
            }
        }
        ClockKind::Day => "dddd",
    };
    let fmt = custom_format.unwrap_or(default_fmt);
    Some(format_dotnet_datetime(dt, fmt, is_ja))
}

fn format_dotnet_datetime(dt: LocalDateTime, fmt: &str, is_ja: bool) -> String {
    const JA_DAYS: [&str; 7] = [
        "日曜日",
        "月曜日",
        "火曜日",
        "水曜日",
        "木曜日",
        "金曜日",
        "土曜日",
    ];
    const JA_SHORT_DAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
    const EN_DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const EN_SHORT_DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const EN_MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const EN_SHORT_MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];

    let wd = dt.weekday_sun0() as usize;
    let m_idx = (dt.month.saturating_sub(1) as usize).min(11);
    let mut out = String::new();
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '\'' || ch == '"' {
            let quote = ch;
            i += 1;
            while i < chars.len() && chars[i] != quote {
                out.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            continue;
        }
        if matches!(ch, 'y' | 'M' | 'd' | 'H' | 'h' | 'm' | 's' | 't') {
            let start = i;
            while i < chars.len() && chars[i] == ch {
                i += 1;
            }
            let count = i - start;
            match (ch, count) {
                ('y', 1) => out.push_str(&format!("{}", dt.year % 100)),
                ('y', 2) => out.push_str(&format!("{:02}", dt.year % 100)),
                ('y', _) => out.push_str(&format!("{:04}", dt.year)),
                ('M', 1) => out.push_str(&format!("{}", dt.month)),
                ('M', 2) => out.push_str(&format!("{:02}", dt.month)),
                ('M', 3) => {
                    if is_ja {
                        out.push_str(&format!("{}月", dt.month));
                    } else {
                        out.push_str(EN_SHORT_MONTHS[m_idx]);
                    }
                }
                ('M', _) => {
                    if is_ja {
                        out.push_str(&format!("{}月", dt.month));
                    } else {
                        out.push_str(EN_MONTHS[m_idx]);
                    }
                }
                ('d', 1) => out.push_str(&format!("{}", dt.day)),
                ('d', 2) => out.push_str(&format!("{:02}", dt.day)),
                ('d', 3) => out.push_str(if is_ja {
                    JA_SHORT_DAYS[wd]
                } else {
                    EN_SHORT_DAYS[wd]
                }),
                ('d', _) => out.push_str(if is_ja { JA_DAYS[wd] } else { EN_DAYS[wd] }),
                ('H', 1) => out.push_str(&format!("{}", dt.hour)),
                ('H', _) => out.push_str(&format!("{:02}", dt.hour)),
                ('h', 1) => {
                    let h12 = match dt.hour % 12 {
                        0 => 12,
                        v => v,
                    };
                    out.push_str(&format!("{h12}"));
                }
                ('h', _) => {
                    let h12 = match dt.hour % 12 {
                        0 => 12,
                        v => v,
                    };
                    out.push_str(&format!("{h12:02}"));
                }
                ('m', 1) => out.push_str(&format!("{}", dt.minute)),
                ('m', _) => out.push_str(&format!("{:02}", dt.minute)),
                ('s', 1) => out.push_str(&format!("{}", dt.second)),
                ('s', _) => out.push_str(&format!("{:02}", dt.second)),
                ('t', _) => {
                    let pm = dt.hour >= 12;
                    out.push_str(if is_ja {
                        if pm { "午後" } else { "午前" }
                    } else if pm {
                        "PM"
                    } else {
                        "AM"
                    });
                }
                _ => {}
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

fn apply_modifiers(input: &str, modifiers: &[String]) -> String {
    let mut value = input.to_owned();
    for m in modifiers {
        value = match m.as_str() {
            "uppercase" => value.to_uppercase(),
            "lowercase" => value.to_lowercase(),
            "trim" => value.trim().to_owned(),
            "percent-encode" => uri_escape_data_string(&value),
            "json-stringify" => json_escape(&value),
            _ => value,
        };
    }
    value
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            other => out.push(other),
        }
    }
    out
}

fn parse_snippet_pieces(template: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut i = 0;
    while i < template.len() {
        let Some(rel_open) = template[i..].find('{') else {
            literal.push_str(&template[i..]);
            break;
        };
        let open = i + rel_open;
        literal.push_str(&template[i..open]);
        let Some(rel_close) = template[open + 1..].find('}') else {
            literal.push_str(&template[open..]);
            break;
        };
        let close = open + 1 + rel_close;
        let source = &template[open..=close];
        if let Some(piece) = read_snippet_token(&template[open + 1..close], source) {
            if !literal.is_empty() {
                pieces.push(Piece::Literal(std::mem::take(&mut literal)));
            }
            pieces.push(piece);
            i = close + 1;
        } else {
            literal.push('{');
            i = open + 1;
        }
    }
    if !literal.is_empty() {
        pieces.push(Piece::Literal(literal));
    }
    pieces
}

fn read_snippet_token(body: &str, source: &str) -> Option<Piece> {
    let parts = split_pipes(body)?;
    if parts.is_empty() {
        return None;
    }
    let modifiers: Vec<String> = parts[1..].to_vec();
    if modifiers.iter().any(|m| {
        !matches!(
            m.as_str(),
            "uppercase" | "lowercase" | "trim" | "percent-encode" | "json-stringify" | "raw"
        )
    }) {
        return None;
    }
    let head = &parts[0];
    if head == "cursor" {
        return modifiers.is_empty().then_some(Piece::CursorMark);
    }
    if let Some(rest) = head.strip_prefix("snippet:") {
        let key = rest.trim();
        return (!key.is_empty() && modifiers.is_empty()).then(|| Piece::Reference {
            key: key.to_owned(),
            source: source.to_owned(),
        });
    }
    let (command, params) = read_command(head)?;
    match command.as_str() {
        "clipboard" => {
            if !only_keys(&params, &["offset"]) {
                return None;
            }
            let offset = if let Some(raw) = params.get("offset") {
                if !raw.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                raw.parse::<usize>().ok()?
            } else {
                0
            };
            Some(Piece::Clipboard { offset, modifiers })
        }
        "selection" | "selectedtext" => params.is_empty().then_some(Piece::Selection { modifiers }),
        "uuid" => params.is_empty().then_some(Piece::Uuid { modifiers }),
        "date" | "time" | "datetime" | "day" => {
            read_clock_piece(&command, &params, source, modifiers)
        }
        "argument" | "query" => read_argument_piece(&params, source, modifiers),
        "snippet" => {
            if only_keys(&params, &["name"])
                && modifiers.is_empty()
                && let Some(name) = params.get("name")
                && !name.trim().is_empty()
            {
                Some(Piece::Reference {
                    key: name.trim().to_owned(),
                    source: source.to_owned(),
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn read_clock_piece(
    command: &str,
    params: &HashMap<String, String>,
    source: &str,
    modifiers: Vec<String>,
) -> Option<Piece> {
    if !only_keys(params, &["offset", "format", "locale"]) {
        return None;
    }
    let format = params.get("format").cloned();
    let locale = params.get("locale").cloned();
    if (format.is_some() && locale.is_some())
        || format.as_deref() == Some("")
        || locale.as_deref() == Some("")
    {
        return None;
    }
    if let Some(loc) = &locale
        && !is_valid_locale_tag(loc)
    {
        return None;
    }
    let mut offsets = Vec::new();
    if let Some(raw_offsets) = params.get("offset") {
        let items: Vec<&str> = raw_offsets.split_whitespace().collect();
        if items.is_empty() {
            return None;
        }
        for item in items {
            let unit = item.chars().last()?;
            if !matches!(unit, 'm' | 'h' | 'd' | 'M' | 'y') || item.len() < 2 {
                return None;
            }
            let num_str = &item[..item.len() - unit.len_utf8()];
            if !num_str
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-'))
            {
                return None;
            }
            let amount: i64 = num_str.parse().ok()?;
            offsets.push((unit, amount));
        }
    }
    let kind = match command {
        "date" => ClockKind::Date,
        "time" => ClockKind::Time,
        "datetime" => ClockKind::DateTime,
        _ => ClockKind::Day,
    };
    Some(Piece::Clock {
        kind,
        offsets,
        format,
        locale,
        source: source.to_owned(),
        modifiers,
    })
}

fn read_argument_piece(
    params: &HashMap<String, String>,
    source: &str,
    modifiers: Vec<String>,
) -> Option<Piece> {
    if !only_keys(params, &["name", "default", "options"]) {
        return None;
    }
    let name = params
        .get("name")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    if params.contains_key("name") && name.is_empty() {
        return None;
    }
    let mut options = Vec::new();
    if let Some(raw_options) = params.get("options") {
        options = raw_options
            .split(',')
            .map(|o| o.trim().to_owned())
            .filter(|o| !o.is_empty())
            .collect();
        if options.is_empty() {
            return None;
        }
    }
    Some(Piece::Argument {
        name,
        options,
        default: params.get("default").cloned(),
        source: source.to_owned(),
        modifiers,
    })
}

fn only_keys(params: &HashMap<String, String>, allowed: &[&str]) -> bool {
    params.keys().all(|k| allowed.contains(&k.as_str()))
}

fn split_pipes(body: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in body.chars() {
        if escaped {
            current.push(c);
            escaped = false;
        } else if c == '\\' && quoted {
            current.push(c);
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
            current.push(c);
        } else if c == '|' && !quoted {
            parts.push(current.trim().to_owned());
            current.clear();
        } else {
            current.push(c);
        }
    }
    if quoted || escaped {
        return None;
    }
    parts.push(current.trim().to_owned());
    parts.iter().all(|p| !p.is_empty()).then_some(parts)
}

fn read_command(head: &str) -> Option<(String, HashMap<String, String>)> {
    let chars: Vec<(usize, char)> = head.char_indices().collect();
    let skip_ws = |mut idx: usize| -> usize {
        while idx < chars.len() && chars[idx].1.is_whitespace() {
            idx += 1;
        }
        idx
    };
    let starts_param = |idx: usize| -> bool {
        let mut p = idx;
        while p < chars.len() && !chars[p].1.is_whitespace() && chars[p].1 != '=' {
            p += 1;
        }
        if p == idx {
            return false;
        }
        let eq = skip_ws(p);
        eq < chars.len() && chars[eq].1 == '='
    };

    let mut i = skip_ws(0);
    let cmd_start = i;
    while i < chars.len() && !chars[i].1.is_whitespace() && chars[i].1 != '=' {
        i += 1;
    }
    if i == cmd_start {
        return None;
    }
    let slice_range = |start: usize, end: usize| -> &str {
        let b0 = if start < chars.len() {
            chars[start].0
        } else {
            head.len()
        };
        let b1 = if end < chars.len() {
            chars[end].0
        } else {
            head.len()
        };
        &head[b0..b1]
    };
    let command = slice_range(cmd_start, i).to_lowercase();
    let mut params = HashMap::new();
    loop {
        i = skip_ws(i);
        if i >= chars.len() {
            break;
        }
        let key_start = i;
        while i < chars.len() && !chars[i].1.is_whitespace() && chars[i].1 != '=' {
            i += 1;
        }
        if i == key_start {
            return None;
        }
        let key = slice_range(key_start, i).to_owned();
        i = skip_ws(i);
        if i >= chars.len() || chars[i].1 != '=' {
            return None;
        }
        i = skip_ws(i + 1);
        let value = if i < chars.len() && chars[i].1 == '"' {
            let (val, next) = read_quoted_chars(&chars, i + 1)?;
            i = next;
            val
        } else {
            let val_start = i;
            let mut end = i;
            while i < chars.len() {
                if chars[i].1.is_whitespace() {
                    let after = skip_ws(i);
                    if starts_param(after) {
                        i = after;
                        break;
                    }
                    i = after;
                } else {
                    i += 1;
                    end = i;
                }
            }
            if end == val_start {
                return None;
            }
            slice_range(val_start, end).to_owned()
        };
        if params.contains_key(&key) {
            return None;
        }
        params.insert(key, value);
    }
    Some((command, params))
}

fn read_quoted_chars(chars: &[(usize, char)], mut i: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    while i < chars.len() {
        let c = chars[i].1;
        i += 1;
        if c == '"' {
            return Some((out, i));
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        if i >= chars.len() {
            return None;
        }
        let esc = chars[i].1;
        i += 1;
        match esc {
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx(clipboard: &[&str]) -> SnippetContext {
        // 2026-09-25 14:30 JST (Friday)
        SnippetContext {
            clipboard_history: clipboard.iter().map(|s| (*s).to_owned()).collect(),
            selection: "選んだ文字".to_owned(),
            now: LocalDateTime {
                year: 2026,
                month: 9,
                day: 25,
                hour: 14,
                minute: 30,
                second: 0,
            },
            locale: "ja-JP".to_owned(),
            fixed_uuid: Some("uuid-1".to_owned()),
        }
    }

    fn snip(text: &str) -> SnippetRef {
        SnippetRef {
            id: "self".to_owned(),
            name: "s".to_owned(),
            text: text.to_owned(),
            keyword: None,
            enabled: true,
            show_confirmation: false,
            is_shared: false,
        }
    }

    #[test]
    fn quicklink_template_matches_friday_semantics() {
        assert!(quicklink_has_arguments("https://example.com/?q={argument}"));
        assert!(!quicklink_is_url_like(r"C:\Work\{argument}"));
        assert!(!quicklink_is_url_like("file:///C:/test"));
        assert!(quicklink_is_url_like("mailto:{argument}"));

        let args = quicklink_arguments(
            r#"https://ex.com/{argument name="a"}/{argument name="b" default="1"}/{argument name="a" default="2"}"#,
        );
        assert_eq!(args.len(), 2);
        assert_eq!(args[0].default.as_deref(), Some("2"));

        let mut vals = HashMap::new();
        vals.insert("q".to_owned(), "日本語 & a+b".to_owned());
        assert_eq!(
            quicklink_fill(r#"https://ex.com/?q={argument name="q"}"#, &vals),
            "https://ex.com/?q=%E6%97%A5%E6%9C%AC%E8%AA%9E%20%26%20a%2Bb"
        );
        assert_eq!(
            quicklink_fill(r#"C:\Dir\{argument name="q"}"#, &vals),
            r"C:\Dir\日本語 & a+b"
        );
    }

    #[test]
    fn snippet_values_and_modifiers_match_friday_tests() {
        let ctx = test_ctx(&["今のコピー", "ひとつ前"]);
        let vals = HashMap::new();
        let cases = [
            ("{clipboard}", "今のコピー"),
            ("{clipboard offset=1}", "ひとつ前"),
            ("{clipboard offset=5}", ""),
            ("{selection}", "選んだ文字"),
            ("{selectedText}", "選んだ文字"),
            ("{uuid}", "uuid-1"),
            ("{date}", "2026/09/25"),
            ("{time}", "14:30"),
            ("{datetime}", "2026/09/25 14:30"),
            ("{day}", "金曜日"),
            (r#"{date format="yyyy-MM-dd"}"#, "2026-09-25"),
            ("{date format=M月d日, yyyy}", "9月25日, 2026"),
            (r#"{day locale="en-US"}"#, "Friday"),
            (r#"{date offset="+1d" format="MM-dd"}"#, "09-26"),
            (r#"{time offset="+3h +30m"}"#, "18:00"),
            (r#"{date offset="-1M" format="yyyy-MM"}"#, "2026-08"),
            (r#"{date offset="+10000y"}"#, r#"{date offset="+10000y"}"#),
            (r#"{date offset="+200000M"}"#, r#"{date offset="+200000M"}"#),
            ("{{date}}", "{2026/09/25}"),
            ("a { b", "a { b"),
        ];
        for (tmpl, expected) in cases {
            let res = snippet_expand(&snip(tmpl), &[], &ctx, &vals);
            assert_eq!(res.text, expected, "template: {tmpl}");
        }

        let mod_ctx = test_ctx(&[" aBc "]);
        for (tmpl, expected) in [
            ("{clipboard | uppercase}", " ABC "),
            ("{clipboard | trim | uppercase}", "ABC"),
            ("{clipboard|lowercase}", " abc "),
            ("{clipboard | percent-encode}", "%20aBc%20"),
            ("{clipboard | raw}", " aBc "),
        ] {
            let res = snippet_expand(&snip(tmpl), &[], &mod_ctx, &vals);
            assert_eq!(res.text, expected, "mod: {tmpl}");
        }

        let json_ctx = test_ctx(&["a\"b\\c\nd\u{0001}"]);
        assert_eq!(
            snippet_expand(&snip("{clipboard | json-stringify}"), &[], &json_ctx, &vals).text,
            "a\\\"b\\\\c\\nd\\u0001"
        );
    }

    #[test]
    fn snippet_malformed_and_arguments_and_nesting_match_friday() {
        let ctx = test_ctx(&[]);
        let vals = HashMap::new();
        for bad in [
            "{unknown}",
            "{clipboard | shout}",
            "{clipboard offset=-1}",
            "{clipboard offset=1 offset=2}",
            r#"{date format="yyyy" locale="en-US"}"#,
            r#"{date locale="xx-invalid-zz"}"#,
            r#"{date offset="+1w"}"#,
            r#"{argument options=" , "}"#,
            "{cursor | trim}",
            r#"{date format="unterminated}"#,
            "{ }",
        ] {
            assert_eq!(snippet_expand(&snip(bad), &[], &ctx, &vals).text, bad);
        }

        let s = snip(
            r#"{argument name="宛先"} 様 {argument} {argument name="宛先"} {argument name="敬称" default="さん"} {argument name="部署" options="営業, 開発"}"#,
        );
        let args = snippet_arguments(&s, &[]);
        assert_eq!(
            args.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            vec!["宛先", "", "部署"]
        );
        assert_eq!(args[1].display_name(), "引数");
        let mut filled_vals = HashMap::new();
        filled_vals.insert("宛先".to_owned(), "田中".to_owned());
        filled_vals.insert(String::new(), "x".to_owned());
        filled_vals.insert("部署".to_owned(), "開発".to_owned());
        let expanded = snippet_expand(&s, &[], &ctx, &filled_vals);
        assert_eq!(expanded.text, "田中 様 x 田中 さん 開発");
        assert!(expanded.missing_arguments.is_empty());

        // Nested snippet + cycle safety
        let inner = SnippetRef {
            id: "inner".to_owned(),
            name: "inner".to_owned(),
            text: r#"{argument name=部署 options="営業,, 開発 , " default=開発}"#.to_owned(),
            keyword: None,
            enabled: true,
            show_confirmation: false,
            is_shared: false,
        };
        let outer =
            snip("{argument name=宛先}{snippet:inner}{snippet:inner}{argument default=さん}");
        let mut nest_vals = HashMap::new();
        nest_vals.insert("宛先".to_owned(), "{date}".to_owned());
        nest_vals.insert("部署".to_owned(), "営業".to_owned());
        let nest_res = snippet_expand(&outer, &[inner], &ctx, &nest_vals);
        assert_eq!(nest_res.text, "{date}営業営業さん");

        // Cursor position
        let cur = snippet_expand(&snip("Hello {cursor}World"), &[], &ctx, &vals);
        assert_eq!(cur.text, "Hello World");
        assert_eq!(cur.cursor_from_end, Some(5));

        // Grapheme-aware cursor count: ZWJ family emoji + flag + combining e-acute = 3 graphemes
        let grapheme = snippet_expand(&snip("Hi {cursor}👨‍👩‍👧‍👦🇯🇵e\u{0301}"), &[], &ctx, &vals);
        assert_eq!(grapheme.text, "Hi 👨‍👩‍👧‍👦🇯🇵e\u{0301}");
        assert_eq!(grapheme.cursor_from_end, Some(3));
    }
}
