//! 実フォルダを走査してインデックス規模・走査時間・クエリ時間を計測する。
//! 使い方: cargo run --release --example bench -- <root> [max_depth] [query...]

use serde::Serialize;
use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use friday_search::crawler::{CrawlOptions, crawl_changed};
use friday_search::incremental::{crawl_directories, fingerprint};
use friday_search::index::{Index, PreparedCrawl, PreparedItems};
use friday_search::ranking::{RankingParams, search};

/// 確保中のバイト数を数えるアロケータ。インデックスが持つメモリを測る
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: 確保と解放はすべて `System` に渡し、数えるだけで `GlobalAlloc` の契約を変えない
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: 呼び出し元が守る `alloc` の契約を、同じ `layout` のまま渡す
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` は同じ `layout` で上の `alloc` が `System` から得たもの
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}

/// 同じ起点からの確保量と累積ピークを工程ごとに読む。
fn memory_stage(label: &str, base: usize) {
    println!(
        "stage {label}: live {:.3} MB, peak {:.3} MB",
        mb(LIVE.load(Ordering::Relaxed).saturating_sub(base)),
        mb(PEAK.load(Ordering::Relaxed).saturating_sub(base))
    );
}

/// `PROCESS_MEMORY_COUNTERS_EX`。確保要求量ではなく、OS から見た実際の占有を測るために使う
#[repr(C)]
#[derive(Default)]
struct ProcessMemory {
    cb: u32,
    page_fault_count: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged_pool: usize,
    quota_paged_pool: usize,
    quota_peak_non_paged_pool: usize,
    quota_non_paged_pool: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private_usage: usize,
}

unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut ProcessMemory, cb: u32) -> i32;
}

/// このプロセスの Private Bytes（コミット済みの専有量）と作業セット
fn process_memory() -> (usize, usize) {
    let mut counters = ProcessMemory {
        cb: size_of::<ProcessMemory>() as u32,
        ..Default::default()
    };
    // SAFETY: 大きさを正しく渡した構造体へ書かせるだけ
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok == 0 {
        return (0, 0);
    }
    (counters.private_usage, counters.working_set)
}

/// このプロセスのコミットのピーク（Private の最大に近い。起動からの最大なので、増えた分は差で見る）
fn peak_commit() -> usize {
    let mut counters = ProcessMemory {
        cb: size_of::<ProcessMemory>() as u32,
        ..Default::default()
    };
    // SAFETY: 大きさを正しく渡した構造体へ書かせるだけ
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok == 0 { 0 } else { counters.peak_pagefile }
}

#[derive(Serialize)]
struct QueryResult<'a> {
    query: &'a str,
    hits: usize,
    best_ms: f64,
    first_ms: f64,
    peak_extra_mb: f64,
}

#[derive(Serialize)]
struct Report<'a> {
    root: &'a str,
    depth: usize,
    items: usize,
    errors: usize,
    crawl_ms: f64,
    build_ms: f64,
    /// 投入後にインデックスが持つヒープ（MB）
    index_mb: f64,
    /// 走査から投入までの確保の最大（MB）
    peak_mb: f64,
    /// 差分の取り込み 1 回（1 か所）
    update_ms: f64,
    recrawl_ms: f64,
    recrawl_extra_mb: f64,
    queries: Vec<QueryResult<'a>>,
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--update-snapshot") {
        let bytes = std::fs::read(&args[1]).unwrap();
        let mut index = Index::new();
        index.load_snapshot(postcard::from_bytes(&bytes).unwrap());
        let snapshot = index.to_snapshot();
        let source = &snapshot.sources[0].name;
        let scope = index.item_at(10).path().to_owned();
        let item = index.item_at(10);
        let mut samples = Vec::new();
        #[cfg(feature = "profile")]
        let mut stages = vec![Vec::new(); friday_search::profile::LABELS.len()];
        #[cfg(feature = "profile")]
        friday_search::profile::take();
        for _ in 0..21 {
            let prepared = PreparedItems::new(vec![item.clone()]);
            let started = Instant::now();
            index.replace_within(source, std::slice::from_ref(&scope), prepared);
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            #[cfg(feature = "profile")]
            for (stage, (_, ms)) in friday_search::profile::take().iter().enumerate() {
                stages[stage].push(*ms);
            }
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "update: p50 {:.3} p95 {:.3} max {:.3} ms",
            samples[10], samples[19], samples[20]
        );
        #[cfg(feature = "profile")]
        for (label, mut values) in friday_search::profile::LABELS.iter().zip(stages) {
            values.sort_by(f64::total_cmp);
            println!(
                "stage update {label}: p50 {:.3} p95 {:.3} max {:.3} ms",
                values[10], values[19], values[20]
            );
        }
        compare_queries(&index, &args[2..]);
        return;
    }
    if args.first().is_some_and(|arg| arg == "--snapshot") {
        let t0 = Instant::now();
        let bytes = std::fs::read(&args[1]).expect("見本の索引を読めません");
        let read_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        let snapshot = friday_search::index::Snapshot::decode(&bytes)
            .or_else(|_| postcard::from_bytes(&bytes))
            .expect("索引の形式が不正");
        let decode_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let t2 = Instant::now();
        let mut index = Index::new();
        index.load_snapshot(snapshot);
        let load_ms = t2.elapsed().as_secs_f64() * 1000.0;
        println!(
            "snapshot: {} items ({:.2} MB file), read={read_ms:.2}ms decode={decode_ms:.2}ms load={load_ms:.2}ms total={:.2}ms, heap={:.2}MB, dirs={}",
            index.len(),
            bytes.len() as f64 / 1e6,
            t0.elapsed().as_secs_f64() * 1000.0,
            mb(LIVE.load(Ordering::Relaxed)),
            index.dir_rows()
        );
        for (name, size) in index.memory_breakdown() {
            println!("  breakdown {name:20}: {:7.2} MB", mb(size));
        }
        #[cfg(feature = "profile")]
        for (label, ms) in friday_search::profile::take() {
            if ms > 0.0 {
                println!("snapshot stage {label}: {ms:.3} ms");
            }
        }
        compare_queries(&index, &args[2..]);
        return;
    }
    if args.first().is_some_and(|arg| arg == "--content-list") {
        let root = &args[1];
        let options = CrawlOptions {
            max_depth: 8,
            ..Default::default()
        };
        let mut index = Index::new();
        let plan = index.crawl_plan(root, 0, fingerprint(&options));
        let crawl = crawl_directories(Path::new(root), &options, None, SystemTime::now());
        index
            .apply_crawl(root, PreparedCrawl::new(crawl.dirs, &plan, 0))
            .unwrap();
        let parsed = friday_search::query::parse("needle");
        let candidates = index.content_candidates(&parsed, "");
        println!(
            "{}",
            serde_json::to_string(
                &candidates
                    .iter()
                    .map(|(item, _)| item.path().to_owned())
                    .collect::<Vec<_>>()
            )
            .unwrap()
        );
        return;
    }
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_str(), "--content-matrix" | "--content-cancel"))
    {
        let root = &args[1];
        let options = CrawlOptions {
            max_depth: 8,
            ..Default::default()
        };
        let mut index = Index::new();
        let plan = index.crawl_plan(root, 0, fingerprint(&options));
        let crawl = crawl_directories(Path::new(root), &options, None, SystemTime::now());
        index
            .apply_crawl(root, PreparedCrawl::new(crawl.dirs, &plan, 0))
            .unwrap();
        let cache = friday_search::content::ContentCache::default();
        if args[0] == "--content-cancel" {
            use std::sync::atomic::AtomicBool;
            let mut samples = Vec::new();
            let mut completed = 0;
            for _ in 0..21 {
                cache.clear();
                let parsed = friday_search::query::parse("fridayabsentuniquetoken");
                let candidates = index.content_candidates(&parsed, "");
                let cancelled = AtomicBool::new(false);
                let finished = AtomicBool::new(false);
                std::thread::scope(|scope| {
                    let task = scope.spawn(|| {
                        let hits = friday_search::content::search_cached(
                            candidates.iter(),
                            &parsed.text,
                            50,
                            || cancelled.load(Ordering::Acquire),
                            &cache,
                        );
                        finished.store(true, Ordering::Release);
                        hits
                    });
                    std::thread::sleep(Duration::from_millis(1));
                    let already_finished = finished.load(Ordering::Acquire);
                    let started = Instant::now();
                    cancelled.store(true, Ordering::Release);
                    let hits = task.join().unwrap();
                    assert!(hits.is_empty());
                    if already_finished {
                        completed += 1;
                    } else {
                        samples.push(started.elapsed().as_secs_f64() * 1000.0);
                    }
                });
            }
            samples.sort_by(f64::total_cmp);
            if !samples.is_empty() {
                let n = samples.len();
                println!(
                    "cancel: active {n}, completed_before_request {completed}, p50 {:.3} p95 {:.3} max {:.3} ms",
                    samples[n / 2],
                    samples[(n - 1) * 95 / 100],
                    samples[n - 1]
                );
            } else {
                println!("cancel: active 0, completed_before_request {completed}");
            }
            return;
        }
        let first_text = args
            .get(2)
            .map_or("fridayabsentuniquetoken", String::as_str);
        let other_text = args.get(3).map_or("otherabsentuniquetoken", String::as_str);
        let content_limit = args.get(4).map_or(50, |s| s.parse().expect("件数が不正"));
        let extended = format!("{first_text}extra");
        for mode in ["cold", "warm", "extend", "different"] {
            let mut samples = Vec::new();
            let mut result_hash = 0xcbf29ce484222325u64;
            let mut result_count = 0;
            #[cfg(feature = "profile")]
            let mut stages = vec![Vec::new(); friday_search::profile::LABELS.len()];
            let base = LIVE.load(Ordering::Relaxed);
            PEAK.store(base, Ordering::Relaxed);
            for run in 0..21 {
                if mode == "cold"
                    || (mode == "different" && std::env::var_os("FRIDAY_CONTENT_PAIRED").is_some())
                {
                    cache.clear();
                }
                let text = match mode {
                    "extend" => extended.as_str(),
                    "different" => other_text,
                    _ => first_text,
                };
                #[cfg(feature = "profile")]
                friday_search::profile::take();
                if mode == "different" && std::env::var_os("FRIDAY_CONTENT_PAIRED").is_some() {
                    let parsed = friday_search::query::parse(first_text);
                    let candidates = index.content_candidates(&parsed, "");
                    friday_search::content::search_cached(
                        candidates.iter(),
                        &parsed.text,
                        content_limit,
                        || false,
                        &cache,
                    );
                    #[cfg(feature = "profile")]
                    friday_search::profile::take();
                }
                let started = Instant::now();
                let parsed = friday_search::query::parse(text);
                let candidates = index.content_candidates(&parsed, "");
                let hits = friday_search::content::search_cached(
                    candidates.iter(),
                    text,
                    content_limit,
                    || false,
                    &cache,
                );
                let serialized = crate_serialize(&hits);
                samples.push(started.elapsed().as_secs_f64() * 1000.0);
                #[cfg(feature = "profile")]
                for (stage, (_, ms)) in friday_search::profile::take().iter().enumerate() {
                    stages[stage].push(*ms);
                }
                if run == 0 {
                    result_count = hits.len();
                    for byte in serialized {
                        result_hash = (result_hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
                    }
                }
                std::hint::black_box(run);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "content {mode}: p50 {:.3} p95 {:.3} max {:.3} ms live {:.3} peak_extra {:.3} MB",
                samples[10],
                samples[19],
                samples[20],
                mb(LIVE.load(Ordering::Relaxed)),
                mb(PEAK.load(Ordering::Relaxed).saturating_sub(base))
            );
            let (private_now, working_now) = process_memory();
            println!(
                "content os {mode}: private {:.1} MB, working_set {:.1} MB, peak_commit {:.1} MB",
                mb(private_now),
                mb(working_now),
                mb(peak_commit())
            );
            println!("content result {mode}: hits {result_count}, hash {result_hash:016x}");
            #[cfg(feature = "profile")]
            for (label, values) in friday_search::profile::LABELS.iter().zip(&mut stages) {
                values.sort_by(f64::total_cmp);
                println!(
                    "stage {mode} {label}: p50 {:.3} p95 {:.3} max {:.3} ms",
                    values[10], values[19], values[20]
                );
            }
            // 次の異なる語にも毎回同じ準備済みのキャッシュを使う。
        }
        return;
    }
    let capacity_count = args
        .first()
        .and_then(|arg| arg.strip_prefix("--capacity-count="))
        .map(|value| value.parse::<usize>().expect("件数が不正"));
    let snapshot_output = args
        .iter()
        .position(|arg| arg.starts_with("--write-snapshot="))
        .map(|i| args.remove(i)["--write-snapshot=".len()..].to_owned());
    if args.first().is_some_and(|arg| arg == "--content-preview") {
        let text = std::fs::read_to_string(args.get(1).expect("UTF-8 の本文ファイルが必要"))
            .expect("本文を読めません");
        let query = args.get(2).expect("本文の検索語が必要");
        let base = LIVE.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let mut best = f64::MAX;
        let mut hits = 0;
        for _ in 0..5 {
            let started = Instant::now();
            let matches = friday_search::content::find_matches(&text, query, 4097);
            best = best.min(started.elapsed().as_secs_f64() * 1000.0);
            hits = std::hint::black_box(matches.len());
        }
        println!(
            "{}",
            serde_json::json!({
                "text_bytes": text.len(), "matches": hits, "best_ms": best,
                "peak_extra_mb": mb(PEAK.load(Ordering::Relaxed).saturating_sub(base))
            })
        );
        return;
    }
    let capacity = capacity_count.is_some() || args.first().is_some_and(|arg| arg == "--capacity");
    if capacity {
        args.remove(0);
    }
    let json = args.first().is_some_and(|arg| arg == "--json");
    if json {
        args.remove(0);
    }
    let root = args.first().expect("root path が必要");
    let max_depth: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8);
    let queries: Vec<&str> = if args.len() > 2 {
        args[2..].iter().map(String::as_str).collect()
    } else {
        vec!["exe", "生産", "config", "readme", "xls"]
    };

    let options = CrawlOptions {
        max_depth,
        ..Default::default()
    };
    let now = SystemTime::now();
    let unix = now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let mut index = Index::new();
    if let Some(preload) = std::env::var_os("FRIDAY_BENCH_PRELOAD") {
        let preload = preload.to_string_lossy();
        assert_ne!(preload.as_ref(), root, "先行ソースは対象と別の場所にする");
        let preload_options = CrawlOptions {
            max_depth: 10,
            ..Default::default()
        };
        let preload_plan = index.crawl_plan(&preload, unix, fingerprint(&preload_options));
        let preload_crawl =
            crawl_directories(Path::new(preload.as_ref()), &preload_options, None, now);
        index
            .apply_crawl(
                &preload,
                PreparedCrawl::new(preload_crawl.dirs, &preload_plan, unix),
            )
            .unwrap();
        if !json {
            println!("preload: {} items", index.len());
        }
    }
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (private_before, _) = process_memory();
    let repeats = std::env::var("FRIDAY_BENCH_REPEAT")
        .map_or(1, |s| s.parse::<usize>().expect("複製数が不正"));
    assert!(repeats > 0, "複製数は 1 以上");
    let plan = index.crawl_plan(root, unix, fingerprint(&options));
    let t = Instant::now();
    let mut result = crawl_directories(Path::new(root), &options, None, now);
    let crawl_ms = t.elapsed().as_secs_f64() * 1000.0;
    let errors = result.errors;
    if repeats > 1 {
        let started = Instant::now();
        let original_len = result.dirs.len();
        result.dirs.reserve_exact(original_len * (repeats - 1));
        for copy in 1..repeats {
            let mut group = result.dirs[..original_len].to_vec();
            let offset = result.dirs.len() as u32;
            for (row, node) in group.iter_mut().enumerate() {
                if node.parent != friday_search::index::NO_PARENT {
                    node.parent += offset;
                }
                if row == 0 {
                    node.suffix = format!("{root}/bench-copy-{copy}/").into_boxed_str();
                }
            }
            result.dirs.extend(group);
        }
        if !json {
            println!(
                "replicate: {repeats} copies, {:.3} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    if !json && !capacity {
        memory_stage("crawl_complete", base);
    }
    if capacity {
        capacity_report(
            root,
            &options,
            result.dirs,
            unix,
            capacity_count.unwrap_or(500_000),
            snapshot_output.as_deref(),
            &queries,
        );
        return;
    }
    let t = Instant::now();
    let prepared =
        PreparedCrawl::new_observed(result.dirs, &plan, unix, |label, text_len, text_cap| {
            if !json {
                memory_stage(label, base);
                println!("texts {label}: len {text_len}, capacity {text_cap}");
            }
        });
    let prepare_ms = t.elapsed().as_secs_f64() * 1000.0;
    let apply_started = Instant::now();
    index.apply_crawl(root, prepared).unwrap();
    let apply_ms = apply_started.elapsed().as_secs_f64() * 1000.0;
    let build_ms = t.elapsed().as_secs_f64() * 1000.0;
    if !json {
        memory_stage("apply_complete", base);
        println!("timing: prepare {prepare_ms:.3} ms, apply {apply_ms:.3} ms");
    }
    if let Some(path) = snapshot_output {
        std::fs::write(path, postcard::to_allocvec(&index.to_snapshot()).unwrap()).unwrap();
    }
    let index_bytes = LIVE.load(Ordering::Relaxed).saturating_sub(base);
    let peak_bytes = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    if !json {
        println!(
            "crawl: {} items, {errors} errors, {crawl_ms:.1} ms",
            index.len()
        );
    }

    // エイリアスは投入時に 1 回だけ組み立てる。その費用と大きさを可視化する
    let alias_count: usize = (0..index.len()).map(|p| index.aliases_of(p).len()).sum();
    let alias_bytes: usize = (0..index.len())
        .flat_map(|p| index.aliases_of(p).iter())
        .map(|a| a.len())
        .sum();
    if !json {
        println!(
            "index: build {:.0} ms, aliases {} ({:.1} /item, {:.1} MB)",
            build_ms,
            alias_count,
            alias_count as f64 / index.len().max(1) as f64,
            alias_bytes as f64 / 1e6
        );
        println!(
            "memory: index {:.1} MB ({:.0} B/item), peak {:.1} MB",
            mb(index_bytes),
            index_bytes as f64 / index.len().max(1) as f64,
            mb(peak_bytes)
        );
        let (private_now, working_now) = process_memory();
        println!(
            "os: private {:.3} MB, working_set {:.3} MB, peak_commit {:.3} MB",
            mb(private_now),
            mb(working_now),
            mb(peak_commit())
        );
        println!(
            "os_delta: before {:.3} MB, private_delta {:.3} MB, ratio {:.3}",
            mb(private_before),
            (private_now as f64 - private_before as f64) / 1e6,
            (private_now as f64 - private_before as f64) / index_bytes.max(1) as f64
        );
    }

    // 複製した場所は実在しない。再走査で実フォルダへ戻さず、構築直後の索引で検索を測る。
    if repeats > 1 {
        compare_queries(
            &index,
            &queries.iter().map(|q| (*q).to_owned()).collect::<Vec<_>>(),
        );
        return;
    }

    // 最近の更新が時刻の猶予に入った場所だけを読み直してから、変更なしを計測する。
    let later = now + Duration::from_secs(3);
    let plan = index.crawl_plan(root, unix + 3, fingerprint(&options));
    let warm = crawl_directories(Path::new(root), &options, plan.prev(), later);
    index
        .apply_crawl(root, PreparedCrawl::new(warm.dirs, &plan, unix + 3))
        .unwrap();
    drop(plan);
    let steady = LIVE.load(Ordering::Relaxed);
    PEAK.store(steady, Ordering::Relaxed);
    let t = Instant::now();
    let plan = index.crawl_plan(root, unix + 3, fingerprint(&options));
    let again = crawl_directories(Path::new(root), &options, plan.prev(), later);
    let reused = again.reused_dirs;
    let reread = again.reread_dirs;
    index
        .apply_crawl(root, PreparedCrawl::new(again.dirs, &plan, unix + 3))
        .unwrap();
    let recrawl_ms = t.elapsed().as_secs_f64() * 1000.0;
    let recrawl_extra_mb = mb(PEAK.load(Ordering::Relaxed).saturating_sub(steady));
    drop(plan);
    if !json {
        println!(
            "recrawl: {recrawl_ms:.1} ms, reused {reused}, read {reread}, extra {recrawl_extra_mb:.1} MB"
        );
    }

    // 変更監視からの差分の取り込み 1 回（真ん中の項目のフォルダ 1 か所）。ロックを持つ差し替えも含む
    let update_ms = if std::env::var_os("FRIDAY_BENCH_SKIP_UPDATE").is_some() {
        0.0
    } else {
        let changed = if index.is_empty() {
            root.to_owned()
        } else {
            index.item_at(index.len() / 2).path().to_owned()
        };
        let scope = Path::new(&changed)
            .parent()
            .map_or(changed.clone(), |p| p.to_string_lossy().into_owned());
        let options = CrawlOptions {
            max_depth,
            ..Default::default()
        };
        // 1 回目は配列の確保し直しを含む。2 回目以降が、動いているアプリで続く更新に近い
        let mut first_ms = 0.0;
        for run in 0..4 {
            let t = Instant::now();
            let changes = crawl_changed(root, std::slice::from_ref(&scope), &options);
            let prepared = PreparedItems::new(changes.items);
            let t_replace = Instant::now();
            index.replace_within(root, &changes.scopes, prepared);
            let replace_ms = t_replace.elapsed().as_secs_f64() * 1000.0;
            let total_ms = t.elapsed().as_secs_f64() * 1000.0;
            if run == 0 {
                first_ms = total_ms;
            }
            if !json {
                println!(
                    "update #{}: 1 place {total_ms:.1} ms (replace under lock {replace_ms:.1} ms)",
                    run + 1
                );
            }
        }
        first_ms
    };

    let params = RankingParams::default();

    // ウォームアップ
    let _ = search(&index, "a", 0, 50, &params);

    let mut query_results = Vec::new();
    let content_cache = friday_search::content::ContentCache::default();
    for q in queries {
        let mut best = f64::MAX;
        let mut hits = 0;
        let mut first = 0.0;
        let query_base = LIVE.load(Ordering::Relaxed);
        PEAK.store(query_base, Ordering::Relaxed);
        for run in 0..5 {
            let t = Instant::now();
            let r = if let Some(content) = q.strip_prefix("content:") {
                let parsed = friday_search::query::parse(content);
                let live_before = LIVE.load(Ordering::Relaxed);
                let gather = Instant::now();
                let candidates = index.content_candidates(&parsed, "");
                if run == 0 && !json {
                    println!(
                        "  candidates: {:.2} ms under the index lock, {:.2} MB, {} files",
                        gather.elapsed().as_secs_f64() * 1000.0,
                        mb(LIVE.load(Ordering::Relaxed).saturating_sub(live_before)),
                        candidates.iter().count()
                    );
                }
                friday_search::content::search_cached(
                    candidates.iter(),
                    &parsed.text,
                    50,
                    || false,
                    &content_cache,
                )
            } else {
                search(&index, q, 0, 50, &params)
            };
            let elapsed = t.elapsed().as_secs_f64() * 1000.0;
            if run == 0 {
                first = elapsed;
            }
            best = best.min(elapsed);
            hits = r.len();
        }
        if !json {
            println!(
                "query {q:>10}: {hits:>3} hits (top50), first {first:.2} ms, best {best:.2} ms, extra {:.2} MB",
                mb(PEAK.load(Ordering::Relaxed).saturating_sub(query_base))
            );
        }
        query_results.push(QueryResult {
            query: q,
            hits,
            best_ms: best,
            first_ms: first,
            peak_extra_mb: mb(PEAK.load(Ordering::Relaxed).saturating_sub(query_base)),
        });
    }
    if json {
        println!(
            "{}",
            serde_json::to_string(&Report {
                root,
                depth: max_depth,
                items: index.len(),
                errors,
                crawl_ms,
                build_ms,
                index_mb: mb(index_bytes),
                peak_mb: mb(peak_bytes),
                update_ms,
                recrawl_ms,
                recrawl_extra_mb,
                queries: query_results,
            })
            .expect("計測結果の JSON 化に失敗")
        );
    }
}

/// 実フォルダの構成を複製し、50 万件で保持量と検索時間を測る。新しいファイルは作らない。
fn capacity_report(
    root: &str,
    options: &CrawlOptions,
    template: Vec<friday_search::index::DirNode>,
    unix: i64,
    target_count: usize,
    snapshot_output: Option<&str>,
    queries: &[&str],
) {
    let count: usize = template
        .iter()
        .map(|n| {
            n.children
                .as_ref()
                .map_or(0, friday_search::index::CrawlChildren::len)
        })
        .sum();
    assert!(count > 0, "項目のあるフォルダが必要");
    let base = LIVE.load(Ordering::Relaxed);
    let (private_before, ws_before) = process_memory();
    let mut index = Index::new();
    let mut left = target_count;
    let mut round = 0;
    while left > 0 {
        let source = format!("{root}/capacity-{round}");
        let mut nodes = Vec::new();
        for node in &template {
            let mut node = node.clone();
            if nodes.is_empty() {
                node.suffix = format!("{source}/").into_boxed_str();
            }
            let children = node.children.as_mut().expect("全走査の結果");
            children.truncate(left);
            left -= children.len();
            nodes.push(node);
            if left == 0 {
                break;
            }
        }
        let plan = index.crawl_plan(&source, unix, fingerprint(options));
        let prepared = PreparedCrawl::new(nodes, &plan, unix);
        index.apply_crawl(&source, prepared).unwrap();
        round += 1;
    }
    println!(
        "capacity: {} items, {} dirs, index {:.2} MB",
        index.len(),
        index.dir_rows(),
        mb(LIVE.load(Ordering::Relaxed).saturating_sub(base))
    );
    for (label, bytes) in index.memory_breakdown() {
        println!("  {label}: {:.2} MB", mb(bytes));
    }
    // 確保要求量には出ない、アロケータの管理領域と端数も含む実際の占有（同じ手順の前後比較用）
    let (private_after, ws_after) = process_memory();
    println!(
        "  OS から見た増分: Private {:.1} MB, 作業セット {:.1} MB",
        mb(private_after.saturating_sub(private_before)),
        mb(ws_after.saturating_sub(ws_before))
    );
    if let Some(path) = snapshot_output {
        std::fs::write(path, postcard::to_stdvec(&index.to_snapshot()).unwrap())
            .expect("見本を保存できません");
    }
    compare_queries(
        &index,
        &queries.iter().map(|q| (*q).to_owned()).collect::<Vec<_>>(),
    );
}

/// 同じスナップショットを旧版と新版へ渡し、順位・スコアを含む結果も照合する。
fn compare_queries(index: &Index, queries: &[String]) {
    let params = RankingParams::default();
    println!("comparison: {} items", index.len());
    let init = Instant::now();
    let _ = search(index, "a", 0, 200, &params);
    println!("prepare: {:.2} ms", init.elapsed().as_secs_f64() * 1000.0);
    let base = LIVE.load(Ordering::Relaxed);
    for query in queries {
        PEAK.store(base, Ordering::Relaxed);
        let mut samples = Vec::new();
        let mut fingerprint = 0xcbf29ce484222325u64;
        let mut count = 0;
        #[cfg(feature = "profile")]
        let mut stages: Vec<Vec<f64>> = vec![Vec::new(); friday_search::profile::LABELS.len()];
        #[cfg(feature = "profile")]
        friday_search::profile::take();
        for run in 0..21 {
            let started = Instant::now();
            let hits = search(index, query, 0, 200, &params);
            #[cfg(feature = "profile")]
            let _ = crate_serialize(&hits);
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            #[cfg(feature = "profile")]
            for (stage, (_, ms)) in friday_search::profile::take().iter().enumerate() {
                stages[stage].push(*ms);
            }
            if run == 0 {
                count = hits.len();
                for hit in hits {
                    for byte in serde_json::to_vec(&hit).unwrap() {
                        fingerprint = (fingerprint ^ u64::from(byte)).wrapping_mul(0x100000001b3);
                    }
                }
            }
        }
        #[cfg(feature = "profile")]
        for (label, mut values) in friday_search::profile::LABELS.iter().zip(stages) {
            values.sort_by(f64::total_cmp);
            println!(
                "stage {query} {label}: p50 {:.3} p95 {:.3} max {:.3} ms",
                values[10], values[19], values[20]
            );
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "query {query}: hits {count}, p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms, hash {fingerprint:016x}, peak_extra {:.3} MB",
            samples[10],
            samples[19],
            samples[20],
            mb(PEAK.load(Ordering::Relaxed).saturating_sub(base))
        );
    }
}

fn crate_serialize(hits: &[friday_search::ranking::Hit]) -> Vec<u8> {
    friday_search::measure!(18, serde_json::to_vec(hits).unwrap())
}
