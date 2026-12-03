use crate::{Wake, icons::capture_window_thumbnail};
use friday_core::models::IconBitmap;
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const CAPACITY: usize = 32;
const REFRESH_AFTER: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    hwnd: isize,
    width: u32,
    height: u32,
}

struct Thumbnail {
    key: Key,
    bitmap: Option<IconBitmap>,
    captured: Instant,
}

#[derive(Default)]
struct State {
    cache: VecDeque<Thumbnail>,
    queue: VecDeque<Key>,
    pending: HashSet<Key>,
    generation: u64,
    started: bool,
    stopped: bool,
    ready: bool,
}

pub(crate) struct Thumbnails {
    work: Arc<(Mutex<State>, Condvar)>,
    wake: Option<Wake>,
}

impl Thumbnails {
    pub(crate) fn new(wake: Option<Wake>) -> Self {
        Self {
            work: Arc::default(),
            wake,
        }
    }

    pub(crate) fn resolve(&self, id: &str, width: u32, height: u32) -> Option<IconBitmap> {
        let hwnd = id.strip_prefix("hwnd:")?.parse().ok()?;
        if hwnd == 0 || width == 0 || height == 0 {
            return None;
        }
        let key = Key {
            hwnd,
            width: width.min(512),
            height: height.min(512),
        };
        let (lock, available) = &*self.work;
        let mut state = lock.lock().unwrap();
        let mut result = None;
        if let Some(index) = state.cache.iter().position(|item| item.key == key) {
            let item = state.cache.remove(index).unwrap();
            let fresh = item.captured.elapsed() < REFRESH_AFTER;
            result = item.bitmap.clone();
            state.cache.push_back(item);
            if fresh {
                return result;
            }
        }
        if !state.started {
            let work = Arc::clone(&self.work);
            let wake = self.wake.clone();
            if thread::Builder::new()
                .name("friday-window-thumbnails".to_owned())
                .spawn(move || worker(&work, wake.as_ref()))
                .is_err()
            {
                return result;
            }
            state.started = true;
        }
        if state.pending.insert(key) {
            if state.queue.len() == CAPACITY
                && let Some(dropped) = state.queue.pop_front()
            {
                state.pending.remove(&dropped);
            }
            state.queue.push_back(key);
            available.notify_one();
        }
        result
    }

    pub(crate) fn poll_ready(&self) -> bool {
        std::mem::take(&mut self.work.0.lock().unwrap().ready)
    }

    pub(crate) fn clear(&self) {
        let mut state = self.work.0.lock().unwrap();
        state.cache.clear();
        state.queue.clear();
        state.pending.clear();
        state.cache.shrink_to_fit();
        state.queue.shrink_to_fit();
        state.pending.shrink_to_fit();
        state.generation = state.generation.wrapping_add(1);
        state.ready = false;
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.clear();
        let (lock, available) = &*self.work;
        lock.lock().unwrap().stopped = true;
        // PrintWindow calls into another process. An unresponsive target must not delay shutdown.
        available.notify_all();
    }
}

fn worker(work: &(Mutex<State>, Condvar), wake: Option<&Wake>) {
    let (lock, available) = work;
    loop {
        let mut state = available
            .wait_while(lock.lock().unwrap(), |state| {
                !state.stopped && state.queue.is_empty()
            })
            .unwrap();
        if state.stopped {
            return;
        }
        let key = state.queue.pop_back().unwrap();
        let generation = state.generation;
        drop(state);
        let bitmap = capture_window_thumbnail(key.hwnd, key.width, key.height);
        let mut state = lock.lock().unwrap();
        if state.generation != generation {
            continue;
        }
        state.pending.remove(&key);
        state.cache.retain(|item| item.key != key);
        if state.cache.len() == CAPACITY {
            state.cache.pop_front();
        }
        state.cache.push_back(Thumbnail {
            key,
            bitmap,
            captured: Instant::now(),
        });
        let needs_wake = !std::mem::replace(&mut state.ready, true);
        drop(state);
        if needs_wake && let Some(wake) = wake {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_is_lazy_and_clear_discards_window_requests() {
        let (send, receive) = std::sync::mpsc::channel();
        let thumbnails = Thumbnails::new(Some(Arc::new(move || {
            let _ = send.send(());
        })));
        assert!(!thumbnails.work.0.lock().unwrap().started);
        assert!(thumbnails.resolve("invalid", 100, 50).is_none());
        assert!(!thumbnails.work.0.lock().unwrap().started);
        assert!(thumbnails.resolve("hwnd:-1", 100, 50).is_none());
        receive.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(thumbnails.poll_ready());
        assert!(!thumbnails.poll_ready());
        assert_eq!(thumbnails.work.0.lock().unwrap().cache.len(), 1);
        thumbnails.clear();
        assert!(thumbnails.work.0.lock().unwrap().cache.is_empty());
    }
}
