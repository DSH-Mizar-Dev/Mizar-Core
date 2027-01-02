//! Coarse link-watchdog state owner for the shell.
//!
//! The shell still owns the timer task, the connection object and the ping
//! timeout. This object owns the miss count, the running gate and the drop
//! decision, ported from `LinkWatchdogCoordinator`.

use std::sync::Mutex;

use mizar_runtime::{LinkWatchdog, ProbeDisposition, PROBE_TIMEOUT_MS, WATCHDOG_INTERVAL_MS};

/// What one probe result means for the socket the shell is watching.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum WatchdogDecision {
    /// The answer still belongs to the current socket and it answered.
    KeepGoing,
    /// The answer was for a replaced socket or a closed tick gate.
    Ignored,
    /// The miss budget is spent. The shell drops that socket and logs the
    /// runtime's `DROP_LOG` line.
    Drop,
}

/// The link watchdog's state machine.
#[derive(uniffi::Object)]
pub struct LinkWatchdogCore {
    inner: Mutex<LinkWatchdog>,
}

#[uniffi::export]
impl LinkWatchdogCore {
    /// A stopped watchdog with no partial miss sequence.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(LinkWatchdog::new()),
        }
    }

    /// Whether a watchdog is currently running.
    pub fn is_running(&self) -> bool {
        lock(&self.inner).is_running()
    }

    /// Consecutive unanswered probes on the current socket.
    pub fn miss_count(&self) -> u32 {
        lock(&self.inner).miss_count()
    }

    /// Misses needed before a local or remote route is dropped.
    pub fn misses_needed(&self, local_route: bool) -> u32 {
        LinkWatchdog::misses_needed(local_route)
    }

    /// Probe period in milliseconds.
    pub fn interval_ms(&self) -> u64 {
        WATCHDOG_INTERVAL_MS
    }

    /// Per-probe deadline in milliseconds.
    pub fn probe_timeout_ms(&self) -> u64 {
        PROBE_TIMEOUT_MS
    }

    /// Log line for the shell to record when the budget is spent.
    pub fn drop_log(&self) -> String {
        mizar_runtime::DROP_LOG.to_string()
    }

    /// Replace the watchdog for the current socket. Returns whether it started.
    pub fn start(&self, app_active: bool, has_connection: bool) -> bool {
        lock(&self.inner).start(app_active, has_connection)
    }

    /// Stop the watchdog and clear any partial miss sequence.
    pub fn stop(&self) {
        lock(&self.inner).stop();
    }

    /// Whether this tick should send a probe. A closed gate ends the loop.
    pub fn tick_gate(&self, app_active: bool, reconnecting: bool, has_connection: bool) -> bool {
        lock(&self.inner).tick_gate(app_active, reconnecting, has_connection)
    }

    /// Record one probe issued for `still_current`.
    pub fn on_probe(
        &self,
        still_current: bool,
        answered: bool,
        local_route: bool,
    ) -> WatchdogDecision {
        match lock(&self.inner).on_probe(still_current, answered, local_route) {
            ProbeDisposition::Continue => WatchdogDecision::KeepGoing,
            ProbeDisposition::Ignored => WatchdogDecision::Ignored,
            ProbeDisposition::Drop => WatchdogDecision::Drop,
        }
    }
}

impl Default for LinkWatchdogCore {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_route_drops_after_one_miss_and_remote_after_two() {
        let watchdog = LinkWatchdogCore::new();
        assert!(watchdog.start(true, true));
        assert_eq!(watchdog.interval_ms(), 5_000);
        assert_eq!(watchdog.probe_timeout_ms(), 3_000);
        assert_eq!(watchdog.on_probe(true, false, true), WatchdogDecision::Drop);
        assert!(!watchdog.is_running());
        assert_eq!(watchdog.miss_count(), 0);

        assert!(watchdog.start(true, true));
        assert_eq!(
            watchdog.on_probe(true, false, false),
            WatchdogDecision::KeepGoing
        );
        assert_eq!(watchdog.miss_count(), 1);
        assert_eq!(
            watchdog.on_probe(true, true, false),
            WatchdogDecision::KeepGoing
        );
        assert_eq!(watchdog.miss_count(), 0);
        assert_eq!(
            watchdog.on_probe(true, false, false),
            WatchdogDecision::KeepGoing
        );
        assert_eq!(
            watchdog.on_probe(true, false, false),
            WatchdogDecision::Drop
        );
    }

    #[test]
    fn failed_gates_and_stale_answers_do_not_drop_the_wrong_socket() {
        let watchdog = LinkWatchdogCore::new();
        assert!(!watchdog.start(false, true));
        assert!(!watchdog.is_running());
        assert!(watchdog.start(true, true));
        assert_eq!(
            watchdog.on_probe(false, false, true),
            WatchdogDecision::Ignored
        );
        assert!(!watchdog.is_running());
        assert!(watchdog.start(true, true));
        assert!(!watchdog.tick_gate(false, false, true));
        assert!(!watchdog.is_running());
        watchdog.stop();
        assert_eq!(watchdog.miss_count(), 0);
    }
}
