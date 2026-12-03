//! Friday Core — pure Rust domain models, state machines, calculator/color parser,
//! typed backend service contracts, and deterministic Phase 2 mock backend.
//!
//! Strictly independent of Rune UI and Win32 APIs.

#![forbid(unsafe_code)]

pub mod ai_actions;
#[cfg(feature = "bench")]
pub mod bench;
pub mod calculator;
pub mod file_search;
pub mod mock;
pub mod models;
pub mod navigation;
pub mod note_editing;
pub mod note_title;
pub mod notes;
pub mod palette;
pub mod placement;
pub mod services;
pub mod settings;
pub mod template;
pub mod tile_sizing;
pub mod window_layout;
pub mod window_switch;
