//! Real filesystem, clipboard, and snippet preview builder.
//!
//! Reads bounded text previews and the first eight naturally ordered folder children.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use friday_core::calculator::try_parse_color;
use friday_core::models::{
    ClipboardEntry, ClipboardTypeFilter, FileTypeFilter, FolderChildPreview, IconBitmap, InfoRow,
    MatchRange, PreviewContent, PreviewData, SnippetEntry,
};

use crate::paths::{FridayPaths, format_bytes, format_relative_time, now_unix};

const MAX_TEXT_PREVIEW_BYTES: usize = 256 * 1024;
const MAX_FOLDER_PREVIEW_ITEMS: usize = 8;
/// C# `MainWindow.FileSearch.cs:249` `PreviewMatchLimit`: markers kept per preview. One more is
/// searched so the UI can tell 「一致 n / 4096+」 (`_previewMatchesTruncated`, :817).
const PREVIEW_MATCH_LIMIT: usize = 4096;
const MAX_CONTENT_MARKERS: usize = PREVIEW_MATCH_LIMIT + 1;
const CONTENT_UNREADABLE: &str = "本文を読み取れません（ファイルが変更された可能性があります）";

/// Builds a real preview for any filesystem path (file or directory).
#[cfg(test)]
pub fn build_file_preview(
    paths: &FridayPaths,
    path_str: &str,
    content_query: Option<&str>,
) -> PreviewData {
    build_file_preview_cancellable(paths, path_str, content_query, false, &|| false)
}

pub(super) fn build_file_preview_cancellable(
    paths: &FridayPaths,
    path_str: &str,
    content_query: Option<&str>,
    folder_expected: bool,
    cancelled: &dyn Fn() -> bool,
) -> PreviewData {
    let path = Path::new(path_str);
    let title = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path_str.to_owned());

    let metadata = if content_query.is_some() {
        fs::symlink_metadata(path)
    } else {
        fs::metadata(path)
    };
    let Ok(meta) = metadata else {
        return PreviewData {
            title,
            content: PreviewContent::MissingFile {
                message: if content_query.is_some() {
                    CONTENT_UNREADABLE.to_owned()
                } else if folder_expected {
                    friday_core::file_search::FOLDER_UNREADABLE_MESSAGE.to_owned()
                } else {
                    format!(
                        "ファイルが見つかりません:\n{}",
                        paths.shorten_display(path_str)
                    )
                },
            },
            info: vec![InfoRow {
                label: "場所".to_owned(),
                value: paths.shorten_display(path_str),
            }],
        };
    };

    let now = now_unix();
    let modified_label = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| format_relative_time(d.as_secs() as i64, now).0)
        .unwrap_or_else(|| "—".to_owned());

    let parent_display = paths.parent_display(path_str).unwrap_or_default();

    if meta.is_dir() || folder_expected {
        let Ok((entries, total_count)) = crate::direct_path::folder_listing(
            path,
            "",
            FileTypeFilter::All,
            MAX_FOLDER_PREVIEW_ITEMS,
            cancelled,
        ) else {
            return PreviewData {
                title,
                content: PreviewContent::MissingFile {
                    message: friday_core::file_search::FOLDER_UNREADABLE_MESSAGE.to_owned(),
                },
                info: Vec::new(),
            };
        };
        let children: Vec<_> = entries
            .into_iter()
            .map(|entry| {
                let is_dir = entry.kind == friday_search::index::ItemKind::Folder;
                let ext = if is_dir {
                    String::new()
                } else {
                    file_extension(Path::new(&entry.name))
                };
                FolderChildPreview {
                    name: entry.name,
                    is_dir,
                    ext,
                }
            })
            .collect();
        let remaining_count = total_count.saturating_sub(children.len());
        return PreviewData {
            title,
            content: PreviewContent::Folder {
                items: children,
                remaining_count,
            },
            info: vec![
                InfoRow {
                    label: "種類".to_owned(),
                    value: "フォルダ".to_owned(),
                },
                InfoRow {
                    label: "項目数".to_owned(),
                    value: format!("{total_count} 件"),
                },
                InfoRow {
                    label: "更新日時".to_owned(),
                    value: modified_label,
                },
                InfoRow {
                    label: "場所".to_owned(),
                    value: parent_display,
                },
            ],
        };
    }

    let ext = file_extension(path);

    let mut info = vec![
        InfoRow {
            label: "種類".to_owned(),
            value: if ext.is_empty() {
                "ファイル".to_owned()
            } else {
                format!(".{ext} ファイル")
            },
        },
        InfoRow {
            label: "サイズ".to_owned(),
            value: format_bytes(meta.len()),
        },
        InfoRow {
            label: "更新日時".to_owned(),
            value: modified_label,
        },
        InfoRow {
            label: "場所".to_owned(),
            value: parent_display,
        },
    ];

    if content_query.is_none() && is_image_ext(&ext) {
        let content = image_content(
            crate::icons::decode_image_file(path_str),
            format!("{} ({})", ext.to_uppercase(), format_bytes(meta.len())),
        );
        return PreviewData {
            title,
            content,
            info,
        };
    }

    if friday_search::content::supports(&title)
        && let Some((text, searchable)) = read_text_preview(path, &meta, content_query.is_some())
    {
        let mut matches = content_query
            .filter(|_| searchable)
            .map(|q| find_utf8_matches(&text, q))
            .unwrap_or_default();
        let matches_truncated = matches.len() > PREVIEW_MATCH_LIMIT;
        matches.truncate(PREVIEW_MATCH_LIMIT);
        if !matches.is_empty() {
            info.push(InfoRow {
                label: "一致箇所".to_owned(),
                value: format!(
                    "{} 件{}",
                    matches.len(),
                    if matches_truncated { "以上" } else { "" }
                ),
            });
        }
        return PreviewData {
            title,
            content: PreviewContent::Text {
                content: text,
                matches,
                active_match: 0,
                matches_truncated,
            },
            info,
        };
    }

    PreviewData {
        title,
        content: PreviewContent::Text {
            content: if content_query.is_some() {
                CONTENT_UNREADABLE.to_owned()
            } else {
                format!(
                    "バイナリファイル ({})\n\nEnter で既定のアプリで開くことができます。",
                    format_bytes(meta.len())
                )
            },
            matches: Vec::new(),
            active_match: 0,
            matches_truncated: false,
        },
        info,
    }
}

/// Builds a preview for a clipboard history entry.
pub fn build_clipboard_preview(entry: &ClipboardEntry) -> PreviewData {
    let bitmap = if entry.kind == ClipboardTypeFilter::Image && !entry.full_text.trim().is_empty() {
        crate::icons::decode_image_file(entry.full_text.trim())
    } else {
        None
    };
    build_clipboard_preview_with_image(entry, bitmap)
}

pub(crate) fn build_clipboard_preview_with_image(
    entry: &ClipboardEntry,
    bitmap: Option<IconBitmap>,
) -> PreviewData {
    let info = vec![
        InfoRow {
            label: "種類".to_owned(),
            value: entry.kind.label().to_owned(),
        },
        InfoRow {
            label: "コピー元".to_owned(),
            value: entry.source_app.clone(),
        },
        InfoRow {
            label: "日時".to_owned(),
            value: entry.timestamp_label.clone(),
        },
        InfoRow {
            label: "サイズ".to_owned(),
            value: entry.size_label.clone(),
        },
    ];

    let content = match entry.kind {
        ClipboardTypeFilter::Color => {
            if let Some(card) = try_parse_color(entry.full_text.trim()) {
                PreviewContent::Color {
                    rgba: card.rgba,
                    hex: card.hex,
                    rgb: card.rgb,
                    hsl: card.hsl,
                }
            } else {
                PreviewContent::Text {
                    content: entry.full_text.clone(),
                    matches: Vec::new(),
                    active_match: 0,
                    matches_truncated: false,
                }
            }
        }
        ClipboardTypeFilter::Image => image_content(bitmap, entry.title.clone()),
        ClipboardTypeFilter::File if entry.file_missing => PreviewContent::MissingFile {
            message: format!("元のファイルが見つかりません:\n{}", entry.full_text),
        },
        _ => PreviewContent::Text {
            content: entry.full_text.clone(),
            matches: Vec::new(),
            active_match: 0,
            matches_truncated: false,
        },
    };

    PreviewData {
        title: entry.title.clone(),
        content,
        info,
    }
}

/// Builds a preview for a snippet entry.
pub fn build_snippet_preview(entry: &SnippetEntry) -> PreviewData {
    let mut info = vec![InfoRow {
        label: "キーワード".to_owned(),
        value: entry.keyword.clone().unwrap_or_else(|| "なし".to_owned()),
    }];
    if !entry.arguments.is_empty() {
        info.push(InfoRow {
            label: "引数".to_owned(),
            value: entry
                .arguments
                .iter()
                .map(|a| format!("{{{}}}", a.name))
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    PreviewData {
        title: entry.name.clone(),
        content: PreviewContent::Text {
            content: entry.template.clone(),
            matches: Vec::new(),
            active_match: 0,
            matches_truncated: false,
        },
        info,
    }
}

fn image_content(bitmap: Option<IconBitmap>, caption: String) -> PreviewContent {
    if let Some(bitmap) = bitmap {
        PreviewContent::Image {
            width: bitmap.width,
            height: bitmap.height,
            bitmap,
            caption,
        }
    } else {
        PreviewContent::MissingFile {
            message: "画像のプレビューを作成できません".to_owned(),
        }
    }
}

fn is_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "ico"
            | "svg"
            | "tif"
            | "tiff"
            | "avif"
            | "heic"
    )
}

fn file_extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn read_text_preview(path: &Path, meta: &fs::Metadata, content: bool) -> Option<(String, bool)> {
    let limit = if content {
        friday_search::content::MAX_BYTES
    } else {
        MAX_TEXT_PREVIEW_BYTES
    };
    #[cfg(windows)]
    if content {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
            return Some((
                "リンクやクラウドの未取得ファイルは本文を表示しません".to_owned(),
                false,
            ));
        }
    }
    let oversized = || {
        (
            format!(
                "このテキストは {} KB を超えるため表示できません",
                limit / 1024
            ),
            false,
        )
    };
    if meta.len() > limit as u64 {
        return Some(oversized());
    }
    let mut buf = Vec::with_capacity(meta.len() as usize + 1);
    File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > limit {
        return Some(oversized());
    }
    crate::preview_text::decode_text(&buf).map(|text| (text.into_owned(), true))
}

fn find_utf8_matches(hay: &str, needle: &str) -> Vec<MatchRange> {
    friday_search::content::find_utf8_byte_matches(hay, needle, MAX_CONTENT_MARKERS)
        .into_iter()
        .map(|(start, end)| MatchRange { start, end })
        .collect()
}
