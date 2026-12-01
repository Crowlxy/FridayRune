//! 文字列の「ゆるい一致」。ノートの検索・ノートの中の検索・メニューなど、索引を持たない画面の照合に使う（ADR-0099）。
//!
//! 検索コアの `relevance::normalize` と同じ畳み込み（書式文字を落とす・半角カナと全角英数・カタカナ・
//! 濁点の合成・Latin-1 の発音区別符号・小文字化）を、C# の文字列（UTF-16）のまま使う。
//! 畳み込みの定義を 1 か所に集めるのが目的で、C# 側の `CompareInfo` の比較と置き換える。
//!
//! 位置はすべて元の文字列の UTF-16 の添字（C# の `string` の添字と同じ）。純粋で、I/O を持たない。

use crate::relevance::{VoicedMark, compose_voiced, fold_char, is_format_char, voiced_mark};

/// 畳んだ文字 1 つ。元の UTF-16 での範囲（開始, 終了。終了は含まない）を持つ。
type FoldedChar = (char, u32, u32);

/// 小文字化。畳んだあとに小文字が複数文字になる字は無い（テストで全文字を確かめる）。
fn lowercase(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_lowercase();
    }
    // かな・漢字・ハングルには大小が無い。引く費用を避ける
    if matches!(ch, '\u{3040}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7A3}') {
        return ch;
    }
    ch.to_lowercase().next().unwrap_or(ch)
}

/// 書式文字か濁点・半濁点かもしれない単位。直後の単位がこれに当たらなければ、合成の確認を省ける。
fn may_modify(unit: u16) -> bool {
    matches!(unit, 0x00AD | 0x061C | 0x200B..=0x2069 | 0x3099..=0x309C | 0xFEFF..=0xFFFB)
}

fn mark_of(unit: u16) -> Option<VoicedMark> {
    char::from_u32(u32::from(unit)).and_then(voiced_mark)
}

fn is_format_unit(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_format_char)
}

/// UTF-16 を 1 文字ずつ畳みながら返す。確保をしない。
/// 並べた文字は `relevance::normalize_into` と同じ結果になる（テストで全文字について固定する）。
/// 対になっていない代用対は U+FFFD として扱う。
struct Folder<'a> {
    units: &'a [u16],
    at: usize,
}

fn fold_stream(units: &[u16]) -> Folder<'_> {
    Folder { units, at: 0 }
}

impl Iterator for Folder<'_> {
    type Item = FoldedChar;

    fn next(&mut self) -> Option<FoldedChar> {
        loop {
            let unit = *self.units.get(self.at)?;
            let start = self.at as u32;
            // 大多数: 畳むものが無い ASCII と漢字
            if unit < 0x80 {
                self.at += 1;
                return Some(((unit as u8).to_ascii_lowercase() as char, start, start + 1));
            }
            if (0x4E00..=0x9FFF).contains(&unit) {
                self.at += 1;
                let ch = char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER);
                return Some((ch, start, start + 1));
            }

            // かな本体: ひらがなはそのまま、カタカナはひらがなへ（`fold_char` と同じ）
            let mut folded = if (0x3041..=0x3096).contains(&unit) {
                self.at += 1;
                char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER)
            } else if (0x30A1..=0x30F6).contains(&unit) {
                self.at += 1;
                char::from_u32(u32::from(unit) - 0x60).unwrap_or(char::REPLACEMENT_CHARACTER)
            } else {
                let (ch, len) = decode(self.units, self.at);
                self.at += len;
                if is_format_char(ch) {
                    continue;
                }
                // 単独の濁点・半濁点は落とす（合成できるものは、直前の字が先読みで取り込む）
                if voiced_mark(ch).is_some() {
                    continue;
                }
                fold_char(ch)[0]
            };
            let mut end = self.at as u32;

            // 直後の濁点・半濁点を取り込む。間にある書式文字は読み飛ばす
            let mut next = self.at;
            while let Some(&candidate) = self.units.get(next) {
                if !may_modify(candidate) {
                    break;
                }
                if is_format_unit(candidate) {
                    next += 1;
                    continue;
                }
                let Some(mark) = mark_of(candidate) else {
                    break;
                };
                next += 1;
                self.at = next;
                // 合成できない印は落とす。直前の字はそのままなので、続く印はまたその字に合成されうる
                if let Some(composed) = compose_voiced(folded, mark) {
                    folded = composed;
                    end = next as u32;
                }
            }
            return Some((lowercase(folded), start, end));
        }
    }
}

/// `at` の位置の文字と、その UTF-16 の単位数。対になっていない代用対は U+FFFD（1 単位）。
fn decode(units: &[u16], at: usize) -> (char, usize) {
    let unit = units[at];
    if let Some(ch) = char::from_u32(u32::from(unit)) {
        return (ch, 1);
    }
    if (0xD800..0xDC00).contains(&unit)
        && let Some(&low) = units.get(at + 1)
        && (0xDC00..0xE000).contains(&low)
    {
        let code = 0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
        if let Some(ch) = char::from_u32(code) {
            return (ch, 2);
        }
    }
    (char::REPLACEMENT_CHARACTER, 1)
}

/// `needle` に当たる範囲を、`hay` の頭から順に最大 `max_matches` 件。重ならない。
/// 戻り値は元の UTF-16 の（開始, 長さ）。畳んで空になる `needle` は何にも当たらない。
///
/// 畳みながら 1 回だけ走査する（KMP）。`hay` の長さに比例した時間で、確保は `needle` のぶんだけ。
pub fn find_all(hay: &[u16], needle: &[u16], max_matches: usize) -> Vec<(u32, u32)> {
    let needle: Vec<char> = fold_stream(needle).map(|(c, _, _)| c).collect();
    let n = needle.len();
    let mut found = Vec::new();
    if n == 0 || max_matches == 0 {
        return found;
    }
    // failure[i] = needle[..=i] の最長の「真の接頭辞 = 接尾辞」の長さ
    let mut failure = vec![0usize; n];
    let mut k = 0usize;
    for i in 1..n {
        while k > 0 && needle[i] != needle[k] {
            k = failure[k - 1];
        }
        if needle[i] == needle[k] {
            k += 1;
        }
        failure[i] = k;
    }

    // 直近 n 文字の開始位置（輪になった配列）。一致の頭の位置を引く。剰余は 1 文字ごとの費用になるので使わない
    let mut starts = vec![0u32; n];
    let mut slot = 0usize;
    let mut state = 0usize;
    for (c, s, e) in fold_stream(hay) {
        starts[slot] = s;
        slot += 1;
        if slot == n {
            slot = 0;
        }
        while state > 0 && needle[state] != c {
            state = failure[state - 1];
        }
        if needle[state] == c {
            state += 1;
        }
        if state == n {
            // いま書いた位置の次（= slot）が、n 文字前の開始位置
            found.push((starts[slot], e - starts[slot]));
            if found.len() >= max_matches {
                break;
            }
            // 重ならない
            state = 0;
        }
    }
    found
}

/// UTF-16 の 1 単位を 1 対 1 で畳む。長さと添字が変わらないので、呼び出し側が自分の走査（あいまい一致の点数など）に使える。
///
/// `find_all` との違い: 濁点の合成・書式文字の削除のように文字数が変わる畳み込みはしない。
/// 代用対の単位はそのまま返す。
pub fn fold_unit(unit: u16) -> u16 {
    let Some(ch) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let folded = lowercase(fold_char(ch)[0]);
    u16::try_from(u32::from(folded)).unwrap_or(unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relevance::normalize;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn find(hay: &str, needle: &str) -> Vec<(u32, u32)> {
        find_all(&units(hay), &units(needle), 1000)
    }

    fn folded(text: &str) -> String {
        fold_stream(&units(text)).map(|(c, _, _)| c).collect()
    }

    #[test]
    fn folding_agrees_with_the_search_core() {
        let corpus = [
            "Excel",
            "Ｍｅｅｔｉｎｇ　ＮＯＴＥ",
            "プロジェクト計画書",
            "ﾌﾟﾛｼﾞｪｸﾄ ﾊﾟﾜｰ ｶﾞ",
            "ぷろじぇくと が゛",
            "Résumé Ünïcode Ångström",
            "zero\u{200B}width\u{FEFF}text",
            "İstanbul ǅ",
            "𠮷野家 😀 ABC",
            "ヴァイオリン ゔ",
            "ふ\u{200B}゛ ゛ゔ ﾊﾟ ｳﾞ ｶ゙",
            "わ゛゛゛ ゐ゛ ふ゛゜ ふ゜゛ ﾎﾞﾟ",
            "",
        ];
        for text in corpus {
            assert_eq!(folded(text), normalize(text), "{text:?}");
        }
    }

    #[test]
    fn folding_agrees_with_the_search_core_for_every_scalar_value() {
        // 畳んだあとに小文字が複数文字になる字が残らないこと（`lowercase` の前提）も、ここで確かめる
        for code in 0..=0x10FFFFu32 {
            let Some(ch) = char::from_u32(code) else {
                continue;
            };
            let text = ch.to_string();
            assert_eq!(folded(&text), normalize(&text), "U+{code:04X}");
        }
    }

    #[test]
    fn folding_agrees_with_the_search_core_for_a_character_and_marks() {
        let marks = [
            '\u{3099}', '\u{309A}', '\u{309B}', '\u{309C}', '\u{FF9E}', '\u{FF9F}',
        ];
        for code in (0x20..0x7Fu32)
            .chain(0x3040..=0x30FFu32)
            .chain(0xFF61..=0xFF9Fu32)
        {
            let Some(ch) = char::from_u32(code) else {
                continue;
            };
            for first in marks {
                let text = format!("{ch}{first}");
                assert_eq!(folded(&text), normalize(&text), "{text:?}");
                for second in marks {
                    let text = format!("{ch}{first}\u{200B}{second}");
                    assert_eq!(folded(&text), normalize(&text), "{text:?}");
                }
            }
        }
    }

    #[test]
    fn width_kana_and_case_are_ignored() {
        assert_eq!(find("Ａｂｃ ABC abc", "abc").len(), 3);
        assert_eq!(find("これはプロジェクトです", "ぷろじぇくと"), [(3, 6)]);
        assert_eq!(find("これはぷろじぇくとです", "プロジェクト"), [(3, 6)]);
        assert_eq!(find("全角ＡＢＣ", "abc"), [(2, 3)]);
    }

    #[test]
    fn half_width_kana_with_voiced_marks_is_one_match_with_the_original_range() {
        // ﾌ ﾟ ﾛ ｼ ﾞ ｪ ｸ ﾄ は 8 単位。畳むと「ぷろじぇくと」の 6 文字
        let hay = "これはﾌﾟﾛｼﾞｪｸﾄです";
        assert_eq!(find(hay, "ぷろじぇくと"), [(3, 8)]);
        assert_eq!(find(hay, "プロジェクト"), [(3, 8)]);
        assert_eq!(find("ぷろじぇくと", "ﾌﾟﾛｼﾞｪｸﾄ"), [(0, 6)]);
    }

    #[test]
    fn positions_count_utf16_units_across_surrogate_pairs() {
        // 𠮷 は 2 単位
        assert_eq!(find("𠮷野家", "野"), [(2, 1)]);
        assert_eq!(find("𠮷野家", "𠮷"), [(0, 2)]);
        assert_eq!(find("a😀b😀c", "b"), [(3, 1)]);
    }

    #[test]
    fn matches_do_not_overlap_and_are_limited() {
        assert_eq!(find("aaaa", "aa"), [(0, 2), (2, 2)]);
        assert_eq!(
            find_all(&units("ababab"), &units("ab"), 2),
            [(0, 2), (2, 2)]
        );
        assert!(find_all(&units("ababab"), &units("ab"), 0).is_empty());
    }

    #[test]
    fn the_scan_finds_what_a_naive_search_would_find() {
        // 接頭辞が繰り返す語でも取りこぼさない（KMP の失敗表）
        assert_eq!(find("aabaabaac", "aabaac"), [(3, 6)]);
        assert_eq!(find("abababac", "ababac"), [(2, 6)]);
        assert_eq!(find("aaab", "aab"), [(1, 3)]);
        assert!(find("aaaa", "aab").is_empty());
        // 小さな文字集合の全組み合わせを、全探索と突き合わせる
        let alphabet = ['a', 'b', 'あ'];
        let mut hays = vec![String::new()];
        let mut layer = vec![String::new()];
        for _ in 0..7 {
            layer = layer
                .iter()
                .flat_map(|h| alphabet.iter().map(move |c| format!("{h}{c}")))
                .collect();
            hays.extend(layer.iter().cloned());
        }
        for hay in &hays {
            for needle in ["a", "ab", "aa", "aba", "abab", "ああ", "baab"] {
                let h: Vec<char> = hay.chars().collect();
                let n: Vec<char> = needle.chars().collect();
                let mut expected = Vec::new();
                let mut i = 0;
                while i + n.len() <= h.len() {
                    if h[i..i + n.len()] == n[..] {
                        expected.push((i as u32, n.len() as u32));
                        i += n.len();
                    } else {
                        i += 1;
                    }
                }
                // 位置は UTF-16 の添字。この文字集合はすべて 1 単位
                assert_eq!(find(hay, needle), expected, "{hay:?} / {needle:?}");
            }
        }
    }

    #[test]
    fn format_characters_inside_the_haystack_are_part_of_the_match() {
        assert_eq!(find("a\u{200B}bc", "abc"), [(0, 4)]);
        // 端の書式文字は範囲に入れない
        assert_eq!(find("\u{200B}abc\u{200B}", "abc"), [(1, 3)]);
    }

    #[test]
    fn an_empty_or_foldless_needle_matches_nothing() {
        assert!(find("abc", "").is_empty());
        assert!(find("abc", "\u{200B}").is_empty());
        assert!(find("", "a").is_empty());
        assert!(find("a", "ab").is_empty());
    }

    #[test]
    fn unpaired_surrogates_do_not_panic() {
        let hay: Vec<u16> = vec![0x61, 0xD800, 0x62, 0xDC00, 0x63];
        assert_eq!(find_all(&hay, &units("b"), 10), [(2, 1)]);
        // 対の途中で終わる代用対
        assert!(find_all(&[0x61, 0xD800], &units("b"), 10).is_empty());
    }

    #[test]
    fn dotted_capital_i_folds_to_plain_i_before_lowercasing() {
        // İ（U+0130）は発音区別符号を落とす段で I になるので、小文字化で 2 文字には増えない
        assert_eq!(find("xİy", "i"), [(1, 1)]);
        assert_eq!(find("xİy", "y"), [(2, 1)]);
    }

    #[test]
    fn fold_unit_is_one_to_one() {
        assert_eq!(fold_unit(u16::from(b'A')), u16::from(b'a'));
        assert_eq!(fold_unit('Ａ' as u16), u16::from(b'a'));
        assert_eq!(fold_unit('ア' as u16), 'あ' as u16);
        assert_eq!(fold_unit('ｱ' as u16), 'あ' as u16);
        assert_eq!(fold_unit('é' as u16), u16::from(b'e'));
        assert_eq!(fold_unit('漢' as u16), '漢' as u16);
        // 代用対の単位・書式文字・長音は動かさない
        assert_eq!(fold_unit(0xD842), 0xD842);
        assert_eq!(fold_unit(0x200B), 0x200B);
        assert_eq!(fold_unit('ー' as u16), 'ー' as u16);
        assert_eq!(fold_unit(0x0130), u16::from(b'i'));
    }
}
