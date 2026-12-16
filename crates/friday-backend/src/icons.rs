//! Asynchronous native Windows icon extraction and bounded LRU cache (`IconService`).
//!
//! Design goals (matching Friday ADR-0023 while keeping tray idle CPU at 0.000%):
//! - **Zero UI / search blocking**: `resolve()` returns immediately from the bounded cache
//!   (`192` entries) or enqueues background extraction and returns `None` so rows paint their
//!   crisp vector fallback instantly.
//! - **Lazy COM STA worker**: the worker thread is spawned only on the first icon request and
//!   parks on a `Condvar` when idle (zero periodic timers, zero startup overhead).
//! - **Smart deduplication**:
//!   - Folders share one `"<folder>"` icon via the system image list (zero disk I/O).
//!   - Regular files & UNC paths share one `"<ext>.<ext>"` icon via `SHGFI_USEFILEATTRIBUTES`
//!     so 307k indexed files reuse ~50 cached bitmaps without touching disk or network shares.
//!   - Applications, shortcuts, executables, `.ico`, `.url`, `.appref-ms`, and `shell:AppsFolder`
//!     entries resolve unique per-file icons via `IShellItemImageFactory` (falling back to
//!     `SHGetImageList` / `SHGetFileInfoW`).
//! - **ADR-0023 optical normalization & crispness**:
//!   - Extracts at `max(48, target_px * 2)` source resolution, trims transparent margins so Win32
//!     icons and Store/MSIX app logos match visual scale (`ContentRatio = 28/32`, optical boost up
//!     to `1.08`), resamples once via separable area-averaging in premultiplied space (no edge
//!     fringing), and converts to straight-alpha sRGB RGBA8 for `rune::Pixels`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use friday_core::models::{IconBitmap, ItemKind};

/// Bounded icon cache capacity (matches Old Friday `IconCache.CacheCapacity`).
const CACHE_CAPACITY: usize = 192;

/// Maximum pending background extraction jobs. Excess oldest jobs are dropped so currently
/// visible rows always win during rapid typing or scrolling.
const MAX_PENDING_JOBS: usize = 256;

/// Fire a wake notification at least every N extracted icons in a burst so rows stream in
/// smoothly while coalescing most redraws into a single UI wake.
const WAKE_BATCH_SIZE: usize = 8;

/// Oversampling multiplier before single-pass area-averaging downscale.
const SOURCE_OVERSAMPLE: u32 = 2;

/// Minimum source extraction size (Windows `SHIL_EXTRALARGE` is 48px).
const MIN_SOURCE_PX: u32 = 48;

/// Maximum source extraction size (`SHIL_JUMBO` is 256px).
const MAX_SOURCE_PX: u32 = 256;

/// Target ratio of the trimmed ink bounding-box long edge inside the final square icon.
const CONTENT_RATIO: f64 = 28.0 / 32.0;

/// Maximum optical boost for round / low-fill-factor glyphs so they match square icons visually.
const MAX_OPTICAL_BOOST: f64 = 1.08;

/// Alpha threshold below which faint drop shadows do not inflate the measured ink bounding box.
const INK_ALPHA: u8 = 16;

static NEXT_BITMAP_ID: AtomicU64 = AtomicU64::new(1);

/// A process-unique bitmap id (the UI texture cache keys on it).
pub(crate) fn next_bitmap_id() -> u64 {
    NEXT_BITMAP_ID.fetch_add(1, Ordering::Relaxed)
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Canonical cache key deciding whether an icon is shared across items or extracted per path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum IconKey {
    Folder,
    FileGeneric,
    FileExt(String),
    Path(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    key: IconKey,
    target_px: u32,
}

struct PendingJob {
    cache_key: CacheKey,
    raw_path: String,
}

struct SharedState {
    /// Cached bitmaps (`None` caches negative misses so missing files are never re-queried).
    cache: HashMap<CacheKey, Option<IconBitmap>>,
    cache_capacity: usize,
    /// Insertion / touch order for bounded LRU eviction (oldest at front, newest at back).
    order: VecDeque<CacheKey>,
    /// Keys currently queued or being extracted by the worker thread.
    in_flight: HashSet<CacheKey>,
    /// LIFO work queue (newest visible requests popped from back).
    queue: VecDeque<PendingJob>,
    /// Set on `Drop` so the worker thread terminates cleanly.
    shutdown: bool,
}

impl SharedState {
    fn new() -> Self {
        Self {
            cache: HashMap::new(),
            cache_capacity: CACHE_CAPACITY,
            order: VecDeque::new(),
            in_flight: HashSet::new(),
            queue: VecDeque::new(),
            shutdown: false,
        }
    }

    fn insert(&mut self, key: CacheKey, value: Option<IconBitmap>) {
        if let Some(existing) = self.cache.get_mut(&key) {
            if value.is_some() {
                *existing = value;
            }
            return;
        }
        self.cache.insert(key.clone(), value);
        self.order.push_back(key);
        self.trim(self.cache_capacity);
    }

    fn trim(&mut self, capacity: usize) {
        self.cache_capacity = capacity;
        while self.order.len() > capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.cache.remove(&evicted);
            }
        }
    }
}

/// Non-blocking asynchronous icon service owned by `RealBackend`.
pub struct IconService {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    dirty: Arc<AtomicBool>,
    wake: Option<Wake>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl IconService {
    pub fn new(wake: Option<Wake>) -> Self {
        Self {
            shared: Arc::new((Mutex::new(SharedState::new()), Condvar::new())),
            dirty: Arc::new(AtomicBool::new(false)),
            wake,
            worker: Mutex::new(None),
        }
    }

    /// Returns a cached straight-alpha RGBA8 bitmap if ready, otherwise enqueues background
    /// extraction (if eligible) and returns `None`.
    pub fn resolve(&self, kind: ItemKind, target_path: &str, target_px: u32) -> Option<IconBitmap> {
        let icon_key = icon_key_for(kind, target_path)?;
        let target_px = target_px.clamp(16, 128);
        let cache_key = CacheKey {
            key: icon_key,
            target_px,
        };

        let (lock, cvar) = &*self.shared;
        let should_spawn = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.cache_capacity = CACHE_CAPACITY;
            if let Some(cached) = state.cache.get(&cache_key).cloned() {
                if let Some(index) = state.order.iter().position(|key| key == &cache_key) {
                    state.order.remove(index);
                    state.order.push_back(cache_key);
                }
                return cached;
            }
            if state.in_flight.contains(&cache_key) {
                return None;
            }
            state.in_flight.insert(cache_key.clone());
            state.queue.push_back(PendingJob {
                cache_key,
                raw_path: target_path.trim().to_owned(),
            });
            while state.queue.len() > MAX_PENDING_JOBS {
                if let Some(dropped) = state.queue.pop_front() {
                    state.in_flight.remove(&dropped.cache_key);
                }
            }
            cvar.notify_one();
            true
        };

        if should_spawn {
            self.ensure_worker_started();
        }
        None
    }

    /// Returns `true` (and clears the flag) when background icon extraction has produced at least
    /// one new cached result since the previous poll.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn trim_idle(&self) {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(job) = state.queue.pop_front() {
            state.in_flight.remove(&job.cache_key);
        }
        state.trim(32);
        state.cache.shrink_to_fit();
        state.order.shrink_to_fit();
        state.queue.shrink_to_fit();
        state.in_flight.shrink_to_fit();
    }

    fn ensure_worker_started(&self) {
        let mut guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let dirty = Arc::clone(&self.dirty);
        let wake = self.wake.clone();
        if let Ok(handle) = thread::Builder::new()
            .name("friday-icon-loader".to_owned())
            .spawn(move || worker_loop(shared, dirty, wake))
        {
            *guard = Some(handle);
        }
    }
}

impl Drop for IconService {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            state.queue.clear();
            cvar.notify_all();
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

fn worker_loop(
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    dirty: Arc<AtomicBool>,
    wake: Option<Wake>,
) {
    let _com = platform::ComStaGuard::init();
    let (lock, cvar) = &*shared;
    let mut batch_ready = 0usize;

    loop {
        let job = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.shutdown {
                    return;
                }
                // LIFO pop so the most recently visible rows always extract first.
                if let Some(job) = state.queue.pop_back() {
                    break job;
                }
                // Queue drained: flush one coalesced wake before parking on the condvar.
                if batch_ready > 0 {
                    batch_ready = 0;
                    dirty.store(true, Ordering::Release);
                    if let Some(ref w) = wake {
                        w();
                    }
                }
                state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };

        let bitmap =
            extract_icon_bitmap(&job.cache_key.key, &job.raw_path, job.cache_key.target_px);
        let produced_image = bitmap.is_some();

        {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.in_flight.remove(&job.cache_key);
            state.insert(job.cache_key, bitmap);
        }

        if produced_image {
            batch_ready += 1;
            if batch_ready >= WAKE_BATCH_SIZE {
                batch_ready = 0;
                dirty.store(true, Ordering::Release);
                if let Some(ref w) = wake {
                    w();
                }
            }
        }
    }
}

/// Determines the cache key for `(kind, target_path)`, or `None` when the item should keep its
/// built-in vector glyph fallback.
pub(crate) fn icon_key_for(kind: ItemKind, target_path: &str) -> Option<IconKey> {
    match kind {
        ItemKind::Command
        | ItemKind::WindowsSetting
        | ItemKind::SystemAction
        | ItemKind::BuiltinFeature
        | ItemKind::WindowCommand
        | ItemKind::WebFallback
        | ItemKind::FileSearchFallback
        | ItemKind::AiFallback => return None,
        ItemKind::Application | ItemKind::File | ItemKind::Folder | ItemKind::Quicklink => {}
    }

    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower_prefix = trimmed.get(..12).unwrap_or(trimmed).to_ascii_lowercase();
    if lower_prefix.starts_with("http://")
        || lower_prefix.starts_with("https://")
        || lower_prefix.starts_with("friday://")
        || lower_prefix.starts_with("ms-settings:")
    {
        return None;
    }

    if kind == ItemKind::Folder {
        return Some(IconKey::Folder);
    }

    if kind == ItemKind::Application {
        return Some(IconKey::Path(normalize_path_key(trimmed)));
    }

    // Quicklinks pointing to directories (trailing slash/backslash) use the shared folder icon.
    if kind == ItemKind::Quicklink && (trimmed.ends_with('\\') || trimmed.ends_with('/')) {
        return Some(IconKey::Folder);
    }

    // UNC files never touch the network share — always key by extension.
    let is_unc = trimmed.starts_with("\\\\");
    let ext = Path::new(trimmed)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    if !is_unc
        && (trimmed
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("shell:"))
            || ext.as_deref().is_some_and(has_per_file_icon_extension))
    {
        return Some(IconKey::Path(normalize_path_key(trimmed)));
    }

    match ext {
        Some(ext) if !ext.is_empty() => Some(IconKey::FileExt(format!(".{ext}"))),
        _ => Some(IconKey::FileGeneric),
    }
}

fn has_per_file_icon_extension(ext_lower: &str) -> bool {
    matches!(
        ext_lower,
        "exe"
            | "lnk"
            | "ico"
            | "cur"
            | "ani"
            | "url"
            | "appref-ms"
            | "msi"
            | "scr"
            | "cpl"
            | "dll"
            | "ocx"
            | "pif"
            | "msc"
    )
}

fn normalize_path_key(path: &str) -> String {
    path.trim().replace('/', "\\").to_ascii_lowercase()
}

/// Raw premultiplied BGRA8 buffer extracted from Windows Shell (top-down rows).
#[derive(Clone, Debug)]
struct RawBgra {
    width: usize,
    height: usize,
    bgra: Vec<u8>,
}

#[cfg(windows)]
fn rgba_bitmap(width: u32, height: u32, rgba: Vec<u8>) -> IconBitmap {
    IconBitmap {
        id: NEXT_BITMAP_ID.fetch_add(1, Ordering::Relaxed),
        width,
        height,
        rgba: Arc::from(rgba),
    }
}

#[cfg(any(windows, test))]
fn fit_dimensions(width: u32, height: u32, max_width: u32, max_height: u32) -> Option<(u32, u32)> {
    if [width, height, max_width, max_height].contains(&0) {
        return None;
    }
    let mut size = (width, height);
    if size.0 > max_width {
        size = (
            max_width,
            (u64::from(height) * u64::from(max_width) / u64::from(width)).max(1) as u32,
        );
    }
    if size.1 > max_height {
        size = (
            (u64::from(width) * u64::from(max_height) / u64::from(height)).max(1) as u32,
            max_height,
        );
    }
    Some(size)
}

#[cfg(windows)]
pub(crate) use platform::{
    capture_window_thumbnail, decode_image_bytes, decode_image_bytes_full, decode_image_file,
    shell_type_name,
};

#[cfg(not(windows))]
pub(crate) fn shell_type_name(_extension: &str, _folder: bool) -> Option<String> {
    None
}

#[cfg(not(windows))]
pub(crate) fn decode_image_file(_path: &str) -> Option<IconBitmap> {
    None
}

#[cfg(not(windows))]
pub(crate) fn decode_image_bytes(_bytes: &[u8]) -> Option<IconBitmap> {
    None
}

#[cfg(not(windows))]
pub(crate) fn decode_image_bytes_full(_bytes: &[u8]) -> Option<IconBitmap> {
    None
}

#[cfg(not(windows))]
pub(crate) fn capture_window_thumbnail(
    _hwnd: isize,
    _width: u32,
    _height: u32,
) -> Option<IconBitmap> {
    None
}

fn extract_icon_bitmap(key: &IconKey, raw_path: &str, target_px: u32) -> Option<IconBitmap> {
    let source_px = target_px
        .saturating_mul(SOURCE_OVERSAMPLE)
        .clamp(MIN_SOURCE_PX, MAX_SOURCE_PX);
    let raw = platform::load_shell_icon_bgra(key, raw_path, source_px)?;
    let rgba = fit_and_normalize_to_straight_rgba(&raw, target_px as usize);
    Some(IconBitmap {
        id: NEXT_BITMAP_ID.fetch_add(1, Ordering::Relaxed),
        width: target_px,
        height: target_px,
        rgba: Arc::from(rgba),
    })
}

/// Ports Friday ADR-0023 (`IconCache.Fit` + `Resample`):
/// 1. Finds the tight ink bounding box (`alpha > INK_ALPHA`) to remove inconsistent transparent
///    padding between Win32 icons and Store/MSIX app logos.
/// 2. Applies bounded optical size boost for low-fill (circular/thin) shapes.
/// 3. Resamples in a single separable area-averaging pass in premultiplied space (zero edge halo).
/// 4. Un-premultiplies and swizzles BGRA -> straight-alpha sRGB RGBA8 for `rune::Pixels`.
fn fit_and_normalize_to_straight_rgba(src: &RawBgra, target_px: usize) -> Vec<u8> {
    let (w, h) = (src.width, src.height);
    if w == 0 || h == 0 || target_px == 0 || src.bgra.len() < w * h * 4 {
        return vec![0; target_px * target_px * 4];
    }

    let mut min_x = w;
    let mut min_y = h;
    let mut max_x: isize = -1;
    let mut max_y: isize = -1;
    let mut alpha_sum: u64 = 0;

    for y in 0..h {
        let row_off = y * w * 4;
        for x in 0..w {
            let a = src.bgra[row_off + x * 4 + 3];
            if a <= INK_ALPHA {
                continue;
            }
            alpha_sum += u64::from(a);
            min_x = min_x.min(x);
            max_x = max_x.max(x as isize);
            min_y = min_y.min(y);
            max_y = max_y.max(y as isize);
        }
    }

    let (origin_x, origin_y, side) = if max_x < 0 {
        (0.0, 0.0, w.max(h) as f64)
    } else {
        let ink_w = (max_x as usize - min_x + 1) as f64;
        let ink_h = (max_y as usize - min_y + 1) as f64;
        let fill = (alpha_sum as f64) / 255.0 / (ink_w * ink_h);
        let boost = (1.0 + 0.4 * (0.95 - fill)).clamp(1.0, MAX_OPTICAL_BOOST);
        let side = ink_w.max(ink_h) / (CONTENT_RATIO * boost);
        let ox = min_x as f64 + ink_w * 0.5 - side * 0.5;
        let oy = min_y as f64 + ink_h * 0.5 - side * 0.5;
        (ox, oy, side)
    };

    resample_bgra_premul_to_rgba_straight(
        src,
        (origin_x, origin_y),
        (side, side),
        (target_px, target_px),
    )
}

fn resample_bgra_premul_to_rgba_straight(
    src: &RawBgra,
    (origin_x, origin_y): (f64, f64),
    (side_x, side_y): (f64, f64),
    (target_w, target_h): (usize, usize),
) -> Vec<u8> {
    let (w, h) = (src.width, src.height);
    let xs = axis_weights(origin_x, side_x, target_w, w);
    let ys = axis_weights(origin_y, side_y, target_h, h);

    // Horizontal pass (premultiplied BGRA floats).
    let mut rows = vec![0.0f32; h * target_w * 4];
    for y in 0..h {
        let src_row = y * w * 4;
        let dst_row = y * target_w * 4;
        for (dx, taps) in xs.iter().enumerate() {
            let (mut b, mut g, mut r, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for &(sx, weight) in taps {
                let i = src_row + sx * 4;
                b += f32::from(src.bgra[i]) * weight;
                g += f32::from(src.bgra[i + 1]) * weight;
                r += f32::from(src.bgra[i + 2]) * weight;
                a += f32::from(src.bgra[i + 3]) * weight;
            }
            let o = dst_row + dx * 4;
            rows[o] = b;
            rows[o + 1] = g;
            rows[o + 2] = r;
            rows[o + 3] = a;
        }
    }

    // Vertical pass + un-premultiply + BGRA -> straight RGBA8.
    let mut result = vec![0u8; target_w * target_h * 4];
    for (dy, taps) in ys.iter().enumerate() {
        let out_row = dy * target_w * 4;
        for dx in 0..target_w {
            let (mut b, mut g, mut r, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for &(sy, weight) in taps {
                let i = (sy * target_w + dx) * 4;
                b += rows[i] * weight;
                g += rows[i + 1] * weight;
                r += rows[i + 2] * weight;
                a += rows[i + 3] * weight;
            }
            let o = out_row + dx * 4;
            let alpha = a.clamp(0.0, 255.0);
            if alpha <= 0.5 {
                // Fully transparent: zero RGB to avoid noise.
                result[o] = 0;
                result[o + 1] = 0;
                result[o + 2] = 0;
                result[o + 3] = 0;
            } else if alpha >= 254.5 {
                result[o] = r.clamp(0.0, 255.0).round() as u8;
                result[o + 1] = g.clamp(0.0, 255.0).round() as u8;
                result[o + 2] = b.clamp(0.0, 255.0).round() as u8;
                result[o + 3] = 255;
            } else {
                let inv = 255.0 / alpha;
                result[o] = (r * inv).clamp(0.0, 255.0).round() as u8;
                result[o + 1] = (g * inv).clamp(0.0, 255.0).round() as u8;
                result[o + 2] = (b * inv).clamp(0.0, 255.0).round() as u8;
                result[o + 3] = alpha.round().clamp(1.0, 255.0) as u8;
            }
        }
    }
    result
}

fn axis_weights(origin: f64, side: f64, count: usize, length: usize) -> Vec<Vec<(usize, f32)>> {
    let k = side / (count as f64);
    let mut weights = Vec::with_capacity(count);
    for d in 0..count {
        let start = origin + (d as f64) * k;
        let end = start + k;
        let s_begin = start.floor() as isize;
        let s_end = end.ceil() as isize;
        let mut taps = Vec::new();
        for s in s_begin..s_end {
            if s < 0 || s >= length as isize {
                continue;
            }
            let sf = s as f64;
            let overlap = end.min(sf + 1.0) - start.max(sf);
            if overlap > 0.0 {
                taps.push((s as usize, (overlap / k) as f32));
            }
        }
        weights.push(taps);
    }
    weights
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{IconKey, RawBgra, fit_dimensions, rgba_bitmap};
    use friday_core::models::IconBitmap;
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type HResult = i32;
    type HIcon = isize;
    type HBitmap = isize;
    type HDc = isize;
    type Bool = i32;

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;

    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;

    const SHGFI_TYPENAME: u32 = 0x0000_0400;
    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_LARGEICON: u32 = 0x0000_0000;
    const SHGFI_USEFILEATTRIBUTES: u32 = 0x0000_0010;
    const SHGFI_SYSICONINDEX: u32 = 0x0000_4000;

    const SHIL_EXTRALARGE: i32 = 0x2;
    const SHIL_JUMBO: i32 = 0x4;
    const ILD_TRANSPARENT: u32 = 0x1;

    const SIIGBF_BIGGERSIZEOK: i32 = 0x1;
    const SIIGBF_ICONONLY: i32 = 0x4;
    const SIIGBF_THUMBNAILONLY: i32 = 0x8;

    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    impl Guid {
        const fn from_parts(data1: u32, data2: u16, data3: u16, tail: u64) -> Self {
            Self {
                data1,
                data2,
                data3,
                data4: tail.to_be_bytes(),
            }
        }
    }

    const CLSID_WIC_FACTORY: Guid =
        Guid::from_parts(0xcacaf262, 0x9370, 0x4615, 0xa13b9f5539da4c0a);
    const IID_WIC_FACTORY: Guid = Guid::from_parts(0xec5ec8a9, 0xc395, 0x4314, 0x9c7754d7a935ff70);
    const WIC_RGBA: Guid = Guid::from_parts(0xf5c7ad2d, 0x6a8d, 0x43dd, 0xa7a8a29935261ae9);
    const WIC_PBGRA: Guid = Guid::from_parts(0x6fddc324, 0x4e03, 0x4bfe, 0xb1853d77768dc910);

    const IID_ISHELL_ITEM_IMAGE_FACTORY: Guid = Guid {
        data1: 0xbcc1_8b79,
        data2: 0xba16,
        data3: 0x442f,
        data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b],
    };

    const IID_IIMAGE_LIST: Guid = Guid {
        data1: 0x46eb_5926,
        data2: 0x582e,
        data3: 0x4017,
        data4: [0x9f, 0xdf, 0xe8, 0x99, 0x8d, 0xaa, 0x09, 0x50],
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        cx: i32,
        cy: i32,
    }

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: HIcon,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    impl Default for ShFileInfoW {
        fn default() -> Self {
            Self {
                h_icon: 0,
                i_icon: 0,
                dw_attributes: 0,
                sz_display_name: [0; 260],
                sz_type_name: [0; 80],
            }
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct IconInfo {
        f_icon: Bool,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: HBitmap,
        hbm_color: HBitmap,
    }

    #[repr(C)]
    struct Bitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut c_void,
    }

    impl Default for Bitmap {
        fn default() -> Self {
            Self {
                bm_type: 0,
                bm_width: 0,
                bm_height: 0,
                bm_width_bytes: 0,
                bm_planes: 0,
                bm_bits_pixel: 0,
                bm_bits: ptr::null_mut(),
            }
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> HResult;
        fn CoUninitialize();
        fn CoCreateInstance(
            class: *const Guid,
            outer: *mut c_void,
            context: u32,
            iid: *const Guid,
            out: *mut *mut c_void,
        ) -> HResult;
    }

    #[link(name = "windowscodecs")]
    unsafe extern "system" {
        fn WICConvertBitmapSource(
            format: *const Guid,
            source: *mut c_void,
            out: *mut *mut c_void,
        ) -> HResult;
    }

    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn SHCreateMemStream(bytes: *const u8, count: u32) -> *mut c_void;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetFileInfoW(
            psz_path: *const u16,
            dw_file_attributes: u32,
            psfi: *mut ShFileInfoW,
            cb_file_info: u32,
            u_flags: u32,
        ) -> usize;
        fn SHGetImageList(
            i_image_list: i32,
            riid: *const Guid,
            ppv_obj: *mut *mut c_void,
        ) -> HResult;
        fn SHCreateItemFromParsingName(
            psz_path: *const u16,
            pbc: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HResult;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetIconInfo(h_icon: HIcon, piconinfo: *mut IconInfo) -> Bool;
        fn DestroyIcon(h_icon: HIcon) -> Bool;
        fn IsIconic(hwnd: isize) -> Bool;
        fn IsHungAppWindow(hwnd: isize) -> Bool;
        fn PrintWindow(hwnd: isize, dc: HDc, flags: u32) -> Bool;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: HDc) -> HDc;
        fn DeleteDC(hdc: HDc) -> Bool;
        fn GetObjectW(h: isize, c: i32, pv: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: HDc,
            hbm: HBitmap,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut c_void,
            lpbmi: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
        fn DeleteObject(ho: isize) -> Bool;
        fn CreateDIBSection(
            dc: HDc,
            info: *const BitmapInfoHeader,
            usage: u32,
            bits: *mut *mut u8,
            mapping: isize,
            offset: u32,
        ) -> HBitmap;
        fn SelectObject(dc: HDc, object: isize) -> isize;
        fn SetStretchBltMode(dc: HDc, mode: i32) -> i32;
        fn SetBrushOrgEx(dc: HDc, x: i32, y: i32, previous: *mut c_void) -> Bool;
        fn StretchBlt(
            dst: HDc,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            src: HDc,
            sx: i32,
            sy: i32,
            sw: i32,
            sh: i32,
            op: u32,
        ) -> Bool;
        fn GdiFlush() -> Bool;
    }

    /// RAII COM STA initializer for the dedicated icon worker thread.
    pub(super) struct ComStaGuard {
        initialized: bool,
    }

    impl ComStaGuard {
        pub(super) fn init() -> Self {
            // SAFETY: Initializes COM STA on the dedicated worker thread; paired with `CoUninitialize` on drop.
            let hr = unsafe {
                CoInitializeEx(
                    ptr::null_mut(),
                    COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                )
            };
            Self {
                initialized: hr >= 0,
            }
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: Matches the successful `CoInitializeEx` call on the same thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComObject(*mut c_void);

    impl ComObject {
        fn obtain(create: impl FnOnce(*mut *mut c_void) -> HResult) -> Option<Self> {
            let mut raw = ptr::null_mut();
            let status = create(&mut raw);
            let object = Self(raw);
            (status >= 0 && !raw.is_null()).then_some(object)
        }

        // SAFETY: Callers choose a slot belonging to the object's actual COM interface.
        unsafe fn slot(&self, index: usize) -> usize {
            // SAFETY: A non-null owned interface points to its vtable.
            unsafe { *(*(self.0 as *const *const usize)).add(index) }
        }
    }

    impl Drop for ComObject {
        fn drop(&mut self) {
            if self.0.is_null() {
                return;
            }
            // SAFETY: Valid COM interface pointer; vtable slot 2 is `IUnknown::Release`.
            unsafe {
                let vtable = *(self.0 as *const *const usize);
                let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                    std::mem::transmute(*vtable.add(2));
                release(self.0);
            }
        }
    }

    struct IconGuard(HIcon);
    impl Drop for IconGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: Owned HICON handle.
                unsafe {
                    let _ = DestroyIcon(self.0);
                }
            }
        }
    }

    struct BitmapGuard(HBitmap);
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: Owned GDI HBITMAP handle.
                unsafe {
                    let _ = DeleteObject(self.0);
                }
            }
        }
    }

    struct MemoryDcGuard(HDc);
    impl Drop for MemoryDcGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: Owns a DC obtained from `CreateCompatibleDC`.
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub(super) fn load_shell_icon_bgra(
        key: &IconKey,
        raw_path: &str,
        source_px: u32,
    ) -> Option<RawBgra> {
        match key {
            IconKey::Folder => {
                system_image_list_bgra("folder", FILE_ATTRIBUTE_DIRECTORY, true, source_px)
            }
            IconKey::FileGeneric => {
                system_image_list_bgra("file", FILE_ATTRIBUTE_NORMAL, true, source_px)
            }
            IconKey::FileExt(ext) => {
                let dummy = format!("file{ext}");
                system_image_list_bgra(&dummy, FILE_ATTRIBUTE_NORMAL, true, source_px)
            }
            IconKey::Path(_) => {
                if let Some(bgra) =
                    shell_item_image_factory_bgra(raw_path, source_px, SIIGBF_ICONONLY)
                {
                    return Some(bgra);
                }
                if raw_path
                    .get(..6)
                    .is_some_and(|p| p.eq_ignore_ascii_case("shell:"))
                {
                    return None;
                }
                system_image_list_bgra(raw_path, 0, false, source_px)
            }
        }
    }

    /// Queries `IShellItemImageFactory::GetImage` with `SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK`.
    /// Works for `.exe`, `.lnk`, `.ico`, `.appref-ms`, and `shell:AppsFolder\<AUMID>` Store apps.
    fn shell_item_image_factory_bgra(path: &str, source_px: u32, flags: i32) -> Option<RawBgra> {
        let wide = to_wide(path);
        let mut raw_ptr: *mut c_void = ptr::null_mut();
        // SAFETY: Valid NUL-terminated UTF-16 path and output pointer.
        let hr = unsafe {
            SHCreateItemFromParsingName(
                wide.as_ptr(),
                ptr::null_mut(),
                &IID_ISHELL_ITEM_IMAGE_FACTORY,
                &mut raw_ptr,
            )
        };
        if hr < 0 || raw_ptr.is_null() {
            return None;
        }
        let factory = ComObject(raw_ptr);

        let mut hbm: HBitmap = 0;
        let size = Size {
            cx: source_px as i32,
            cy: source_px as i32,
        };
        // SAFETY: `factory.0` implements `IShellItemImageFactory`; vtable slot 3 is `GetImage`.
        let hr = unsafe {
            let vtable = *(factory.0 as *const *const usize);
            let get_image: unsafe extern "system" fn(
                *mut c_void,
                Size,
                i32,
                *mut HBitmap,
            ) -> HResult = std::mem::transmute(*vtable.add(3));
            get_image(factory.0, size, flags | SIIGBF_BIGGERSIZEOK, &mut hbm)
        };
        if hr < 0 || hbm == 0 {
            return None;
        }
        let _hbm_guard = BitmapGuard(hbm);
        hbitmap_to_premul_bgra(hbm)
    }

    pub(crate) fn shell_type_name(extension: &str, folder: bool) -> Option<String> {
        use std::collections::HashMap;
        use std::sync::{LazyLock, Mutex};

        type TypeNames = HashMap<(String, bool), Option<String>>;
        static CACHE: LazyLock<Mutex<TypeNames>> = LazyLock::new(|| Mutex::new(HashMap::new()));

        let key = (extension.to_owned(), folder);
        let mut cache = CACHE.lock().ok()?;
        if let Some(name) = cache.get(&key) {
            return name.clone();
        }

        let path: Vec<u16> = if folder || extension.is_empty() {
            "item".encode_utf16().chain(Some(0)).collect()
        } else {
            format!("item.{extension}")
                .encode_utf16()
                .chain(Some(0))
                .collect()
        };
        let _com = ComStaGuard::init();
        let mut info = ShFileInfoW::default();
        // SAFETY: The synthetic path is NUL-terminated and info is writable for the given size.
        // These flags return text only and do not open the named file or allocate an icon.
        let ok = unsafe {
            SHGetFileInfoW(
                path.as_ptr(),
                if folder {
                    FILE_ATTRIBUTE_DIRECTORY
                } else {
                    FILE_ATTRIBUTE_NORMAL
                },
                &mut info,
                std::mem::size_of::<ShFileInfoW>() as u32,
                SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
            )
        };
        let end = info
            .sz_type_name
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(info.sz_type_name.len());
        let name =
            (ok != 0 && end != 0).then(|| String::from_utf16_lossy(&info.sz_type_name[..end]));
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, name.clone());
        name
    }

    pub(crate) fn decode_image_file(path: &str) -> Option<IconBitmap> {
        let _com = ComStaGuard::init();
        let wide = to_wide(path);
        if let Some(bitmap) = wic_decode(Some(&wide), None, PREVIEW_MAX) {
            return Some(bitmap);
        }
        let raw = shell_item_image_factory_bgra(path, 512, SIIGBF_THUMBNAILONLY)?;
        let (width, height) = fit_dimensions(raw.width as u32, raw.height as u32, 512, 512)?;
        Some(rgba_bitmap(
            width,
            height,
            super::resample_bgra_premul_to_rgba_straight(
                &raw,
                (0.0, 0.0),
                (raw.width as f64, raw.height as f64),
                (width as usize, height as usize),
            ),
        ))
    }

    /// Longest side of decoded previews.
    const PREVIEW_MAX: u32 = 512;

    pub(crate) fn decode_image_bytes(bytes: &[u8]) -> Option<IconBitmap> {
        decode_stream(bytes, PREVIEW_MAX)
    }

    /// Decodes at full size (clipboard images written back to the clipboard).
    pub(crate) fn decode_image_bytes_full(bytes: &[u8]) -> Option<IconBitmap> {
        decode_stream(bytes, u32::MAX)
    }

    fn decode_stream(bytes: &[u8], max: u32) -> Option<IconBitmap> {
        if bytes.len() > 32 * 1024 * 1024
            || !(bytes.starts_with(b"BM") || bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        {
            return None;
        }
        let _com = ComStaGuard::init();
        // SAFETY: The byte slice is valid and SHCreateMemStream copies its input.
        let stream = ComObject(unsafe { SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32) });
        if stream.0.is_null() {
            return None;
        }
        wic_decode(None, Some(&stream), max)
    }

    fn wic_decode(
        filename: Option<&[u16]>,
        stream: Option<&ComObject>,
        max: u32,
    ) -> Option<IconBitmap> {
        // SAFETY: Requests the named in-process WIC factory, writing to a valid pointer.
        let factory = ComObject::obtain(|out| unsafe {
            CoCreateInstance(
                &CLSID_WIC_FACTORY,
                ptr::null_mut(),
                1,
                &IID_WIC_FACTORY,
                out,
            )
        })?;
        let decoder = if let Some(filename) = filename {
            // SAFETY: IWICImagingFactory slot 3 is CreateDecoderFromFilename. The filename is NUL-terminated.
            let open: unsafe extern "system" fn(
                *mut c_void,
                *const u16,
                *const Guid,
                u32,
                i32,
                *mut *mut c_void,
            ) -> HResult = unsafe { std::mem::transmute(factory.slot(3)) };
            // SAFETY: The factory, filename and output pointer stay live; vendor selection is optional.
            ComObject::obtain(|out| unsafe {
                open(
                    factory.0,
                    filename.as_ptr(),
                    ptr::null(),
                    0x8000_0000,
                    0,
                    out,
                )
            })?
        } else {
            let stream = stream?;
            // SAFETY: IWICImagingFactory slot 4 is CreateDecoderFromStream.
            let open: unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *const Guid,
                i32,
                *mut *mut c_void,
            ) -> HResult = unsafe { std::mem::transmute(factory.slot(4)) };
            // SAFETY: stream contains a live IStream; output pointer is writable.
            ComObject::obtain(|out| unsafe { open(factory.0, stream.0, ptr::null(), 0, out) })?
        };
        // SAFETY: IWICBitmapDecoder slot 13 is GetFrame.
        let get_frame: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HResult =
            unsafe { std::mem::transmute(decoder.slot(13)) };
        // SAFETY: The decoder is live; frame index is checked by WIC.
        let frame = ComObject::obtain(|out| unsafe { get_frame(decoder.0, 0, out) })?;
        // SAFETY: The frame derives from IWICBitmapSource and slot 3 is GetSize.
        let get_size: unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32) -> HResult =
            unsafe { std::mem::transmute(frame.slot(3)) };
        let (mut width, mut height) = (0, 0);
        // SAFETY: Both size pointers are writable and frame is live.
        if unsafe { get_size(frame.0, &mut width, &mut height) } < 0 {
            return None;
        }
        let (out_width, out_height) = fit_dimensions(width, height, max, max)?;
        if u64::from(width) * u64::from(height) > 100_000_000 {
            return None;
        }
        let scaled = if (width, height) == (out_width, out_height) {
            None
        } else {
            // SAFETY: IWICImagingFactory slot 11 is CreateBitmapScaler.
            let create_scaler: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult =
                unsafe { std::mem::transmute(factory.slot(11)) };
            // SAFETY: The factory is live and out is a writable COM pointer.
            let scaler = ComObject::obtain(|out| unsafe { create_scaler(factory.0, out) })?;
            // SAFETY: A live bitmap source is converted to premultiplied BGRA for accurate scaling.
            let premul = ComObject::obtain(|out| unsafe {
                WICConvertBitmapSource(&WIC_PBGRA, frame.0, out)
            })?;
            // SAFETY: IWICBitmapScaler slot 8 is Initialize.
            let init: unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                u32,
                u32,
                i32,
            ) -> HResult = unsafe { std::mem::transmute(scaler.slot(8)) };
            // SAFETY: The scaler and source are live, and 3 selects the area-averaging Fant filter.
            if unsafe { init(scaler.0, premul.0, out_width, out_height, 3) } < 0 {
                return None;
            }
            Some((scaler, premul))
        };
        let source = scaled.as_ref().map_or(frame.0, |(scaler, _)| scaler.0);
        // SAFETY: The live source implements IWICBitmapSource and WIC_RGBA requests straight alpha.
        let converted =
            ComObject::obtain(|out| unsafe { WICConvertBitmapSource(&WIC_RGBA, source, out) })?;
        // SAFETY: IWICBitmapSource slot 7 is CopyPixels.
        let copy: unsafe extern "system" fn(
            *mut c_void,
            *const c_void,
            u32,
            u32,
            *mut u8,
        ) -> HResult = unsafe { std::mem::transmute(converted.slot(7)) };
        let mut rgba = vec![0; (out_width * out_height * 4) as usize];
        // SAFETY: Null rect requests the full image. Stride and byte count match the allocation.
        if unsafe {
            copy(
                converted.0,
                ptr::null(),
                out_width * 4,
                rgba.len() as u32,
                rgba.as_mut_ptr(),
            )
        } < 0
        {
            return None;
        }
        Some(rgba_bitmap(out_width, out_height, rgba))
    }

    struct Dib {
        dc: MemoryDcGuard,
        _bitmap: BitmapGuard,
        previous: isize,
        pixels: *mut u8,
    }

    impl Dib {
        fn new(width: i32, height: i32) -> Option<Self> {
            // SAFETY: Creates a memory DC with no borrowed handle.
            let dc = MemoryDcGuard(unsafe { CreateCompatibleDC(0) });
            if dc.0 == 0 {
                return None;
            }
            let header = BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: width,
                bi_height: -height,
                bi_planes: 1,
                bi_bit_count: 32,
                ..BitmapInfoHeader::default()
            };
            let mut pixels = ptr::null_mut();
            // SAFETY: A true-color BI_RGB bitmap needs just the initialized header. Pixels is writable.
            let bitmap = BitmapGuard(unsafe {
                CreateDIBSection(dc.0, &header, DIB_RGB_COLORS, &mut pixels, 0, 0)
            });
            if bitmap.0 == 0 || pixels.is_null() {
                return None;
            }
            // SAFETY: Both handles are valid and the previous object stays owned by the DC.
            let previous = unsafe { SelectObject(dc.0, bitmap.0) };
            (previous != 0 && previous != -1).then_some(Self {
                dc,
                _bitmap: bitmap,
                previous,
                pixels,
            })
        }
    }

    impl Drop for Dib {
        fn drop(&mut self) {
            if self.previous != 0 && self.previous != -1 {
                // SAFETY: Detaches the selected bitmap before the owned GDI handles are released.
                unsafe {
                    SelectObject(self.dc.0, self.previous);
                }
            }
        }
    }

    pub(crate) fn capture_window_thumbnail(
        hwnd: isize,
        max_width: u32,
        max_height: u32,
    ) -> Option<IconBitmap> {
        // SAFETY: These queries validate the HWND and avoid known non-rendering windows.
        if unsafe { IsHungAppWindow(hwnd) != 0 || IsIconic(hwnd) != 0 } {
            return None;
        }
        let (outer, visible) = crate::win32::window_frames(hwnd)?;
        let width = outer.width();
        let height = outer.height();
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 34_000_000 {
            return None;
        }
        let left = visible.left.clamp(outer.left, outer.right) - outer.left;
        let top = visible.top.clamp(outer.top, outer.bottom) - outer.top;
        let crop_width = visible.right.clamp(outer.left, outer.right) - outer.left - left;
        let crop_height = visible.bottom.clamp(outer.top, outer.bottom) - outer.top - top;
        let crop_width = u32::try_from(crop_width).ok()?;
        let crop_height = u32::try_from(crop_height).ok()?;
        let (w, h) = fit_dimensions(crop_width, crop_height, max_width, max_height)?;
        let source = Dib::new(width, height)?;
        let target = Dib::new(w as i32, h as i32)?;
        // SAFETY: Both GDI DCs remain live, the HWND is checked by Windows, and the crop lies within the source DIB.
        let render = |flags| unsafe {
            PrintWindow(hwnd, source.dc.0, flags) != 0
                && SetStretchBltMode(target.dc.0, 4) != 0
                && SetBrushOrgEx(target.dc.0, 0, 0, ptr::null_mut()) != 0
                && StretchBlt(
                    target.dc.0,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    source.dc.0,
                    left,
                    top,
                    crop_width as i32,
                    crop_height as i32,
                    0x00CC_0020,
                ) != 0
                && GdiFlush() != 0
        };
        let pixels = || {
            // SAFETY: render flushes GDI before exposing the exact destination DIB allocation.
            unsafe { std::slice::from_raw_parts(target.pixels, (w * h * 4) as usize) }
        };
        const PW_RENDERFULLCONTENT: u32 = 2;
        let rendered = render(PW_RENDERFULLCONTENT);
        let has_color = rendered && pixels().as_chunks::<4>().0.iter().any(|p| p[..3] != [0; 3]);
        // DWM can report success with a black surface for legacy controls. Give WM_PRINT a chance.
        if !has_color && !render(0) && !rendered {
            return None;
        }
        let bgra = pixels();
        let mut rgba = Vec::with_capacity(bgra.len());
        for pixel in bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
        Some(rgba_bitmap(w, h, rgba))
    }

    /// Reads an icon from the Windows system image list (`SHIL_EXTRALARGE` 48px or `SHIL_JUMBO`
    /// 256px), falling back to `SHGetFileInfoW(SHGFI_ICON | SHGFI_LARGEICON)` if needed.
    fn system_image_list_bgra(
        path: &str,
        attributes: u32,
        use_attributes: bool,
        source_px: u32,
    ) -> Option<RawBgra> {
        let wide = to_wide(path);
        let mut info = ShFileInfoW::default();
        let flags = SHGFI_SYSICONINDEX
            | if use_attributes {
                SHGFI_USEFILEATTRIBUTES
            } else {
                0
            };
        // SAFETY: Valid NUL-terminated path and properly sized `ShFileInfoW`.
        let ok = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                attributes,
                &mut info,
                std::mem::size_of::<ShFileInfoW>() as u32,
                flags,
            )
        };
        if ok != 0 {
            let list_id = if source_px <= 48 {
                SHIL_EXTRALARGE
            } else {
                SHIL_JUMBO
            };
            let mut raw_list: *mut c_void = ptr::null_mut();
            // SAFETY: Valid IID and output pointer.
            let hr = unsafe { SHGetImageList(list_id, &IID_IIMAGE_LIST, &mut raw_list) };
            if hr >= 0 && !raw_list.is_null() {
                let image_list = ComObject(raw_list);
                let mut hicon: HIcon = 0;
                // SAFETY: `image_list.0` implements `IImageList`; vtable slot 10 is `GetIcon`.
                // (`IUnknown` = 0..2, `Add`=3, `ReplaceIcon`=4, `SetOverlayImage`=5, `Replace`=6,
                // `AddMasked`=7, `Draw`=8, `Remove`=9, `GetIcon`=10.)
                let hr = unsafe {
                    let vtable = *(image_list.0 as *const *const usize);
                    let get_icon: unsafe extern "system" fn(
                        *mut c_void,
                        i32,
                        u32,
                        *mut HIcon,
                    ) -> HResult = std::mem::transmute(*vtable.add(10));
                    get_icon(image_list.0, info.i_icon, ILD_TRANSPARENT, &mut hicon)
                };
                if hr >= 0 && hicon != 0 {
                    let _guard = IconGuard(hicon);
                    if let Some(bgra) = hicon_to_premul_bgra(hicon) {
                        return Some(bgra);
                    }
                }
            }
        }

        // Fallback: classic 32px HICON directly from `SHGetFileInfoW`.
        let mut fallback = ShFileInfoW::default();
        let fallback_flags = SHGFI_ICON
            | SHGFI_LARGEICON
            | if use_attributes {
                SHGFI_USEFILEATTRIBUTES
            } else {
                0
            };
        // SAFETY: Valid path and output struct.
        let ok = unsafe {
            SHGetFileInfoW(
                wide.as_ptr(),
                attributes,
                &mut fallback,
                std::mem::size_of::<ShFileInfoW>() as u32,
                fallback_flags,
            )
        };
        if ok == 0 || fallback.h_icon == 0 {
            return None;
        }
        let _guard = IconGuard(fallback.h_icon);
        hicon_to_premul_bgra(fallback.h_icon)
    }

    fn hbitmap_to_premul_bgra(hbm: HBitmap) -> Option<RawBgra> {
        let mut bm = Bitmap::default();
        // SAFETY: Queries dimensions of a valid HBITMAP.
        let got = unsafe {
            GetObjectW(
                hbm,
                std::mem::size_of::<Bitmap>() as i32,
                (&mut bm as *mut Bitmap).cast(),
            )
        };
        if got == 0 {
            return None;
        }
        let w = bm.bm_width;
        let h = bm.bm_height.abs();
        if w <= 0 || h <= 0 || w > 2048 || h > 2048 {
            return None;
        }
        // SAFETY: A null input creates a memory DC, released by `MemoryDcGuard`.
        let hdc = unsafe { CreateCompatibleDC(0) };
        if hdc == 0 {
            return None;
        }
        let _dc_guard = MemoryDcGuard(hdc);
        let mut bgra = read_dib_32(hdc, hbm, w, h)?;
        let has_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_alpha {
            for px in bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        } else {
            premultiply_bgra_in_place(&mut bgra);
        }
        Some(RawBgra {
            width: w as usize,
            height: h as usize,
            bgra,
        })
    }

    fn hicon_to_premul_bgra(hicon: HIcon) -> Option<RawBgra> {
        let mut ii = IconInfo::default();
        // SAFETY: Queries bitmaps owned by `GetIconInfo`; deleted by guards below.
        if unsafe { GetIconInfo(hicon, &mut ii) } == 0 {
            return None;
        }
        let _color_guard = BitmapGuard(ii.hbm_color);
        let _mask_guard = BitmapGuard(ii.hbm_mask);
        if ii.hbm_color == 0 {
            return None;
        }

        let mut bm = Bitmap::default();
        // SAFETY: Valid HBITMAP from `GetIconInfo`.
        if unsafe {
            GetObjectW(
                ii.hbm_color,
                std::mem::size_of::<Bitmap>() as i32,
                (&mut bm as *mut Bitmap).cast(),
            )
        } == 0
        {
            return None;
        }
        let w = bm.bm_width;
        let h = bm.bm_height.abs();
        if w <= 0 || h <= 0 || w > 512 || h > 512 {
            return None;
        }

        // SAFETY: A null input creates a memory DC, released by `MemoryDcGuard`.
        let hdc = unsafe { CreateCompatibleDC(0) };
        if hdc == 0 {
            return None;
        }
        let _dc_guard = MemoryDcGuard(hdc);
        let mut color = read_dib_32(hdc, ii.hbm_color, w, h)?;
        let has_alpha = color.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        if !has_alpha && ii.hbm_mask != 0 {
            if let Some(mask) = read_dib_32(hdc, ii.hbm_mask, w, h) {
                for (c, m) in color
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(mask.as_chunks::<4>().0)
                {
                    // White mask pixel (non-zero) means transparent.
                    c[3] = if m[0] == 0 { 255 } else { 0 };
                }
            }
        } else if !has_alpha {
            for px in color.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        premultiply_bgra_in_place(&mut color);
        Some(RawBgra {
            width: w as usize,
            height: h as usize,
            bgra: color,
        })
    }

    fn read_dib_32(hdc: HDc, hbm: HBitmap, w: i32, h: i32) -> Option<Vec<u8>> {
        let mut header = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: w,
            bi_height: -h, // top-down
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            ..Default::default()
        };
        let mut bits = vec![0u8; (w as usize) * (h as usize) * 4];
        // SAFETY: `bits` is sized to `w * h * 4` bytes matching 32bpp `header`.
        let lines = unsafe {
            GetDIBits(
                hdc,
                hbm,
                0,
                h as u32,
                bits.as_mut_ptr().cast(),
                &mut header,
                DIB_RGB_COLORS,
            )
        };
        (lines != 0).then_some(bits)
    }

    fn premultiply_bgra_in_place(bgra: &mut [u8]) {
        for px in bgra.as_chunks_mut::<4>().0 {
            let a = u16::from(px[3]);
            if a == 255 {
                continue;
            }
            if a == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                continue;
            }
            px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
            px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
            px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::{IconKey, RawBgra};

    pub(super) struct ComStaGuard;
    impl ComStaGuard {
        pub(super) fn init() -> Self {
            Self
        }
    }

    pub(super) fn load_shell_icon_bgra(
        _key: &IconKey,
        _raw_path: &str,
        _source_px: u32,
    ) -> Option<RawBgra> {
        None
    }
}

#[cfg(all(test, windows))]
pub(crate) fn test_bmp(width: u32, height: u32) -> Vec<u8> {
    let stride = (width * 3).div_ceil(4) * 4;
    let mut bmp = vec![0; (54 + stride * height) as usize];
    let len = bmp.len() as u32;
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&len.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&width.to_le_bytes());
    bmp[22..26].copy_from_slice(&height.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    for row in bmp[54..].chunks_exact_mut(stride as usize) {
        for pixel in row[..(width * 3) as usize].as_chunks_mut::<3>().0 {
            pixel.copy_from_slice(&[15, 110, 219]);
        }
    }
    bmp
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn non_square_images_fit_both_bounds_without_upscaling() {
        assert_eq!(fit_dimensions(1920, 1080, 320, 200), Some((320, 180)));
        assert_eq!(fit_dimensions(1080, 1920, 320, 200), Some((112, 200)));
        assert_eq!(fit_dimensions(3, 2, 320, 200), Some((3, 2)));
        assert_eq!(fit_dimensions(1, 4096, 320, 200), Some((1, 200)));
        assert_eq!(fit_dimensions(1, 1, 0, 200), None);
    }

    #[test]
    fn idle_icon_trim_keeps_the_latest_thirty_two_entries() {
        let icons = IconService::new(None);
        let key = |index| CacheKey {
            key: IconKey::FileExt(format!(".{index}")),
            target_px: 32,
        };
        {
            let mut state = icons.shared.0.lock().unwrap();
            for i in 0..80 {
                state.insert(key(i), None);
            }
        }
        assert!(icons.resolve(ItemKind::File, "0.0", 32).is_none());
        icons.trim_idle();
        let state = icons.shared.0.lock().unwrap();
        assert_eq!(state.cache.len(), 32);
        assert!(!state.cache.contains_key(&key(1)));
        assert!(state.cache.contains_key(&key(0)));
        assert!(state.cache.contains_key(&key(79)));
    }

    #[cfg(windows)]
    #[test]
    fn wic_decodes_png_with_straight_alpha() {
        let png = [
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xb8, 0x9d, 0xc7, 0xdf, 0x00, 0x00, 0x05, 0x59, 0x01, 0xd9, 0x3b, 0x57,
            0x33, 0xad, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let bitmap = decode_image_bytes(&png).unwrap();
        assert_eq!((bitmap.width, bitmap.height), (1, 1));
        assert_eq!(bitmap.rgba.as_ref(), [219, 110, 15, 128]);
    }

    #[cfg(windows)]
    #[test]
    fn wic_decodes_and_scales_real_file_and_bitmap_stream_pixels() {
        let bmp = test_bmp(1024, 512);
        let bitmap = decode_image_bytes(&bmp).unwrap();
        assert_eq!((bitmap.width, bitmap.height), (512, 256));
        assert_eq!(&bitmap.rgba[..4], &[219, 110, 15, 255]);
        let root = crate::tests::temp_root("preview-image");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("image.bmp");
        std::fs::write(&file, bmp).unwrap();
        let paths = crate::paths::FridayPaths::from_root(&root);
        let preview = crate::preview::build_file_preview(&paths, file.to_str().unwrap(), None);
        let friday_core::models::PreviewContent::Image {
            width,
            height,
            bitmap,
            ..
        } = preview.content
        else {
            panic!("expected a decoded image");
        };
        assert_eq!((width, height), (512, 256));
        assert_eq!(&bitmap.rgba[..4], &[219, 110, 15, 255]);
        assert!(decode_image_bytes(b"BMjunk").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn key_routing_deduplicates_folders_and_regular_files() {
        assert_eq!(
            icon_key_for(ItemKind::Folder, r"C:\Users\hru00\Desktop"),
            Some(IconKey::Folder)
        );
        assert_eq!(
            icon_key_for(ItemKind::File, r"C:\Users\hru00\Desktop\main.RS"),
            Some(IconKey::FileExt(".rs".to_owned()))
        );
        assert_eq!(
            icon_key_for(ItemKind::File, r"\\fileserver\share\report.PDF"),
            Some(IconKey::FileExt(".pdf".to_owned()))
        );
        assert_eq!(
            icon_key_for(ItemKind::File, r"\\fileserver\share\app.exe"),
            Some(IconKey::FileExt(".exe".to_owned()))
        );
        assert_eq!(
            icon_key_for(ItemKind::File, r"C:\Windows\notepad.exe"),
            Some(IconKey::Path(r"c:\windows\notepad.exe".to_owned()))
        );
        assert_eq!(
            icon_key_for(ItemKind::Application, r"C:\ProgramData\Start\Code.lnk"),
            Some(IconKey::Path(r"c:\programdata\start\code.lnk".to_owned()))
        );
        assert_eq!(
            icon_key_for(ItemKind::Quicklink, "https://example.com"),
            None
        );
        assert_eq!(
            icon_key_for(ItemKind::BuiltinFeature, "friday://files"),
            None
        );
        assert_eq!(icon_key_for(ItemKind::Command, "wt"), None);
    }

    #[test]
    fn fit_trims_transparent_margins_and_outputs_straight_rgba() {
        // 64x64 source with a centered 16x16 opaque blue-red square (BGRA: B=40, G=120, R=220, A=255).
        let w = 64usize;
        let h = 64usize;
        let mut bgra = vec![0u8; w * h * 4];
        for y in 24..40 {
            for x in 24..40 {
                let i = (y * w + x) * 4;
                bgra[i] = 40;
                bgra[i + 1] = 120;
                bgra[i + 2] = 220;
                bgra[i + 3] = 255;
            }
        }
        let raw = RawBgra {
            width: w,
            height: h,
            bgra,
        };
        let out = fit_and_normalize_to_straight_rgba(&raw, 32);
        assert_eq!(out.len(), 32 * 32 * 4);
        // Center pixel should be opaque RGBA (R=220, G=120, B=40, A=255).
        let center = (16 * 32 + 16) * 4;
        assert_eq!(out[center], 220);
        assert_eq!(out[center + 1], 120);
        assert_eq!(out[center + 2], 40);
        assert_eq!(out[center + 3], 255);
        // Corner pixel stays transparent.
        assert_eq!(out[3], 0);
        // Because margins were trimmed to ContentRatio (28/32), row 4 col 16 should be opaque!
        let inner = (4 * 32 + 16) * 4;
        assert!(
            out[inner + 3] > 200,
            "trimmed icon should fill ~28/32 of 32px box"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn extracts_real_windows_icons_asynchronously_with_cache_dedup() {
        let woken = Arc::new(AtomicBool::new(false));
        let woken_cb = Arc::clone(&woken);
        let svc = IconService::new(Some(Arc::new(move || {
            woken_cb.store(true, Ordering::Release);
        })));

        // First requests return None immediately (non-blocking) and enqueue background extraction.
        assert!(svc.resolve(ItemKind::Folder, r"C:\Windows", 32).is_none());
        assert!(svc.resolve(ItemKind::File, r"C:\foo\bar.txt", 32).is_none());
        assert!(
            svc.resolve(ItemKind::Application, r"C:\Windows\notepad.exe", 32)
                .is_none()
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut folder = None;
        let mut txt = None;
        let mut notepad = None;
        while Instant::now() < deadline {
            if folder.is_none() {
                folder = svc.resolve(ItemKind::Folder, r"C:\Windows", 32);
            }
            if txt.is_none() {
                txt = svc.resolve(ItemKind::File, r"C:\foo\bar.txt", 32);
            }
            if notepad.is_none() {
                notepad = svc.resolve(ItemKind::Application, r"C:\Windows\notepad.exe", 32);
            }
            if folder.is_some() && txt.is_some() && notepad.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }

        let folder = folder.expect("folder icon should extract on Windows");
        let txt = txt.expect(".txt icon should extract on Windows");
        let notepad = notepad.expect("notepad.exe icon should extract on Windows");

        assert_eq!((folder.width, folder.height), (32, 32));
        assert_eq!(folder.rgba.len(), 32 * 32 * 4);
        assert!(
            folder.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
            "folder icon must contain visible pixels"
        );
        assert!(
            txt.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
            ".txt icon must contain visible pixels"
        );
        assert!(
            notepad.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
            "notepad.exe icon must contain visible pixels"
        );
        assert!(woken.load(Ordering::Acquire), "wake callback must fire");
        assert!(svc.take_dirty(), "dirty flag should be set once");
        assert!(!svc.take_dirty(), "dirty flag clears after take");

        // Different .txt path must hit the exact same cached IconBitmap id (zero duplicate extraction).
        let txt2 = svc
            .resolve(ItemKind::File, r"D:\other\notes.TXT", 32)
            .expect("second .txt path should hit shared extension cache immediately");
        assert_eq!(txt.id, txt2.id);
    }
}
