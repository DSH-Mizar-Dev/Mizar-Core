//! UniFFI boundary. The shell sends coarse commands and reads immutable snapshots.
//! This crate must not grow view code, and the Live Activity extension must not link it.
//!
//! `dispatch` records the command. Snapshot commands also enter the mailbox, which
//! collapses one domain to its latest frame. Edge events are produced by the kernel
//! through `note_*` and are not part of the exported command list.

use std::sync::Mutex;

use mizar_runtime::{CoreEvent, DomainSnapshot, Mailbox, SnapshotDomain as RuntimeDomain};

uniffi::setup_scaffolding!();

/// Which snapshot a frame carries.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotDomain {
    /// Connection and path.
    Link,
    /// The session list.
    SessionList,
    /// Live narrative for one session.
    Narrative,
    /// The composer draft.
    Composer,
    /// Account and pairing.
    Account,
}

/// What the shell receives.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum ShellEvent {
    /// A domain snapshot.
    Snapshot {
        /// Which block of UI this is.
        domain: SnapshotDomain,
        /// Monotonic for that domain.
        revision: u64,
    },
    /// An approval the user has to answer.
    Approval {
        /// Stable id.
        id: String,
    },
    /// A question the user has to answer.
    Question {
        /// Stable id.
        id: String,
    },
    /// Work only the shell can do.
    PlatformRequest {
        /// Stable id.
        id: String,
    },
}

/// A coarse command from the shell.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum Command {
    /// Publish one domain revision into the mailbox.
    PublishSnapshot {
        /// Which block changed.
        domain: SnapshotDomain,
        /// New revision.
        revision: u64,
    },
    /// Open a direct or relay session.
    Connect {
        /// Host authority or base URL.
        authority: String,
    },
    /// Queue text for a session. Empty text is refused.
    Send {
        /// Session id.
        session_id: String,
        /// User text.
        text: String,
    },
    /// Answer an approval.
    Approval {
        /// Approval id.
        id: String,
        /// Whether the user allowed it.
        allow: bool,
    },
    /// Answer a question.
    Question {
        /// Question id.
        id: String,
        /// The user's answer.
        answer: String,
    },
    /// Stop the running turn.
    Stop {
        /// Session id.
        session_id: String,
    },
    /// Switch the engine for later turns.
    SwitchEngine {
        /// Engine id.
        engine_id: String,
    },
    /// Archive a session.
    Archive {
        /// Session id.
        session_id: String,
    },
    /// Clear the cache. Sent media stays.
    ClearCache,
    /// A push token from the shell.
    PushToken {
        /// Device token.
        token: String,
    },
    /// The result of a platform request.
    KeychainResult {
        /// Request id.
        id: String,
        /// Payload the shell read.
        payload: String,
    },
    /// A Bonjour result.
    Bonjour {
        /// Service name.
        name: String,
    },
}

/// Why a command was refused.
#[derive(uniffi::Error, Debug, thiserror::Error, PartialEq, Eq)]
pub enum FfiError {
    /// `Send` carried no text.
    #[error("the text is empty")]
    EmptyText,
}

/// The object the shell holds.
#[derive(uniffi::Object)]
pub struct CoreHandle {
    mailbox: Mutex<Mailbox>,
    recorded: Mutex<Vec<String>>,
    now_ms: Mutex<u64>,
}

#[uniffi::export]
impl CoreHandle {
    /// An empty core. The first snapshot of a domain may be polled immediately.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            mailbox: Mutex::new(Mailbox::new()),
            recorded: Mutex::new(Vec::new()),
            now_ms: Mutex::new(0),
        }
    }

    /// Apply one command. Snapshot commands enter the mailbox at the core clock.
    pub fn dispatch(&self, command: Command) -> Result<(), FfiError> {
        match &command {
            Command::Send { text, .. } if text.is_empty() => return Err(FfiError::EmptyText),
            Command::PublishSnapshot { domain, revision } => {
                let now_ms = *lock(&self.now_ms);
                lock(&self.mailbox).push_snapshot(
                    now_ms,
                    DomainSnapshot {
                        domain: to_runtime(*domain),
                        revision: *revision,
                    },
                );
            }
            _ => {}
        }
        lock(&self.recorded).push(record(&command));
        Ok(())
    }

    /// Advance the clock and return every event that is ready.
    pub fn poll(&self, now_ms: u64) -> Vec<ShellEvent> {
        *lock(&self.now_ms) = now_ms;
        let mut mailbox = lock(&self.mailbox);
        mailbox.poll(now_ms);
        let mut events = Vec::new();
        while let Some(event) = mailbox.pop() {
            events.push(from_runtime(event));
        }
        events
    }

    /// Snapshots that never reached the shell.
    pub fn dropped_snapshots(&self) -> u64 {
        lock(&self.mailbox).dropped_snapshots()
    }

    /// Commands accepted so far, in order. Empty sends are absent.
    pub fn recorded(&self) -> Vec<String> {
        lock(&self.recorded).clone()
    }
}

impl Default for CoreHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreHandle {
    /// Queue an approval the shell must answer. Not a command.
    pub fn note_approval(&self, id: impl Into<String>) {
        lock(&self.mailbox).push_approval(id);
    }

    /// Queue a question the shell must answer.
    pub fn note_question(&self, id: impl Into<String>) {
        lock(&self.mailbox).push_question(id);
    }

    /// Queue a platform request.
    pub fn note_platform_request(&self, id: impl Into<String>) {
        lock(&self.mailbox).push_platform_request(id);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn to_runtime(domain: SnapshotDomain) -> RuntimeDomain {
    match domain {
        SnapshotDomain::Link => RuntimeDomain::Link,
        SnapshotDomain::SessionList => RuntimeDomain::SessionList,
        SnapshotDomain::Narrative => RuntimeDomain::Narrative,
        SnapshotDomain::Composer => RuntimeDomain::Composer,
        SnapshotDomain::Account => RuntimeDomain::Account,
    }
}

fn from_runtime(event: CoreEvent) -> ShellEvent {
    match event {
        CoreEvent::Snapshot(snapshot) => ShellEvent::Snapshot {
            domain: from_domain(snapshot.domain),
            revision: snapshot.revision,
        },
        CoreEvent::Approval { id } => ShellEvent::Approval { id },
        CoreEvent::Question { id } => ShellEvent::Question { id },
        CoreEvent::PlatformRequest { id } => ShellEvent::PlatformRequest { id },
    }
}

fn from_domain(domain: RuntimeDomain) -> SnapshotDomain {
    match domain {
        RuntimeDomain::Link => SnapshotDomain::Link,
        RuntimeDomain::SessionList => SnapshotDomain::SessionList,
        RuntimeDomain::Narrative => SnapshotDomain::Narrative,
        RuntimeDomain::Composer => SnapshotDomain::Composer,
        RuntimeDomain::Account => SnapshotDomain::Account,
    }
}

fn record(command: &Command) -> String {
    match command {
        Command::PublishSnapshot { domain, revision } => {
            format!("snapshot:{domain:?}:{revision}")
        }
        Command::Connect { authority } => format!("connect:{authority}"),
        Command::Send { session_id, text } => format!("send:{session_id}:{text}"),
        Command::Approval { id, allow } => format!("approval:{id}:{allow}"),
        Command::Question { id, answer } => format!("question:{id}:{answer}"),
        Command::Stop { session_id } => format!("stop:{session_id}"),
        Command::SwitchEngine { engine_id } => format!("engine:{engine_id}"),
        Command::Archive { session_id } => format!("archive:{session_id}"),
        Command::ClearCache => "clear-cache".to_string(),
        Command::PushToken { token } => format!("push:{token}"),
        Command::KeychainResult { id, payload } => format!("keychain:{id}:{payload}"),
        Command::Bonjour { name } => format!("bonjour:{name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, CoreHandle, FfiError, ShellEvent, SnapshotDomain};

    #[test]
    fn a_second_snapshot_collapses_and_an_empty_send_is_refused() {
        let core = CoreHandle::new();
        core.dispatch(Command::PublishSnapshot {
            domain: SnapshotDomain::Narrative,
            revision: 1,
        })
        .unwrap();
        core.dispatch(Command::PublishSnapshot {
            domain: SnapshotDomain::Narrative,
            revision: 2,
        })
        .unwrap();
        let events = core.poll(0);
        assert_eq!(
            events,
            vec![ShellEvent::Snapshot {
                domain: SnapshotDomain::Narrative,
                revision: 2,
            }]
        );
        assert_eq!(core.dropped_snapshots(), 1);
        assert_eq!(
            core.dispatch(Command::Send {
                session_id: "s".to_string(),
                text: String::new(),
            }),
            Err(FfiError::EmptyText)
        );
        core.dispatch(Command::Send {
            session_id: "s".to_string(),
            text: "hi".to_string(),
        })
        .unwrap();
        core.note_approval("a1");
        assert_eq!(
            core.poll(1),
            vec![ShellEvent::Approval {
                id: "a1".to_string()
            }]
        );
        let sends: Vec<String> = core
            .recorded()
            .into_iter()
            .filter(|line| line.starts_with("send:"))
            .collect();
        assert_eq!(sends, vec!["send:s:hi".to_string()]);
    }
}
