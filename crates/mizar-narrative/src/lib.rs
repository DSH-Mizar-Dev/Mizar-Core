//! Narrative state machines. Slice S1 fills this crate from the iOS 1.0.4 reducer.
//!
//! The crate exists in the initial workspace so later commits do not add a
//! `Cargo.toml` (the workspace pre-commit hook treats any new `version` line as
//! an app version bump).

/// Placeholder until the narrative slice lands. Callers must not treat this as behavior.
pub fn slice_pending() -> &'static str {
    "narrative"
}
