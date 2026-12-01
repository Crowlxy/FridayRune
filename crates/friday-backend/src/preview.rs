//! Real filesystem, clipboard, and snippet preview builder.
//!
//! Reads up to 64 KB of text files (supporting UTF-8 and Shift-JIS via `encoding_rs`),
//! enumerates up to 40 folder children, and extracts real file metadata (`size`, `modified`).

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use friday_core::calculator::try_parse_color;
use friday_core::models::{
    ClipboardEntry, ClipboardTypeFilter, FolderChildPreview, IconBitmap, InfoRow, MatchRange,
    PreviewContent, PreviewData, SnippetEntry,
};

use crate::paths::{FridayPaths, format_bytes, format_relative_time, now_unix};

const MAX_TEXT_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_FOLDER_PREVIEW_ITEMS: usize = 40;

/// Builds a real preview for any filesystem path (file or directory).
pub fn build_file_preview(
    paths: &FridayPaths,
    path_str: &str,
    content_query: Option<&str>,
) -> PreviewData {
    let path = Path::new(path_str);
    let title = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path_str.to_owned());

    let Ok(meta) = fs::metadata(path) else {
        return PreviewData {
            title,
            content: PreviewContent::MissingFile {
                message: format!(
                    "ファイルが見つかりません:\n{}",
                    paths.shorten_display(path_str)
                ),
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

    if meta.is_dir() {
        let mut children = Vec::new();
        let mut total_count = 0usize;
        if let Ok(rd) = fs::read_dir(path) {
            for entry in rd.flatten() {
                total_count += 1;
                if children.len() < MAX_FOLDER_PREVIEW_ITEMS {
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let ext = if is_dir {
                        String::new()
                    } else {
                        Path::new(&name)
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase()
                    };
                    children.push(FolderChildPreview { name, is_dir, ext });
                }
            }
        }
        children.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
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

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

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

    if is_image_ext(&ext) {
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

    if let Some(text) = read_text_preview(path) {
        let matches = content_query
            .map(|q| find_utf8_matches(&text, q))
            .unwrap_or_default();
        if !matches.is_empty() {
            info.push(InfoRow {
                label: "一致箇所".to_owned(),
                value: format!("{} 件", matches.len()),
            });
        }
        return PreviewData {
            title,
            content: PreviewContent::Text {
                content: text,
                matches,
                active_match: 0,
            },
            info,
        };
    }

    PreviewData {
        title,
        content: PreviewContent::Text {
            content: format!(
                "バイナリファイル ({})\n\nEnter で既定のアプリで開くことができます。",
                format_bytes(meta.len())
            ),
            matches: Vec::new(),
            active_match: 0,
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

pub(crate) fn is_image_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| is_image_ext(&ext.to_ascii_lowercase()))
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

fn read_text_preview(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; MAX_TEXT_PREVIEW_BYTES];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    // Reject binary files containing NUL bytes in the first 4 KB (unless UTF-16 BOM).
    let has_utf16_bom = buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF]);
    if !has_utf16_bom && buf.iter().take(4096).any(|&b| b == 0) {
        return None;
    }
    if let Ok(s) = std::str::from_utf8(&buf) {
        return Some(s.to_owned());
    }
    if buf.starts_with(&[0xFF, 0xFE]) {
        let (decoded, _, _) = encoding_rs::UTF_16LE.decode(&buf[2..]);
        return Some(decoded.into_owned());
    }
    if buf.starts_with(&[0xFE, 0xFF]) {
        let (decoded, _, _) = encoding_rs::UTF_16BE.decode(&buf[2..]);
        return Some(decoded.into_owned());
    }
    let (decoded, _, had_errors) = encoding_rs::SHIFT_JIS.decode(&buf);
    if !had_errors {
        return Some(decoded.into_owned());
    }
    let (utf8_lossy, _, _) = encoding_rs::UTF_8.decode(&buf);
    Some(utf8_lossy.into_owned())
}

fn find_utf8_matches(hay: &str, needle: &str) -> Vec<MatchRange> {
    friday_search::content::find_utf8_byte_matches(hay, needle, 64)
        .into_iter()
        .map(|(start, end)| MatchRange { start, end })
        .collect()
}
