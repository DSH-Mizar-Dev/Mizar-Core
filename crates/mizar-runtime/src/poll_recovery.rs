//! When a poll that cannot read should stop asking and rebuild the socket.
//!
//! Port of `PollRecovery.swift`. Nothing here sleeps. Two connection-shaped
//! failures earn one attempt, attempts are 30 seconds apart, and a missing
//! socket is due immediately unless an attempt is still inside that window.
//! An answered tick clears the failure count and leaves the rate-limit stamp.

/// Consecutive connection-shaped failures that earn one reconnect attempt.
pub const FAILURES_BEFORE_RECONNECT: u32 = 2;

/// Shortest gap between two attempts.
pub const MINIMUM_INTERVAL_MS: u64 = 30_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollRecovery {
    consecutive_failures: u32,
    last_attempt_ms: Option<u64>,
}

impl PollRecovery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
    }

    pub fn record_failure(&mut self) {
        self.consecutive_failures += 1;
    }

    /// Whether the next tick should try to rebuild the socket.
    ///
    /// `now_ms` is a monotonic millisecond reading chosen by the caller.
    pub fn reconnect_is_due(&self, connection_missing: bool, now_ms: u64) -> bool {
        if !connection_missing && self.consecutive_failures < FAILURES_BEFORE_RECONNECT {
            return false;
        }
        match self.last_attempt_ms {
            None => true,
            Some(last) => now_ms.saturating_sub(last) >= MINIMUM_INTERVAL_MS,
        }
    }

    pub fn note_attempt(&mut self, now_ms: u64) {
        self.last_attempt_ms = Some(now_ms);
    }

    pub fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.last_attempt_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_000_000;

    #[test]
    fn one_failure_waits() {
        let mut recovery = PollRecovery::new();
        recovery.record_failure();
        assert!(!recovery.reconnect_is_due(false, START));
    }

    #[test]
    fn two_failures_ask_for_reconnect() {
        let mut recovery = PollRecovery::new();
        recovery.record_failure();
        recovery.record_failure();
        assert!(recovery.reconnect_is_due(false, START));
    }

    #[test]
    fn missing_socket_is_immediate() {
        let recovery = PollRecovery::new();
        assert!(recovery.reconnect_is_due(true, START));
    }

    #[test]
    fn attempts_are_rate_limited() {
        let mut recovery = PollRecovery::new();
        recovery.record_failure();
        recovery.record_failure();
        recovery.note_attempt(START);
        assert!(!recovery.reconnect_is_due(false, START + 29_000));
        assert!(recovery.reconnect_is_due(false, START + 30_000));
    }

    #[test]
    fn missing_socket_is_rate_limited_too() {
        let mut recovery = PollRecovery::new();
        recovery.note_attempt(START);
        assert!(!recovery.reconnect_is_due(true, START + 10_000));
        assert!(recovery.reconnect_is_due(true, START + 30_000));
    }

    #[test]
    fn success_resets_the_count() {
        let mut recovery = PollRecovery::new();
        recovery.record_failure();
        recovery.record_failure();
        recovery.record_success();
        assert_eq!(recovery.failures(), 0);
        assert!(!recovery.reconnect_is_due(false, START));
    }

    #[test]
    fn reset_clears_everything() {
        let mut recovery = PollRecovery::new();
        recovery.record_failure();
        recovery.record_failure();
        recovery.note_attempt(START);
        recovery.reset();
        assert_eq!(recovery.failures(), 0);
        assert!(recovery.reconnect_is_due(true, START));
    }
}
