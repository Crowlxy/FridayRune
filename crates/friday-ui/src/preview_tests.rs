//! Text previews lay out a bounded window of a (up to 64 KB) file, not all of it.

use friday_core::models::{MatchRange, PaletteMode, PreviewContent};
use rune::{Env, Runtime};

use crate::palette::split::{PREVIEW_TEXT_BYTES, PREVIEW_TEXT_LINES, text_window};
use crate::{FridayUiState, root_view};

fn source(lines: usize) -> String {
    (0..lines)
        .map(|i| format!("fn line_{i}() {{ let value = {i}; }}\n"))
        .collect()
}

#[test]
fn short_text_is_shown_whole() {
    let s = "fn main() {}\n";
    let w = text_window(s, &[], 0, false);
    assert_eq!(w.text, s);
    assert!(!w.cut_before && !w.cut_after);
}

#[test]
fn long_text_is_capped_by_lines_and_bytes() {
    let s = source(3000);
    let w = text_window(&s, &[], 0, false);
    assert!(w.text.len() <= PREVIEW_TEXT_BYTES);
    assert!(w.text.lines().count() <= PREVIEW_TEXT_LINES);
    assert!(w.text.starts_with("fn line_0()"));
    assert!(!w.cut_before && w.cut_after);

    // One huge line: the byte cap still holds, on a char boundary.
    let wide = "見".repeat(40_000);
    let w = text_window(&wide, &[], 0, false);
    assert!(w.text.len() <= PREVIEW_TEXT_BYTES && w.cut_after);
}

#[test]
fn window_follows_an_active_match_past_the_top() {
    let s = source(3000);
    let needle = "line_2500()";
    let at = s.find(needle).unwrap();
    let early = s.find("line_3()").unwrap();
    let matches = [
        MatchRange {
            start: early,
            end: early + 6,
        },
        MatchRange {
            start: at,
            end: at + needle.len(),
        },
    ];
    let w = text_window(&s, &matches, 1, false);
    assert!(w.cut_before && w.cut_after);
    assert_eq!(w.matches.len(), 1, "the early match is outside the window");
    let m = w.matches[w.active];
    assert_eq!(&w.text[m.start..m.end], needle);
    // A few lines of context stay above the match.
    assert!(w.text[..m.start].lines().count() >= 3);

    // Matches inside the head window keep their ranges and active index.
    let w = text_window(&s, &matches, 0, false);
    assert!(!w.cut_before);
    assert_eq!(w.active, 0);
    assert_eq!(&w.text[w.matches[0].start..w.matches[0].end], "line_3");
}

#[test]
fn file_search_preview_lays_out_only_the_window() {
    crate::rune_compat::ensure_runtime_hooks();
    let mut rt = Runtime::new(
        FridayUiState::new(),
        root_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let big = source(2000);
    assert!(big.len() > 60_000);
    rt.update(|s, _| {
        s.push_mode(PaletteMode::FileSearch);
        s.preview.content = PreviewContent::Text {
            content: big.clone(),
            matches: Vec::new(),
            active_match: 0,
            matches_truncated: false,
        };
    });
    rt.frame(1.0 / 60.0);
    let longest = rt
        .elements()
        .iter()
        .filter_map(|e| e.text.as_ref().map(String::len))
        .max()
        .unwrap_or(0);
    assert!(
        longest <= PREVIEW_TEXT_BYTES,
        "a {longest}-byte text element was laid out"
    );
    assert!(rt.elements().iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.starts_with("fn line_0()"))
    }));
}
