//! Friday Search Core。
//!
//! 構成:
//! - `index`: 検索対象の保持（純粋なデータ構造。登録フォルダ単位で差し替え可能）
//! - `crawler`: 登録フォルダの走査（I/O）
//! - `relevance`: 関連度（役割付きエイリアス × 一致段階のセル表。純粋。ADR-0011）
//! - `learning`: クエリ単位の学習ランキング（純粋。ADR-0011）
//! - `naming`: 命名手段からエイリアス列への変換（純粋）
//! - `text`: 索引を持たない画面の「ゆるい一致」（UTF-16 のまま畳んで照合する。純粋。ADR-0099）
//! - `query` / `syntax`: 検索式の解析（Everything 互換の演算子・関数）と述語の評価（純粋。ADR-0013 / ADR-0132）
//! - `ranking`: スコアリング（I/O を持たない純粋関数。現在時刻は引数で受け取る）

pub mod content;
pub mod crawler;
pub mod index;
pub mod learning;
pub mod naming;
pub mod query;
pub mod ranking;
pub mod relevance;
pub mod syntax;
pub mod text;

pub mod incremental;

pub mod profile;
