//! UniFFI boundary. The shell sends coarse commands and reads immutable snapshots.
//! This crate must not grow view code, and the Live Activity extension must not link it.
//!
//! `dispatch` records the command. Snapshot commands enter the mailbox, which
//! collapses one domain to its latest frame. `Connect` drives the runtime pump:
//! the shell opens the dial URL and sends the queued text, then delivers inbound
//! frames back. Edge events are produced by the kernel through `note_*` and are
//! not part of the exported command list.

mod bridge;

use std::sync::{Arc, Mutex};

use mizar_runtime::{
    Configuration, ConnectFailure, Connection, CoreEvent, DomainSnapshot, Mailbox,
    SnapshotDomain as RuntimeDomain,
};

use crate::bridge::{BridgeOut, BridgeQueue, BridgeSocket};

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
    /// Open this WebSocket. The pump does not dial.
    Dial {
        /// `ws://` or `wss://` URL.
        url: String,
    },
    /// Text the shell must send on the socket it opened.
    Outbound {
        /// One Mizar frame.
        text: String,
    },
    /// The pump stopped. The shell closes its socket.
    Hangup,
    /// The link failed before or after the dial.
    LinkFailed {
        /// Stable code.
        code: String,
        /// Sentence the shell may show.
        message: String,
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
    /// Open a direct session. The shell performs the dial.
    Connect {
        /// Host authority, `host:port`.
        authority: String,
        /// Device token inside hello. Not a relay header.
        token: String,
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
    /// One text frame the shell read from the socket.
    SocketText {
        /// Server frame JSON.
        text: String,
    },
    /// One binary frame the shell read from the socket.
    SocketBinary {
        /// Frame bytes.
        bytes: Vec<u8>,
    },
    /// The peer closed the socket. An empty reason is a close with no reason.
    SocketClosed {
        /// Close reason, or empty.
        reason: String,
    },
}

/// Why a command was refused.
#[derive(uniffi::Error, Debug, thiserror::Error, PartialEq, Eq)]
pub enum FfiError {
    /// `Send` carried no text.
    #[error("the text is empty")]
    EmptyText,
    /// `begin_call` ran before a welcome, or the socket was gone.
    #[error("the link is not open")]
    NotOpen,
    /// `begin_call` was given payload text that is not JSON.
    #[error("the payload is not json")]
    BadPayload,
}

/// A request the shell asked the pump to send.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum CallState {
    /// The host has not answered.
    Pending,
    /// The host answered. `null` is an empty result.
    Ready {
        /// JSON text of the result.
        json: String,
    },
    /// The host rejected the call, or it timed out.
    Failed {
        /// Stable code.
        code: String,
        /// Sentence the shell may show.
        message: String,
    },
}

/// The object the shell holds.
#[derive(uniffi::Object)]
pub struct CoreHandle {
    mailbox: Mutex<Mailbox>,
    recorded: Mutex<Vec<String>>,
    now_ms: Mutex<u64>,
    pending: Mutex<Vec<ShellEvent>>,
    link: Mutex<Option<Link>>,
    link_revision: Mutex<u64>,
}

struct Link {
    connection: Connection<BridgeSocket>,
    bridge: Arc<Mutex<BridgeQueue>>,
    phase: &'static str,
}

// SAFETY: `BridgeSocket` holds only `Arc<Mutex<_>>`. The factory closes over
// that same `Arc`. Both are `Send`, and the connection state is plain data.
unsafe impl Send for Link {}

#[uniffi::export]
impl CoreHandle {
    /// An empty core. The first snapshot of a domain may be polled immediately.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            mailbox: Mutex::new(Mailbox::new()),
            recorded: Mutex::new(Vec::new()),
            now_ms: Mutex::new(0),
            pending: Mutex::new(Vec::new()),
            link: Mutex::new(None),
            link_revision: Mutex::new(0),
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
            Command::Connect { authority, token } => self.open_link(authority, token),
            Command::SocketText { text } => self.deliver_text(text),
            Command::SocketBinary { bytes } => self.deliver_binary(bytes),
            Command::SocketClosed { reason } => self.deliver_close(reason),
            _ => {}
        }
        lock(&self.recorded).push(record(&command));
        Ok(())
    }

    /// Advance the clock and return every event that is ready.
    pub fn poll(&self, now_ms: u64) -> Vec<ShellEvent> {
        *lock(&self.now_ms) = now_ms;
        {
            let mut link = lock(&self.link);
            if let Some(link) = link.as_mut() {
                if let Err(error) = link
                    .connection
                    .poll(i64::try_from(now_ms).unwrap_or(i64::MAX))
                {
                    lock(&self.pending).push(failed_event(&error));
                }
                self.observe_phase(link);
            }
        }
        let mut events = std::mem::take(&mut *lock(&self.pending));
        let mut mailbox = lock(&self.mailbox);
        mailbox.poll(now_ms);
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

    /// Send one request on the open link. The shell transmits the queued frame.
    ///
    /// An empty `payload_json` omits the payload. Any other text must be JSON.
    pub fn begin_call(&self, method: String, payload_json: String) -> Result<String, FfiError> {
        let payload = if payload_json.is_empty() {
            None
        } else {
            Some(mizar_protocol::parse_json(&payload_json).map_err(|_| FfiError::BadPayload)?)
        };
        let now_ms = *lock(&self.now_ms);
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return Err(FfiError::NotOpen);
        };
        if link.connection.welcome().is_none() {
            return Err(FfiError::NotOpen);
        }
        let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
        let id = link
            .connection
            .begin_request(&method, payload, now)
            .map_err(|_| FfiError::NotOpen)?;
        self.take_outbound(link);
        Ok(id)
    }

    /// The answer for `id`, once. Pending stays pending.
    pub fn take_call(&self, id: String) -> CallState {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return CallState::Failed {
                code: "NOT_OPEN".to_string(),
                message: "the link is not open".to_string(),
            };
        };
        match link.connection.take_request(&id) {
            Some(Ok(Some(value))) => CallState::Ready {
                json: value.to_json(),
            },
            Some(Ok(None)) => CallState::Ready {
                json: "null".to_string(),
            },
            Some(Err(error)) => CallState::Failed {
                code: error.code,
                message: error.message,
            },
            None => CallState::Pending,
        }
    }
}

impl Default for CoreHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreHandle {
    fn open_link(&self, authority: &str, token: &str) {
        let now_ms = *lock(&self.now_ms);
        let mut slot = lock(&self.link);
        if slot.is_none() {
            let bridge = Arc::new(Mutex::new(BridgeQueue::default()));
            let queue = Arc::clone(&bridge);
            let connection =
                Connection::new(Configuration::new(token).authority(authority), move || {
                    BridgeSocket {
                        queue: Arc::clone(&queue),
                    }
                });
            *slot = Some(Link {
                connection,
                bridge,
                phase: "",
            });
        }
        let link = slot.as_mut().expect("link was just installed");
        let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
        if let Err(error) = link.connection.connect(now) {
            lock(&self.pending).push(failed_event(&error));
        }
        self.take_outbound(link);
        self.observe_phase(link);
    }

    fn deliver_text(&self, text: &str) {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return;
        };
        link.connection.receive_text(text);
        self.observe_phase(link);
    }

    fn deliver_binary(&self, bytes: &[u8]) {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return;
        };
        link.connection.receive_binary(bytes);
        self.observe_phase(link);
    }

    fn deliver_close(&self, reason: &str) {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return;
        };
        let reason = if reason.is_empty() {
            None
        } else {
            Some(reason)
        };
        link.connection.receive_close(reason);
        self.observe_phase(link);
    }

    fn take_outbound(&self, link: &Link) {
        let mut queue = link
            .bridge
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut pending = lock(&self.pending);
        for item in queue.outbound.drain(..) {
            pending.push(match item {
                BridgeOut::Dial(url) => ShellEvent::Dial { url },
                BridgeOut::Text(text) => ShellEvent::Outbound { text },
                BridgeOut::Close => ShellEvent::Hangup,
            });
        }
    }

    fn observe_phase(&self, link: &mut Link) {
        let phase = phase_of(&link.connection);
        if phase == link.phase {
            return;
        }
        link.phase = phase;
        let revision = {
            let mut slot = lock(&self.link_revision);
            *slot = slot.saturating_add(1);
            *slot
        };
        let now_ms = *lock(&self.now_ms);
        lock(&self.mailbox).push_snapshot(
            now_ms,
            DomainSnapshot {
                domain: RuntimeDomain::Link,
                revision,
            },
        );
    }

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

fn phase_of(connection: &Connection<BridgeSocket>) -> &'static str {
    if connection.welcome().is_some() {
        "ready"
    } else if connection.failure().is_some() {
        "failed"
    } else {
        "connecting"
    }
}

fn failed_event(error: &ConnectFailure) -> ShellEvent {
    match error.mizar() {
        Some(error) => ShellEvent::LinkFailed {
            code: error.code.clone(),
            message: error.message.clone(),
        },
        None => ShellEvent::LinkFailed {
            code: "UPGRADE_REFUSED".to_string(),
            message: "the socket upgrade was refused".to_string(),
        },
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
        Command::Connect { authority, .. } => format!("connect:{authority}"),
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
        Command::SocketText { text } => format!("socket-text:{}", text.len()),
        Command::SocketBinary { bytes } => format!("socket-binary:{}", bytes.len()),
        Command::SocketClosed { .. } => "socket-closed".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{CallState, Command, CoreHandle, FfiError, ShellEvent, SnapshotDomain};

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

    #[test]
    fn connect_queues_the_dial_and_a_welcome_does_not_dial_again() {
        let core = CoreHandle::new();
        core.dispatch(Command::Connect {
            authority: "127.0.0.1:19390".to_string(),
            token: "mz_test".to_string(),
        })
        .unwrap();
        let events = core.poll(0);
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Dial { url } if url == "ws://127.0.0.1:19390/mizar/v1/ws"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Outbound { text } if text.contains("\"type\":\"hello\"")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Outbound { text } if text == "{\"method\":\"state.subscribe\"}"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Snapshot {
                domain: SnapshotDomain::Link,
                revision: 1
            }
        )));

        let welcome = concat!(
            r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
            r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
        );
        core.dispatch(Command::SocketText {
            text: welcome.to_string(),
        })
        .unwrap();
        assert_eq!(
            core.poll(33),
            vec![ShellEvent::Snapshot {
                domain: SnapshotDomain::Link,
                revision: 2,
            }]
        );

        core.dispatch(Command::Connect {
            authority: "127.0.0.1:19390".to_string(),
            token: "mz_test".to_string(),
        })
        .unwrap();
        assert_eq!(core.poll(66), Vec::<ShellEvent>::new());
    }

    #[test]
    fn an_empty_authority_fails_without_a_dial() {
        let core = CoreHandle::new();
        core.dispatch(Command::Connect {
            authority: String::new(),
            token: "mz_test".to_string(),
        })
        .unwrap();
        let events = core.poll(0);
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::LinkFailed { code, .. } if code == "BAD_AUTHORITY"
        )));
        assert!(events
            .iter()
            .all(|event| !matches!(event, ShellEvent::Dial { .. })));
    }

    #[test]
    fn a_call_waits_for_the_host_answer() {
        let core = CoreHandle::new();
        core.dispatch(Command::Connect {
            authority: "127.0.0.1:19390".to_string(),
            token: "mz_test".to_string(),
        })
        .unwrap();
        let _ = core.poll(0);
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
                r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
            )
            .to_string(),
        })
        .unwrap();
        let _ = core.poll(33);
        let id = core.begin_call("ping".to_string(), String::new()).unwrap();
        let events = core.poll(66);
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Outbound { text } if text.contains(&id) && text.contains("ping")
        )));
        assert_eq!(core.take_call(id.clone()), CallState::Pending);
        core.dispatch(Command::SocketText {
            text: format!(r#"{{"id":"{id}","type":"ok","v":1}}"#),
        })
        .unwrap();
        assert_eq!(
            core.take_call(id),
            CallState::Ready {
                json: "null".to_string(),
            }
        );
        assert_eq!(
            core.begin_call("ping".to_string(), "not-json".to_string()),
            Err(FfiError::BadPayload)
        );
    }
}
