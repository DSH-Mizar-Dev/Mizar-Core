//! Orchestrator. Later slices own reconnect, watchdog, routing, and the UniFFI command loop.
//!
//! Shells never call the lower crates for business decisions once this facade exists.
//! Platform capabilities (keychain, push token, StoreKit, Bonjour results) arrive as inputs.

/// Placeholder until the runtime slice lands.
pub fn slice_pending() -> &'static str {
    "runtime"
}
