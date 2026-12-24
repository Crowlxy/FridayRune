//! File Search / Clipboard / Snippets split pane (ADR-0019 / 0026 / 0029): 290px list, 1px divider,
//! right preview (16:9 stage + 「情報」 table), content-search skeleton, and rich preview variants.

use std::rc::Rc;

use friday_core::models::{
    ClipboardEntry, ClipboardTypeFilter, IconBitmap, IconHint, ItemKind, MatchRange, PaletteMode,
    PreviewContent, PreviewData, SearchStatus,
};
use rune::{
    Color, El, GrowthSpec, LoopSpec, ScrollFade, ScrollSpec, Span, SurfaceFit, TextStyle, col, el,
    rich, row, spacer, text,
};

use super::rows::{
    self, ListRow, clip_thumb, empty_row, list_row, render_icon, render_item_icon, section_header,
    split_row_key,
};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, clipboard_icon};
use crate::tokens::{FridayTheme, dim, fixed, hex, typo};
use crate::widgets::{badge, color_swatch, glyph, vline};

/// Heading of the content-search skeleton list (C# `PaletteRows.SearchingContentTitle`).
pub const SEARCHING_CONTENT_TITLE: &str = "本文を検索しています…";

/// Right preview column padding (C# `PreviewColumn Padding="12,12,12,0"`).
const PREVIEW_PAD: f32 = 12.0;

/// File-preview stage aspect: 2:1 leaves room for all five file properties under it, where 16:9
/// cut the list off after the third.
pub const PREVIEW_ASPECT: f32 = 2.0;

/// Height of the Quick Look stage: the space between its padding and the title bar, so a whole
/// picture shows without scrolling and the properties start below the fold.
const QUICKLOOK_STAGE_HEIGHT: f32 = 276.0;

/// Property table under a preview: one compact line per property, names in a fixed column.
const INFO_ROW_HEIGHT: f32 = 24.0;
const INFO_LABEL_WIDTH: f32 = 84.0;

pub fn split_body(s: &FridayUiState, t: &FridayTheme) -> El {
    // File Search and a Launcher `content:` search share one layout (C# `HasFilePreview`).
    let file = s.has_file_preview();
    let loading = file && s.search_page.status == SearchStatus::LoadingContent;
    let row_count = s.selectable_count();
    // With no selectable rows the list spans the full width so the message never truncates and
    // there is no preview column (C# `ApplyListWidth`: only selectable rows or the skeleton
    // narrow the list; `UpdatePreview` collapses `FilePane` without a hit). The skeleton keeps
    // the split so the columns don't jump when results land.
    if row_count == 0 && !loading {
        return rows::list_container("split-empty").child(empty_state(s, t));
    }

    // The list column never gives up width to the preview: exactly `FILE_LIST_WIDTH` in every
    // state (results, folder drill-in, skeleton), so the right column never moves.
    let mut left = col()
        .key("split-left")
        .role("listbox")
        .w(dim::FILE_LIST_WIDTH)
        .min_w(dim::FILE_LIST_WIDTH)
        .h_full()
        .min_h(0.0)
        .px(8.0)
        .pb(6.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(16.0))
        .scroll_margin(dim::LIST_SCROLL_MARGIN);

    match s.mode {
        _ if loading => left = skeleton_list(left, SEARCHING_CONTENT_TITLE, t),
        _ if file => left = file_list(left, s, t),
        PaletteMode::Clipboard => left = clipboard_list(left, s, t),
        PaletteMode::Snippets => left = snippet_list(left, s, t),
        _ => {}
    }

    let right = if loading {
        skeleton_preview(t)
    } else {
        preview_pane(&s.preview, s, t, false)
    };
    row()
        .key("split-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(left)
        .child(vline(t))
        .child(right)
}

fn empty_state(s: &FridayUiState, t: &FridayTheme) -> El {
    let q = s.query.text.trim();
    if s.has_file_preview() {
        if let Some(content) = friday_core::file_search::content_query(&s.query.text) {
            if content.is_empty() {
                return col()
                    .w_full()
                    .child(section_header("本文検索", true, t))
                    .child(rows::hint_row(
                        "files-hint",
                        glyphs::SEARCH,
                        friday_core::file_search::CONTENT_BLANK_MESSAGE,
                        &["例: content:見積".into()],
                        t,
                    ));
            }
            return empty_row(":?", friday_core::file_search::CONTENT_EMPTY_MESSAGE, t);
        }
        if s.folder_drilldown.is_some() {
            let msg = s.search_page.status_notice.clone().unwrap_or_else(|| {
                friday_core::file_search::folder_empty_message(q, s.file_filter, false)
            });
            return empty_row(":/", &msg, t);
        }
        if q.is_empty() {
            return rows::hint_row(
                "files-hint",
                glyphs::FILE_SEARCH,
                friday_core::file_search::BLANK_MESSAGE,
                &[],
                t,
            );
        }
        let msg = friday_core::file_search::empty_message(s.file_filter);
        return empty_row(":?", &msg, t);
    }
    if s.mode == PaletteMode::Clipboard {
        if !q.is_empty() {
            return empty_row(":?", "一致する履歴はありません", t);
        }
        let kind = if s.clipboard_filter == ClipboardTypeFilter::All {
            "クリップボード"
        } else {
            s.clipboard_filter.label()
        };
        return empty_row(":/", &format!("{kind}の履歴はありません"), t);
    }
    if q.is_empty() {
        return empty_row(":/", "スニペットはありません", t);
    }
    empty_row(":?", &format!("「{q}」に一致する項目はありません"), t)
}

fn file_list(mut left: El, s: &FridayUiState, t: &FridayTheme) -> El {
    let header = match (&s.folder_drilldown, s.query.text.trim()) {
        (Some(folder), _) => friday_core::file_search::folder_name(folder).to_owned(),
        // C# `FileSearch.Rows`: any typed query (a `content:` one too) heads 「検索結果」.
        (None, q) if !q.is_empty() => "検索結果".to_owned(),
        _ => "最近使った項目".to_owned(),
    };
    left = left.child(section_header(&header, true, t));
    let theme = *t;
    let count = s.search_page.items.len();
    let selected_key = (count > 0)
        .then(|| s.search_page.items.get(s.selected))
        .flatten()
        .map(|item| file_row_key(&item.id.0));
    let vlist = col()
        .key("file-virtual-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            dim::ROW_HEIGHT,
            |s: &FridayUiState, idx| match s.search_page.items.get(idx) {
                Some(item) => file_row_key(&item.id.0).into(),
                None => format!("row-missing-{idx}").into(),
            },
            move |s: &FridayUiState, idx| {
                let Some(item) = s.search_page.items.get(idx) else {
                    return el();
                };
                // Folders are prefixed with their parent name (secondary) unless we're inside a folder
                // (matching C# `FileSearch.ParentName`, verified 219/219 via `filesearch-rs`).
                let prefix = (item.kind == ItemKind::Folder && s.folder_drilldown.is_none())
                    .then(|| friday_core::file_search::parent_name(&item.target_path))
                    .filter(|p| !p.is_empty());
                list_row(
                    ListRow {
                        id: &item.id.0,
                        title: &item.title,
                        prefix,
                        ranges: &item.match_ranges,
                        trailing: None,
                        icon: render_item_icon(
                            s,
                            item.kind,
                            &item.target_path,
                            &item.icon,
                            24.0,
                            &theme,
                        ),
                    },
                    idx == s.selected,
                    idx,
                    &theme,
                )
            },
        )
        // Keys are item ids: they change only with the result set, never with the selection.
        .virtual_rows_version(s.generation)
        .virtual_overscan(0.5, 0.25)
        .virtual_selected_row(selected_key.as_deref());
    left.child(vlist)
}

/// Virtual-row key of a File Search row, from the item's stable id.
fn file_row_key(id: &str) -> String {
    format!("row-{id}")
}

/// One entry of the flat Clipboard list: a date-group header or a clip row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipRowDesc {
    /// Group header named after `clipboard_items[row]` (pinned → 「ピン留め」, else its date group).
    Header { row: usize, first: bool },
    /// `clipboard_items[row]`.
    Row(usize),
}

fn clip_group(entry: &ClipboardEntry) -> &str {
    if entry.pinned {
        "ピン留め"
    } else {
        &entry.date_group
    }
}

/// Flat Clipboard rows (index-only): a header wherever the group changes, then each clip.
pub fn build_clip_rows(items: &[ClipboardEntry]) -> Vec<ClipRowDesc> {
    let mut out = Vec::with_capacity(items.len() + 4);
    let mut last: Option<&str> = None;
    for (i, entry) in items.iter().enumerate() {
        let group = clip_group(entry);
        if last != Some(group) {
            out.push(ClipRowDesc::Header {
                row: i,
                first: last.is_none(),
            });
            last = Some(group);
        }
        out.push(ClipRowDesc::Row(i));
    }
    out
}

fn clipboard_list(left: El, s: &FridayUiState, t: &FridayTheme) -> El {
    let descs: Rc<[ClipRowDesc]> = build_clip_rows(&s.clipboard_items).into();
    // Header positions shift when a clip is pinned at the same count: version by the layout.
    let version = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        descs.hash(&mut h);
        // Row keys are item ids: a reorder or refill with the same layout rekeys.
        s.clipboard_items.iter().for_each(|c| c.id.0.hash(&mut h));
        h.finish()
    };
    let theme = *t;
    let key_descs = descs.clone();
    let selected_key = s.selected_row_key().map(|(_, k)| k);
    left.child(
        col()
            .key("clip-virtual-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                descs.len(),
                dim::ROW_HEIGHT,
                move |s: &FridayUiState, i| match key_descs.get(i) {
                    Some(ClipRowDesc::Row(idx)) => match s.clipboard_items.get(*idx) {
                        Some(entry) => split_row_key(&entry.id.0).into(),
                        None => format!("split-row-missing-{idx}").into(),
                    },
                    _ => format!("clip-section-{i}").into(),
                },
                move |s: &FridayUiState, i| match descs.get(i) {
                    Some(ClipRowDesc::Header { row, first }) => match s.clipboard_items.get(*row) {
                        Some(entry) => section_header(clip_group(entry), *first, &theme),
                        None => el(),
                    },
                    Some(ClipRowDesc::Row(idx)) => clipboard_row(s, *idx, &theme),
                    None => el(),
                },
            )
            .virtual_rows_version(version)
            .virtual_overscan(0.5, 0.25)
            .virtual_selected_row(selected_key.as_deref()),
    )
}

fn clipboard_row(s: &FridayUiState, idx: usize, t: &FridayTheme) -> El {
    let Some(entry) = s.clipboard_items.get(idx) else {
        return el();
    };
    // Ctrl held: Ctrl+1…0 instant-paste keycaps on the first ten pinned clips
    // (Friday `ClipboardRules` number slots belong to the pinned shelf).
    let slot = s.clipboard_slot_of_row(idx).filter(|_| s.ctrl_held);
    let trailing = slot.map(|slot| {
        let digit = if slot == 9 {
            "0".to_owned()
        } else {
            (slot + 1).to_string()
        };
        row()
            .key(format!("clip-shortcut-{idx}"))
            .gap(3.0)
            .child(keycap("Ctrl", KeycapKind::Standard, t))
            .child(keycap(&digit, KeycapKind::Standard, t))
    });
    let trailing = trailing.or_else(|| {
        entry
            .pinned
            .then(|| glyph(glyphs::PIN, 12.0, t.text_tertiary))
    });
    list_row(
        ListRow {
            id: &entry.id.0,
            title: &entry.title,
            prefix: None,
            ranges: &[],
            trailing,
            icon: clipboard_row_icon(s, entry, t),
        },
        idx == s.selected,
        idx,
        t,
    )
}

/// Row icon of a clip: an image clip shows its real thumbnail (the neutral image tile while it
/// decodes or when the image is gone); every other clip keeps its type icon.
fn clipboard_row_icon(s: &FridayUiState, entry: &ClipboardEntry, t: &FridayTheme) -> El {
    if entry.kind == ClipboardTypeFilter::Image
        && entry.color_rgba.is_none()
        && !entry.file_missing
        && let Some(pixels) = s.clipboard_thumb_pixels(&entry.id, 24.0)
    {
        return clip_thumb(&pixels, 24.0);
    }
    render_icon(&clipboard_icon(entry), t)
}

fn snippet_list(left: El, s: &FridayUiState, t: &FridayTheme) -> El {
    let theme = *t;
    // Row keys are snippet ids: a reorder or refill with the same count rekeys.
    let snippet_version = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.snippet_items.iter().for_each(|c| c.id.0.hash(&mut h));
        h.finish()
    };
    let selected_key = s.selected_row_key().map(|(_, k)| k);
    left.child(section_header("スニペット", true, t)).child(
        col()
            .key("snippet-virtual-rows")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                s.snippet_items.len(),
                dim::ROW_HEIGHT,
                |s: &FridayUiState, i| match s.snippet_items.get(i) {
                    Some(snip) => split_row_key(&snip.id.0).into(),
                    None => format!("split-row-missing-{i}").into(),
                },
                move |s: &FridayUiState, i| snippet_row(s, i, &theme),
            )
            .virtual_rows_version(snippet_version)
            .virtual_overscan(0.5, 0.25)
            .virtual_selected_row(selected_key.as_deref()),
    )
}

fn snippet_row(s: &FridayUiState, idx: usize, t: &FridayTheme) -> El {
    let Some(snip) = s.snippet_items.get(idx) else {
        return el();
    };
    let trailing = if snip.shared {
        Some(badge("共有", t))
    } else {
        snip.keyword.as_deref().map(|k| {
            text(k)
                .max_w(90.0)
                .truncate()
                .font(typo::list_meta())
                .color(t.text_tertiary)
        })
    };
    let icon = IconHint::Glyph {
        codepoint: '\u{F2F0}',
        tone: None,
    };
    list_row(
        ListRow {
            id: &snip.id.0,
            title: &snip.name,
            prefix: None,
            ranges: &[],
            trailing,
            icon: render_icon(&icon, t),
        },
        idx == s.selected,
        idx,
        t,
    )
}

/// Opacity wave for skeleton bars: 50–100 %, ~3.6 s sine, phase from (x + y) / 1600 (DESIGN §8).
/// Rune holds the calm first pose under Reduce Motion (`cx.reduced_motion`).
pub(crate) fn skeleton_wave(x: f32, y: f32) -> LoopSpec {
    let period = 3.6;
    let phase = f64::from(((x + y) / 1600.0).fract()) * period;
    LoopSpec::opacity(period, phase, 0.5, 1.0)
}

fn skeleton_list(mut left: El, heading: &str, t: &FridayTheme) -> El {
    left = left.child(section_header(heading, true, t));
    const TITLE_WIDTHS: [f32; 9] = [0.64, 0.78, 0.52, 0.71, 0.48, 0.82, 0.58, 0.67, 0.54];
    const SUB_WIDTHS: [f32; 9] = [0.44, 0.56, 0.36, 0.49, 0.34, 0.58, 0.42, 0.46, 0.38];
    for i in 0..9 {
        let y = 36.0 + i as f32 * dim::ROW_HEIGHT;
        let mut r = row()
            .key(format!("skel-{i}"))
            .role("presentation")
            .w_full()
            .h(dim::ROW_HEIGHT)
            .px(8.0)
            .gap(10.0)
            .radius(dim::RADIUS_ROW)
            .center_y();
        if i == 0 {
            r = r.fill(t.selection.alpha(t.selection.a * 0.6));
        }
        left = left.child(
            r.child(
                el().key(format!("skel-icon-{i}"))
                    .size(24.0, 24.0)
                    .radius(6.0)
                    .fill(t.skeleton_bar)
                    .looping(skeleton_wave(16.0, y)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(5.0)
                    .justify_center()
                    .child(
                        el().key(format!("skel-bar-{i}"))
                            .w_frac(TITLE_WIDTHS[i])
                            .h(11.0)
                            .radius(4.0)
                            .fill(t.skeleton_bar)
                            .looping(skeleton_wave(60.0, y)),
                    )
                    .child(
                        el().key(format!("skel-sub-{i}"))
                            .w_frac(SUB_WIDTHS[i])
                            .h(8.0)
                            .radius(3.0)
                            .fill(t.skeleton_bar.alpha(t.skeleton_bar.a * 0.65))
                            .looping(skeleton_wave(96.0, y + 10.0)),
                    ),
            ),
        );
    }
    left
}

fn skeleton_stage_card(t: &FridayTheme, large: bool) -> El {
    let mut inner = col()
        .w_full()
        .h_full()
        .padding(14.0)
        .gap(9.0)
        .justify_center();
    let lines: &[f32] = if large {
        &[0.42, 0.88, 0.76, 0.92, 0.64, 0.84, 0.50]
    } else {
        &[0.45, 0.86, 0.72, 0.90, 0.56]
    };
    for (i, &w) in lines.iter().enumerate() {
        let y = 60.0 + i as f32 * 22.0;
        let h = if i == 0 { 12.0 } else { 9.0 };
        inner = inner.child(
            el().key(format!("skel-stage-line-{i}"))
                .w_frac(w)
                .h(h)
                .radius(4.0)
                .fill(t.skeleton_bar.alpha(if i == 0 {
                    t.skeleton_bar.a
                } else {
                    t.skeleton_bar.a * 0.72
                }))
                .looping(skeleton_wave(360.0, y)),
        );
    }
    let mut card = el()
        .key("skel-stage")
        .w_full()
        .aspect_ratio(PREVIEW_ASPECT)
        .radius(dim::RADIUS_CARD)
        .continuous_corners()
        .fill(t.skeleton_stage)
        .child(inner);
    if !large {
        card = card.border(1.0, t.card_stroke);
    }
    card
}

fn skeleton_info_rows(t: &FridayTheme) -> El {
    let mut info = col().key("skel-info-group").w_full().gap(0.0);
    const VAL_WIDTHS: [f32; 4] = [110.0, 74.0, 136.0, 162.0];
    for (i, &vw) in VAL_WIDTHS.iter().enumerate() {
        let y = 290.0 + i as f32 * INFO_ROW_HEIGHT;
        info = info.child(
            row()
                .key(format!("skel-info-{i}"))
                .w_full()
                .h(INFO_ROW_HEIGHT)
                .center_y()
                .child(
                    el().w(INFO_LABEL_WIDTH).child(
                        el().w(52.0)
                            .h(9.0)
                            .radius(4.0)
                            .fill(t.skeleton_bar.alpha(t.skeleton_bar.a * 0.75))
                            .looping(skeleton_wave(320.0, y)),
                    ),
                )
                .child(
                    el().w(vw)
                        .h(9.0)
                        .radius(4.0)
                        .fill(t.skeleton_bar)
                        .looping(skeleton_wave(560.0, y)),
                ),
        );
    }
    info
}

/// The right column of the split (C# `FilePane` / `PreviewSkeleton`): everything right of the
/// list and its divider, the same box for results, folder previews and the skeleton.
fn preview_column(key: &'static str) -> El {
    col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .pt(PREVIEW_PAD)
        .px(PREVIEW_PAD)
        .pb(8.0)
        .gap(12.0)
}

fn skeleton_preview(t: &FridayTheme) -> El {
    preview_column("preview-pane")
        .role("presentation")
        .label("プレビューを読み込み中")
        .child(skeleton_stage_card(t, false))
        .child(skeleton_info_rows(t))
}

/// Right preview pane (also reused enlarged by Quick Look with `large = true`).
/// C# `UpdateContentMarker` (MainWindow.FileSearch.cs:840): where the `content:` needle sits
/// in the text preview, or that the body no longer contains it. `None` outside a content search
/// or for a non-text preview.
pub(crate) fn content_match_status(s: &FridayUiState, content: &PreviewContent) -> Option<String> {
    let PreviewContent::Text {
        matches,
        active_match,
        matches_truncated,
        ..
    } = content
    else {
        return None;
    };
    friday_core::file_search::content_query(&s.query.text)?;
    Some(if matches.is_empty() {
        "一致箇所なし（本文が変更された可能性があります）".to_owned()
    } else {
        format!(
            "一致 {} / {}{} · 拡大中 Enter で次へ",
            active_match + 1,
            matches.len(),
            if *matches_truncated { "+" } else { "" }
        )
    })
}

pub fn preview_pane(p: &PreviewData, s: &FridayUiState, t: &FridayTheme, large: bool) -> El {
    let pane = if large {
        col()
            .key("quicklook-body")
            .grow(1.0)
            .h_full()
            .min_h(0.0)
            .w_full()
            .min_w(0.0)
            .clip_rounded(0.0)
            .padding(14.0)
            .gap(12.0)
    } else {
        preview_column("preview-pane")
    };
    let mut pane = pane
        .role("region")
        .label("プレビュー")
        .scroll(ScrollSpec::default());

    // Snippets show the live expansion (dates, clipboard, nested snippets, typed arguments)
    // rather than the raw template; the template still drives the 差し込み chips below.
    let expanded = snippet_live_preview(s, &p.content);
    pane = pane.child(preview_stage(
        expanded.as_ref().unwrap_or(&p.content),
        s,
        t,
        large,
    ));

    if s.mode == PaletteMode::Snippets
        && let PreviewContent::Text { content, .. } = &p.content
    {
        let vars = template_variables(content);
        if !vars.is_empty() {
            let mut chips = row().w_full().gap(6.0).flex_wrap();
            for v in vars {
                chips = chips.child(badge(&v, t));
            }
            pane = pane.child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("差し込み")
                            .font(typo::preview_info())
                            .color(t.text_tertiary),
                    )
                    .child(chips),
            );
        }
    }

    if !p.info.is_empty() {
        let mut info = col().key("preview-info").w_full().gap(0.0);
        // C# `PreviewMatchStatus` (MainWindow.FileSearch.cs:840): in a `content:` search the text
        // preview says where the hit is, or that the body no longer contains it.
        // Quick Look carries it in its title instead (C# `QuickLookTitle`).
        if !large && let Some(status) = content_match_status(s, &p.content) {
            info = info.child(
                text(status)
                    .key("preview-match-status")
                    .w_full()
                    .wrap()
                    .pb(6.0)
                    .font(typo::preview_info())
                    .color(t.text_secondary),
            );
        }
        for r in &p.info {
            info = info.child(
                row()
                    .key(format!("info-{}", r.label))
                    .w_full()
                    .h(INFO_ROW_HEIGHT)
                    .center_y()
                    .child(
                        text(r.label.as_str())
                            .w(INFO_LABEL_WIDTH)
                            .min_w(INFO_LABEL_WIDTH)
                            .truncate()
                            .font(typo::list_meta())
                            .color(t.text_tertiary),
                    )
                    .child(
                        text(r.value.as_str())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .font(typo::list_meta())
                            .color(t.text_primary),
                    ),
            );
        }
        pane = pane.child(info);
    } else if matches!(p.content, PreviewContent::Loading) && !large {
        pane = pane.child(skeleton_info_rows(t));
    }
    pane
}

/// The selected snippet's expansion as preview text (`None` outside Snippets, for non-text
/// previews, or when the backend cannot expand it).
fn snippet_live_preview(s: &FridayUiState, content: &PreviewContent) -> Option<PreviewContent> {
    if s.mode != PaletteMode::Snippets || !matches!(content, PreviewContent::Text { .. }) {
        return None;
    }
    let snip = s.snippet_items.get(s.selected)?;
    let expansion = s
        .backend
        .expand_snippet(&snip.id, &s.typed_argument_values())?;
    Some(PreviewContent::Text {
        content: expansion.text,
        matches: Vec::new(),
        active_match: 0,
        matches_truncated: false,
    })
}

/// `{name}` / `{name:choice}` placeholders inside a snippet template.
fn template_variables(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        let name = &after[..close];
        if !name.is_empty() && name.len() < 40 && !out.iter().any(|v: &String| v == name) {
            out.push(name.to_owned());
        }
        rest = &after[close + 1..];
    }
    out
}

/// Stage frame behind image / chart previews. Per Apple Liquid Glass HIG and `rust-glass`,
/// inline content containers stay quiet and recessed (`card_fill` + hairline stroke) while
/// floating overlays (Quick Look, popovers, pills) carry refractive Liquid Glass.
/// Extensions whose OS icon lives in each file itself (the backend reads the real path for
/// these), so a synthetic `file.<ext>` would queue a bogus extraction: keep the badge instead.
const PER_FILE_ICON_EXTS: [&str; 14] = [
    "exe",
    "lnk",
    "ico",
    "cur",
    "ani",
    "url",
    "appref-ms",
    "msi",
    "scr",
    "cpl",
    "dll",
    "ocx",
    "pif",
    "msc",
];

/// Real OS icon for a folder-preview child, keyed only by kind / extension (no disk I/O).
pub(crate) fn folder_child_icon(
    s: &FridayUiState,
    is_dir: bool,
    ext: &str,
) -> Option<rune::Pixels> {
    if is_dir {
        return s.resolve_icon_pixels(ItemKind::Folder, "folder", 16.0);
    }
    if PER_FILE_ICON_EXTS
        .iter()
        .any(|e| e.eq_ignore_ascii_case(ext))
    {
        return None;
    }
    s.resolve_icon_pixels(ItemKind::File, &format!("file.{ext}"), 16.0)
}

/// The fixed 2:1 file-preview stage (C# `PreviewStage`) holding text or a folder's contents at
/// the top-left, clipped to its corners, so a file and a folder preview share one frame.
fn file_stage(key: &'static str, t: &FridayTheme) -> El {
    el().key(key)
        .w_full()
        .aspect_ratio(PREVIEW_ASPECT)
        .radius(dim::RADIUS_CARD)
        .continuous_corners()
        .clip_rounded(dim::RADIUS_CARD)
        .fill(t.card_fill)
        .border(1.0, t.card_stroke)
}

fn stage_card(t: &FridayTheme, large: bool) -> El {
    let stage = el()
        .key("preview-stage")
        .w_full()
        .radius(dim::RADIUS_CARD)
        .continuous_corners()
        .center();
    if large {
        stage.h(QUICKLOOK_STAGE_HEIGHT)
    } else {
        stage
            .aspect_ratio(PREVIEW_ASPECT)
            .fill(t.card_fill)
            .border(1.0, t.card_stroke)
    }
}

fn preview_stage(content: &PreviewContent, s: &FridayUiState, t: &FridayTheme, large: bool) -> El {
    match content {
        PreviewContent::Text {
            content,
            matches,
            active_match,
            ..
        } => {
            let win = text_window(content, matches, *active_match, large);
            let face = match (is_prose(win.text), large) {
                (true, true) => typo::ai_answer(),
                (true, false) => typo::prose_preview(),
                (false, true) => typo::mono13(),
                (false, false) => typo::mono_preview(),
            };
            let body = if win.matches.is_empty() {
                text(win.text)
                    .w_full()
                    .min_w(0.0)
                    .wrap()
                    .selectable(true)
                    .font(face)
                    .color(t.text_primary)
            } else {
                rich(win.text, match_spans(win.text, &win.matches, win.active, t))
                    .w_full()
                    .min_w(0.0)
                    .wrap()
                    .selectable(true)
                    .font(face)
                    .color(t.text_primary)
            };
            let body = if win.cut_before || win.cut_after {
                let ellipsis = || text("…").font(face).color(t.text_tertiary);
                let mut col_body = col().w_full().min_w(0.0);
                if win.cut_before {
                    col_body = col_body.child(ellipsis());
                }
                col_body = col_body.child(body);
                if win.cut_after {
                    col_body = col_body.child(ellipsis());
                }
                col_body
            } else {
                body
            };
            // File text sits in the fixed 16:9 stage and scrolls inside it (C#
            // `PreviewTextScroller` in `PreviewStage`); clipboard / snippet text keeps its own
            // height (C# `ClipPane` gives the content the remaining rows).
            if !large && s.has_file_preview() {
                return file_stage("preview-text", t)
                    .role("document")
                    .scroll(ScrollSpec::default())
                    .child(el().w_full().min_w(0.0).padding(12.0).child(body));
            }
            let mut card = el()
                .key("preview-text")
                .role("document")
                .w_full()
                .min_w(0.0)
                .min_h(if large { QUICKLOOK_STAGE_HEIGHT } else { 150.0 })
                .padding(12.0)
                .radius(dim::RADIUS_CARD)
                .continuous_corners()
                .clip_rounded(dim::RADIUS_CARD);
            if !large {
                card = card.fill(t.card_fill).border(1.0, t.card_stroke);
            }
            card.child(body)
        }
        PreviewContent::ImageMock {
            caption,
            accent_bars,
            ..
        } => stage_card(t, large)
            .padding(12.0)
            .child(chart_image(caption, accent_bars, large)),
        PreviewContent::Color {
            rgba,
            hex: hx,
            rgb,
            hsl,
        } => {
            let readout = |k: &str, v: &str| {
                row()
                    .w_full()
                    .h(22.0)
                    .center_y()
                    .child(
                        text(k)
                            .w(40.0)
                            .font(typo::preview_info())
                            .color(t.text_tertiary),
                    )
                    .child(text(v).font(typo::mono_preview()).color(t.text_primary))
            };
            col()
                .key("preview-color")
                .w_full()
                .gap(8.0)
                .child(
                    el().w_full()
                        .h(120.0)
                        .child(color_swatch(*rgba, 430.0, 120.0, dim::RADIUS_CARD, t).w_full()),
                )
                .child(readout("HEX", hx))
                .child(readout("RGB", rgb))
                .child(readout("HSL", hsl))
        }
        PreviewContent::Folder {
            items,
            remaining_count,
        } => {
            // C# `ShowFolderContentsAsync`: up to 8 children inside the same 16:9 stage as a
            // file preview (`PreviewFolderList Padding="12,10" Spacing="4"`).
            let mut list = col()
                .key("preview-folder")
                .w_full()
                .px(8.0)
                .py(10.0)
                .gap(4.0);
            if items.is_empty() && *remaining_count == 0 {
                list = list.child(
                    text("空のフォルダ")
                        .key("folder-empty")
                        .px(4.0)
                        .font(typo::subtitle())
                        .color(t.text_tertiary),
                );
            }
            for (i, child) in items.iter().take(FOLDER_PREVIEW_ROWS).enumerate() {
                let name = child.name.clone();
                let is_dir = child.is_dir;
                let icon = match folder_child_icon(s, is_dir, &child.ext) {
                    Some(pixels) => rows::os_icon(&pixels, 16.0),
                    None if is_dir => glyph(glyphs::FOLDER, 16.0, fixed::FOLDER_YELLOW),
                    None => rows::file_badge(&child.ext, 16.0),
                };
                list = list.child(
                    row()
                        .key(format!("folder-child-{i}"))
                        .role("button")
                        .label(child.name.as_str())
                        .w_full()
                        .h(20.0)
                        .px(4.0)
                        .gap(8.0)
                        .center_y()
                        .radius(dim::RADIUS_THUMB)
                        .hover(t.row_hover)
                        // C# `FolderPreviewButton` tooltip (MainWindow.FileSearch.cs:1041).
                        .help(if is_dir {
                            "Friday で中を見る"
                        } else {
                            "既定のアプリで開く"
                        })
                        .on_press(move |s: &mut FridayUiState| {
                            s.activate_folder_child(&name, is_dir);
                        })
                        .child(icon)
                        .child(
                            text(child.name.as_str())
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate()
                                .font(typo::subtitle())
                                .color(t.text_primary),
                        ),
                );
            }
            if !items.is_empty() || *remaining_count > 0 {
                // Children past the 8 shown (the backend may list more than the stage shows).
                let rest = items.len() + remaining_count - items.len().min(FOLDER_PREVIEW_ROWS);
                let more = if rest > 0 {
                    format!("ほか {rest} 件 ・ Tab で中を見る")
                } else {
                    "Tab で中を見る".to_owned()
                };
                list = list.child(
                    text(more)
                        .key("folder-more")
                        .px(4.0)
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                );
            }
            if large {
                return list
                    .radius(dim::RADIUS_CARD)
                    .fill(t.card_fill)
                    .border(1.0, t.card_stroke);
            }
            file_stage("preview-stage", t).child(list)
        }
        PreviewContent::MissingFile { message } => stage_card(t, large).child(
            col()
                .gap(8.0)
                .center()
                .child(glyph(glyphs::DANGER, 24.0, t.text_tertiary))
                .child(
                    text(message.as_str())
                        .font(typo::row_subtitle())
                        .color(t.text_tertiary),
                ),
        ),
        PreviewContent::Image {
            bitmap,
            caption,
            width,
            height,
        } => image_preview(s, bitmap, caption, (*width, *height), t, large),
        PreviewContent::Loading => skeleton_stage_card(t, large),
        PreviewContent::None => {
            let label = if s.mode == PaletteMode::Clipboard
                && s.clipboard_filter != ClipboardTypeFilter::All
            {
                "この種類の項目はありません"
            } else {
                "プレビューはありません"
            };
            stage_card(t, large).child(
                text(label)
                    .font(typo::row_subtitle())
                    .color(t.text_tertiary),
            )
        }
    }
}

/// Folder children listed in the preview stage (C# `FolderPreviewRows`).
const FOLDER_PREVIEW_ROWS: usize = 8;

/// `trace_name` of a decoded preview image (lets tests find it in the element tree).
pub const PREVIEW_IMAGE_TRACE: &str = "preview-image-pixels";

/// A real decoded image (`PreviewContent::Image`): drawn whole at its own aspect ratio
/// (`SurfaceFit::Fit`, letterboxed in the stage), with wheel/pinch zoom, drag pan when zoomed,
/// its pixel size badge, and a compact floating zoom HUD pill in Quick Look or when zoomed.
fn image_preview(
    s: &FridayUiState,
    bitmap: &IconBitmap,
    caption: &str,
    (width, height): (u32, u32),
    t: &FridayTheme,
    large: bool,
) -> El {
    let target_key = bitmap.id;
    let zoom = s.image_zoom.effective_for(target_key);
    let show_hud = large || zoom.is_zoomed();
    let (stage_child, has_pixels) = match s.preview_image_pixels(bitmap) {
        Some(px) => {
            let picture = el()
                .key("preview-image")
                .role("img")
                .label(caption)
                .trace_name(PREVIEW_IMAGE_TRACE)
                .w_full()
                .h_full()
                .pixels_fit(&px, SurfaceFit::Fit);
            (
                crate::image_zoom::zoom_viewport(picture, target_key, &zoom, large),
                true,
            )
        }
        None => (
            text("画像を表示できません")
                .key("preview-image-error")
                .font(typo::row_subtitle())
                .color(t.text_tertiary),
            false,
        ),
    };
    let (w, h) = if width > 0 && height > 0 {
        (width, height)
    } else {
        (bitmap.width, bitmap.height)
    };
    let dims_badge = if has_pixels && show_hud {
        badge(&format!("{w} × {h}"), t)
            .key("preview-image-dims")
            .pin(Some(10.0), None, None, Some(10.0))
    } else {
        badge(&format!("{w} × {h}"), t)
            .key("preview-image-dims")
            .pin(None, None, Some(10.0), Some(10.0))
    };
    let mut stage = stage_card(t, large)
        .clip_rounded(dim::RADIUS_CARD)
        .child(stage_child)
        .child(dims_badge);
    if has_pixels && show_hud {
        stage = stage.child(
            crate::image_zoom::zoom_hud_pill(target_key, &zoom, t, large).pin(
                None,
                None,
                Some(10.0),
                Some(10.0),
            ),
        );
    }
    stage
}

/// Lines / bytes of a text preview the split pane lays out (its card shows ~18 lines), and
/// the larger window Quick Look gets. A previewed source file can be 64 KB; shaping and
/// wrapping all of it on every selection cost File Search 10+ ms per frame for `*.rs`.
pub const PREVIEW_TEXT_LINES: usize = 80;
pub const PREVIEW_TEXT_BYTES: usize = 6 * 1024;
pub const QUICKLOOK_TEXT_LINES: usize = 400;
pub const QUICKLOOK_TEXT_BYTES: usize = 32 * 1024;
/// Lines kept above the active content match when the window has to start past the top.
const MATCH_CONTEXT_LINES: usize = 3;

/// The slice of a text preview that is laid out, with match ranges rebased onto it.
pub struct TextWindow<'a> {
    pub text: &'a str,
    pub matches: Vec<MatchRange>,
    pub active: usize,
    pub cut_before: bool,
    pub cut_after: bool,
}

/// Picks at most `lines` lines / `bytes` bytes of `content` (on char boundaries): from the
/// top, or — when the active content match lies past that — from a few lines above the match.
pub fn text_window<'a>(
    content: &'a str,
    matches: &[MatchRange],
    active: usize,
    large: bool,
) -> TextWindow<'a> {
    let (max_lines, max_bytes) = if large {
        (QUICKLOOK_TEXT_LINES, QUICKLOOK_TEXT_BYTES)
    } else {
        (PREVIEW_TEXT_LINES, PREVIEW_TEXT_BYTES)
    };
    let end_from = |start: usize| -> usize {
        let mut end = (start + max_bytes).min(content.len());
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        content[start..end]
            .match_indices('\n')
            .nth(max_lines.saturating_sub(1))
            .map_or(end, |(i, _)| start + i)
    };
    let mut start = 0;
    let mut end = end_from(start);
    if let Some(m) = matches.get(active).filter(|m| m.end <= content.len())
        && m.end > end
        && content.is_char_boundary(m.start)
        && content.is_char_boundary(m.end)
    {
        start = content[..m.start]
            .rmatch_indices('\n')
            .nth(MATCH_CONTEXT_LINES)
            .map_or(0, |(i, _)| i + 1);
        end = end_from(start).max(m.end.min(content.len()));
    }
    let mut rebased = Vec::new();
    let mut new_active = 0;
    for (i, m) in matches.iter().enumerate() {
        if m.start >= start && m.end <= end && m.start < m.end {
            if i == active {
                new_active = rebased.len();
            }
            rebased.push(MatchRange {
                start: m.start - start,
                end: m.end - start,
            });
        }
    }
    TextWindow {
        text: &content[start..end],
        matches: rebased,
        active: new_active,
        cut_before: start > 0,
        cut_after: end < content.trim_end().len(),
    }
}

/// Whether a text preview reads as Japanese / CJK prose rather than code or data. The monospaced
/// face puts every full-width character in a two-column cell, which spaces such prose apart;
/// source files with a few Japanese comments stay under the threshold and keep their columns.
fn is_prose(text: &str) -> bool {
    let (mut wide, mut total) = (0usize, 0usize);
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        total += 1;
        wide += usize::from(matches!(
            c,
            '\u{3000}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}'
                | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}'
        ));
    }
    wide * 3 > total
}

fn match_spans(text: &str, matches: &[MatchRange], active: usize, t: &FridayTheme) -> Vec<Span> {
    matches
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.end <= text.len()
                && m.start < m.end
                && text.is_char_boundary(m.start)
                && text.is_char_boundary(m.end)
        })
        .map(|(i, m)| {
            let bg = if i == active {
                t.content_active_match
            } else {
                t.content_match
            };
            Span::new(m.start, m.end).bg(bg, 1.5).color(t.text_match)
        })
        .collect()
}

/// Mock "Sales 2026" bar chart image (white sheet, gridlines, rounded bars, month axis).
fn chart_image(caption: &str, bars: &[f32], large: bool) -> El {
    let ink = hex(0x1F4E79);
    let grid = Color::BLACK.alpha(0.07);
    let plot_h = if large { 170.0 } else { 120.0 };
    let bar_w = if large { 34.0 } else { 22.0 };
    let mut chart = row()
        .w_full()
        .h(plot_h)
        .gap(if large { 22.0 } else { 12.0 })
        .items_end()
        .justify_center();
    for (i, &h) in bars.iter().enumerate() {
        let c = if i + 1 == bars.len() {
            hex(0xED7D31)
        } else {
            hex(0x2E75B6)
        };
        chart = chart.child(
            el().key(format!("chart-bar-{i}"))
                .w(bar_w)
                .h((plot_h - 4.0) * h.clamp(0.0, 1.0))
                .radius(3.0)
                .fill(c),
        );
    }
    let mut lines = col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .justify_between();
    for _ in 0..5 {
        lines = lines.child(el().w_full().h(1.0).fill(grid));
    }
    let mut axis = row()
        .w_full()
        .gap(if large { 22.0 } else { 12.0 })
        .justify_center();
    for m in 4..4 + bars.len() {
        axis = axis.child(
            text(m.to_string())
                .w(bar_w)
                .font(TextStyle::new(9.0, 400.0).lh(11.0))
                .color(Color::BLACK.alpha(0.45))
                .center(),
        );
    }
    col()
        .key("preview-image")
        .role("img")
        .label(caption)
        .w_full()
        .h_full()
        .padding(if large { 18.0 } else { 12.0 })
        .gap(6.0)
        .radius(4.0)
        .fill(hex(0xF7F9FB))
        .child(
            text(caption)
                .font(TextStyle::new(if large { 14.0 } else { 11.0 }, 500.0).lh(16.0))
                .color(ink),
        )
        .child(spacer())
        .child(el().w_full().h(plot_h).child(lines).child(chart))
        .child(axis)
}

#[cfg(test)]
mod tests {
    use super::is_prose;

    #[test]
    fn japanese_text_is_prose_and_commented_code_is_not() {
        assert!(is_prose(
            "お世話になっております。\n見積書 v3 を送付します。"
        ));
        assert!(!is_prose(
            "let total = price * 1.1; // 税込\nprintln!(\"{total}\");"
        ));
        assert!(!is_prose("Plain English text."));
        assert!(!is_prose(""));
    }
}
