//! UniFFI boundary. The shell sends coarse commands and reads immutable snapshots.
//! This crate must not grow view code, and the Live Activity extension must not link it.
//!
//! The scaffolding crate is present so a later slice can fill `src/` without adding
//! a new `Cargo.toml` (that file's `version` line is rejected by the workspace hook).

/// Placeholder until the binding slice replaces the Swift and Kotlin business cores.
pub fn slice_pending() -> &'static str {
    "ffi"
}
