//! Folder-listing name order identical to C# Friday (`FileSearch.NaturalComparer`).
//!
//! C# compares ASCII digit runs as numbers and every other character alone with
//! `string.Compare(a, b, StringComparison.CurrentCultureIgnoreCase)`. On Windows, .NET 5+ runs
//! that through ICU (the `icu.dll` shipped with Windows 10 1903+), so this module builds the same
//! collator .NET does: the user's locale rules at secondary strength (case ignored) plus .NET's
//! custom rules that keep kana type and width apart. Without `icu.dll` it falls back to the
//! culture-free lowercase compare.

use std::cmp::Ordering;

/// C# `NaturalComparer` with the culture-aware per-character compare.
pub fn compare_natural(x: &str, y: &str) -> Ordering {
    friday_core::file_search::compare_natural_with(x, y, &compare_char)
}

/// C# `FileSearch.CompareEntries`: folders first, natural name order, ordinal path.
pub fn compare_folder_entries(a: (bool, &str, &str), b: (bool, &str, &str)) -> Ordering {
    friday_core::file_search::compare_folder_entries_with(a, b, &compare_char)
}

/// `string.Compare(a.ToString(), b.ToString(), StringComparison.CurrentCultureIgnoreCase)`.
pub fn compare_char(a: char, b: char) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    #[cfg(windows)]
    if let Some(order) = icu::compare(a, b) {
        return order;
    }
    a.to_lowercase().cmp(b.to_lowercase())
}

#[allow(
    clippy::missing_const_for_thread_local,
    reason = "false positive on rust-1.99: the COLLATOR initializer is already `const`"
)]
#[cfg(windows)]
mod icu {
    use std::cell::Cell;
    use std::cmp::Ordering;
    use std::ffi::c_void;

    type UCollator = c_void;
    /// `UCOL_DEFAULT`.
    const DEFAULT: i32 = -1;
    /// `UCOL_SECONDARY`: what .NET uses for `IgnoreCase` (case is a tertiary difference).
    const SECONDARY: i32 = 1;

    /// `UParseError` (line, offset, preContext[16], postContext[16]).
    #[repr(C)]
    struct ParseError {
        line: i32,
        offset: i32,
        pre: [u16; 16],
        post: [u16; 16],
    }

    #[link(name = "icu")]
    unsafe extern "C" {
        fn ucol_open(locale: *const u8, status: *mut i32) -> *mut UCollator;
        fn ucol_close(coll: *mut UCollator);
        fn ucol_getRules(coll: *const UCollator, len: *mut i32) -> *const u16;
        fn ucol_openRules(
            rules: *const u16,
            rules_len: i32,
            normalization: i32,
            strength: i32,
            parse_error: *mut ParseError,
            status: *mut i32,
        ) -> *mut UCollator;
        fn ucol_strcoll(
            coll: *const UCollator,
            source: *const u16,
            source_len: i32,
            target: *const u16,
            target_len: i32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }

    /// The user's locale as an ICU id (`ja-JP` → `ja_JP`), NUL-terminated.
    fn user_locale() -> Vec<u8> {
        let mut buf = [0u16; 85];
        // SAFETY: `buf` holds LOCALE_NAME_MAX_LENGTH (85) UTF-16 units.
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        let name = if len > 1 {
            String::from_utf16_lossy(&buf[..len as usize - 1])
        } else {
            String::new()
        };
        let mut id: Vec<u8> = name.replace('-', "_").into_bytes();
        id.push(0);
        id
    }

    /// .NET `g_HiraganaWithoutVoicedSoundMarkChars`: hiragana whose katakana gets a custom rule
    /// (voiced forms are left out to avoid clashing with the locale's own voicing rules).
    const HIRAGANA_WITHOUT_VOICED: [u16; 61] = [
        0x3041, 0x3042, 0x3043, 0x3044, 0x3045, 0x3046, 0x3047, 0x3048, 0x3049, 0x304A, 0x304B,
        0x304D, 0x304F, 0x3051, 0x3053, 0x3055, 0x3057, 0x3059, 0x305B, 0x305D, 0x305F, 0x3061,
        0x3063, 0x3064, 0x3066, 0x3068, 0x306A, 0x306B, 0x306C, 0x306D, 0x306E, 0x306F, 0x3072,
        0x3075, 0x3078, 0x307B, 0x307E, 0x307F, 0x3080, 0x3081, 0x3082, 0x3083, 0x3084, 0x3085,
        0x3086, 0x3087, 0x3088, 0x3089, 0x308A, 0x308B, 0x308C, 0x308D, 0x308E, 0x308F, 0x3090,
        0x3091, 0x3092, 0x3093, 0x3095, 0x3096, 0x309D,
    ];

    /// Narrow forms of the halfwidth katakana `U+FF61..=U+FF9D` (0: `U+FF70`, not in .NET's
    /// `g_HalfFullLowerChars`).
    const HALFWIDTH_KATAKANA: [u16; 61] = [
        0x3002, 0x300C, 0x300D, 0x3001, 0x30FB, 0x30F2, 0x30A1, 0x30A3, 0x30A5, 0x30A7, 0x30A9,
        0x30E3, 0x30E5, 0x30E7, 0x30C3, 0, 0x30A2, 0x30A4, 0x30A6, 0x30A8, 0x30AA, 0x30AB, 0x30AD,
        0x30AF, 0x30B1, 0x30B3, 0x30B5, 0x30B7, 0x30B9, 0x30BB, 0x30BD, 0x30BF, 0x30C1, 0x30C4,
        0x30C6, 0x30C8, 0x30CA, 0x30CB, 0x30CC, 0x30CD, 0x30CE, 0x30CF, 0x30D2, 0x30D5, 0x30D8,
        0x30DB, 0x30DE, 0x30DF, 0x30E0, 0x30E1, 0x30E2, 0x30E4, 0x30E6, 0x30E8, 0x30E9, 0x30EA,
        0x30EB, 0x30EC, 0x30ED, 0x30EF, 0x30F3,
    ];

    /// .NET `g_HalfFullLowerChars` / `g_HalfFullHigherChars`, in .NET's order.
    fn width_pairs() -> Vec<(u32, u32)> {
        let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(212);
        // Fullwidth ASCII (no `\` ↔ `＼`).
        pairs.extend(
            (0x21..=0x7E)
                .filter(|&c| c != 0x5C)
                .map(|c| (c, c + 0xFEE0)),
        );
        pairs.extend([
            (0x00A2, 0xFFE0),
            (0x00A3, 0xFFE1),
            (0x00AC, 0xFFE2),
            (0x00AF, 0xFFE3),
            (0x00A6, 0xFFE4),
            (0x00A5, 0xFFE5),
            (0x20A9, 0xFFE6),
        ]);
        for (i, &narrow) in HALFWIDTH_KATAKANA.iter().enumerate() {
            if narrow != 0 {
                pairs.push((u32::from(narrow), 0xFF61 + i as u32));
            }
        }
        // Halfwidth Hangul ↔ compatibility jamo.
        pairs.push((0x3164, 0xFFA0));
        for (wide_start, narrow_start, count) in [
            (0xFFA1, 0x3131, 30),
            (0xFFC2, 0x314F, 6),
            (0xFFCA, 0x3155, 6),
            (0xFFD2, 0x315B, 6),
            (0xFFDA, 0x3161, 3),
        ] {
            pairs.extend((0..count).map(|k| (narrow_start + k, wide_start + k)));
        }
        pairs
    }

    /// .NET `CloneCollatorWithOptions` for `IgnoreCase` (pal_collation.c): secondary strength
    /// would also drop kana type and width, so it appends `FillIgnoreKanaRules` /
    /// `FillIgnoreWidthRules` with primary differences (`&ぁ<ァ`, `&A<Ａ`, `&ア<ｱ`, escaping
    /// ASCII syntax characters), puts fullwidth case back together (`&ａ=Ａ`), and ends with the
    /// `&a=a` terminator.
    fn dotnet_custom_rules() -> String {
        let push = |rules: &mut String, lower: u32, op: char, higher: u32| {
            let (Some(lower), Some(higher)) = (char::from_u32(lower), char::from_u32(higher))
            else {
                return;
            };
            rules.push('&');
            // .NET `NeedsEscape`.
            if matches!(lower, '\u{21}'..='\u{2F}' | '\u{3A}'..='\u{40}' | '\u{5B}'..='\u{60}' | '\u{7B}'..='\u{7E}')
            {
                rules.push('\\');
            }
            rules.push(lower);
            rules.push(op);
            rules.push(higher);
        };
        let mut rules = String::with_capacity(2048);
        for &h in &HIRAGANA_WITHOUT_VOICED {
            push(&mut rules, u32::from(h), '<', u32::from(h) + 0x60);
        }
        for (lower, higher) in width_pairs() {
            push(&mut rules, lower, '<', higher);
        }
        for upper in 0xFF21..=0xFF3A {
            push(&mut rules, upper + 0x20, '=', upper);
        }
        rules.push_str("&a=a");
        rules
    }

    /// The locale's collator with .NET's `CurrentCultureIgnoreCase` options.
    fn open() -> Option<*mut UCollator> {
        let locale = user_locale();
        let mut status = 0i32;
        // SAFETY: `locale` is NUL-terminated and `status` is writable.
        let base = unsafe { ucol_open(locale.as_ptr(), &mut status) };
        if base.is_null() || status > 0 {
            return None;
        }
        let mut len = 0i32;
        // SAFETY: `base` is live; ICU writes the length of the rules it owns into `len`.
        let base_rules = unsafe { ucol_getRules(base, &mut len) };
        let mut rules: Vec<u16> = if base_rules.is_null() || len <= 0 {
            Vec::new()
        } else {
            // SAFETY: ICU guarantees `len` readable units at `base_rules` while `base` lives.
            unsafe { std::slice::from_raw_parts(base_rules, len as usize) }.to_vec()
        };
        // SAFETY: `base` is live and not used after this.
        unsafe { ucol_close(base) };
        rules.extend(dotnet_custom_rules().encode_utf16());
        let mut parse = ParseError {
            line: 0,
            offset: 0,
            pre: [0; 16],
            post: [0; 16],
        };
        let mut status = 0i32;
        // SAFETY: `rules` holds `rules.len()` units; `parse` and `status` are writable.
        let coll = unsafe {
            ucol_openRules(
                rules.as_ptr(),
                rules.len() as i32,
                DEFAULT,
                SECONDARY,
                &mut parse,
                &mut status,
            )
        };
        (!coll.is_null() && status <= 0).then_some(coll)
    }

    // One collator per thread (ICU collators aren't shared across threads). Never closed:
    // it lives as long as the thread.
    // `UNOPENED` until first use; `0` once opening failed.
    const UNOPENED: usize = usize::MAX;
    thread_local!(static COLLATOR: Cell<usize> = const { Cell::new(UNOPENED) });

    fn collator() -> Option<*mut UCollator> {
        let ptr = COLLATOR.with(|cell| {
            if cell.get() == UNOPENED {
                cell.set(open().map_or(0, |c| c as usize));
            }
            cell.get()
        });
        (ptr != 0).then_some(ptr as *mut UCollator)
    }

    pub(super) fn compare(a: char, b: char) -> Option<Ordering> {
        let coll = collator()?;
        let (mut ab, mut bb) = ([0u16; 2], [0u16; 2]);
        let a16 = a.encode_utf16(&mut ab);
        let b16 = b.encode_utf16(&mut bb);
        // SAFETY: `coll` is a live collator owned by this thread; both slices are valid UTF-16
        // with their exact lengths.
        let r = unsafe {
            ucol_strcoll(
                coll,
                a16.as_ptr(),
                a16.len() as i32,
                b16.as_ptr(),
                b16.len() as i32,
            )
        };
        Some(r.cmp(&0))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// `.NET 10` (ICU, ja-JP) output of C# `NaturalComparer`; see testdata/natural_order_ja.txt.
    const FIXTURE: &str = include_str!("testdata/natural_order_ja.txt");

    fn field(name: &str) -> &'static str {
        FIXTURE
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('\t'))
            .unwrap()
    }

    fn ja_user_locale() -> bool {
        let mut buf = [0u16; 85];
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
        }
        // SAFETY: `buf` holds LOCALE_NAME_MAX_LENGTH UTF-16 units.
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        len > 1 && String::from_utf16_lossy(&buf[..len as usize - 1]) == "ja-JP"
    }

    #[test]
    fn symbols_sort_like_icu_not_like_code_points() {
        // ICU puts `_` before `-`, and `~` before letters; code-point order does the opposite.
        assert_eq!(compare_natural("a_b", "a-b"), Ordering::Less);
        assert_eq!(compare_natural("~x", "a"), Ordering::Less);
        assert_eq!(compare_natural("file2", "file10"), Ordering::Less);
        assert_eq!(compare_natural("Abc", "abc"), Ordering::Equal);
        assert_eq!(
            compare_folder_entries((false, "a", "1"), (true, "z", "2")),
            Ordering::Greater,
            "folders first"
        );
    }

    #[test]
    fn per_character_order_matches_dotnet_current_culture_ignore_case() {
        if !ja_user_locale() {
            eprintln!("skipped: the fixture was recorded for ja-JP");
            return;
        }
        let chars: Vec<char> = field("chars").chars().collect();
        let table: Vec<char> = field("table").chars().collect();
        let mut wrong = Vec::new();
        for (i, &a) in chars.iter().enumerate() {
            for (j, &b) in chars.iter().enumerate() {
                let want = match table[i * chars.len() + j] {
                    '<' => Ordering::Less,
                    '=' => Ordering::Equal,
                    _ => Ordering::Greater,
                };
                let got = compare_char(a, b);
                if got != want {
                    wrong.push(format!("{a:?} vs {b:?}: want {want:?} got {got:?}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} mismatches:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn name_list_sorts_exactly_like_csharp() {
        if !ja_user_locale() {
            eprintln!("skipped: the fixture was recorded for ja-JP");
            return;
        }
        let mut names: Vec<&str> = field("names").split('\u{1f}').collect();
        // Stable, like LINQ `OrderBy`.
        names.sort_by(|a, b| compare_natural(a, b));
        let want: Vec<&str> = field("sorted").split('\u{1f}').collect();
        assert_eq!(names, want);
    }
}
