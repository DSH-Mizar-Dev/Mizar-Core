//! Whether the foreground should keep asking, decided without a clock.
//!
//! Port of `RunningPoll.swift`. One poll task exists while a session list row
//! is running, the open conversation holds an unfinished turn, or a prompt was
//! just accepted — and only while the app is on screen. A later observation
//! that still wants the poll does not restart it.

/// How long between ticks on a relayed link.
pub const INTERVAL_MS: u64 = 10_000;
/// How long between ticks on a local-network link.
pub const LOCAL_INTERVAL_MS: u64 = 3_000;
/// How long between ticks while a prompt is held for the end of a turn.
pub const HELD_PROMPT_INTERVAL_MS: u64 = 3_000;

/// What the caller should do to its one poll task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollAction {
    Start,
    Stop,
    None,
}

/// The fields `RunningPoll.markingSessionRunning` copies.
///
/// Later session slices own the full row. This value is only the list entry
/// the poll decision is allowed to mark.
#[derive(Clone, Debug, PartialEq)]
pub struct PollSession {
    pub session_id: String,
    pub updated_at: f64,
    pub running: bool,
    pub blank: bool,
    pub agent_available: bool,
    pub cwd: Option<String>,
    pub parent_session_id: Option<String>,
    pub origin: Option<String>,
}

impl PollSession {
    pub fn new(session_id: impl Into<String>, running: bool) -> Self {
        let session_id = session_id.into();
        Self {
            cwd: Some(format!("/Users/you/projects/{session_id}")),
            session_id,
            updated_at: 1_800_000_000_000.0,
            running,
            blank: false,
            agent_available: true,
            parent_session_id: None,
            origin: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunningPoll {
    is_polling: bool,
}

impl RunningPoll {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_polling(&self) -> bool {
        self.is_polling
    }

    pub fn should_poll(
        any_session_running: bool,
        conversation_turn_is_running: bool,
        app_is_active: bool,
    ) -> bool {
        (any_session_running || conversation_turn_is_running) && app_is_active
    }

    pub fn observe(
        &mut self,
        any_session_running: bool,
        conversation_turn_is_running: bool,
        app_is_active: bool,
    ) -> PollAction {
        let wanted = Self::should_poll(
            any_session_running,
            conversation_turn_is_running,
            app_is_active,
        );
        match (wanted, self.is_polling) {
            (true, false) => {
                self.is_polling = true;
                PollAction::Start
            }
            (false, true) => {
                self.is_polling = false;
                PollAction::Stop
            }
            _ => PollAction::None,
        }
    }

    pub fn marking_session_running(sessions: &[PollSession], session_id: &str) -> Vec<PollSession> {
        let Some(index) = sessions.iter().position(|row| row.session_id == session_id) else {
            return sessions.to_vec();
        };
        if sessions[index].running {
            return sessions.to_vec();
        }
        let mut marked = sessions.to_vec();
        marked[index].running = true;
        marked
    }

    pub fn any_session_running(sessions: &[PollSession]) -> bool {
        sessions.iter().any(|row| row.running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_is_ten_seconds() {
        assert_eq!(INTERVAL_MS, 10_000);
        assert_eq!(LOCAL_INTERVAL_MS, 3_000);
        assert_eq!(HELD_PROMPT_INTERVAL_MS, 3_000);
    }

    #[test]
    fn nothing_running_does_not_start() {
        let mut poll = RunningPoll::new();
        assert_eq!(poll.observe(false, false, true), PollAction::None);
        assert!(!poll.is_polling());
    }

    #[test]
    fn starts_once() {
        let mut poll = RunningPoll::new();
        assert_eq!(poll.observe(true, false, true), PollAction::Start);
        assert!(poll.is_polling());
        assert_eq!(poll.observe(true, false, true), PollAction::None);
        assert_eq!(poll.observe(true, false, true), PollAction::None);
        assert!(poll.is_polling());
    }

    #[test]
    fn stops_when_nothing_runs() {
        let mut poll = RunningPoll::new();
        let _ = poll.observe(true, false, true);
        assert_eq!(poll.observe(false, false, true), PollAction::Stop);
        assert!(!poll.is_polling());
        assert_eq!(poll.observe(false, false, true), PollAction::None);
        assert!(!poll.is_polling());
    }

    #[test]
    fn inactive_phone_does_not_poll() {
        let mut idle = RunningPoll::new();
        assert_eq!(idle.observe(true, false, false), PollAction::None);
        assert!(!idle.is_polling());

        let mut polling = RunningPoll::new();
        let _ = polling.observe(true, false, true);
        assert_eq!(polling.observe(true, false, false), PollAction::Stop);
        assert!(!polling.is_polling());
    }

    #[test]
    fn running_row_starts_it() {
        assert!(!RunningPoll::any_session_running(&[]));
        assert!(!RunningPoll::any_session_running(&[PollSession::new(
            "a", false
        )]));
        assert!(RunningPoll::any_session_running(&[
            PollSession::new("a", false),
            PollSession::new("b", true),
        ]));
        assert!(!RunningPoll::any_session_running(&[
            PollSession::new("a", false),
            PollSession::new("b", false),
        ]));
    }

    #[test]
    fn conversation_running_starts_it() {
        let mut poll = RunningPoll::new();
        assert_eq!(poll.observe(false, true, true), PollAction::Start);
        assert!(poll.is_polling());
        assert_eq!(poll.observe(false, true, true), PollAction::None);
        assert_eq!(poll.observe(true, false, true), PollAction::None);
        assert!(poll.is_polling());
    }

    #[test]
    fn conversation_end_stops_it() {
        let mut poll = RunningPoll::new();
        let _ = poll.observe(false, true, true);
        assert_eq!(poll.observe(false, false, true), PollAction::Stop);
        assert!(!poll.is_polling());
        assert_eq!(poll.observe(false, false, true), PollAction::None);
    }

    #[test]
    fn conversation_cannot_start_in_background() {
        let mut poll = RunningPoll::new();
        assert_eq!(poll.observe(false, true, false), PollAction::None);
        assert!(!poll.is_polling());
        assert!(!RunningPoll::should_poll(false, true, false));
    }

    #[test]
    fn send_marks_the_row() {
        let stopped = vec![PollSession::new("a", false), PollSession::new("b", false)];
        let marked = RunningPoll::marking_session_running(&stopped, "b");
        assert_eq!(marked.len(), stopped.len());
        assert!(marked
            .iter()
            .any(|row| row.session_id == "b" && row.running));
        assert!(marked
            .iter()
            .any(|row| row.session_id == "a" && !row.running));
        assert_eq!(marked[1].cwd.as_deref(), Some("/Users/you/projects/b"));
        assert!(RunningPoll::any_session_running(&marked));
        let mut poll = RunningPoll::new();
        assert_eq!(
            poll.observe(RunningPoll::any_session_running(&marked), false, true),
            PollAction::Start
        );
        assert_eq!(RunningPoll::marking_session_running(&marked, "b"), marked);
        assert_eq!(
            RunningPoll::marking_session_running(&marked, "missing"),
            marked
        );
    }

    #[test]
    fn both_conditions_are_required() {
        assert!(RunningPoll::should_poll(true, false, true));
        assert!(!RunningPoll::should_poll(true, false, false));
        assert!(!RunningPoll::should_poll(false, false, true));
        assert!(!RunningPoll::should_poll(false, false, false));
        let mut poll = RunningPoll::new();
        assert_eq!(poll.observe(true, false, true), PollAction::Start);
    }
}
