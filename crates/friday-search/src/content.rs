//! 本文を保存しないファイル内容検索。読み取り量と同時実行数を制限する。

use crate::index::{Item, ItemKind};
use crate::ranking::Hit;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

pub const MAX_BYTES: usize = 1024 * 1024;

const CACHE_BYTES: usize = 64 * 1024 * 1024;
const CACHE_TEXT_BYTES: usize = 56 * 1024 * 1024;
const CACHE_FILES: usize = 16_384;

/// パレットを開いている間だけ使う。本文も不一致の判定もディスクへ保存しない。
#[derive(Default)]
pub struct ContentCache {
    state: Mutex<CacheState>,
}

#[derive(Default)]
struct CacheState {
    generation: u64,
    files: HashMap<String, CachedFile>,
    bytes: usize,
    text_bytes: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct FileVersion {
    size: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    #[cfg(windows)]
    attributes: u32,
}

impl FileVersion {
    fn of(metadata: &Metadata) -> Option<Self> {
        Some(Self {
            size: metadata.len(),
            modified: metadata.modified().ok()?,
            created: metadata.created().ok(),
            #[cfg(windows)]
            attributes: {
                use std::os::windows::fs::MetadataExt;
                metadata.file_attributes()
            },
        })
    }
}

#[derive(Clone)]
enum CachedBody {
    Text(Arc<str>),
    NotText,
    /// 本文が上限に収まらない場合も、直前の不一致を検索語の追加時に使える。
    Unstored {
        excluded: Option<Arc<str>>,
    },
}

struct CachedFile {
    version: FileVersion,
    body: CachedBody,
    bytes: usize,
}

impl ContentCache {
    /// 実行中の検索が後から本文を戻さないよう、世代も進める。
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let generation = state.generation.wrapping_add(1);
        *state = CacheState {
            generation,
            ..CacheState::default()
        };
    }

    fn generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    fn get(&self, path: &str, version: &FileVersion, generation: u64) -> Option<CachedBody> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != generation {
            return None;
        }
        state
            .files
            .get(path)
            .filter(|file| &file.version == version)
            .map(|file| file.body.clone())
    }

    fn put(
        &self,
        path: &str,
        version: FileVersion,
        text: Option<&str>,
        needle: &Arc<str>,
        matched: bool,
        generation: u64,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != generation {
            return;
        }
        if let Some(old) = state.files.remove(path) {
            state.bytes -= old.bytes;
            if let CachedBody::Text(text) = old.body {
                state.text_bytes -= text.len();
            }
        }
        // 表とパスの管理領域も予算へ含める。満杯でも既に入った本文を追い出さず、走査による総入れ替えを避ける。
        let mut bytes = path.len() + 256 + needle.len();
        if state.files.len() >= CACHE_FILES || state.bytes + bytes > CACHE_BYTES {
            return;
        }
        let body = match text {
            Some(text)
                if state.text_bytes + text.len() <= CACHE_TEXT_BYTES
                    && state.bytes + bytes + text.len() <= CACHE_BYTES =>
            {
                bytes += text.len();
                state.text_bytes += text.len();
                CachedBody::Text(Arc::from(text))
            }
            Some(_) => CachedBody::Unstored {
                excluded: (!matched).then(|| Arc::clone(needle)),
            },
            None => CachedBody::NotText,
        };
        state.bytes += bytes;
        state.files.insert(
            path.to_owned(),
            CachedFile {
                version,
                body,
                bytes,
            },
        );
    }
}

/// 本文検索と同じ解析・小文字化で一致範囲を元の UTF-16 添字へ戻す。I/O は行わない。
#[inline(never)]
pub fn find_matches(text: &str, query: &str, limit: usize) -> Vec<(usize, usize)> {
    let parsed = crate::query::parse(query);
    let needle = parsed.text.trim().to_lowercase();
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }
    let folded = text.to_lowercase();
    let mut chars = text.chars().peekable();
    let (mut byte_at, mut utf16_at) = (0, 0);
    let mut ranges = Vec::new();
    for (start, matched) in folded.match_indices(&needle) {
        if start < byte_at {
            // 小文字化で増えた文字の別の部分は、すでに元の同じ文字を強調している。
            continue;
        }
        while let Some(&c) = chars.peek() {
            let bytes = c.to_lowercase().map(char::len_utf8).sum::<usize>();
            if byte_at + bytes > start {
                break;
            }
            byte_at += bytes;
            utf16_at += c.len_utf16();
            chars.next();
        }
        let original_start = utf16_at;
        while byte_at < start + matched.len() {
            let Some(c) = chars.next() else { break };
            // 文脈付きの Greek sigma も、小文字化前後の UTF-8 長は同じ。
            byte_at += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            utf16_at += c.len_utf16();
        }
        ranges.push((original_start, utf16_at - original_start));
        if ranges.len() == limit {
            break;
        }
    }
    ranges
}
/// 元の UTF-8 バイト境界に厳密一致する大文字小文字非区別の一致範囲（`start..end`）を返す。
/// `to_lowercase()` でバイト長が変わる Unicode 文字（`İ`, `Σ`, `ß` 等）が含まれていても
/// 絶対に不正な UTF-8 バイト境界を返さない。
pub fn find_utf8_byte_matches(text: &str, query: &str, limit: usize) -> Vec<(usize, usize)> {
    let parsed = crate::query::parse(query);
    let needle = parsed.text.trim().to_lowercase();
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }
    let folded = text.to_lowercase();
    let mut chars = text.char_indices().peekable();
    let mut folded_byte_at = 0usize;
    let mut ranges = Vec::new();
    for (start, matched) in folded.match_indices(&needle) {
        if start < folded_byte_at {
            continue;
        }
        let mut orig_start = text.len();
        while let Some(&(idx, c)) = chars.peek() {
            let bytes = c.to_lowercase().map(char::len_utf8).sum::<usize>();
            if folded_byte_at + bytes > start {
                orig_start = idx;
                break;
            }
            folded_byte_at += bytes;
            chars.next();
        }
        let mut orig_end = orig_start;
        while folded_byte_at < start + matched.len() {
            let Some((idx, c)) = chars.next() else { break };
            folded_byte_at += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            orig_end = idx + c.len_utf8();
        }
        if orig_start < orig_end
            && orig_end <= text.len()
            && text.is_char_boundary(orig_start)
            && text.is_char_boundary(orig_end)
        {
            ranges.push((orig_start, orig_end));
            if ranges.len() == limit {
                break;
            }
        }
    }
    ranges
}

const READ_CHUNK: usize = 64 * 1024;
const CANDIDATE_BATCH: usize = 64;

/// 1 回の検索の間だけ再利用する。本文を次の検索へ残さない。
struct ReadBuffer {
    bytes: Vec<u8>,
    /// UTF-16 の復号結果（ASCII は小文字）。
    decoded: String,
    /// 大小のある非 ASCII 文字を含む本文を小文字にしたもの。
    folded: String,
}

impl ReadBuffer {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            decoded: String::new(),
            folded: String::new(),
        }
    }
}

/// プレビューと同じテキスト・コード形式。圧縮文書や実行形式を本文として読まない。
pub fn supports(name: &str) -> bool {
    const NAMES: [&str; 5] = [
        "dockerfile",
        "makefile",
        "license",
        ".gitignore",
        ".editorconfig",
    ];
    if NAMES.iter().any(|n| name.eq_ignore_ascii_case(n)) {
        return true;
    }
    // 索引の全ファイルに対して呼ぶので、小文字化のために確保しない。最長の拡張子は 12 バイト。
    let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    let mut lower = [0u8; 12];
    let Some(slot) = lower.get_mut(..extension.len()) else {
        return false;
    };
    slot.copy_from_slice(extension.as_bytes());
    slot.make_ascii_lowercase();
    let Ok(extension) = std::str::from_utf8(slot) else {
        return false;
    };
    matches!(
        extension,
        "cs" | "csx"
            | "rs"
            | "py"
            | "pyw"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cc"
            | "java"
            | "go"
            | "rb"
            | "php"
            | "swift"
            | "kt"
            | "kts"
            | "sh"
            | "bash"
            | "ps1"
            | "psm1"
            | "psd1"
            | "bat"
            | "cmd"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sql"
            | "json"
            | "jsonc"
            | "xml"
            | "xaml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "config"
            | "csproj"
            | "props"
            | "targets"
            | "sln"
            | "slnx"
            | "txt"
            | "md"
            | "log"
            | "csv"
            | "tsv"
            | "gitignore"
            | "editorconfig"
    )
}

/// 改行・タブ以外の制御文字（`char::is_control` と同じ C0・DEL・C1）を含むか。UTF-8 のバイト列で判定する。
fn has_ascii_control(bytes: &[u8]) -> bool {
    // 64 バイトごとに分岐なしで集める。ベクトル化されるので、文字へ復号するより速い。
    for chunk in bytes.chunks(64) {
        let mut found = 0u8;
        for &b in chunk {
            found |= u8::from((b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) | (b == 0x7f));
        }
        if found != 0 {
            return true;
        }
    }
    false
}

fn has_c1_control(bytes: &[u8]) -> bool {
    // C1（U+0080..=U+009F）は C2 80..=C2 9F。ASCII だけの本文には無い。
    !bytes.is_ascii()
        && bytes
            .windows(2)
            .any(|w| w[0] == 0xc2 && (0x80..=0x9f).contains(&w[1]))
}

/// UTF-8（BOM 可）と BOM 付き UTF-16。バイナリ、不正な符号列は除外する。
/// 返す本文は、ASCII の大文字だけを小文字にしたもの（元の領域を直接書き換えるので、コピーが要らない）。
/// UTF-16 は `scratch` へ復号する（確保を使い回す）。
fn decode_lowered<'a>(bytes: &'a mut [u8], scratch: &'a mut String) -> Option<&'a str> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        #[cfg(feature = "profile")]
        let _utf16_span = crate::profile::Span::new(23);
        let little = bytes[0] == 0xff;
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        scratch.clear();
        scratch.reserve_exact(bytes.len() / 2);
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|p| {
            if little {
                u16::from_le_bytes(*p)
            } else {
                u16::from_be_bytes(*p)
            }
        });
        for c in char::decode_utf16(units) {
            let c = c.ok()?;
            if c.is_control() && !matches!(c, '\r' | '\n' | '\t') {
                return None;
            }
            scratch.push(c.to_ascii_lowercase());
        }
        Some(scratch.as_str())
    } else {
        let start = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        };
        // C0・DEL は UTF-8 と Shift_JIS のどちらでも本文にならない。
        // バイナリを高価な復号へ回す前に落とす（UTF-16 の NUL は別の経路で扱う）。
        if has_ascii_control(&bytes[start..]) {
            return None;
        }
        if crate::measure!(22, std::str::from_utf8(&bytes[start..]).is_ok()) {
            #[cfg(feature = "profile")]
            let _utf8_span = crate::profile::Span::new(22);
            // UTF-8 の ASCII 以外のバイトは 0x80 以上なので、ASCII だけを直しても符号列は壊れない。
            // Shift_JIS の後続バイトには ASCII の英字と同じ値があるため、直すのは UTF-8 と確かめた後。
            bytes.make_ascii_lowercase();
            let body = &bytes[start..];
            if has_c1_control(body) {
                return None;
            }
            std::str::from_utf8(body).ok()
        } else if start == 0 {
            decode_shift_jis(bytes, scratch)
        } else {
            None
        }
    }
}

/// BOM のない UTF-8 でない本文を Shift_JIS（Windows-31J と同じ範囲）として読む。
/// 不正な並びはもちろん、実際の文字ではない読み替え（0x80・0xA0・0xFD〜0xFF）も本文として扱わない。
fn decode_shift_jis<'a>(bytes: &[u8], scratch: &'a mut String) -> Option<&'a str> {
    #[cfg(feature = "profile")]
    let _shift_jis_span = crate::profile::Span::new(24);
    let text = encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)?;
    if text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            || ('\u{f8f0}'..='\u{f8f3}').contains(&c)
    }) {
        return None;
    }
    *scratch = text.into_owned();
    scratch.make_ascii_lowercase();
    Some(scratch.as_str())
}

/// 小文字化の対象にならない、日本語で多い範囲。テストで `char::to_lowercase` との一致を確かめる。
fn is_uncased(c: char) -> bool {
    matches!(c,
        '\u{3000}'..='\u{30ff}' // 記号・ひらがな・カタカナ
        | '\u{3400}'..='\u{4dbf}' // CJK 統合漢字拡張 A
        | '\u{4e00}'..='\u{9fff}' // CJK 統合漢字
        | '\u{ac00}'..='\u{d7a3}' // ハングル音節
        | '\u{ff61}'..='\u{ff9f}' // 半角カタカナ・記号
    )
}

/// 小文字にした本文を `out` へ作る。`str::to_lowercase` と同じ結果にする。
/// 文脈で変わる語末の Σ だけは `str::to_lowercase` に任せるため、含むときは false を返す。
fn fold_into(text: &str, out: &mut String) -> bool {
    out.clear();
    out.reserve_exact(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let ascii = rest.bytes().position(|b| b >= 0x80).unwrap_or(rest.len());
        if ascii > 0 {
            let start = out.len();
            out.push_str(&rest[..ascii]);
            out[start..].make_ascii_lowercase();
            rest = &rest[ascii..];
            continue;
        }
        let Some(c) = rest.chars().next() else { break };
        rest = &rest[c.len_utf8()..];
        if is_uncased(c) {
            out.push(c);
        } else if c == '\u{3a3}' {
            return false;
        } else {
            out.extend(c.to_lowercase());
        }
    }
    true
}

/// 小文字の検索語 `needle` が、ASCII を小文字にした本文 `text` に含まれるか。`str::to_lowercase` の結果と同じ。
/// ASCII の大小は、他の文字の小文字化にも語末の Σ の判定にも影響しない。
#[cfg(test)]
fn matches_lowered(text: &str, needle: &str, folded: &mut String) -> bool {
    if text.is_ascii() {
        // ASCII だけの本文は、日本語等を含む検索語には一致しない。
        needle.is_ascii() && text.contains(needle)
    } else if !needs_fold(text) {
        // 日本語など大小のない文字だけなら、小文字化しても本文は変わらない。
        text.contains(needle)
    } else if fold_into(text, folded) {
        folded.contains(needle)
    } else {
        // 語末の Σ は文脈で変わるので、従来の str::to_lowercase のままにする。
        text.to_lowercase().contains(needle)
    }
}

/// ASCII を小文字にした本文に、小文字化で変わりうる文字があるか。
fn needs_fold(text: &str) -> bool {
    text.chars().any(|c| !c.is_ascii() && !is_uncased(c))
}

fn matches_file(
    path: &str,
    needle: &Arc<str>,
    cancelled: &(impl Fn() -> bool + Sync),
    buffer: &mut ReadBuffer,
    cache: Option<(&ContentCache, u64)>,
) -> bool {
    if cancelled() {
        return false;
    }
    let Ok(metadata) = crate::measure!(11, std::fs::symlink_metadata(path)) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MAX_BYTES as u64 {
        return false;
    }
    // 索引の作成後にリンク・クラウドのプレースホルダーへ変わったものも開かない。
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
            return false;
        }
    }
    let version = FileVersion::of(&metadata);
    if let Some((cache, generation)) = cache
        && let Some(version) = &version
        && let Some(body) = crate::measure!(17, cache.get(path, version, generation))
    {
        match body {
            CachedBody::Text(text) => return crate::measure!(16, text.contains(needle.as_ref())),
            CachedBody::NotText => return false,
            CachedBody::Unstored {
                excluded: Some(previous),
            } if needle.contains(previous.as_ref()) => return false,
            _ => {}
        }
    }
    let Ok(mut file) = crate::measure!(12, File::open(Path::new(path))) else {
        return false;
    };
    let Ok(text) = read_body(&mut file, metadata.len() as usize, cancelled, buffer) else {
        return false;
    };
    let matched = crate::measure!(16, text.is_some_and(|text| text.contains(needle.as_ref())));
    if !cancelled()
        && let Some((cache, generation)) = cache
        && let Some(version) = version
        // 読み取りの途中で変わった本文を次の検索へ残さない。
        && crate::measure!(11, file.metadata()).ok().and_then(|m| FileVersion::of(&m)).as_ref() == Some(&version)
    {
        crate::measure!(
            17,
            cache.put(path, version, text, needle, matched, generation)
        );
    }
    matched
}

fn read_body<'a>(
    file: &mut File,
    size: usize,
    cancelled: &(impl Fn() -> bool + Sync),
    buffer: &'a mut ReadBuffer,
) -> Result<Option<&'a str>, ()> {
    // 大きさが分かっているので、読み取り用の領域へ直接読む。末尾の 1 バイトは終端の確認用。
    let capped_size = size.min(MAX_BYTES);
    let bytes = &mut buffer.bytes;
    bytes.clear();
    // 2 倍に伸ばす確保だと、大きいファイルの後に必要な量の倍近くが残る。
    bytes.reserve_exact(capped_size + 1);
    bytes.resize(capped_size + 1, 0);
    let mut filled = 0;
    loop {
        if cancelled() {
            return Err(());
        }
        if filled == bytes.len() {
            // 確認後に伸びたファイル。上限を超えるなら全体を飛ばす。
            if bytes.len() > MAX_BYTES {
                return Ok(None);
            }
            bytes.resize((bytes.len() * 2).min(MAX_BYTES + 1), 0);
        }
        let end = bytes.len().min(filled + READ_CHUNK);
        let Ok(read) = crate::measure!(13, file.read(&mut bytes[filled..end])) else {
            return Err(());
        };
        if read == 0 {
            break;
        }
        filled += read;
    }
    if cancelled() {
        return Err(());
    }
    let Some(text) = crate::measure!(
        14,
        decode_lowered(&mut buffer.bytes[..filled], &mut buffer.decoded)
    ) else {
        return Ok(None);
    };
    #[cfg(feature = "profile")]
    let _fold_span = crate::profile::Span::new(15);
    if text.is_ascii() || !needs_fold(text) {
        return Ok(Some(text));
    }
    if !fold_into(text, &mut buffer.folded) {
        buffer.folded = text.to_lowercase();
    }
    Ok(Some(&buffer.folded))
}

/// 候補は安定した索引の写し。I/O 中に索引のロックを保持しない。
/// 大小を区別しない連続文字列一致。上限へ達したら残りを読まず、取消時は結果を捨てる。
pub fn search(
    candidates: impl Iterator<Item = (Item, bool)>,
    text: &str,
    limit: usize,
    cancelled: impl Fn() -> bool + Sync,
) -> Vec<Hit> {
    search_inner(candidates, text, limit, cancelled, None)
}

/// 更新されたファイルだけ読み直し、同じ本文の復号・小文字化を繰り返さない。
pub fn search_cached(
    candidates: impl Iterator<Item = (Item, bool)>,
    text: &str,
    limit: usize,
    cancelled: impl Fn() -> bool + Sync,
    cache: &ContentCache,
) -> Vec<Hit> {
    search_inner(
        candidates,
        text,
        limit,
        cancelled,
        Some((cache, cache.generation())),
    )
}

fn search_inner(
    candidates: impl Iterator<Item = (Item, bool)>,
    text: &str,
    limit: usize,
    cancelled: impl Fn() -> bool + Sync,
    cache: Option<(&ContentCache, u64)>,
) -> Vec<Hit> {
    let needle: Arc<str> = text.trim().to_lowercase().into();
    if needle.is_empty() || limit == 0 || cancelled() {
        return Vec::new();
    }
    let mut candidates = candidates;
    let mut hits = Vec::new();
    // 本文 I/O は最大 4 並列に抑え、大量ファイル走査時のピークメモリ・CPU/消費電力スパイクを防ぐ。
    let worker_count = rayon::current_num_threads().clamp(1, 4);
    let mut buffers: Vec<_> = (0..worker_count).map(|_| ReadBuffer::new()).collect();
    loop {
        if cancelled() {
            return Vec::new();
        }
        // 上限の残りより多く読まない。候補の取り出し中にも取消を確認する。
        let mut batch = Vec::with_capacity(CANDIDATE_BATCH.min(limit - hits.len()));
        for _ in 0..CANDIDATE_BATCH.min(limit - hits.len()) {
            if cancelled() {
                return Vec::new();
            }
            let Some(candidate) = candidates.next() else {
                break;
            };
            batch.push(candidate);
        }
        if batch.is_empty() {
            break;
        }
        // ローカルは最大 8 本、共有先は最大 2 本が次の候補を取り合う。
        // 結果は候補の位置に書くので、返す順は索引の順のまま。
        let matched: Vec<AtomicBool> = batch.iter().map(|_| AtomicBool::new(false)).collect();
        let next = AtomicUsize::new(0);
        let work = |buffer: &mut ReadBuffer| {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some((item, _)) = batch.get(i) else {
                    break;
                };
                if matches_file(item.path(), &needle, &cancelled, buffer, cache) {
                    matched[i].store(true, Ordering::Relaxed);
                }
            }
        };
        let workers = if batch.iter().any(|(item, _)| item.path().starts_with(r"\\")) {
            worker_count.min(2)
        } else {
            worker_count
        };
        buffers[..workers].par_iter_mut().for_each(work);
        for ((item, pinned), matched) in batch
            .into_iter()
            .zip(matched.iter().map(|m| m.load(Ordering::Relaxed)))
        {
            if matched {
                hits.push(Hit {
                    id: item.id().to_owned(),
                    kind: ItemKind::File,
                    name: item.name().to_owned(),
                    path: item.path().to_owned(),
                    score: 1.0,
                    pinned,
                });
                if hits.len() == limit {
                    break;
                }
            }
        }
        if hits.len() == limit {
            break;
        }
    }
    if cancelled() { Vec::new() } else { hits }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_search_revalidates_edits_deletion_and_binary_content() {
        let dir = std::env::temp_dir().join(format!("friday-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("body.txt");
        let item = Item::at_path(ItemKind::File, path.to_string_lossy().into_owned());
        let cache = ContentCache::default();
        let lookup = |query: &str| {
            search_cached(
                std::iter::once((item.clone(), true)),
                query,
                10,
                || false,
                &cache,
            )
        };
        std::fs::write(&path, "OLD İ ΟΣ 日本語").unwrap();
        assert_eq!(lookup("old").len(), 1);
        assert_eq!(lookup("i\u{307}").len(), 1);
        assert_eq!(lookup("ος").len(), 1);
        assert!(lookup("οσ").is_empty());
        assert_eq!(lookup("日本語").len(), 1);
        assert!(lookup("old")[0].pinned);
        // 大きさが同じ更新も時刻で検出する。
        std::fs::write(&path, "NEW İ ΟΣ 日本語").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000))
            .unwrap();
        assert!(lookup("old").is_empty());
        assert_eq!(lookup("new").len(), 1);
        std::fs::write(&path, b"NEW\0BINARY").unwrap();
        assert!(lookup("new").is_empty());
        std::fs::remove_file(&path).unwrap();
        assert!(lookup("new").is_empty());
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn clearing_cache_rejects_an_older_search_and_releases_storage() {
        let cache = ContentCache::default();
        let version = FileVersion {
            size: 4,
            modified: SystemTime::UNIX_EPOCH,
            created: None,
            #[cfg(windows)]
            attributes: 0,
        };
        let generation = cache.generation();
        let needle: Arc<str> = Arc::from("none");
        cache.put(
            "body.txt",
            version.clone(),
            Some("body"),
            &needle,
            false,
            generation,
        );
        assert!(cache.get("body.txt", &version, generation).is_some());
        cache.clear();
        cache.put(
            "body.txt",
            version.clone(),
            Some("body"),
            &needle,
            false,
            generation,
        );
        assert!(
            cache
                .get("body.txt", &version, cache.generation())
                .is_none()
        );
        let state = cache.state.lock().unwrap();
        assert_eq!(state.bytes, 0);
        assert_eq!(state.files.capacity(), 0);
    }

    #[test]
    fn cache_stays_bounded_and_keeps_miss_evidence_for_query_refinement() {
        let cache = ContentCache::default();
        let version = FileVersion {
            size: MAX_BYTES as u64,
            modified: SystemTime::UNIX_EPOCH,
            created: None,
            #[cfg(windows)]
            attributes: 0,
        };
        let generation = cache.generation();
        let needle: Arc<str> = Arc::from("missing");
        let text = "x".repeat(MAX_BYTES);
        for i in 0..70 {
            cache.put(
                &format!("{i}.txt"),
                version.clone(),
                Some(&text),
                &needle,
                false,
                generation,
            );
        }
        assert!(matches!(
            cache.get("69.txt", &version, generation),
            Some(CachedBody::Unstored { excluded: Some(_) })
        ));
        let state = cache.state.lock().unwrap();
        assert!(state.bytes <= CACHE_BYTES);
        assert!(state.text_bytes <= CACHE_TEXT_BYTES);
    }

    #[test]
    fn match_ranges_keep_content_semantics_and_original_utf16_positions() {
        assert_eq!(
            find_matches("😀 İ ΟΣ K 日本語 NEEDLE needle", "needle ext:rs", 10),
            vec![(14, 6), (21, 6)]
        );
        assert_eq!(find_matches("😀İİ", "i", 10), vec![(2, 1), (3, 1)]);
        assert_eq!(find_matches("😀İİ", "\u{307}", 10), vec![(2, 1), (3, 1)]);
        assert_eq!(find_matches("ΟΣ ΟΣ", "ος", 10), vec![(0, 2), (3, 2)]);
        assert!(find_matches("ΟΣ", "οσ", 10).is_empty());
        assert_eq!(find_matches("Ｋ K k", "k", 10), vec![(2, 1), (4, 1)]);
        assert_eq!(find_matches("aa aa", "\"aa\" ext:md", 1), vec![(0, 2)]);
        assert!(find_matches("aa", "ext:md", 10).is_empty());
        assert!(find_matches("aa", "a", 0).is_empty());
    }

    /// 本番と同じ関数を、元の本文の大小のまま比べられる形で呼ぶ。
    fn decode(bytes: &[u8]) -> Option<String> {
        let mut copy = bytes.to_vec();
        decode_lowered(&mut copy, &mut String::new()).map(str::to_owned)
    }

    fn matches_text(text: &str, needle: &str, folded: &mut String) -> bool {
        matches_lowered(&text.to_ascii_lowercase(), needle, folded)
    }

    fn shift_jis(text: &str) -> Vec<u8> {
        let (bytes, _, lossy) = encoding_rs::SHIFT_JIS.encode(text);
        assert!(!lossy);
        bytes.into_owned()
    }

    #[test]
    fn shift_jis_text_is_decoded_and_matched_without_corrupting_trail_bytes() {
        // 「ア」は 83 41、「ソ」は 83 5C、「表」は 95 5C。後続バイトが ASCII の英字・記号と同じ値になる。
        let text = "ABC アソ表 納品予定日 Key";
        let bytes = shift_jis(text);
        assert!(bytes.windows(2).any(|w| w == [0x83, 0x41]));
        assert_eq!(decode(&bytes).as_deref(), Some("abc アソ表 納品予定日 key"));
        let mut folded = String::new();
        for needle in ["アソ表", "納品予定日", "abc", "key", "ｋ"] {
            let found = decode(&bytes).is_some_and(|t| matches_lowered(&t, needle, &mut folded));
            assert_eq!(found, text.to_lowercase().contains(needle), "{needle}");
        }
        // 半角カタカナは本文。BOM 付き UTF-8 の不正な並び・実際の文字ではない読み替えは本文にしない。
        assert!(decode(&shift_jis("ｱｲｳ")).is_some());
        assert!(decode(b"\xef\xbb\xbf\x83").is_none());
        for single in [0x80u8, 0xa0, 0xfd, 0xfe, 0xff] {
            assert!(decode(&[b'a', single]).is_none(), "{single:#x}");
        }
        // 後続バイトの欠けた先頭バイト、NUL を含む並びは本文にしない。
        assert!(decode(&[0x83]).is_none());
        assert!(decode(&[0x83, 0x00]).is_none());
        assert!(decode(&[0x82, 0xa0, 0x00]).is_none());
    }

    #[test]
    fn shift_jis_file_is_found_by_search() {
        let dir = std::env::temp_dir().join(format!("friday-sjis-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sjis = dir.join("sjis.txt");
        let utf8 = dir.join("utf8.txt");
        let binary = dir.join("binary.txt");
        std::fs::write(
            &sjis,
            shift_jis("見積書\r\n納品予定日: 2026-10-12 NEEDLE\r\n"),
        )
        .unwrap();
        std::fs::write(&utf8, "納品予定日\n").unwrap();
        std::fs::write(&binary, [0x00u8, 0x83, 0x41, 0xff, 0x01]).unwrap();
        let item = |path: &std::path::Path| {
            (
                Item::at_path(ItemKind::File, path.to_string_lossy().into_owned()),
                false,
            )
        };
        let hits = search(
            [&sjis, &utf8, &binary].map(|p| item(p)).into_iter(),
            "納品予定日",
            10,
            || false,
        );
        let upper = search([item(&sjis)].into_iter(), "needle", 10, || false);
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["sjis.txt", "utf8.txt"]);
        assert_eq!(upper.len(), 1);
    }

    #[test]
    fn decodes_supported_encodings_and_rejects_binary() {
        // 返す本文は、ASCII だけ小文字になる。
        assert_eq!(decode("本文".as_bytes()).as_deref(), Some("本文"));
        assert_eq!(decode(b"\xef\xbb\xbfHello").as_deref(), Some("hello"));
        for little in [true, false] {
            let mut bytes = if little {
                vec![0xff, 0xfe]
            } else {
                vec![0xfe, 0xff]
            };
            for unit in "本文😀".encode_utf16() {
                bytes.extend(if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            assert_eq!(decode(&bytes).as_deref(), Some("本文😀"));
        }
        for bytes in [
            b"a\0b".as_slice(),
            &[0xff],
            &[0xff, 0xfe, 0x00],
            &[0xff, 0xfe, 0x00, 0xd8],
        ] {
            assert!(decode(bytes).is_none());
        }
        assert!(decode(&vec![b'a'; MAX_BYTES + 1]).is_none());
    }

    /// 最適化の前の実装。新しい実装が同じ結果を返すことの基準にする。
    fn reference_decode(bytes: &[u8]) -> Option<String> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
            let little = bytes[0] == 0xff;
            if !bytes.len().is_multiple_of(2) {
                return None;
            }
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| {
                    if little {
                        u16::from_le_bytes([p[0], p[1]])
                    } else {
                        u16::from_be_bytes([p[0], p[1]])
                    }
                })
                .collect();
            String::from_utf16(&units).ok()?
        } else {
            let stripped = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]);
            match std::str::from_utf8(stripped.unwrap_or(bytes)) {
                Ok(text) => text.to_owned(),
                // BOM のない UTF-8 でない本文は Shift_JIS として読む。
                Err(_) if stripped.is_none() => encoding_rs::SHIFT_JIS
                    .decode_without_bom_handling_and_without_replacement(bytes)?
                    .into_owned(),
                Err(_) => return None,
            }
        };
        (!text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
                || ('\u{f8f0}'..='\u{f8f3}').contains(&c)
        }))
        .then_some(text)
    }

    fn reference_matches(text: &str, needle: &str) -> bool {
        text.to_lowercase().contains(needle)
    }

    /// 決まった種から作る疑似乱数（依存を増やさない）。
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % bound
        }
    }

    #[test]
    fn uncased_ranges_have_no_lowercase_mapping() {
        for c in (0..=0x10ffff)
            .filter_map(char::from_u32)
            .filter(|&c| is_uncased(c))
        {
            assert!(c.to_lowercase().eq(std::iter::once(c)), "{c:?}");
        }
    }

    #[test]
    fn folding_matches_str_to_lowercase_for_every_scalar() {
        let mut out = String::new();
        for c in (0..=0x10ffff).filter_map(char::from_u32) {
            let text = format!("A{c}b{c}");
            if fold_into(&text, &mut out) {
                assert_eq!(out, text.to_lowercase(), "{c:?}");
            } else {
                assert_eq!(c, '\u{3a3}');
            }
        }
        // Σ は str::to_lowercase に任せる。
        assert!(!fold_into("ΟΣ ΣΑ", &mut out));
    }

    #[test]
    fn decode_and_match_agree_with_the_reference_on_generated_inputs() {
        const PIECES: [&str; 22] = [
            "a",
            "Key",
            "NEEDLE",
            "needle",
            " ",
            "\n",
            "\r\n",
            "\t",
            "日本語",
            "本文",
            "ｋ",
            "K",
            "İ",
            "i\u{307}",
            "Σ",
            "ος",
            "ΟΣ",
            "😀",
            "\u{85}",
            "\u{7f}",
            "\u{1}",
            "é",
        ];
        const NEEDLES: [&str; 9] = [
            "needle", "key", "本文", "k", "i\u{307}", "ος", "σ", "😀", "é",
        ];
        let mut rng = Lcg(7);
        let (mut scratch, mut folded) = (String::new(), String::new());
        for round in 0..4000 {
            let text: String = (0..rng.next(12))
                .map(|_| PIECES[rng.next(PIECES.len())])
                .collect();
            let mut inputs: Vec<Vec<u8>> = vec![text.as_bytes().to_vec()];
            let mut bom = vec![0xef, 0xbb, 0xbf];
            bom.extend(text.as_bytes());
            inputs.push(bom);
            for big in [false, true] {
                let mut bytes = if big {
                    vec![0xfe, 0xff]
                } else {
                    vec![0xff, 0xfe]
                };
                for unit in text.encode_utf16() {
                    bytes.extend(if big {
                        unit.to_be_bytes()
                    } else {
                        unit.to_le_bytes()
                    });
                }
                inputs.push(bytes);
            }
            // 壊れた入力: 奇数長・孤立したサロゲート・不正な UTF-8・途中で切れた文字。
            let mut odd = vec![0xff, 0xfe];
            odd.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            odd.push(0x41);
            inputs.push(odd);
            let mut lone = vec![0xff, 0xfe, 0x00, 0xd8];
            lone.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            inputs.push(lone);
            let mut bad = text.as_bytes().to_vec();
            bad.push(0xff);
            inputs.push(bad);
            if !text.is_ascii() {
                let mut cut = text.as_bytes().to_vec();
                cut.pop();
                inputs.push(cut);
            }
            for bytes in &inputs {
                let expected = reference_decode(bytes);
                let mut copy = bytes.clone();
                let actual = decode_lowered(&mut copy, &mut scratch).map(str::to_owned);
                assert_eq!(
                    actual,
                    expected.as_deref().map(str::to_ascii_lowercase),
                    "round {round}: {bytes:?}"
                );
                if let (Some(lowered), Some(text)) = (actual, expected) {
                    for needle in NEEDLES {
                        assert_eq!(
                            matches_lowered(&lowered, needle, &mut folded),
                            reference_matches(&text, needle),
                            "round {round}: {text:?} / {needle:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn supports_ignores_case_and_rejects_long_extensions() {
        assert!(supports("MAIN.Rs"));
        assert!(supports("Dockerfile"));
        assert!(supports("a.EditorConfig"));
        assert!(!supports("a.verylongextension"));
        assert!(!supports("a.日本語"));
        assert!(!supports("noextension"));
        assert!(!supports("trailing."));
    }

    #[test]
    fn two_readers_keep_index_order_and_limit() {
        let dir = std::env::temp_dir().join(format!("friday-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut candidates = Vec::new();
        for i in 0..150 {
            let path = dir.join(format!("f{i:03}.txt"));
            // 大きさをそろえず、2 本の進み方がずれるようにする。
            let body = if i % 3 == 0 {
                "needle ".repeat(1 + i * 30)
            } else {
                "none".to_owned()
            };
            std::fs::write(&path, body).unwrap();
            candidates.push((
                Item::at_path(ItemKind::File, path.to_string_lossy().into_owned()),
                false,
            ));
        }
        let hits = search(candidates.into_iter(), "NEEDLE", 40, || false);
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        let expected: Vec<String> = (0..150)
            .step_by(3)
            .take(40)
            .map(|i| format!("f{i:03}.txt"))
            .collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn only_text_formats_are_supported() {
        for name in [
            "main.RS",
            "README.md",
            "Dockerfile",
            "settings.json",
            ".editorconfig",
        ] {
            assert!(supports(name));
        }
        for name in [
            "data.pdf",
            "book.xlsx",
            "image.png",
            "app.exe",
            "archive.zip",
        ] {
            assert!(!supports(name));
        }
    }

    #[test]
    fn reused_ascii_buffer_and_unicode_context_keep_matching_semantics() {
        let mut lowercase = String::new();
        assert!(matches_text("LONG NEEDLE TEXT", "needle", &mut lowercase));
        assert!(!matches_text("no", "needle", &mut lowercase));
        assert!(!matches_text("", "needle", &mut lowercase));
        assert!(matches_text("日本語の本文", "本文", &mut lowercase));
        assert!(matches_text("ΟΣ", "ος", &mut lowercase));
        assert!(!matches_text("ΟΣ", "οσ", &mut lowercase));
        assert!(matches_text("K", "k", &mut lowercase));
        assert!(matches_text("İ", "i\u{307}", &mut lowercase));
        assert!(matches_text("KEY", "key", &mut lowercase));
        assert!(!matches_text("ASCII ONLY", "本文", &mut lowercase));
        assert!(!matches_text("ASCII ONLY", "i\u{307}", &mut lowercase));
        assert!(matches_text("ASCII ONLY", "ascii", &mut lowercase));
        assert!(!matches_text("本文", "ascii", &mut lowercase));
    }

    #[test]
    fn cancelled_search_stops_consuming_candidates() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let cancelled = AtomicBool::new(false);
        let consumed = AtomicUsize::new(0);
        let candidates = (0..100).map(|_| {
            consumed.fetch_add(1, Ordering::Relaxed);
            cancelled.store(true, Ordering::Release);
            (
                Item::at_path(ItemKind::File, "missing.txt".to_owned()),
                false,
            )
        });
        assert!(
            search(candidates, "本文", 200, || cancelled
                .load(Ordering::Acquire))
            .is_empty()
        );
        assert_eq!(consumed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn utf8_byte_matches_always_land_on_char_boundaries_across_case_expansion() {
        // Turkish İ (2 bytes) expands to 3 bytes on to_lowercase(), while Kelvin K (3 bytes)
        // shrinks to 1 byte — making lower.len() potentially shift byte offsets mid-codepoint!
        let text = "İ K 見積書_2026_Friday 🚀 見積";
        for needle in ["見積", "friday", "2026", "k"] {
            let ranges = find_utf8_byte_matches(text, needle, 16);
            assert!(!ranges.is_empty(), "expected match for {needle}");
            for (s, e) in ranges {
                assert!(text.is_char_boundary(s) && text.is_char_boundary(e));
                assert!(s < e && e <= text.len());
                let slice = &text[s..e];
                assert!(!slice.is_empty());
            }
        }
    }
}
