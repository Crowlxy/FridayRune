use std::fmt::{self, Write};

use chrono::{Datelike, Local, NaiveDate, NaiveTime, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

pub(super) const MANIFEST_NAME: &str = "release.json";
pub(super) const EXE_NAME: &str = "friday.exe";
const PREFIX: &str = "app-";
const PARTIAL: &str = ".partial";

// System.Version accepts two to four signed, nonnegative i32 components, then
// AppVersion normalizes to three. GitHub tag validation has its own SemVer parser.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct AppVersion(i32, i32, i32);

impl AppVersion {
    pub(super) fn parse(text: &str) -> Option<Self> {
        fn component(text: &str) -> Option<i32> {
            let text = text
                .trim_end_matches('\0')
                .trim_matches(|c: char| matches!(c, ' ' | '\t'..='\r'));
            text.parse::<i32>().ok().filter(|value| *value >= 0)
        }

        let mut parts = text.trim().split('.');
        let major = component(parts.next()?)?;
        let minor = component(parts.next()?)?;
        let patch = parts.next().map_or(Some(0), component)?;
        if let Some(revision) = parts.next() {
            component(revision)?;
        }
        parts.next().is_none().then_some(Self(major, minor, patch))
    }

    pub(super) fn from_directory_name(name: &str) -> Option<Self> {
        if strip_suffix(name, PARTIAL).is_some()
            || !name.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX)
        {
            return None;
        }
        Self::parse(&name[PREFIX.len()..])
    }

    pub(super) fn directory_name(self, partial: bool) -> String {
        let suffix = if partial { PARTIAL } else { "" };
        format!("{PREFIX}{self}{suffix}")
    }
}

impl fmt::Display for AppVersion {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}.{}.{}", self.0, self.1, self.2)
    }
}

pub(super) fn is_safe_relative_path(path: &str) -> bool {
    !path.trim().is_empty()
        && !path.contains(':')
        && path
            .split(['/', '\\'])
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn strip_suffix<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let (head, tail) = text.split_at_checked(text.len().checked_sub(suffix.len())?)?;
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

#[derive(Debug)]
pub(super) struct VersionDirectory<T> {
    pub(super) name: T,
    pub(super) version: AppVersion,
    pub(super) partial: bool,
    pub(super) ready: bool,
}

impl<T> VersionDirectory<T> {
    pub(super) fn parse(name: &str, value: T, ready: bool) -> Option<Self> {
        let partial = strip_suffix(name, PARTIAL);
        Some(Self {
            name: value,
            version: AppVersion::from_directory_name(partial.unwrap_or(name))?,
            partial: partial.is_some(),
            ready: partial.is_none() && ready,
        })
    }
}

pub(super) fn obsolete_directories<T>(
    directories: &[VersionDirectory<T>],
    current: AppVersion,
) -> Vec<&T> {
    let mut older_ready: Vec<_> = directories
        .iter()
        .filter(|dir| dir.version < current && dir.ready)
        .collect();
    older_ready.sort_by_key(|dir| std::cmp::Reverse(dir.version));
    older_ready
        .into_iter()
        .skip(1)
        .chain(directories.iter().filter(|dir| {
            (!dir.partial && !dir.ready && dir.version < current)
                || (dir.partial && dir.version <= current)
        }))
        .map(|dir| &dir.name)
        .collect()
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReleaseManifest {
    pub(super) version: String,
    #[serde(default = "beta", skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
    #[serde(default = "default_published_at")]
    published_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    feed: Option<String>,
    #[serde(default, deserialize_with = "null_as_empty")]
    notes: Vec<Option<String>>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub(super) files: Vec<Option<ReleaseFile>>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct ReleaseFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<String>,
    #[serde(default)]
    pub(super) size: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) sha256: Option<String>,
}

impl ReleaseManifest {
    pub(super) fn for_executable(version: AppVersion, size: i64, sha256: String) -> Self {
        Self {
            version: version.to_string(),
            channel: Some("stable".to_owned()),
            published_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            feed: Some("https://github.com/Crowlxy/FridayRune/releases".to_owned()),
            notes: Vec::new(),
            files: vec![Some(ReleaseFile {
                path: Some(EXE_NAME.to_owned()),
                size,
                sha256: Some(sha256),
            })],
        }
    }

    pub(super) fn parse(json: &str) -> Option<Self> {
        let object = serde_json::from_str::<serde_json::Value>(json).ok()?;
        // System.Text.Json binds properties by name and ignores unknown fields.
        if !object.is_object() {
            return None;
        }
        let mut manifest = serde_json::from_value::<Self>(object).ok()?;
        AppVersion::parse(&manifest.version)?;
        manifest.published_at = normalize_published_at(&manifest.published_at)?;
        Some(manifest)
    }

    pub(super) fn serialize(&self) -> Result<String, serde_json::Error> {
        let json = serde_json::to_string_pretty(self)?;
        let mut escaped = String::with_capacity(json.len());
        for c in json.chars() {
            match c {
                '\n' => escaped.push_str("\r\n"),
                c if c >= '\u{7f}'
                    && (c.is_control()
                        || c.is_whitespace()
                        || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{feff}' | '\u{fffe}'..)) =>
                {
                    for word in c.encode_utf16(&mut [0; 2]) {
                        let _ = write!(escaped, "\\u{word:04X}");
                    }
                }
                _ => escaped.push(c),
            }
        }
        // serde writes C0 hexadecimal escape digits in lowercase.
        let mut output = String::with_capacity(escaped.len());
        let mut chars = escaped.chars();
        while let Some(c) = chars.next() {
            output.push(c);
            if c == '\\'
                && let Some(next) = chars.next()
            {
                output.push(next);
                if next == 'u' {
                    output.extend(chars.by_ref().take(4).map(|c| c.to_ascii_uppercase()));
                }
            }
        }
        Ok(output)
    }

    pub(super) fn display_version(&self) -> String {
        if let Some(channel) = self
            .channel
            .as_deref()
            .filter(|c| !c.is_empty() && *c != "stable")
        {
            let mut chars = channel.chars();
            if let Some(first) = chars.next() {
                let mut uppercase = first.to_uppercase();
                let upper = uppercase
                    .next()
                    .filter(|_| uppercase.next().is_none())
                    .unwrap_or(first);
                return format!("{} {upper}{}", self.version, chars.as_str());
            }
        }
        self.version.clone()
    }
}

fn beta() -> Option<String> {
    Some("beta".to_owned())
}

fn default_published_at() -> String {
    "0001-01-01T00:00:00+00:00".to_owned()
}

fn null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

// The .NET writer emits a numeric offset, seconds, and at most seven fractional digits.
fn normalize_published_at(text: &str) -> Option<String> {
    let date = text.get(..10)?;
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    if date.year() < 1 {
        return None;
    }
    let mut tail = text.get(10..)?;
    let mut time = NaiveTime::MIN;
    let mut fraction = "";
    if let Some(rest) = tail.strip_prefix('T') {
        let mut end = 5;
        if rest.as_bytes().get(5) == Some(&b':') {
            end += 3;
        }
        time = NaiveTime::parse_from_str(
            rest.get(..end)?,
            if end == 5 { "%H:%M" } else { "%H:%M:%S" },
        )
        .ok()?;
        if time.nanosecond() != 0 {
            return None;
        }
        tail = rest.get(end..)?;
        if end == 8
            && let Some(rest) = tail.strip_prefix('.')
        {
            let count = rest.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=16).contains(&count) {
                return None;
            }
            fraction = rest[..count.min(7)].trim_end_matches('0');
            tail = &rest[count..];
        }
    } else if !tail.is_empty() {
        return None;
    }
    let offset = match tail {
        "" => {
            Local
                .from_local_datetime(&date.and_time(time))
                .latest()?
                .offset()
                .local_minus_utc()
                / 60
        }
        "Z" => 0,
        offset => {
            let sign = match offset.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hours = two_digits(offset.get(1..3)?)?;
            let minutes = match offset.get(3..)? {
                "" => 0,
                rest => two_digits(rest.strip_prefix(':')?)?,
            };
            if minutes >= 60 || hours * 60 + minutes > 14 * 60 {
                return None;
            }
            sign * (hours * 60 + minutes)
        }
    };
    let utc = date
        .and_time(time)
        .checked_sub_signed(chrono::Duration::minutes(i64::from(offset)))?;
    if !(1..=9999).contains(&utc.year()) {
        return None;
    }
    let mut result = date.and_time(time).format("%Y-%m-%dT%H:%M:%S").to_string();
    if !fraction.is_empty() {
        result.push('.');
        result.push_str(fraction);
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.abs();
    let _ = write!(result, "{sign}{:02}:{:02}", offset / 60, offset % 60);
    Some(result)
}

fn two_digits(text: &str) -> Option<i32> {
    if text.len() == 2 && text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_version_compatibility() {
        assert!(AppVersion::parse("1.10") > AppVersion::parse("1.2.0"));
        assert_eq!(AppVersion::parse("1.2.3.4"), AppVersion::parse("1.2.3"));
        assert!(AppVersion::parse("1.2.3-rc.1").is_none());
        assert!(AppVersion::parse("1.2.2147483648").is_none());
        let version = AppVersion::parse("1.2.3").unwrap();
        assert_eq!(version.directory_name(true), "app-1.2.3.partial");
        assert_eq!(version.directory_name(false), "app-1.2.3");
    }

    #[test]
    fn manifest_uses_original_defaults_and_escaping() {
        let manifest = ReleaseManifest::parse(
            r#"{"version":"1.2","notes":["変更点🦊"],"files":[{"path":"friday.exe","size":3,"sha256":"abcd"}]}"#,
        )
        .unwrap();
        assert_eq!(manifest.display_version(), "1.2 Beta");
        assert!(
            manifest
                .serialize()
                .unwrap()
                .contains("変更点\\uD83E\\uDD8A")
        );
        assert_eq!(manifest.files[0].as_ref().unwrap().size, 3);
        assert!(ReleaseManifest::parse(r#"{"version":"1.2","files":[{"size":"3"}]}"#).is_none());
    }

    #[test]
    fn relative_paths_stay_inside_their_version() {
        assert!(is_safe_relative_path("nested/friday.exe"));
        assert!(is_safe_relative_path("nested\\friday.exe"));
        for path in ["", " ", "../friday.exe", "x\\..\\b", "C:b", "/x", "a//b"] {
            assert!(!is_safe_relative_path(path), "{path}");
        }
    }

    #[test]
    fn obsolete_keeps_one_ready_older_version() {
        let entries = [
            ("app-1.0", true),
            ("app-1.1", false),
            ("app-1.2", true),
            ("app-1.3.PARTIAL", false),
            ("app-1.4.partial", false),
            ("app-1.4", true),
        ];
        let versions: Vec<_> = entries
            .into_iter()
            .filter_map(|(name, ready)| VersionDirectory::parse(name, name, ready))
            .collect();
        assert_eq!(
            obsolete_directories(&versions, AppVersion::parse("1.3").unwrap()),
            vec![&"app-1.0", &"app-1.1", &"app-1.3.PARTIAL"]
        );
    }
}
