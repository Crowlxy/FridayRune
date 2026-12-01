//! 工程計測専用。通常ビルドには時計読み取り・集計を含めない。
#[cfg(feature = "profile")]
mod enabled {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    pub const LABELS: [&str; 26] = [
        "query",
        "scan",
        "mask",
        "fuzzy",
        "shared",
        "usage",
        "path_build",
        "path_match",
        "select_sort",
        "hits",
        "candidates",
        "metadata",
        "open",
        "read",
        "decode",
        "fold",
        "body_match",
        "cache",
        "serialize",
        "compact",
        "id_patch",
        "alias_patch",
        "utf8",
        "utf16",
        "shift_jis",
        "snapshot_prepare",
    ];
    struct Counters([AtomicU64; LABELS.len()]);
    static THREADS: Mutex<Vec<Arc<Counters>>> = Mutex::new(Vec::new());
    thread_local! {
        static LOCAL: Arc<Counters> = {
            let counters = Arc::new(Counters(std::array::from_fn(|_| AtomicU64::new(0))));
            THREADS.lock().unwrap().push(Arc::clone(&counters));
            counters
        };
    }
    pub struct Span(usize, Instant);
    impl Span {
        pub fn new(stage: usize) -> Self {
            Self(stage, Instant::now())
        }
    }
    impl Drop for Span {
        fn drop(&mut self) {
            let ns = self.1.elapsed().as_nanos() as u64;
            LOCAL.with(|c| {
                c.0[self.0].fetch_add(ns, Ordering::Relaxed);
            });
        }
    }
    pub fn take() -> Vec<(&'static str, f64)> {
        let threads = THREADS.lock().unwrap();
        LABELS
            .iter()
            .enumerate()
            .map(|(i, &label)| {
                (
                    label,
                    threads
                        .iter()
                        .map(|c| c.0[i].swap(0, Ordering::Relaxed))
                        .sum::<u64>() as f64
                        / 1e6,
                )
            })
            .collect()
    }
}
#[cfg(feature = "profile")]
pub use enabled::*;

#[macro_export]
macro_rules! measure {
    ($stage:expr, $body:expr) => {{
        #[cfg(feature = "profile")]
        let _span = $crate::profile::Span::new($stage);
        $body
    }};
}
