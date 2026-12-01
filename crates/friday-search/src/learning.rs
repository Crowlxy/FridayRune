//! クエリ単位の学習ランキング（ADR-0011）。
//!
//! 1 行 = 「どの項目を、どのクエリを送信して選んだか」。呼び戻しは**クエリの前方一致**で行うので、
//! 1 行がそのクエリのあらゆる前置に効く（`excel` の行は `e` / `ex` / `exc` …で引ける）。
//!
//! 項目単位のカウンタにしない理由: `ex` で Excel を選んだ実績が `exp` にも効いてしまう。
//! I/O を持たない純粋ロジック。現在時刻は引数で受け取る。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::relevance::{MAX_USAGE, normalize};

/// 学習した選択 1 件。送信されたクエリ全体で持ち、前置では持たない。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearningRecord {
    /// 項目の安定 ID
    pub item_key: String,
    /// 送信されたクエリ（正規化済み）
    pub query: String,
    pub count: u32,
    pub last_used_unix: i64,
}

/// 学習の加点の重み。設定から注入する。
#[derive(Debug, Clone, Copy)]
pub struct LearningParams {
    /// 頻度が占める上限
    pub frequency_ceiling: f64,
    /// 直近性が占める上限
    pub recency_ceiling: f64,
    /// 確信度が占める上限
    pub confidence_ceiling: f64,
    /// 直近性がこの日数で e 分の 1 になる
    pub recency_days: f64,
}

impl Default for LearningParams {
    fn default() -> Self {
        Self {
            frequency_ceiling: 2_000.0,
            recency_ceiling: 700.0,
            confidence_ceiling: 300.0,
            recency_days: 14.0,
        }
    }
}

/// 学習表。行数には上限があり、超えたら回数の少ない順・古い順に捨てる。
#[derive(Debug, Default, Clone)]
pub struct LearningTable {
    records: Vec<LearningRecord>,
}

impl LearningTable {
    /// 行数の上限。学習が無制限に増えて起動時の読み込みを重くしないため。
    pub const CAP: usize = 1_000;
    /// 長すぎるクエリは学習しない。前方一致で呼び戻す仕組みに寄与しないため。
    pub const QUERY_LIMIT: usize = 64;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn records(&self) -> &[LearningRecord] {
        &self.records
    }

    /// 選択を 1 件記録する。空の項目 ID・空のクエリ・長すぎるクエリは無視する。
    pub fn record(&mut self, item_key: &str, query: &str, now_unix: i64) {
        let query = normalize(query);
        if item_key.is_empty() || query.is_empty() || query.chars().count() > Self::QUERY_LIMIT {
            return;
        }

        let touched = match self
            .records
            .iter()
            .position(|r| r.item_key == item_key && r.query == query)
        {
            Some(pos) => {
                let existing = &mut self.records[pos];
                existing.count = existing.count.saturating_add(1);
                existing.last_used_unix = now_unix;
                pos
            }
            None => {
                self.records.push(LearningRecord {
                    item_key: item_key.to_owned(),
                    query,
                    count: 1,
                    last_used_unix: now_unix,
                });
                self.records.len() - 1
            }
        };

        // 上限を超えたら 1 行だけ捨てる。回数だけで選ぶと、表が回数 2 以上の行で埋まったあとは
        // 新しい行が入った瞬間に捨てられ、何も学習しなくなる。回数を使われていない期間で割り引いた値の
        // 最も小さい行を捨て、いま記録した行は捨てない
        if self.records.len() > Self::CAP {
            let victim = self
                .records
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != touched)
                .min_by(|(_, a), (_, b)| {
                    retention(a, now_unix)
                        .total_cmp(&retention(b, now_unix))
                        .then_with(|| a.last_used_unix.cmp(&b.last_used_unix))
                })
                .map(|(i, _)| i);
            if let Some(victim) = victim {
                self.records.swap_remove(victim);
            }
        }
    }

    /// このクエリについて学習した加点。項目 ID ごとに 1 つ。
    ///
    /// クエリの前置になっている行をすべて足し合わせる。空クエリでは何も返さない
    /// （空クエリにはすべての項目が等しく関連するので、学習で順序を付けるのは
    /// 項目単位の実績の仕事）。
    pub fn usage(&self, query: &str, now_unix: i64, params: &LearningParams) -> HashMap<&str, i32> {
        let query = normalize(query);
        if query.is_empty() {
            return HashMap::new();
        }

        let mut totals: HashMap<&str, (u32, i64)> = HashMap::new();
        for record in self.records.iter().filter(|r| r.query.starts_with(&query)) {
            let entry = totals
                .entry(record.item_key.as_str())
                .or_insert((0, i64::MIN));
            entry.0 = entry.0.saturating_add(record.count);
            entry.1 = entry.1.max(record.last_used_unix);
        }
        if totals.is_empty() {
            return HashMap::new();
        }

        // このクエリでの選択が何件に散ったか。散るほど 1 件あたりの確信度が下がる
        let bucket: u64 = totals.values().map(|(count, _)| u64::from(*count)).sum();
        totals
            .into_iter()
            .map(|(key, (count, last_used))| {
                let share = f64::from(count) / bucket as f64;
                (key, score(count, last_used, share, now_unix, params))
            })
            .collect()
    }

    /// 項目 1 件の加点。**必ず `MAX_USAGE` 以下**に収める。これが崩れると防火壁が崩れる。
    ///
    /// 頻度は飽和しつつ平らにはならず、直近性は指数で減衰し、確信度は選択の散り方で下がる。
    pub fn score(
        count: u32,
        last_used_unix: i64,
        share: f64,
        now_unix: i64,
        params: &LearningParams,
    ) -> i32 {
        score(count, last_used_unix, share, now_unix, params)
    }

    /// 該当する項目の行をすべて消す（「ランキングをリセット」）。戻り値は消した件数。
    pub fn reset(&mut self, item_key: &str) -> usize {
        let before = self.records.len();
        self.records.retain(|r| r.item_key != item_key);
        before - self.records.len()
    }

    pub fn reset_all(&mut self) {
        self.records.clear();
    }

    pub fn has_records(&self, item_key: &str) -> bool {
        self.records.iter().any(|r| r.item_key == item_key)
    }

    /// 取り込む。壊れた行（空の ID / 空のクエリ / 回数 0）は捨てる。
    pub fn import(&mut self, records: Vec<LearningRecord>) {
        self.records = records
            .into_iter()
            .filter(|r| !r.item_key.is_empty() && !r.query.is_empty() && r.count > 0)
            .take(Self::CAP)
            .collect();
    }

    pub fn export(&self) -> &[LearningRecord] {
        &self.records
    }
}

/// 上限を超えたときに残す優先度。回数を、最後に使ってからの期間（30 日で半分）で割り引く。
fn retention(record: &LearningRecord, now_unix: i64) -> f64 {
    let age_days = now_unix.saturating_sub(record.last_used_unix).max(0) as f64 / 86_400.0;
    f64::from(record.count) / (1.0 + age_days / 30.0)
}

fn score(
    count: u32,
    last_used_unix: i64,
    share: f64,
    now_unix: i64,
    params: &LearningParams,
) -> i32 {
    let age_days = now_unix.saturating_sub(last_used_unix).max(0) as f64 / 86_400.0;
    let frequency = params.frequency_ceiling * (1.0 - (f64::from(count) + 1.0).powf(-0.30));
    let recency = params.recency_ceiling * (-age_days / params.recency_days).exp();
    let confidence = params.confidence_ceiling * share * (f64::from(count) / 3.0).min(1.0);
    ((frequency + recency + confidence).round() as i32).clamp(0, MAX_USAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> LearningParams {
        LearningParams::default()
    }

    #[test]
    fn a_row_is_recalled_under_every_prefix_of_its_query() {
        let mut table = LearningTable::new();
        table.record("excel", "excel", 0);
        for prefix in ["e", "ex", "exc", "exce", "excel"] {
            assert!(
                table.usage(prefix, 0, &params()).contains_key("excel"),
                "前置 {prefix} で引ける"
            );
        }
        // 前置でないクエリでは引けない
        assert!(table.usage("excelx", 0, &params()).is_empty());
        assert!(table.usage("word", 0, &params()).is_empty());
    }

    #[test]
    fn an_empty_query_learns_nothing() {
        let mut table = LearningTable::new();
        table.record("a", "abc", 0);
        assert!(table.usage("", 0, &params()).is_empty());
    }

    #[test]
    fn the_query_is_normalised_on_both_sides() {
        let mut table = LearningTable::new();
        table.record("a", "ｾｲｻﾝ", 0);
        assert!(table.usage("セイサン", 0, &params()).contains_key("a"));
        assert!(table.usage("せい", 0, &params()).contains_key("a"));
    }

    #[test]
    fn repeats_accumulate_on_one_row() {
        let mut table = LearningTable::new();
        for _ in 0..5 {
            table.record("a", "abc", 100);
        }
        assert_eq!(table.len(), 1);
        assert_eq!(table.records()[0].count, 5);
        assert_eq!(table.records()[0].last_used_unix, 100);
    }

    #[test]
    fn different_queries_are_different_rows() {
        let mut table = LearningTable::new();
        table.record("a", "abc", 0);
        table.record("a", "abd", 0);
        assert_eq!(table.len(), 2);
        // 共通の前置では両方が足し合わされる
        let both = table.usage("ab", 0, &params());
        let one = table.usage("abc", 0, &params());
        assert!(both["a"] >= one["a"], "{both:?} / {one:?}");
    }

    #[test]
    fn usage_never_exceeds_the_ceiling() {
        let mut table = LearningTable::new();
        for _ in 0..100_000 {
            table.record("a", "abc", 1_000);
        }
        assert!(table.usage("abc", 1_000, &params())["a"] <= MAX_USAGE);
    }

    #[test]
    fn confidence_falls_as_picks_spread_across_items() {
        let mut focused = LearningTable::new();
        for _ in 0..9 {
            focused.record("a", "q", 0);
        }

        let mut spread = LearningTable::new();
        for _ in 0..9 {
            spread.record("a", "q", 0);
        }
        for _ in 0..9 {
            spread.record("b", "q", 0);
        }

        // 回数は同じで、散った方が確信度の分だけ低い
        assert!(
            focused.usage("q", 0, &params())["a"] > spread.usage("q", 0, &params())["a"],
            "{:?} > {:?}",
            focused.usage("q", 0, &params()),
            spread.usage("q", 0, &params())
        );
    }

    #[test]
    fn recency_decays() {
        let mut table = LearningTable::new();
        table.record("a", "q", 0);
        let fresh = table.usage("q", 0, &params())["a"];
        let aged = table.usage("q", 90 * 86_400, &params())["a"];
        assert!(fresh > aged, "{fresh} > {aged}");
    }

    #[test]
    fn the_cap_keeps_the_most_used_rows() {
        let mut table = LearningTable::new();
        table.record("keeper", "keeper", 0);
        for _ in 0..10 {
            table.record("keeper", "keeper", 0);
        }
        for i in 0..LearningTable::CAP + 50 {
            table.record(&format!("item{i}"), &format!("q{i}"), 0);
        }
        assert_eq!(table.len(), LearningTable::CAP);
        assert!(table.has_records("keeper"), "回数の多い行が残る");
    }

    #[test]
    fn a_full_table_still_learns_new_rows() {
        let mut table = LearningTable::new();
        for i in 0..LearningTable::CAP {
            table.record(&format!("item{i}"), &format!("q{i}"), 0);
            table.record(&format!("item{i}"), &format!("q{i}"), 0);
        }
        // 表が回数 2 の行で埋まったあとでも、いま選んだ行は残り、選び続ければ育つ
        let later = 60 * 86_400;
        for _ in 0..3 {
            table.record("new", "new", later);
            assert!(table.has_records("new"));
        }
        assert_eq!(table.len(), LearningTable::CAP);
        assert!(table.usage("new", later, &params()).contains_key("new"));
    }

    #[test]
    fn overlong_queries_are_not_learned() {
        let mut table = LearningTable::new();
        let long = "a".repeat(LearningTable::QUERY_LIMIT + 1);
        table.record("a", &long, 0);
        assert!(table.is_empty());
    }

    #[test]
    fn reset_removes_only_that_item() {
        let mut table = LearningTable::new();
        table.record("a", "q", 0);
        table.record("b", "q", 0);
        assert_eq!(table.reset("a"), 1);
        assert!(!table.has_records("a"));
        assert!(table.has_records("b"));
    }

    #[test]
    fn import_drops_broken_rows() {
        let mut table = LearningTable::new();
        table.import(vec![
            LearningRecord {
                item_key: "".into(),
                query: "q".into(),
                count: 1,
                last_used_unix: 0,
            },
            LearningRecord {
                item_key: "a".into(),
                query: "".into(),
                count: 1,
                last_used_unix: 0,
            },
            LearningRecord {
                item_key: "b".into(),
                query: "q".into(),
                count: 0,
                last_used_unix: 0,
            },
            LearningRecord {
                item_key: "ok".into(),
                query: "q".into(),
                count: 2,
                last_used_unix: 0,
            },
        ]);
        assert_eq!(table.len(), 1);
        assert_eq!(table.records()[0].item_key, "ok");
    }
}
