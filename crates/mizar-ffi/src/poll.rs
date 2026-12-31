//! Stateful foreground-poll and poll-recovery decisions for the shell.
//!
//! The shell still owns the timer task and the connection; this only holds the
//! small state machines ported from `RunningPoll.swift` and `PollRecovery.swift`.

use std::sync::Mutex;

use mizar_runtime::{PollAction, PollRecovery, RunningPoll};

/// What the caller should do to its one poll task.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum PollDecision {
    /// Start the task.
    Start,
    /// Cancel the task.
    Stop,
    /// Already in the right state.
    None,
}

/// The running-poll state machine.
#[derive(uniffi::Object)]
pub struct RunningPollCore {
    inner: Mutex<RunningPoll>,
}

#[uniffi::export]
impl RunningPollCore {
    /// A poll that is not running.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RunningPoll::new()),
        }
    }

    /// Whether a poll task is up.
    pub fn is_polling(&self) -> bool {
        lock(&self.inner).is_polling()
    }

    /// How long between ticks on a relayed link, in milliseconds.
    pub fn interval_ms(&self) -> u64 {
        mizar_runtime::INTERVAL_MS
    }

    /// How long between ticks on a local-network link, in milliseconds.
    pub fn local_interval_ms(&self) -> u64 {
        mizar_runtime::LOCAL_INTERVAL_MS
    }

    /// How long between ticks while a prompt is held, in milliseconds.
    pub fn held_prompt_interval_ms(&self) -> u64 {
        mizar_runtime::HELD_PROMPT_INTERVAL_MS
    }

    /// Whether a poll is wanted at all.
    pub fn should_poll(
        &self,
        any_session_running: bool,
        conversation_turn_is_running: bool,
        app_is_active: bool,
    ) -> bool {
        RunningPoll::should_poll(
            any_session_running,
            conversation_turn_is_running,
            app_is_active,
        )
    }

    /// Apply one observation and return the task transition.
    pub fn observe(
        &self,
        any_session_running: bool,
        conversation_turn_is_running: bool,
        app_is_active: bool,
    ) -> PollDecision {
        match lock(&self.inner).observe(
            any_session_running,
            conversation_turn_is_running,
            app_is_active,
        ) {
            PollAction::Start => PollDecision::Start,
            PollAction::Stop => PollDecision::Stop,
            PollAction::None => PollDecision::None,
        }
    }

    /// Index of the row a send marks running, or `-1` when none changes.
    pub fn mark_index(
        &self,
        session_ids: Vec<String>,
        running: Vec<bool>,
        session_id: String,
    ) -> i64 {
        let len = session_ids.len().min(running.len());
        for index in 0..len {
            if session_ids[index] == session_id {
                return if running[index] { -1 } else { index as i64 };
            }
        }
        -1
    }

    /// Whether any row says a turn is running.
    pub fn any_running(&self, running: Vec<bool>) -> bool {
        running.into_iter().any(|flag| flag)
    }
}

impl Default for RunningPollCore {
    fn default() -> Self {
        Self::new()
    }
}

/// When a failing poll should rebuild the socket.
#[derive(uniffi::Object)]
pub struct PollRecoveryCore {
    inner: Mutex<PollRecovery>,
}

#[uniffi::export]
impl PollRecoveryCore {
    /// No failures, no previous attempt.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(PollRecovery::new()),
        }
    }

    /// Consecutive connection-shaped failures.
    pub fn failures(&self) -> u32 {
        lock(&self.inner).failures()
    }

    /// Record an answered tick.
    pub fn record_success(&self) {
        lock(&self.inner).record_success();
    }

    /// Record a failure a fresh socket could fix.
    pub fn record_failure(&self) {
        lock(&self.inner).record_failure();
    }

    /// Whether the next tick should try to rebuild the socket.
    pub fn reconnect_is_due(&self, connection_missing: bool, now_ms: u64) -> bool {
        lock(&self.inner).reconnect_is_due(connection_missing, now_ms)
    }

    /// Remember that an attempt started at `now_ms`.
    pub fn note_attempt(&self, now_ms: u64) {
        lock(&self.inner).note_attempt(now_ms);
    }

    /// Forget the failure count and the rate-limit stamp.
    pub fn reset(&self) {
        lock(&self.inner).reset();
    }
}

impl Default for PollRecoveryCore {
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
    fn running_poll_state_machine() {
        let poll = RunningPollCore::new();
        assert!(!poll.is_polling());
        assert_eq!(poll.interval_ms(), 10_000);
        assert_eq!(poll.local_interval_ms(), 3_000);
        assert_eq!(poll.held_prompt_interval_ms(), 3_000);
        assert_eq!(poll.observe(false, false, true), PollDecision::None);
        assert_eq!(poll.observe(true, false, true), PollDecision::Start);
        assert!(poll.is_polling());
        assert_eq!(poll.observe(true, false, true), PollDecision::None);
        assert_eq!(poll.observe(true, false, false), PollDecision::Stop);
        assert!(!poll.is_polling());
        assert_eq!(poll.observe(false, true, true), PollDecision::Start);
    }

    #[test]
    fn marking_index_keeps_payloads_to_the_caller() {
        let poll = RunningPollCore::new();
        let ids = vec!["a".to_string(), "b".to_string()];
        let flags = vec![false, false];
        assert_eq!(poll.mark_index(ids.clone(), flags.clone(), "b".into()), 1);
        assert_eq!(
            poll.mark_index(ids.clone(), flags.clone(), "missing".into()),
            -1
        );
        assert_eq!(poll.mark_index(ids.clone(), flags.clone(), "a".into()), 0);
        assert_eq!(
            poll.mark_index(ids.clone(), vec![true, false], "a".into()),
            -1
        );
        assert!(poll.any_running(vec![false, true]));
        assert!(!poll.any_running(vec![false, false]));
    }

    #[test]
    fn recovery_rate_limits_and_resets() {
        let recovery = PollRecoveryCore::new();
        assert!(recovery.reconnect_is_due(true, 1_000));
        recovery.record_failure();
        assert!(!recovery.reconnect_is_due(false, 1_000));
        recovery.record_failure();
        assert_eq!(recovery.failures(), 2);
        assert!(recovery.reconnect_is_due(false, 1_000));
        recovery.note_attempt(1_000);
        assert!(!recovery.reconnect_is_due(false, 30_999));
        assert!(recovery.reconnect_is_due(false, 31_000));
        recovery.record_success();
        assert_eq!(recovery.failures(), 0);
        recovery.reset();
        assert!(recovery.reconnect_is_due(true, 31_500));
    }
}
