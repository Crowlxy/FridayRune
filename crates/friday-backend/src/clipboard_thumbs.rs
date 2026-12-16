//! Square thumbnails of image clips for the Clipboard list rows (`ClipboardThumbs`).
//!
//! Rows ask for a thumbnail every frame, so `resolve` never blocks: a bounded LRU cache answers
//! at once, and a miss queues one background decode (a lazily started worker that parks on a
//! `Condvar` while idle) and returns `None` so the row shows its vector fallback meanwhile.
//! A clip whose image cannot be read is cached as a miss, so it is not decoded again every frame.
//! A cached thumbnail keeps its `IconBitmap::id`, which is what the UI texture cache keys on.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use friday_core::models::{IconBitmap, ItemId};

use crate::Wake;

/// Thumbnails kept (each is at most 128×128 RGBA, i.e. 64 KiB).
const CACHE_CAPACITY: usize = 64;
/// Queued decodes; the oldest are dropped so the rows on screen now win while scrolling.
const MAX_PENDING_JOBS: usize = 96;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    id: ItemId,
    px: u32,
}

struct Job {
    key: Key,
    db: PathBuf,
    fallback_path: String,
}

#[derive(Default)]
struct State {
    /// `None` caches a clip whose image could not be decoded.
    cache: HashMap<Key, Option<IconBitmap>>,
    /// Least recently used first.
    order: VecDeque<Key>,
    in_flight: HashSet<Key>,
    /// Newest requests pop from the back.
    queue: VecDeque<Job>,
    shutdown: bool,
}

impl State {
    fn insert(&mut self, key: Key, value: Option<IconBitmap>, capacity: usize) {
        if self.cache.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
        }
        self.trim(capacity);
    }

    fn trim(&mut self, capacity: usize) {
        while self.order.len() > capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.cache.remove(&evicted);
            }
        }
    }
}

pub(crate) struct ClipboardThumbs {
    shared: Arc<(Mutex<State>, Condvar)>,
    dirty: Arc<AtomicBool>,
    wake: Option<Wake>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ClipboardThumbs {
    pub(crate) fn new(wake: Option<Wake>) -> Self {
        Self {
            shared: Arc::default(),
            dirty: Arc::default(),
            wake,
            worker: Mutex::new(None),
        }
    }

    /// The cached `px`×`px` thumbnail of image clip `id`, or `None` while it is being decoded
    /// (or when the clip has no readable image). `source` runs only on a cache miss and gives
    /// the clip history database and the entry's image path (`None`: not an image clip).
    pub(crate) fn resolve(
        &self,
        id: &ItemId,
        px: u32,
        source: impl FnOnce() -> Option<(PathBuf, String)>,
    ) -> Option<IconBitmap> {
        let key = Key {
            id: id.clone(),
            px: px.clamp(16, 128),
        };
        let (lock, wake_worker) = &*self.shared;
        {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = state.cache.get(&key).cloned() {
                if let Some(at) = state.order.iter().position(|k| k == &key) {
                    state.order.remove(at);
                    state.order.push_back(key);
                }
                return cached;
            }
            if state.in_flight.contains(&key) {
                return None;
            }
        }
        // Looked up outside the lock: it scans the clip list.
        let (db, fallback_path) = source()?;
        {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !state.in_flight.insert(key.clone()) {
                return None;
            }
            state.queue.push_back(Job {
                key,
                db,
                fallback_path,
            });
            while state.queue.len() > MAX_PENDING_JOBS {
                if let Some(dropped) = state.queue.pop_front() {
                    state.in_flight.remove(&dropped.key);
                }
            }
            wake_worker.notify_one();
        }
        self.ensure_worker();
        None
    }

    /// `true` (once) after a background decode finished since the last call.
    pub(crate) fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// Drops every thumbnail and queued decode (a view hides).
    pub(crate) fn clear(&self) {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state.queue.clear();
        state.in_flight.clear();
        state.cache.clear();
        state.order.clear();
        state.cache.shrink_to_fit();
        state.order.shrink_to_fit();
    }

    fn ensure_worker(&self) {
        let mut guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let dirty = Arc::clone(&self.dirty);
        let wake = self.wake.clone();
        if let Ok(handle) = thread::Builder::new()
            .name("friday-clip-thumbs".to_owned())
            .spawn(move || worker_loop(&shared, &dirty, wake.as_ref()))
        {
            *guard = Some(handle);
        }
    }
}

impl Drop for ClipboardThumbs {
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

fn worker_loop(shared: &(Mutex<State>, Condvar), dirty: &AtomicBool, wake: Option<&Wake>) {
    let (lock, cvar) = shared;
    loop {
        let job = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.shutdown {
                    return;
                }
                if let Some(job) = state.queue.pop_back() {
                    break job;
                }
                state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let thumb = crate::clipboard::preview_image(&job.db, &job.key.id, &job.fallback_path)
            .and_then(|full| cover_square(&full, job.key.px));
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        // `clear` while decoding: the result is for a view that is gone.
        if !state.in_flight.remove(&job.key) {
            continue;
        }
        state.insert(job.key, thumb, CACHE_CAPACITY);
        drop(state);
        dirty.store(true, Ordering::Release);
        if let Some(wake) = wake {
            wake();
        }
    }
}

/// Scales `src` to `px`×`px`, centre-cropping the longer side ("cover", like a file manager's
/// thumbnail). Averages in premultiplied alpha so transparent edges do not fringe.
pub(crate) fn cover_square(src: &IconBitmap, px: u32) -> Option<IconBitmap> {
    let (sw, sh) = (src.width as usize, src.height as usize);
    let side = px as usize;
    if sw == 0 || sh == 0 || side == 0 || src.rgba.len() != sw * sh * 4 {
        return None;
    }
    // The centred square of the source that is shown.
    let crop = sw.min(sh);
    let (x0, y0) = ((sw - crop) / 2, (sh - crop) / 2);
    let step = crop as f32 / side as f32;
    let mut out = vec![0u8; side * side * 4];
    for dy in 0..side {
        let ys = y0 as f32 + dy as f32 * step;
        let (ya, yb) = (ys as usize, (ys + step).ceil() as usize);
        for dx in 0..side {
            let xs = x0 as f32 + dx as f32 * step;
            let (xa, xb) = (xs as usize, (xs + step).ceil() as usize);
            let (mut r, mut g, mut b, mut a, mut n) = (0f32, 0f32, 0f32, 0f32, 0f32);
            for sy in ya..yb.min(y0 + crop).max(ya + 1) {
                for sx in xa..xb.min(x0 + crop).max(xa + 1) {
                    let at = (sy.min(sh - 1) * sw + sx.min(sw - 1)) * 4;
                    let alpha = f32::from(src.rgba[at + 3]);
                    r += f32::from(src.rgba[at]) * alpha;
                    g += f32::from(src.rgba[at + 1]) * alpha;
                    b += f32::from(src.rgba[at + 2]) * alpha;
                    a += alpha;
                    n += 1.0;
                }
            }
            let at = (dy * side + dx) * 4;
            if a > 0.0 {
                out[at] = (r / a).round().clamp(0.0, 255.0) as u8;
                out[at + 1] = (g / a).round().clamp(0.0, 255.0) as u8;
                out[at + 2] = (b / a).round().clamp(0.0, 255.0) as u8;
                out[at + 3] = (a / n).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(IconBitmap {
        id: crate::icons::next_bitmap_id(),
        width: px,
        height: px,
        rgba: Arc::from(out),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> IconBitmap {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend(pixel(x, y));
            }
        }
        IconBitmap {
            id: 1,
            width,
            height,
            rgba: rgba.into(),
        }
    }

    #[test]
    fn cover_crops_the_longer_side_to_the_centre() {
        // 8×4: left quarter red, middle half green, right quarter blue.
        let src = bitmap(8, 4, |x, _| match x {
            0..=1 => [255, 0, 0, 255],
            2..=5 => [0, 255, 0, 255],
            _ => [0, 0, 255, 255],
        });
        let thumb = cover_square(&src, 4).unwrap();
        assert_eq!((thumb.width, thumb.height), (4, 4));
        // The centred 4×4 square is the green band only.
        assert!(thumb.rgba.chunks(4).all(|p| p == [0, 255, 0, 255]));
    }

    #[test]
    fn downscale_averages_and_keeps_alpha() {
        let src = bitmap(4, 4, |x, _| {
            if x < 2 {
                [200, 0, 0, 255]
            } else {
                [0, 0, 200, 255]
            }
        });
        let thumb = cover_square(&src, 2).unwrap();
        assert_eq!(&thumb.rgba[..4], &[200, 0, 0, 255]);
        assert_eq!(&thumb.rgba[4..8], &[0, 0, 200, 255]);
        // One pixel straddling both halves averages them.
        let one = cover_square(&src, 1).unwrap();
        assert_eq!(&one.rgba[..4], &[100, 0, 100, 255]);
    }

    #[test]
    fn malformed_or_empty_bitmaps_have_no_thumbnail() {
        let mut bad = bitmap(2, 2, |_, _| [1, 2, 3, 255]);
        bad.rgba = vec![0u8; 3].into();
        assert!(cover_square(&bad, 4).is_none());
        assert!(cover_square(&bitmap(0, 0, |_, _| [0; 4]), 4).is_none());
        assert!(cover_square(&bitmap(2, 2, |_, _| [0; 4]), 0).is_none());
    }

    #[test]
    fn misses_are_cached_and_the_cache_is_bounded() {
        let thumbs = ClipboardThumbs::new(None);
        let id = ItemId::from("gone");
        // No source (not an image clip): nothing is queued, nothing cached.
        assert!(thumbs.resolve(&id, 24, || None).is_none());
        assert!(thumbs.shared.0.lock().unwrap().in_flight.is_empty());

        let mut state = thumbs.shared.0.lock().unwrap();
        for n in 0..CACHE_CAPACITY + 10 {
            let key = Key {
                id: ItemId(format!("clip-{n}")),
                px: 24,
            };
            state.insert(key, None, CACHE_CAPACITY);
        }
        assert_eq!(state.cache.len(), CACHE_CAPACITY);
        assert!(!state.cache.contains_key(&Key {
            id: ItemId::from("clip-0"),
            px: 24
        }));
        drop(state);
        thumbs.clear();
        assert!(thumbs.shared.0.lock().unwrap().cache.is_empty());
    }
}
