//! UniFFI boundary. The shell sends coarse commands and reads immutable snapshots.
//! This crate must not grow view code, and the Live Activity extension must not link it.
//!
//! `dispatch` records the command. Snapshot commands enter the mailbox, which
//! collapses one domain to its latest frame. `Connect` drives the runtime pump:
//! the shell opens the dial URL and sends the queued text, then delivers inbound
//! frames back. Edge events are produced by the kernel through `note_*` and are
//! not part of the exported command list.

mod bridge;
mod client_rules;
mod content_revision;
mod directory;
mod directory_core;
mod files;
mod frame;
mod link_watchdog;
mod mizar_net;
mod mizar_net_core;
mod narrative;
pub mod narrative_store;
mod notice;
mod overlay;
mod pairing;
mod poll;
mod presence;
mod preview;
mod prompt_queue;
mod route;
mod stash;
mod store;
mod text;
mod tier;

pub use client_rules::{
    AccountDevicePayloadInfo, AccountErrorInfo, AttachmentKindInfo, AttachmentRefInfo,
    MizarErrorInfo, PairingRouteInfo, UploadCallInfo, UploadCore, UploadStepInfo,
};
pub use content_revision::ContentRevisionSyncCore;
pub use directory_core::{
    CatalogRequestInfo, DirectoryDecisionInfo, DirectorySnapshotInfo, SessionDirectoryCore,
};
pub use files::MessagesCursorKind;
pub use frame::{DecodedStateFrame, FrameDecodeResult, StateAppliedKind, StateChannelCore};
pub use link_watchdog::{LinkWatchdogCore, WatchdogDecision};
pub use mizar_net::{
    AcksInfo, CloseInfo, DataPacketInfo, HandshakeInfo, IdentityInfo, MizarNetIdentityCore,
    MizarNetTicketInfo, NatpmpDecodeInfo, PacketHeaderInfo, ParsedHello, SessionKeysInfo,
    SignalMessageInfo, StunMappedAddress, UpnpDeviceInfo,
};
pub use mizar_net_core::{
    CandidateInfo, CandidateKindInfo, DatagramInfo, DialOutcomeInfo, HostPortInfo, PortMappingInfo,
    PunchEngineCore, PunchHealthInfo, PunchIntentInfo, PunchPolicyInfo, PunchRoleInfo,
    PunchSessionCore, PunchSessionOpenInfo,
};
pub use narrative::NarrativeTurnRef;
pub use narrative_store::{NarrativeMutationInfo, NarrativeStoreCore};
pub use notice::NoticeKind;
pub use pairing::PairingTargetInfo;
pub use poll::{PollDecision, PollRecoveryCore, RunningPollCore};
pub use presence::HostEnginePresenceCore;
pub use preview::PreviewHistoryCore;
pub use prompt_queue::PromptQueueCore;
pub use route::RouteEndpoint;
pub use stash::{StashCredentialsInfo, StashPulledEnvelopeInfo};
pub use store::SentMediaIndex;
pub use tier::RelayTierCore;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use mizar_protocol::{is_usable_base_url, JsonValue, ServerFrame, StateFrame, WelcomeFrame};
use mizar_runtime::{
    Configuration, ConnectFailure, Connection, CoreEvent, DomainSnapshot, Mailbox,
    SnapshotDomain as RuntimeDomain, StreamItem,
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
        /// Upgrade headers. A direct dial carries none.
        headers: Vec<HeaderPair>,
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

/// One HTTP header on the WebSocket upgrade.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct HeaderPair {
    /// Header name.
    pub name: String,
    /// Header value.
    pub value: String,
}

/// Fields for one `push.register` object.
///
/// Optional tokens and `platform` are omitted unless their include flag is set.
/// An empty `muted_kinds` list omits the key. Version and the observation time
/// are integers, matching a whole JSON number.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct PushRegister {
    /// Device token.
    pub token: String,
    /// `ios` when `include_platform` is set.
    pub include_platform: bool,
    /// APNs environment.
    pub environment: String,
    /// Locale wire code.
    pub locale: String,
    /// Phone or pad.
    pub device_class: String,
    /// Live Activity payload version.
    pub live_activity_version: i64,
    /// When the Live Activity token was observed, in milliseconds.
    pub observed_at_ms: i64,
    /// Activity token. Ignored unless `include_live_activity_token` is set.
    pub live_activity_token: String,
    /// When false, `liveActivityToken` is omitted.
    pub include_live_activity_token: bool,
    /// Start token. Ignored unless `include_start_token` is set.
    pub live_activity_start_token: String,
    /// When false, `liveActivityStartToken` is omitted.
    pub include_start_token: bool,
    /// Kinds the host must not push. Empty omits the key.
    pub muted_kinds: Vec<String>,
}

/// One skill the phone already holds, for `skill.catalog`.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct SkillKnown {
    /// Skill id.
    pub id: String,
    /// Fingerprint the host diffs against.
    pub fingerprint: String,
}

/// The `client` object inside `account.balance`.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct BalanceClient {
    /// App version string the shell already resolved.
    pub version: String,
    /// Locale identifier.
    pub locale: String,
    /// Seconds east of UTC. Negative is west.
    pub timezone_offset_seconds: i64,
}

/// The durable `session.create` object used by session settings.
///
/// This is not the legacy create, which sends only `cwd`.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct DurableCreate {
    /// Working directory. Empty is sent.
    pub cwd: String,
    /// Client operation id.
    pub operation_id: String,
    /// Engine id.
    pub engine_id: String,
}

/// One `session.messages` object, also used as one `session.sync` item.
///
/// `after_is_null` sends `afterSeq: null`. Otherwise `include_after` sends the
/// integer, and both false omits the key. `updatedAt` is only for a sync item.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct SessionMessagesQuery {
    /// Session id.
    pub session_id: String,
    /// Parent session. Ignored unless `include_parent` is set.
    pub parent_session_id: String,
    /// When false, `parentSessionId` is omitted.
    pub include_parent: bool,
    /// Page-back position. Ignored unless `include_before` is set.
    pub before_seq: i64,
    /// When false, `beforeSeq` is omitted.
    pub include_before: bool,
    /// Delta position. Ignored unless `include_after` is set and `after_is_null` is false.
    pub after_seq: i64,
    /// When false, and `after_is_null` is false, `afterSeq` is omitted.
    pub include_after: bool,
    /// Send `afterSeq` as JSON null. This wins over `include_after`.
    pub after_is_null: bool,
    /// Page size.
    pub max_messages: i64,
    /// Coverage instant in milliseconds. Ignored unless `include_updated_at` is set.
    pub updated_at_ms: i64,
    /// When false, `updatedAt` is omitted.
    pub include_updated_at: bool,
}

/// Fields for one `session.settings.apply` object.
///
/// `expected_revision` is an opaque decimal string. It is not parsed as a number.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct SettingsApply {
    /// Client operation id.
    pub operation_id: String,
    /// Session id.
    pub session_id: String,
    /// Host revision the edit was based on.
    pub expected_revision: String,
    /// Provider id. Ignored unless `include_model` is set.
    pub provider: String,
    /// Model id. Ignored unless `include_model` is set.
    pub model: String,
    /// Reasoning effort. Ignored unless `include_effort` is set.
    pub effort: String,
    /// When false, `configuration.model` is null.
    pub include_model: bool,
    /// When false, `reasoningEffort` is null.
    pub include_effort: bool,
    /// Permission preset. Ignored unless `include_permission` is set.
    pub permission_preset: String,
    /// When false, `permissionPreset` is null.
    pub include_permission: bool,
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
    /// Open a direct, relay, or punched session. The shell performs the dial.
    ///
    /// An empty `authority`, an empty `base_url`, and an empty `endpoint_id`
    /// fail without a dial. A punched route wins when `endpoint_id` is set:
    /// `base_url` is then only the relay hint inside the ticket. Otherwise a
    /// direct authority wins over `base_url`. Empty hello fields are omitted.
    /// `handshake_timeout_ms` of zero keeps the 20 second default.
    /// The shell must open a `mizar-net:` URL with a punch transport.
    Connect {
        /// Host authority, `host:port`. Empty when this is a relay dial.
        authority: String,
        /// Relay room URL. Empty when this is a direct dial.
        base_url: String,
        /// Device token inside hello. Not a relay header.
        token: String,
        /// `appVersion` in hello. Empty omits it.
        app_version: String,
        /// `deviceModel` in hello. Empty omits it.
        device_model: String,
        /// `engine` in hello. Empty omits it.
        engine: String,
        /// `accountId` in hello. Empty omits it.
        account_id: String,
        /// `locale` in hello. Empty omits it.
        locale: String,
        /// How long the hello may go unanswered, in milliseconds.
        handshake_timeout_ms: u64,
        /// Upgrade headers. Direct dials pass an empty list.
        headers: Vec<HeaderPair>,
        /// Far endpoint's base64url public key. Empty for a direct or relay dial.
        endpoint_id: String,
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
    /// A stash envelope is shorter than its header and tag, or its seal nonce
    /// is not twelve bytes.
    #[error("the stash envelope is malformed")]
    StashMalformedEnvelope,
    /// A stash envelope carries a version byte this build does not understand.
    #[error("unsupported stash envelope version")]
    StashUnsupportedVersion,
    /// A stash envelope failed ChaCha20-Poly1305 authentication.
    #[error("stash envelope authentication failed")]
    StashAuthenticationFailed,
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

/// One host event the shell has subscribed to.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum EventPull {
    /// Nothing new is queued.
    Pending,
    /// The subscription is closed.
    Closed,
    /// One server frame, as JSON text.
    Frame {
        /// JSON the shell can decode as a server frame.
        json: String,
    },
}

/// How many command records are kept for diagnostics.
const RECORDED_CAPACITY: usize = 256;
/// How many shell events may wait in the pump queue.
const PENDING_CAPACITY: usize = 256;

/// The object the shell holds.
#[derive(uniffi::Object)]
pub struct CoreHandle {
    mailbox: Mutex<Mailbox>,
    recorded: Mutex<VecDeque<String>>,
    now_ms: Mutex<u64>,
    pending: Mutex<Vec<ShellEvent>>,
    link: Mutex<Option<Link>>,
    link_revision: Mutex<u64>,
    prompt_ids: Mutex<u64>,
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
impl SentMediaIndex {
    /// Load the on-disk index. A missing or unreadable file is empty.
    #[uniffi::constructor]
    pub fn load(root: String) -> Self {
        store::index_load(&root)
    }

    /// Full index JSON for diagnostics and tests.
    pub fn all_json(&self) -> String {
        store::index_all_json(self)
    }

    /// Append one bundle JSON object.
    pub fn append_json(&self, bundle_json: String) -> Result<(), FfiError> {
        store::index_append_json(self, &bundle_json).map_err(|_| FfiError::BadPayload)
    }

    /// Remove the bundle at an index and return its JSON.
    pub fn remove_at_json(&self, position: i64) -> Result<String, FfiError> {
        store::index_remove_at_json(self, position).map_err(|_| FfiError::BadPayload)
    }

    /// Remove a bundle by id (case-insensitive UUID text).
    pub fn remove_id(&self, id: String) {
        let _ = store::index_remove_id(self, &id);
    }

    /// Drop every bundle from memory.
    pub fn clear(&self) {
        store::index_clear(self);
    }

    /// Atomically write `index.json` with sorted keys.
    pub fn save(&self, root: String) -> Result<(), FfiError> {
        store::index_save(self, &root).map_err(|_| FfiError::BadPayload)
    }

    /// Bundles matching one session and prompt text, oldest first.
    pub fn bundles_matching_json(&self, text: String, session_id: String) -> String {
        store::index_bundles_matching_json(self, &text, &session_id)
    }

    /// One bundle counted from the newest match, or `null`.
    pub fn bundle_matching_json(
        &self,
        text: String,
        session_id: String,
        occurrence_from_end: i64,
    ) -> String {
        store::index_bundle_matching_json(self, &text, &session_id, occurrence_from_end)
    }

    /// Index of the bundle LRU removes first, or `-1` when empty.
    pub fn oldest_index(&self) -> i64 {
        store::index_oldest_index(self)
    }
}

#[uniffi::export]
impl CoreHandle {
    /// An empty core. The first snapshot of a domain may be polled immediately.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            mailbox: Mutex::new(Mailbox::new()),
            recorded: Mutex::new(VecDeque::new()),
            now_ms: Mutex::new(0),
            pending: Mutex::new(Vec::new()),
            link: Mutex::new(None),
            link_revision: Mutex::new(0),
            prompt_ids: Mutex::new(0),
        }
    }

    /// Apply one command. Snapshot commands enter the mailbox at the core clock.
    pub fn dispatch(&self, command: Command) -> Result<(), FfiError> {
        match &command {
            Command::Send { text, .. } if text.is_empty() => return Err(FfiError::EmptyText),
            Command::Send { session_id, text } => {
                let request_id = {
                    let mut ids = lock(&self.prompt_ids);
                    *ids = ids.saturating_add(1);
                    format!("p{ids}")
                };
                self.send_prompt(session_id.clone(), text.clone(), request_id, String::new())?;
            }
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
            Command::Connect {
                authority,
                base_url,
                token,
                app_version,
                device_model,
                engine,
                account_id,
                locale,
                handshake_timeout_ms,
                headers,
                endpoint_id,
            } => self.open_link(OpenRequest {
                authority: authority.as_str(),
                base_url: base_url.as_str(),
                token: token.as_str(),
                app_version: app_version.as_str(),
                device_model: device_model.as_str(),
                engine: engine.as_str(),
                account_id: account_id.as_str(),
                locale: locale.as_str(),
                handshake_timeout_ms: *handshake_timeout_ms,
                headers,
                endpoint_id: endpoint_id.as_str(),
            }),
            Command::Stop { session_id } => {
                self.cancel_turn(session_id.clone())?;
            }
            Command::Archive { session_id } => {
                self.archive_session(session_id.clone())?;
            }
            Command::Approval { id, allow } => {
                let outcome = if *allow { "allowed-once" } else { "rejected" };
                self.answer_approval(id.clone(), outcome.to_string())?;
            }
            Command::SocketText { text } => self.deliver_text(text),
            Command::SocketBinary { bytes } => self.deliver_binary(bytes),
            Command::SocketClosed { reason } => self.deliver_close(reason),
            _ => {}
        }
        {
            let mut recorded = lock(&self.recorded);
            if recorded.len() >= RECORDED_CAPACITY {
                recorded.pop_front();
            }
            recorded.push_back(record(&command));
        }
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
                    push_pending(&mut lock(&self.pending), failed_event(&error));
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

    /// Commands accepted so far, in order, bounded to the newest 256.
    /// Empty sends are absent. Secret-bearing fields are redacted.
    pub fn recorded(&self) -> Vec<String> {
        lock(&self.recorded).iter().cloned().collect()
    }

    /// Queue `session.prompt`. `mode` is omitted when empty, which is `queue`.
    ///
    /// The returned id is the wire id. The shell sends the queued frame and
    /// reads the answer with `take_call`. Empty text is refused. An empty
    /// request id is refused. A link without a welcome is not open.
    pub fn send_prompt(
        &self,
        session_id: String,
        text: String,
        request_id: String,
        mode: String,
    ) -> Result<String, FfiError> {
        if text.is_empty() {
            return Err(FfiError::EmptyText);
        }
        if request_id.is_empty() {
            return Err(FfiError::BadPayload);
        }
        let mut fields = std::collections::BTreeMap::new();
        if !mode.is_empty() {
            fields.insert("mode".to_string(), json_string(&mode));
        }
        fields.insert("requestId".to_string(), json_string(&request_id));
        fields.insert("sessionId".to_string(), json_string(&session_id));
        fields.insert("text".to_string(), json_string(&text));
        self.begin_call(
            "session.prompt".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `session.prompt` that names already-uploaded attachments.
    ///
    /// Empty text is omitted. `mode` is omitted when empty. An empty id list,
    /// a blank id, more than eight ids, or an empty request id is refused.
    pub fn send_attachments(
        &self,
        session_id: String,
        text: String,
        request_id: String,
        mode: String,
        attachment_ids: Vec<String>,
    ) -> Result<String, FfiError> {
        if request_id.is_empty()
            || attachment_ids.is_empty()
            || attachment_ids.len() > 8
            || attachment_ids.iter().any(|id| id.is_empty())
        {
            return Err(FfiError::BadPayload);
        }
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(
            "attachmentIds".to_string(),
            JsonValue::Array(attachment_ids.iter().map(|id| json_string(id)).collect()),
        );
        if !mode.is_empty() {
            fields.insert("mode".to_string(), json_string(&mode));
        }
        fields.insert("requestId".to_string(), json_string(&request_id));
        fields.insert("sessionId".to_string(), json_string(&session_id));
        if !text.is_empty() {
            fields.insert("text".to_string(), json_string(&text));
        }
        self.begin_call(
            "session.prompt".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `session.create` for a working directory. An empty directory is sent.
    pub fn create_session(&self, cwd: String) -> Result<String, FfiError> {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("cwd".to_string(), json_string(&cwd));
        self.begin_call(
            "session.create".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `session.fork` at an inclusive log boundary. An empty session id is refused.
    pub fn fork_session(&self, session_id: String, at_seq: i64) -> Result<String, FfiError> {
        if session_id.is_empty() {
            return Err(FfiError::BadPayload);
        }
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("atSeq".to_string(), JsonValue::Integer(at_seq));
        fields.insert("sessionId".to_string(), json_string(&session_id));
        self.begin_call(
            "session.fork".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `push.presence`. The shell reports whether it is on screen.
    pub fn report_presence(&self, foreground: bool) -> Result<String, FfiError> {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("foreground".to_string(), JsonValue::Bool(foreground));
        self.begin_call(
            "push.presence".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `push.unregister` with no payload.
    pub fn unregister_push(&self) -> Result<String, FfiError> {
        self.begin_call("push.unregister".to_string(), String::new())
    }

    /// Queue `session.model.set`. `reasoningEffort` is sent only when `include_effort` is set,
    /// including when that effort is an empty string.
    pub fn set_model(
        &self,
        session_id: String,
        provider: String,
        model: String,
        effort: String,
        include_effort: bool,
    ) -> Result<String, FfiError> {
        let mut fields = std::collections::BTreeMap::new();
        if include_effort {
            fields.insert("reasoningEffort".to_string(), json_string(&effort));
        }
        fields.insert("model".to_string(), json_string(&model));
        fields.insert("provider".to_string(), json_string(&provider));
        fields.insert("sessionId".to_string(), json_string(&session_id));
        self.begin_call(
            "session.model.set".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `session.permission.set`.
    pub fn set_permission(&self, session_id: String, preset: String) -> Result<String, FfiError> {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("preset".to_string(), json_string(&preset));
        fields.insert("sessionId".to_string(), json_string(&session_id));
        self.begin_call(
            "session.permission.set".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// The `session.settings.apply` object. A missing model or permission is JSON null.
    ///
    /// `expected_revision` stays a string. Hosts use opaque decimals wider than `i64`.
    /// `reasoning_effort` is null unless `include_effort` is set, and an empty effort
    /// is still sent when that flag is set.
    pub fn session_settings_apply_json(&self, fields: SettingsApply) -> String {
        let SettingsApply {
            operation_id,
            session_id,
            expected_revision,
            provider,
            model,
            effort,
            include_model,
            include_effort,
            permission_preset,
            include_permission,
        } = fields;
        let model_value = if include_model {
            let mut model_fields = std::collections::BTreeMap::new();
            model_fields.insert("model".to_string(), json_string(&model));
            model_fields.insert("provider".to_string(), json_string(&provider));
            model_fields.insert(
                "reasoningEffort".to_string(),
                if include_effort {
                    json_string(&effort)
                } else {
                    JsonValue::Null
                },
            );
            JsonValue::Object(model_fields)
        } else {
            JsonValue::Null
        };
        let permission = if include_permission {
            json_string(&permission_preset)
        } else {
            JsonValue::Null
        };
        let mut configuration = std::collections::BTreeMap::new();
        configuration.insert("model".to_string(), model_value);
        configuration.insert("permissionPreset".to_string(), permission);
        let mut fields = std::collections::BTreeMap::new();
        fields.insert(
            "configuration".to_string(),
            JsonValue::Object(configuration),
        );
        fields.insert(
            "expectedRevision".to_string(),
            json_string(&expected_revision),
        );
        fields.insert("operationId".to_string(), json_string(&operation_id));
        fields.insert("sessionId".to_string(), json_string(&session_id));
        JsonValue::Object(fields).to_json()
    }

    /// The `session.operation.status` object.
    ///
    /// A session id wins. With no session id, the engine id is used. Both empty
    /// returns an empty string, which the shell treats as "do not send".
    pub fn session_operation_status_json(
        &self,
        operation_id: String,
        session_id: String,
        engine_id: String,
    ) -> String {
        if session_id.is_empty() && engine_id.is_empty() {
            return String::new();
        }
        let mut fields = std::collections::BTreeMap::new();
        if session_id.is_empty() {
            fields.insert("engineId".to_string(), json_string(&engine_id));
        } else {
            fields.insert("sessionId".to_string(), json_string(&session_id));
        }
        fields.insert("operationId".to_string(), json_string(&operation_id));
        JsonValue::Object(fields).to_json()
    }

    /// The `push.register` object. Optional keys are omitted, not sent as null.
    pub fn push_register_json(&self, fields: PushRegister) -> String {
        let mut body = std::collections::BTreeMap::new();
        body.insert("deviceClass".to_string(), json_string(&fields.device_class));
        body.insert("environment".to_string(), json_string(&fields.environment));
        if fields.include_live_activity_token {
            body.insert(
                "liveActivityToken".to_string(),
                json_string(&fields.live_activity_token),
            );
        }
        body.insert(
            "liveActivityTokenObservedAt".to_string(),
            JsonValue::Integer(fields.observed_at_ms),
        );
        body.insert(
            "liveActivityVersion".to_string(),
            JsonValue::Integer(fields.live_activity_version),
        );
        body.insert("locale".to_string(), json_string(&fields.locale));
        if !fields.muted_kinds.is_empty() {
            body.insert(
                "mutedKinds".to_string(),
                JsonValue::Array(
                    fields
                        .muted_kinds
                        .iter()
                        .map(|kind| json_string(kind))
                        .collect(),
                ),
            );
        }
        if fields.include_platform {
            body.insert("platform".to_string(), json_string("ios"));
        }
        if fields.include_start_token {
            body.insert(
                "liveActivityStartToken".to_string(),
                json_string(&fields.live_activity_start_token),
            );
        }
        body.insert("token".to_string(), json_string(&fields.token));
        JsonValue::Object(body).to_json()
    }

    /// `{"sessionId"}` for a session-scoped read or command.
    ///
    /// An empty id is still sent. Callers that must refuse an empty id do that
    /// before they ask for the object.
    pub fn session_id_json(&self, session_id: String) -> String {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("sessionId".to_string(), json_string(&session_id));
        JsonValue::Object(fields).to_json()
    }

    /// The `session.catalog` object. A missing cursor is an empty object.
    pub fn session_catalog_json(&self, cursor: String, include_cursor: bool) -> String {
        let mut fields = std::collections::BTreeMap::new();
        if include_cursor {
            fields.insert("cursor".to_string(), json_string(&cursor));
        }
        JsonValue::Object(fields).to_json()
    }

    /// The `skill.catalog` object. `known` is sent even when it is empty.
    pub fn skill_catalog_json(&self, known: Vec<SkillKnown>) -> String {
        let items = known
            .into_iter()
            .map(|skill| {
                let mut fields = std::collections::BTreeMap::new();
                fields.insert("fingerprint".to_string(), json_string(&skill.fingerprint));
                fields.insert("id".to_string(), json_string(&skill.id));
                JsonValue::Object(fields)
            })
            .collect();
        let mut body = std::collections::BTreeMap::new();
        body.insert("known".to_string(), JsonValue::Array(items));
        JsonValue::Object(body).to_json()
    }

    /// The `relay.set` object.
    pub fn relay_set_json(&self, url: String) -> String {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("url".to_string(), json_string(&url));
        JsonValue::Object(fields).to_json()
    }

    /// Offline stash credentials derived from a pairing token and room.
    ///
    /// Empty token or room yields none. HKDF runs over `SHA-256(token)` hex.
    pub fn stash_credentials(
        &self,
        device_token: String,
        room: String,
    ) -> Option<StashCredentialsInfo> {
        stash::credentials(&device_token, &room)
    }

    /// Offline stash credentials derived from a relay base URL and token.
    pub fn stash_credentials_from_relay_base_url(
        &self,
        relay_base_url: String,
        device_token: String,
    ) -> Option<StashCredentialsInfo> {
        stash::credentials_from_relay_base_url(&relay_base_url, &device_token)
    }

    /// The room at the end of a relay base URL.
    pub fn stash_room_from_relay_base_url(&self, relay_base_url: String) -> Option<String> {
        stash::room_from_url(&relay_base_url)
    }

    /// SHA-256 as 64 lowercase hex characters.
    pub fn stash_sha256_hex(&self, text: String) -> String {
        stash::hash_hex(&text)
    }

    /// The AAD binding one offline stash envelope.
    pub fn stash_envelope_aad(
        &self,
        room: String,
        host_id: String,
        device_id: String,
        bundle_id: String,
        created_at: i64,
    ) -> String {
        stash::aad(&room, &host_id, &device_id, &bundle_id, created_at)
    }

    /// Seal one plaintext into a version-1 stash envelope.
    ///
    /// `key` must be 32 bytes and `nonce` must be 12 bytes. The header reserves
    /// a zero byte after the version.
    pub fn stash_envelope_seal(
        &self,
        plaintext: Vec<u8>,
        key: Vec<u8>,
        nonce: Vec<u8>,
        aad: String,
    ) -> Result<Vec<u8>, FfiError> {
        stash::seal(&plaintext, &key, &nonce, &aad)
    }

    /// Open one stash envelope. Unknown versions and failed authentication are
    /// distinct errors.
    pub fn stash_envelope_open(
        &self,
        envelope: Vec<u8>,
        key: Vec<u8>,
        aad: String,
    ) -> Result<Vec<u8>, FfiError> {
        stash::open(&envelope, &key, &aad)
    }

    /// Decode a relay stash pull response. Entries without an envelope are
    /// skipped; any other contract break is `BadPayload`.
    pub fn stash_parse_pull_response(
        &self,
        json: String,
    ) -> Result<Vec<StashPulledEnvelopeInfo>, FfiError> {
        stash::parse_pull(&json)
    }

    /// The relay ACK JSON body for bundle ids.
    pub fn stash_ack_body_json(&self, bundle_ids: Vec<String>) -> String {
        stash::ack_body(&bundle_ids)
    }

    /// Whether a relay origin may receive the account session token.
    pub fn account_is_host(&self, base_url: String, developer_relay: Option<String>) -> bool {
        client_rules::account_is_host(&base_url, developer_relay.as_deref())
    }

    /// Account request base URL after the trusted developer-relay override.
    pub fn account_request_base_url(
        &self,
        base_url: String,
        path: String,
        developer_relay: Option<String>,
    ) -> String {
        client_rules::account_request_base_url(&base_url, &path, developer_relay.as_deref())
    }

    /// Full account request URL (base override plus route path).
    pub fn account_request_url(
        &self,
        base_url: String,
        path: String,
        developer_relay: Option<String>,
    ) -> String {
        client_rules::account_request_url(&base_url, &path, developer_relay.as_deref())
    }

    /// Join a route path below a base URL without a double slash.
    pub fn account_join_path(&self, base: String, path: String) -> String {
        client_rules::account_join_path(&base, &path)
    }

    /// Parse and clean a developer relay base URL.
    pub fn account_developer_relay_normalized(&self, raw: Option<String>) -> Option<String> {
        client_rules::account_developer_relay_normalized(raw.as_deref())
    }

    /// Classify an account HTTP refusal from status and JSON body.
    pub fn account_error_info(&self, status: i64, body: String) -> AccountErrorInfo {
        client_rules::account_error_info(status, &body)
    }

    /// Whether an HTTP status carries a usable account answer.
    pub fn account_status_is_success(&self, status: i64) -> bool {
        client_rules::account_status_is_success(status)
    }

    /// Wrap a transport failure as a network account error.
    pub fn account_transport_error(&self, message: String, cancelled: bool) -> AccountErrorInfo {
        client_rules::account_transport_error(&message, cancelled)
    }

    /// The fixed cancellation transport error.
    pub fn account_cancelled_transport_error(&self) -> AccountErrorInfo {
        client_rules::account_cancelled_transport_error()
    }

    /// Whether an account error clears the stored session.
    pub fn account_requires_reauthentication(&self, code: String, status: i64) -> bool {
        client_rules::account_requires_reauthentication(&code, status)
    }

    /// Device payload object as JSON.
    pub fn account_device_payload_json(&self, device: AccountDevicePayloadInfo) -> String {
        client_rules::account_device_payload_json(&device)
    }

    /// `register/start` or `register` body JSON. A null code is omitted.
    pub fn account_register_body_json(
        &self,
        username: String,
        email: String,
        password: String,
        code: Option<String>,
        device: AccountDevicePayloadInfo,
    ) -> String {
        client_rules::account_register_body_json(
            &username,
            &email,
            &password,
            code.as_deref(),
            &device,
        )
    }

    /// `{email}` body JSON.
    pub fn account_email_body_json(&self, email: String) -> String {
        client_rules::account_email_body_json(&email)
    }

    /// `password/reset/complete` body JSON.
    pub fn account_reset_complete_body_json(
        &self,
        email: String,
        code: String,
        password: String,
        device: AccountDevicePayloadInfo,
    ) -> String {
        client_rules::account_reset_complete_body_json(&email, &code, &password, &device)
    }

    /// `login` body JSON.
    pub fn account_login_body_json(
        &self,
        identifier: String,
        password: String,
        device: AccountDevicePayloadInfo,
    ) -> String {
        client_rules::account_login_body_json(&identifier, &password, &device)
    }

    /// `apple` body JSON. A null full name is omitted.
    pub fn account_apple_body_json(
        &self,
        identity_token: String,
        nonce: String,
        device: AccountDevicePayloadInfo,
        full_name: Option<String>,
    ) -> String {
        client_rules::account_apple_body_json(
            &identity_token,
            &nonce,
            &device,
            full_name.as_deref(),
        )
    }

    /// `connect` body JSON. A null engine is omitted.
    pub fn account_connect_body_json(&self, device_id: String, engine: Option<String>) -> String {
        client_rules::account_connect_body_json(&device_id, engine.as_deref())
    }

    /// `bootstrap-read` body JSON.
    pub fn account_bootstrap_read_body_json(&self, device_id: String, engine: String) -> String {
        client_rules::account_bootstrap_read_body_json(&device_id, &engine)
    }

    /// `invite/redeem` body JSON.
    pub fn account_redeem_body_json(&self, code: String) -> String {
        client_rules::account_redeem_body_json(&code)
    }

    /// `delete` confirmation guard body JSON.
    pub fn account_delete_body_json(&self) -> String {
        client_rules::account_delete_body_json()
    }

    /// `appstore/transaction` body JSON.
    pub fn account_app_store_transaction_body_json(&self, signed_transaction: String) -> String {
        client_rules::account_app_store_transaction_body_json(&signed_transaction)
    }

    /// `appstore/sync` body JSON.
    pub fn account_app_store_sync_body_json(&self, signed_transactions: Vec<String>) -> String {
        client_rules::account_app_store_sync_body_json(&signed_transactions)
    }

    /// Local `appstore/sync` count validation (1...100).
    pub fn account_app_store_sync_validation(
        &self,
        transaction_count: u32,
    ) -> Option<AccountErrorInfo> {
        client_rules::account_app_store_sync_validation(transaction_count)
    }

    /// `surveys/submit` body JSON from an answers JSON array.
    pub fn account_survey_submit_body_json(
        &self,
        survey_id: String,
        answers_json: String,
    ) -> Result<String, FfiError> {
        client_rules::account_survey_submit_body_json(&survey_id, &answers_json)
    }

    /// Reject a `bootstrap-read` answer that is not a short-lived read-only credential.
    pub fn account_bootstrap_read_validation(
        &self,
        answer_json: String,
    ) -> Option<AccountErrorInfo> {
        client_rules::account_bootstrap_read_validation(&answer_json)
    }

    /// Reject an incomplete `desktops` directory answer.
    pub fn account_desktop_directory_validation(
        &self,
        result_json: String,
    ) -> Option<AccountErrorInfo> {
        client_rules::account_desktop_directory_validation(&result_json)
    }

    /// Reject a device removal answer that does not confirm `{ok:true}`.
    pub fn account_device_removal_validation(
        &self,
        result_json: String,
    ) -> Option<AccountErrorInfo> {
        client_rules::account_device_removal_validation(&result_json)
    }

    /// Account plan wire value, defaulting unknown values to `free`.
    pub fn account_plan_wire(&self, raw: Option<String>) -> String {
        client_rules::account_plan_wire(raw.as_deref())
    }

    /// Avatar kind wire value, defaulting unknown values to `generated`.
    pub fn account_avatar_kind_wire(&self, raw: Option<String>) -> String {
        client_rules::account_avatar_kind_wire(raw.as_deref())
    }

    /// Generated-avatar initials with username fallback.
    pub fn account_display_initials(&self, avatar_initials: String, username: String) -> String {
        client_rules::account_display_initials(&avatar_initials, &username)
    }

    /// Whether a device-ledger row is a phone or tablet.
    pub fn account_device_is_mobile(&self, platform: String) -> bool {
        client_rules::account_device_is_mobile(&platform)
    }

    /// Whether a desktop row reports a mobile platform.
    pub fn account_desktop_is_mobile(&self, platform: String) -> bool {
        client_rules::account_desktop_is_mobile(&platform)
    }

    /// Whether a desktop row belongs in the desktop roster.
    pub fn account_desktop_is_member(&self, platform: String, device_kind: Option<String>) -> bool {
        client_rules::account_desktop_is_member(&platform, device_kind.as_deref())
    }

    /// Whether a notice code is `DEVICE_LIMIT`.
    pub fn account_notice_is_device_limit(&self, code: String) -> bool {
        client_rules::account_notice_is_device_limit(&code)
    }

    /// Whether paid sources include `appstore`.
    pub fn account_paid_via_app_store(&self, paid_sources: Vec<String>) -> bool {
        client_rules::account_paid_via_app_store(&paid_sources)
    }

    /// Whether paid sources include `invite` or `admin`.
    pub fn account_paid_via_invite(&self, paid_sources: Vec<String>) -> bool {
        client_rules::account_paid_via_invite(&paid_sources)
    }

    /// Whether an id is a canonical UUID string.
    pub fn account_uuid_valid(&self, id: String) -> bool {
        client_rules::account_uuid_valid(&id)
    }

    /// Ordered pairing routes for a decoded target.
    pub fn pairing_routes(
        &self,
        authority: Option<String>,
        base_url: Option<String>,
    ) -> Vec<PairingRouteInfo> {
        client_rules::pairing_routes(authority.as_deref(), base_url.as_deref())
    }

    /// Route timeout in seconds (direct 6, relay 20).
    pub fn pairing_route_timeout_seconds(&self, route: PairingRouteInfo) -> i64 {
        client_rules::pairing_route_timeout_seconds(&route)
    }

    /// Whether a pairing route goes through the relay.
    pub fn pairing_route_is_relay(&self, route: PairingRouteInfo) -> bool {
        client_rules::pairing_route_is_relay(&route)
    }

    /// Address named by a pairing route.
    pub fn pairing_route_address(&self, route: PairingRouteInfo) -> String {
        client_rules::pairing_route_address(&route)
    }

    /// Log description of a pairing route.
    pub fn pairing_route_description(&self, route: PairingRouteInfo) -> String {
        client_rules::pairing_route_description(&route)
    }

    /// HTTP URL for one pairing step over a route.
    pub fn pairing_route_url(&self, route: PairingRouteInfo, path: String) -> Option<String> {
        client_rules::pairing_route_url(&route, &path)
    }

    /// `/mizar/v1/pair` URL over a route.
    pub fn pairing_route_pair_url(&self, route: PairingRouteInfo) -> Option<String> {
        client_rules::pairing_route_pair_url(&route)
    }

    /// `BAD_AUTHORITY` error for an undialable pairing route.
    pub fn pairing_route_bad_authority_error(&self, route: PairingRouteInfo) -> MizarErrorInfo {
        client_rules::pairing_route_bad_authority_error(&route)
    }

    /// Single-route selection for the direct pairing entry point.
    pub fn pairing_single_route(
        &self,
        authority: Option<String>,
        base_url: Option<String>,
    ) -> Option<PairingRouteInfo> {
        client_rules::pairing_single_route(authority.as_deref(), base_url.as_deref())
    }

    /// `BAD_AUTHORITY` error for the single-route selector.
    pub fn pairing_single_route_error(
        &self,
        authority: Option<String>,
        base_url: Option<String>,
    ) -> MizarErrorInfo {
        client_rules::pairing_single_route_error(authority.as_deref(), base_url.as_deref())
    }

    /// `BAD_AUTHORITY` error when a target has no dialable address.
    pub fn pairing_plan_empty_error(&self) -> MizarErrorInfo {
        client_rules::pairing_plan_empty_error()
    }

    /// Whether a failed pairing route should fall through to the next route.
    pub fn pairing_should_fall_through(&self, host_answered: bool) -> bool {
        client_rules::pairing_should_fall_through(host_answered)
    }

    /// Map a pairing refusal status and body to an actionable error.
    pub fn pairing_failure(&self, status: i64, body: String) -> MizarErrorInfo {
        client_rules::pairing_failure(status, &body)
    }

    /// Human description for a pairing HTTP status.
    pub fn pairing_describe_status(&self, status: i64) -> String {
        client_rules::pairing_describe_status(status)
    }

    /// Error for a non-200 `/hello` response.
    pub fn pairing_hello_failure(&self, status: i64) -> MizarErrorInfo {
        client_rules::pairing_hello_failure(status)
    }

    /// Fallback error when no pairing route answered.
    pub fn pairing_unreachable_error(&self) -> MizarErrorInfo {
        client_rules::pairing_unreachable_error()
    }

    /// The `account.balance` object.
    pub fn account_balance_json(&self, client: BalanceClient) -> String {
        let mut inner = std::collections::BTreeMap::new();
        inner.insert("locale".to_string(), json_string(&client.locale));
        inner.insert(
            "timezoneOffsetSeconds".to_string(),
            JsonValue::Integer(client.timezone_offset_seconds),
        );
        inner.insert("version".to_string(), json_string(&client.version));
        let mut body = std::collections::BTreeMap::new();
        body.insert("client".to_string(), JsonValue::Object(inner));
        JsonValue::Object(body).to_json()
    }

    /// The durable `session.create` object.
    pub fn durable_session_create_json(&self, fields: DurableCreate) -> String {
        let mut body = std::collections::BTreeMap::new();
        body.insert("cwd".to_string(), json_string(&fields.cwd));
        body.insert("engineId".to_string(), json_string(&fields.engine_id));
        body.insert("operationId".to_string(), json_string(&fields.operation_id));
        JsonValue::Object(body).to_json()
    }

    /// The `workspace.create` object.
    pub fn workspace_create_json(&self, name: String) -> String {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("name".to_string(), json_string(&name));
        JsonValue::Object(fields).to_json()
    }

    /// The `session.messages` object. `updatedAt` stays off this path.
    pub fn session_messages_json(&self, query: SessionMessagesQuery) -> String {
        session_messages_object(&query).to_json()
    }

    /// The `session.sync` object. Each item may include `updatedAt`.
    pub fn session_sync_json(
        &self,
        items: Vec<SessionMessagesQuery>,
        max_bytes: i64,
        max_items: i64,
    ) -> String {
        let mut body = std::collections::BTreeMap::new();
        body.insert(
            "items".to_string(),
            JsonValue::Array(items.iter().map(session_messages_object).collect()),
        );
        body.insert("maxBytes".to_string(), JsonValue::Integer(max_bytes));
        body.insert("maxItems".to_string(), JsonValue::Integer(max_items));
        JsonValue::Object(body).to_json()
    }

    /// Queue `session.cancel` for the running turn.
    pub fn cancel_turn(&self, session_id: String) -> Result<String, FfiError> {
        self.session_call("session.cancel", &session_id)
    }

    /// Queue `session.archive`. The host refuses a session whose turn is running.
    pub fn archive_session(&self, session_id: String) -> Result<String, FfiError> {
        self.session_call("session.archive", &session_id)
    }

    /// Queue `approval.answer`. `outcome` is the host's word, such as `allowed-once`.
    pub fn answer_approval(&self, request_id: String, outcome: String) -> Result<String, FfiError> {
        if request_id.is_empty() || outcome.is_empty() {
            return Err(FfiError::BadPayload);
        }
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("outcome".to_string(), json_string(&outcome));
        fields.insert("requestId".to_string(), json_string(&request_id));
        self.begin_call(
            "approval.answer".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    /// Queue `question.answer`. `answers_json` is the batch object the shell encoded.
    ///
    /// `callId` is inserted here. An empty call id, or batch text that is not
    /// a JSON object, is refused.
    pub fn answer_question(
        &self,
        call_id: String,
        answers_json: String,
    ) -> Result<String, FfiError> {
        if call_id.is_empty() {
            return Err(FfiError::BadPayload);
        }
        let parsed = mizar_protocol::parse_json(&answers_json).map_err(|_| FfiError::BadPayload)?;
        let JsonValue::Object(batch) = parsed else {
            return Err(FfiError::BadPayload);
        };
        let mut fields = batch;
        fields.insert("callId".to_string(), json_string(&call_id));
        self.begin_call(
            "question.answer".to_string(),
            JsonValue::Object(fields).to_json(),
        )
    }

    fn session_call(&self, method: &str, session_id: &str) -> Result<String, FfiError> {
        if session_id.is_empty() {
            return Err(FfiError::BadPayload);
        }
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("sessionId".to_string(), json_string(session_id));
        self.begin_call(method.to_string(), JsonValue::Object(fields).to_json())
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

    /// The welcome frame as JSON, or empty when the link is not ready.
    pub fn welcome_json(&self) -> String {
        let slot = lock(&self.link);
        let Some(link) = slot.as_ref() else {
            return String::new();
        };
        link.connection
            .welcome()
            .map(welcome_json)
            .unwrap_or_default()
    }

    /// Close the socket and fail calls that are still open.
    pub fn close_link(&self) {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return;
        };
        link.connection.disconnect();
        self.take_outbound(link);
        self.observe_phase(link);
    }

    /// Why the socket closed, or empty when it has not.
    pub fn close_reason(&self) -> String {
        lock(&self.link)
            .as_ref()
            .and_then(|link| link.connection.close_reason().map(str::to_string))
            .unwrap_or_default()
    }

    /// Subscribe to host events. Zero means there is no link.
    pub fn open_events(&self) -> u64 {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return 0;
        };
        link.connection.events()
    }

    /// The next event for a subscription opened with `open_events`.
    pub fn take_event(&self, id: u64) -> EventPull {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return EventPull::Closed;
        };
        match link.connection.poll_event(id) {
            StreamItem::Pending => EventPull::Pending,
            StreamItem::Closed => EventPull::Closed,
            StreamItem::Frame(frame) => EventPull::Frame {
                json: frame_json(&frame),
            },
        }
    }

    /// Wire code of the session's state, or `-1` when the host has not said.
    pub fn session_state_code(&self, session_id: String) -> i16 {
        let slot = lock(&self.link);
        let Some(link) = slot.as_ref() else {
            return -1;
        };
        link.connection
            .session_state(&session_id)
            .map(|state| i16::from(state.code()))
            .unwrap_or(-1)
    }

    /// Body text of the session's current state interval.
    pub fn streamed_text(&self, session_id: String) -> String {
        let slot = lock(&self.link);
        let Some(link) = slot.as_ref() else {
            return String::new();
        };
        link.connection.streamed_text(&session_id)
    }

    /// Whether the host went quiet while promising heartbeats.
    ///
    /// `now_ms` is the shell's clock. A terminal state is never stale.
    pub fn state_is_stale(&self, session_id: String, now_ms: u64) -> bool {
        let slot = lock(&self.link);
        let Some(link) = slot.as_ref() else {
            return false;
        };
        let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
        link.connection.is_state_stale(&session_id, now)
    }

    /// Take the state frames buffered for one session, oldest first, encoded.
    pub fn drain_state_frames(&self, session_id: String) -> Vec<Vec<u8>> {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return Vec::new();
        };
        link.connection
            .drain_state_frames(&session_id)
            .iter()
            .map(StateFrame::encode)
            .collect()
    }

    /// Decode a `narrative.update` or `narrative.answer` push into the tagged
    /// event JSON. An empty string means the shell ignores the push.
    pub fn narrative_decode_event_json(&self, name: String, data_json: String) -> String {
        narrative::decode_event(&name, &data_json)
    }

    /// Apply one tagged narrative event to the JSON state. The state shape is
    /// the 1.0.4 `NarrativeState` JSON.
    pub fn narrative_reduce_json(
        &self,
        state_json: String,
        event_json: String,
    ) -> Result<String, FfiError> {
        narrative::reduce(&state_json, &event_json).map_err(|_| FfiError::BadPayload)
    }

    /// Mark live narrative rows interrupted after the link dropped.
    pub fn narrative_mark_link_interrupted_json(
        &self,
        state_json: String,
        focus: String,
    ) -> Result<String, FfiError> {
        narrative::mark_link_interrupted(&state_json, &focus).map_err(|_| FfiError::BadPayload)
    }

    /// Merge two narrative segment lists; `null` on both sides stays `null`.
    pub fn narrative_union_json(
        &self,
        cached_json: String,
        fresh_json: String,
    ) -> Result<String, FfiError> {
        narrative::union(&cached_json, &fresh_json).map_err(|_| FfiError::BadPayload)
    }

    /// Whether the state still has genuine in-flight work.
    pub fn narrative_is_session_live(
        &self,
        state_json: String,
        latest_turn: Option<NarrativeTurnRef>,
        session_running: Option<bool>,
    ) -> Result<bool, FfiError> {
        narrative::is_session_live(&state_json, latest_turn, session_running)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Partition a process list into settled rows and the active cluster.
    pub fn narrative_partition_json(&self, items_json: String) -> Result<String, FfiError> {
        narrative::partition(&items_json).map_err(|_| FfiError::BadPayload)
    }

    /// Fold repeated trivial work on one target into groups.
    pub fn narrative_coalesce_json(&self, items_json: String) -> Result<String, FfiError> {
        narrative::coalesce(&items_json).map_err(|_| FfiError::BadPayload)
    }

    /// Group, then partition.
    pub fn narrative_present_json(&self, items_json: String) -> Result<String, FfiError> {
        narrative::present(&items_json).map_err(|_| FfiError::BadPayload)
    }

    /// Place each process row under the user bubble it belongs to.
    #[allow(clippy::too_many_arguments)]
    pub fn narrative_layout_turn_json(
        &self,
        items_json: String,
        segments_json: String,
        turn_number: Option<i64>,
        order_seq: Option<i64>,
        next_anchor_seq: Option<i64>,
        claims_unanchored_tail: bool,
        turn_started_at_ms: Option<i64>,
        is_notice_only: bool,
    ) -> Result<String, FfiError> {
        narrative::layout_turn(
            &items_json,
            &segments_json,
            turn_number,
            order_seq,
            next_anchor_seq,
            claims_unanchored_tail,
            turn_started_at_ms,
            is_notice_only,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Exact per-entry suppression decisions for a turn's assistant content.
    pub fn narrative_assistant_visibility_json(
        &self,
        entries_json: String,
        defended_ids_json: String,
    ) -> Result<String, FfiError> {
        narrative::assistant_visibility(&entries_json, &defended_ids_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Segments between this prompt and the next one.
    pub fn narrative_segments_json(
        &self,
        anchor_seq: Option<i64>,
        next_anchor_seq: Option<i64>,
        all_json: String,
    ) -> Result<String, FfiError> {
        narrative::segments_json(anchor_seq, next_anchor_seq, &all_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Whether an unanchored segment belongs to the tail turn.
    pub fn narrative_claims_unanchored(
        &self,
        segment_json: String,
        turn_number: Option<i64>,
        turn_started_at_ms: Option<i64>,
    ) -> Result<bool, FfiError> {
        narrative::claims_unanchored(&segment_json, turn_number, turn_started_at_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Whether `narrative_text` is a truncated mid-stream prefix of `history_text`.
    pub fn narrative_is_truncated_prefix(
        &self,
        narrative_text: String,
        history_text: String,
    ) -> bool {
        narrative::is_truncated_prefix(&narrative_text, &history_text)
    }

    /// Whether one route is allowed by the transport switches.
    pub fn route_allows(
        &self,
        endpoint: RouteEndpoint,
        local_network_first: bool,
        direct_connection: bool,
    ) -> bool {
        route::allows(&endpoint, local_network_first, direct_connection)
    }

    /// Allowed routes, keeping the caller's order.
    pub fn route_allowed(
        &self,
        endpoints: Vec<RouteEndpoint>,
        local_network_first: bool,
        direct_connection: bool,
    ) -> Vec<RouteEndpoint> {
        route::allowed(&endpoints, local_network_first, direct_connection)
    }

    /// Distinct routes in reconnect order.
    pub fn reconnect_routes(
        &self,
        endpoints: Vec<RouteEndpoint>,
        active: Option<RouteEndpoint>,
        trying_every_route: bool,
        preferring_relay: bool,
        allowing_local_network: bool,
        allowing_direct_path: bool,
    ) -> Vec<RouteEndpoint> {
        route::reconnect_routes(
            &endpoints,
            active.as_ref(),
            trying_every_route,
            preferring_relay,
            allowing_local_network,
            allowing_direct_path,
        )
    }

    /// Attempts one reconnect call gets.
    pub fn reconnect_attempts(&self, route_count: u32, patient: bool) -> u32 {
        route::reconnect_attempts(route_count, patient)
    }

    /// Whether a route goes through the relay.
    pub fn reconnect_is_relay(&self, endpoint: RouteEndpoint) -> bool {
        route::reconnect_is_relay(&endpoint)
    }

    /// Whether a route goes straight at the computer.
    pub fn reconnect_is_direct(&self, endpoint: RouteEndpoint) -> bool {
        route::reconnect_is_direct(&endpoint)
    }

    /// `MizarSentMedia/index.json` contents, or `[]` when missing or unreadable.
    pub fn sent_media_load_index_json(&self, root: String) -> String {
        store::sent_media_load_index_json(&root)
    }

    /// Validate and atomically write `MizarSentMedia/index.json`.
    pub fn sent_media_save_index(
        &self,
        root: String,
        bundles_json: String,
    ) -> Result<(), FfiError> {
        store::sent_media_save_index(&root, &bundles_json).map_err(|_| FfiError::BadPayload)
    }

    /// Bundles matching one session and prompt text, oldest first.
    pub fn sent_media_bundles_matching_json(
        &self,
        bundles_json: String,
        text: String,
        session_id: String,
    ) -> Result<String, FfiError> {
        store::sent_media_bundles_matching_json(&bundles_json, &text, &session_id)
            .map_err(|_| FfiError::BadPayload)
    }

    /// One bundle counted from the newest match, or `null`.
    pub fn sent_media_bundle_matching_json(
        &self,
        bundles_json: String,
        text: String,
        session_id: String,
        occurrence_from_end: i64,
    ) -> Result<String, FfiError> {
        store::sent_media_bundle_matching_json(
            &bundles_json,
            &text,
            &session_id,
            occurrence_from_end,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Index of the bundle LRU removes first, or `-1` when empty.
    pub fn sent_media_oldest_index(&self, bundles_json: String) -> Result<i64, FfiError> {
        store::sent_media_oldest_index(&bundles_json).map_err(|_| FfiError::BadPayload)
    }

    /// Trimmed prompt key shown in the conversation.
    pub fn sent_media_prompt_key(&self, text: String) -> String {
        store::sent_media_prompt_key(&text)
    }

    /// True when the operator typed no words.
    pub fn sent_media_is_media_only(&self, raw_user_text: String) -> bool {
        store::sent_media_is_media_only(&raw_user_text)
    }

    /// Safe directory component for one session.
    pub fn sent_media_component(&self, session_id: String) -> String {
        store::sent_media_component(&session_id)
    }

    /// Last path piece for a stored asset file.
    pub fn sent_media_file_name(&self, file_name: String) -> String {
        store::sent_media_file_name(&file_name)
    }

    /// Where a preview file lives for one key.
    pub fn preview_file_path(
        &self,
        directory: String,
        host_id: String,
        session_id: String,
        path: String,
    ) -> String {
        store::preview_file_path(&directory, &host_id, &session_id, &path)
    }

    /// Session folder under the preview cache.
    pub fn preview_session_directory(
        &self,
        directory: String,
        host_id: String,
        session_id: String,
    ) -> String {
        store::preview_session_directory(&directory, &host_id, &session_id)
    }

    /// Preview sidecar metadata JSON, or `null`.
    pub fn preview_load_entry_json(
        &self,
        directory: String,
        host_id: String,
        session_id: String,
        path: String,
    ) -> String {
        store::preview_load_entry_json(&directory, &host_id, &session_id, &path)
    }

    /// Write preview sidecar metadata JSON.
    pub fn preview_store_entry_json(
        &self,
        directory: String,
        host_id: String,
        session_id: String,
        path: String,
        entry_json: String,
    ) -> Result<(), FfiError> {
        store::preview_store_entry_json(&directory, &host_id, &session_id, &path, &entry_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// `{directory}/{host}/{session}.json`.
    pub fn stash_path(&self, directory: String, host_id: String, session_id: String) -> String {
        store::stash_path(&directory, &host_id, &session_id)
    }

    /// `{directory}/{host}` folder for one computer's stash files.
    pub fn stash_host_directory(&self, directory: String, host_id: String) -> String {
        store::stash_host_directory(&directory, &host_id)
    }

    /// Stash records JSON for one session, or `[]`.
    pub fn stash_load_json(
        &self,
        directory: String,
        host_id: String,
        session_id: String,
    ) -> String {
        store::stash_load_json(&directory, &host_id, &session_id)
    }

    /// Validate and atomically write one session's stash records.
    pub fn stash_store_json(
        &self,
        directory: String,
        host_id: String,
        session_id: String,
        records_json: String,
    ) -> Result<(), FfiError> {
        store::stash_store_json(&directory, &host_id, &session_id, &records_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// `{directory}/{sanitized session id}.json`.
    pub fn conversation_path(&self, directory: String, session_id: String) -> String {
        store::conversation_path(&directory, &session_id)
    }

    /// One conversation JSON, or `null` when missing or unreadable.
    pub fn conversation_load_json(&self, directory: String, session_id: String) -> String {
        store::conversation_load_json(&directory, &session_id)
    }

    /// Validate and atomically write one conversation JSON.
    pub fn conversation_store_json(
        &self,
        directory: String,
        session_id: String,
        conversation_json: String,
    ) -> Result<(), FfiError> {
        store::conversation_store_json(&directory, &session_id, &conversation_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Next backoff delay in seconds for one attempt and random draw.
    pub fn backoff_next_delay(
        &self,
        steps: Vec<f64>,
        jitter: f64,
        attempt: u32,
        random: f64,
    ) -> Result<f64, FfiError> {
        store::backoff_next_delay(steps, jitter, attempt, random).map_err(|_| FfiError::BadPayload)
    }

    /// Clamp a jitter fraction into `[0, 0.99]`.
    pub fn backoff_clamped_jitter(&self, jitter: f64) -> f64 {
        store::backoff_clamped_jitter(jitter)
    }

    /// Drawn name for one language wire code.
    pub fn code_syntax_language_display_name(&self, language: String) -> String {
        text::language_display_name(&language)
    }

    /// Language wire code from a file name or path.
    pub fn code_syntax_language_detect_file_name(&self, file_name: String) -> String {
        text::language_detect_file_name(&file_name)
    }

    /// Language wire code from a Markdown fence info string.
    pub fn code_syntax_language_detect_hint(&self, language_hint: Option<String>) -> String {
        text::language_detect_hint(language_hint.as_deref())
    }

    /// Highlighted spans as JSON with UTF-16 offsets.
    pub fn code_highlight_tokenize_json(
        &self,
        source: String,
        language: String,
        byte_limit: u64,
    ) -> String {
        text::tokenize_json(&source, &language, byte_limit)
    }

    /// Parsed Markdown blocks as JSON.
    pub fn markdown_parse_json(&self, source: String) -> String {
        text::markdown_parse_json(&source)
    }

    /// One Markdown image reference and its character length, or `null`.
    pub fn markdown_image_reference_json(&self, source: String) -> String {
        text::markdown_image_reference_json(&source)
    }

    /// Every image reference a paragraph is made of, or `null`.
    pub fn markdown_images_json(&self, lines: Vec<String>) -> String {
        text::markdown_images_json(&lines)
    }

    /// Unified diff rows as JSON.
    pub fn unified_diff_parse_json(&self, patch: String) -> String {
        text::unified_diff_parse_json(&patch)
    }

    /// File name and optional directory for one git path.
    pub fn unified_diff_split_path(&self, path: String) -> SplitPathResult {
        let (file_name, directory) = text::unified_diff_split_path(&path);
        SplitPathResult {
            file_name,
            directory,
        }
    }

    /// Normalize one workspace path.
    pub fn files_normalize_path(&self, raw: String, workspace_root: Option<String>) -> String {
        files::normalize(&raw, workspace_root.as_deref())
    }

    /// Index of the git entry a preview path names, or `-1`.
    pub fn files_match_git_index(
        &self,
        preview_path: String,
        entries_json: String,
        workspace_root: Option<String>,
    ) -> Result<i64, FfiError> {
        files::match_git_index(&preview_path, &entries_json, workspace_root.as_deref())
            .map_err(|_| FfiError::BadPayload)
    }

    /// Aggregated session output files as JSON.
    pub fn files_aggregate_outputs_json(
        &self,
        turns_json: String,
        narrative_json: String,
        workspace_root: Option<String>,
        git_paths_json: String,
    ) -> Result<String, FfiError> {
        files::aggregate_outputs_json(
            &turns_json,
            &narrative_json,
            workspace_root.as_deref(),
            &git_paths_json,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Whether a cached watermark above `2^53` still needs one full re-read.
    pub fn history_needs_precision_repair(
        &self,
        delivered_seq: Option<i64>,
        seq_precision_fixed: Option<bool>,
    ) -> bool {
        files::needs_precision_repair(delivered_seq, seq_precision_fixed)
    }

    /// Whether a cached history page covers a session row.
    pub fn history_is_current_at(
        &self,
        synced_updated_at: Option<i64>,
        content_revision: Option<String>,
        updated_at: i64,
        row_content_revision: Option<String>,
    ) -> bool {
        files::history_is_current_at(
            synced_updated_at,
            content_revision.as_deref(),
            updated_at,
            row_content_revision.as_deref(),
        )
    }

    /// Encode one 13-byte-header state frame.
    pub fn state_frame_encode(
        &self,
        state_code: u8,
        flags: u8,
        interval: u32,
        text_seq: u32,
        text: String,
    ) -> Result<Vec<u8>, FfiError> {
        frame::encode(state_code, flags, interval, text_seq, text).map_err(|_| FfiError::BadPayload)
    }

    /// Decode one state frame with a stable failure kind.
    pub fn state_frame_decode(&self, bytes: Vec<u8>) -> FrameDecodeResult {
        frame::decode(&bytes)
    }

    /// Classify one conversation notice.
    pub fn notice_classify(&self, text: String) -> NoticeKind {
        notice::classify(&text)
    }

    /// Drop provider prefix/quotes from a model name.
    pub fn notice_clean_model_name(&self, raw: String) -> String {
        notice::clean_model_name(&raw)
    }

    /// Canonical reasoning-effort token.
    pub fn notice_normalized_effort(&self, raw: String) -> String {
        notice::normalized_effort(&raw)
    }

    /// What the next `session.messages` read should claim.
    pub fn session_messages_cursor_resolving(
        &self,
        has_page: bool,
        delivered_seq: Option<i64>,
        seq_precision_fixed: Option<bool>,
    ) -> MessagesCursorKind {
        files::messages_cursor_resolving(has_page, delivered_seq, seq_precision_fixed)
    }

    /// Whether an offline stash pull should run now.
    pub fn stash_should_pull(
        &self,
        local_agent_mode: bool,
        connected: bool,
        ready_phase: bool,
        relay_base_url: Option<String>,
        seconds_since_last_pull: Option<f64>,
    ) -> bool {
        files::stash_should_pull(
            local_agent_mode,
            connected,
            ready_phase,
            relay_base_url.as_deref(),
            seconds_since_last_pull,
        )
    }

    /// Normalize a self-hosted relay origin into a bare https origin.
    pub fn server_normalize_origin(&self, origin: String) -> Option<String> {
        route::normalize_origin(&origin)
    }

    /// Build a `mizar://pair?…` URI.
    pub fn pairing_build(
        &self,
        authority: String,
        code: String,
        host_name: String,
        protocol_version: i64,
        base_url: Option<String>,
    ) -> Option<String> {
        pairing::build_uri(
            &authority,
            &code,
            &host_name,
            protocol_version,
            base_url.as_deref(),
        )
    }

    /// Parse a `mizar://pair?…` URI.
    pub fn pairing_parse(&self, input: String) -> Option<PairingTargetInfo> {
        pairing::parse_uri(&input)
    }

    /// Build a pairing target for a discovered self-hosted computer.
    pub fn pairing_self_hosted(
        &self,
        origin: String,
        room: String,
        code: String,
        name: Option<String>,
    ) -> Option<PairingTargetInfo> {
        pairing::self_hosted(&origin, &room, &code, name.as_deref())
    }

    /// Build a direct URL for one authority.
    pub fn pairing_url(&self, authority: String, path: String, scheme: String) -> Option<String> {
        pairing::build_url(&authority, &path, &scheme)
    }

    /// Relay WebSocket URL with an explicit path.
    pub fn pairing_relay_web_socket_url(&self, base_url: String, path: String) -> Option<String> {
        pairing::relay_ws(&base_url, &path)
    }

    /// Relay HTTP URL with an explicit path.
    pub fn pairing_relay_http_url(&self, base_url: String, path: String) -> Option<String> {
        pairing::relay_http(&base_url, &path)
    }

    /// Whether a relay base URL can be dialled.
    pub fn pairing_is_usable_base_url(&self, value: String) -> bool {
        is_usable_base_url(&value)
    }

    /// First non-empty answer line truncated to 80 characters.
    pub fn stash_overlay_title(&self, body: String) -> String {
        overlay::title(&body)
    }

    /// Overlay entries inferred from stash bundle turns.
    pub fn stash_overlay_entries_json(
        &self,
        turns_json: String,
        excluded_session_ids_json: String,
        stored_at_ms: i64,
    ) -> Result<String, FfiError> {
        overlay::entries_json(&turns_json, &excluded_session_ids_json, stored_at_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Host rows plus overlay rows the host does not already show, newest first.
    pub fn stash_overlay_merged_list_json(
        &self,
        host_json: String,
        overlay_json: String,
    ) -> Result<String, FfiError> {
        overlay::merged_list_json(&host_json, &overlay_json).map_err(|_| FfiError::BadPayload)
    }

    /// Scoped overlay file path (SHA-256 of host and scope).
    pub fn stash_overlay_path(
        &self,
        directory: String,
        host_id: String,
        scope_key: String,
    ) -> String {
        overlay::scoped_path(&directory, &host_id, &scope_key)
    }

    /// Legacy host-only overlay file path.
    pub fn stash_overlay_legacy_path(&self, directory: String, host_id: String) -> String {
        overlay::legacy_path(&directory, &host_id)
    }

    /// Host part of an authority, lowercased.
    pub fn local_network_host_of(&self, authority: String) -> Option<String> {
        mizar_runtime::host_of(&authority)
    }

    /// Whether an authority is a local-network route.
    pub fn local_network_is_local(&self, authority: String) -> bool {
        mizar_runtime::is_local(&authority)
    }

    /// Whether an authority dials this device itself.
    pub fn local_network_is_loopback(&self, authority: String) -> bool {
        mizar_runtime::is_loopback(&authority)
    }

    /// Why an authority is not local, when it is not.
    pub fn local_network_reason_not_local(&self, authority: String) -> Option<String> {
        mizar_runtime::reason_not_local(&authority).map(str::to_string)
    }

    /// Scheme-and-host origin of a relay URL, lowercased.
    pub fn relay_canonical_origin(&self, value: String) -> Option<String> {
        tier::canonical_origin(&value)
    }

    /// The other public relay preserving the room path.
    pub fn relay_alternate(&self, base_url: String) -> Option<String> {
        tier::alternate(&base_url)
    }

    /// Rebase a room URL onto another relay origin.
    pub fn relay_rebased(&self, base_url: String, origin: String) -> Option<String> {
        tier::rebased(&base_url, &origin)
    }

    /// Index of the paired host a launch should open, or `-1`.
    pub fn host_preferred_index(
        &self,
        host_ids: Vec<String>,
        paired_at_ms: Vec<i64>,
        last_opened_id: Option<String>,
    ) -> i64 {
        tier::preferred_host_index(&host_ids, &paired_at_ms, last_opened_id.as_deref())
    }

    /// Whether a datagram carries a STUN magic cookie.
    pub fn stun_looks_like_stun(&self, data: Vec<u8>) -> bool {
        mizar_net::looks_like(&data)
    }

    /// Twelve-byte STUN transaction id when the datagram is long enough.
    pub fn stun_transaction_id(&self, data: Vec<u8>) -> Option<Vec<u8>> {
        mizar_net::transaction(&data)
    }

    /// A STUN Binding Request with no attributes.
    pub fn stun_binding_request(&self, transaction_id: Vec<u8>) -> Vec<u8> {
        mizar_net::request(&transaction_id)
    }

    /// Parse a STUN Binding Success Response.
    pub fn stun_parse_binding_response(
        &self,
        data: Vec<u8>,
        expected_transaction_id: Vec<u8>,
    ) -> Option<StunMappedAddress> {
        mizar_net::parse_response(&data, &expected_transaction_id)
    }

    /// Base64url ticket wire form.
    pub fn mizar_net_ticket_encode(
        &self,
        v: i64,
        endpoint_id: String,
        relays: Vec<String>,
        direct: Vec<String>,
    ) -> String {
        mizar_net::ticket_encode(v, &endpoint_id, &relays, &direct)
    }

    /// Parse a base64url ticket wire form.
    pub fn mizar_net_ticket_decode(&self, encoded: String) -> Result<MizarNetTicketInfo, FfiError> {
        mizar_net::ticket_decode(&encoded).map_err(|_| FfiError::BadPayload)
    }

    /// Identity from a raw 32-byte Ed25519 seed.
    pub fn mizar_net_identity_from_seed(&self, seed: Vec<u8>) -> Result<IdentityInfo, FfiError> {
        mizar_net::identity_from_seed(&seed).map_err(|_| FfiError::BadPayload)
    }

    /// Identity derived from a secret and purpose (`host` / `device`).
    pub fn mizar_net_identity_derived(
        &self,
        secret: Vec<u8>,
        purpose: String,
    ) -> Result<IdentityInfo, FfiError> {
        mizar_net::identity_derived(&secret, &purpose).map_err(|_| FfiError::BadPayload)
    }

    /// This phone's identity derived from a device token.
    pub fn mizar_net_identity_device(&self, token: String) -> IdentityInfo {
        mizar_net::identity_device(&token)
    }

    /// Sign a message with the seed's endpoint key.
    pub fn mizar_net_identity_sign(
        &self,
        seed: Vec<u8>,
        message: Vec<u8>,
    ) -> Result<Vec<u8>, FfiError> {
        mizar_net::identity_sign(&seed, &message).map_err(|_| FfiError::BadPayload)
    }

    /// Verify a signature against an endpoint id.
    pub fn mizar_net_identity_verify(
        &self,
        signature: Vec<u8>,
        message: Vec<u8>,
        endpoint_id: String,
    ) -> bool {
        mizar_net::identity_verify(&signature, &message, &endpoint_id)
    }

    /// Session salt bound to the two endpoint ids.
    pub fn mizar_net_session_salt(
        &self,
        local_endpoint_id: String,
        remote_endpoint_id: String,
    ) -> Vec<u8> {
        mizar_net::crypto_session_salt(&local_endpoint_id, &remote_endpoint_id)
    }

    /// Directional session keys derived from an X25519 shared secret.
    pub fn mizar_net_session_keys(
        &self,
        shared_secret: Vec<u8>,
        salt: Vec<u8>,
        local_is_dialer: bool,
    ) -> Result<SessionKeysInfo, FfiError> {
        mizar_net::crypto_session_keys(&shared_secret, &salt, local_is_dialer)
            .map_err(|_| FfiError::BadPayload)
    }

    /// X25519 shared secret for a local secret and remote public key.
    pub fn mizar_net_x25519_shared(
        &self,
        secret: Vec<u8>,
        public_key: Vec<u8>,
    ) -> Result<Vec<u8>, FfiError> {
        mizar_net::crypto_x25519_shared(&secret, &public_key).map_err(|_| FfiError::BadPayload)
    }

    /// X25519 public key for a 32-byte local secret.
    pub fn mizar_net_x25519_public(&self, secret: Vec<u8>) -> Result<Vec<u8>, FfiError> {
        mizar_net::crypto_x25519_public(&secret).map_err(|_| FfiError::BadPayload)
    }

    /// Seal one MizarNet packet body with ChaCha20-Poly1305.
    pub fn mizar_net_seal_data(
        &self,
        key: Vec<u8>,
        packet_number: u32,
        authenticated_data: Vec<u8>,
        plaintext: Vec<u8>,
    ) -> Result<Vec<u8>, FfiError> {
        mizar_net::crypto_seal_data(&key, packet_number, &authenticated_data, &plaintext)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Open one MizarNet packet body; a bad tag returns null.
    pub fn mizar_net_open_data(
        &self,
        key: Vec<u8>,
        packet_number: u32,
        authenticated_data: Vec<u8>,
        sealed: Vec<u8>,
    ) -> Option<Vec<u8>> {
        mizar_net::crypto_open_data(&key, packet_number, &authenticated_data, &sealed)
    }

    /// Build one `MZP1` header.
    pub fn mizar_net_packet_header(
        &self,
        kind: u8,
        connection_id: u64,
        payload_length: u32,
    ) -> Result<Vec<u8>, FfiError> {
        mizar_net::punch_header(kind, connection_id, payload_length)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Parse one `MZP1` header.
    pub fn mizar_net_parse_header(&self, data: Vec<u8>) -> Option<PacketHeaderInfo> {
        mizar_net::punch_parse_header(&data)
    }

    /// Canonical hello signing bytes.
    pub fn mizar_net_handshake_message(
        &self,
        kind: u8,
        connection_id: u64,
        ephemeral_public_key: Vec<u8>,
        endpoint_id: String,
    ) -> Result<Vec<u8>, FfiError> {
        mizar_net::punch_handshake_message(kind, connection_id, &ephemeral_public_key, &endpoint_id)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Build a client/server hello packet.
    pub fn mizar_net_hello(
        &self,
        kind: u8,
        connection_id: u64,
        endpoint_id: String,
        ephemeral_public_key: Vec<u8>,
        signature: Vec<u8>,
    ) -> Result<Vec<u8>, FfiError> {
        mizar_net::punch_hello(
            kind,
            connection_id,
            &endpoint_id,
            &ephemeral_public_key,
            &signature,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Parse a client/server hello packet.
    pub fn mizar_net_parse_hello(&self, data: Vec<u8>) -> Option<ParsedHello> {
        mizar_net::punch_parse_hello(&data)
    }

    /// Build a data packet.
    pub fn mizar_net_data_packet(
        &self,
        connection_id: u64,
        packet_number: u32,
        acks: Vec<u32>,
        message_length: u32,
        sealed: Vec<u8>,
    ) -> Vec<u8> {
        mizar_net::punch_data(connection_id, packet_number, &acks, message_length, &sealed)
    }

    /// Parse a data packet.
    pub fn mizar_net_parse_data(&self, data: Vec<u8>) -> Option<DataPacketInfo> {
        mizar_net::punch_parse_data(&data)
    }

    /// Build an ack packet.
    pub fn mizar_net_ack_packet(&self, connection_id: u64, acks: Vec<u32>) -> Vec<u8> {
        mizar_net::punch_ack(connection_id, &acks)
    }

    /// Parse an ack packet.
    pub fn mizar_net_parse_acks(&self, data: Vec<u8>) -> Option<AcksInfo> {
        mizar_net::punch_parse_acks(&data)
    }

    /// Build a keepalive packet.
    pub fn mizar_net_keepalive(&self, connection_id: u64) -> Vec<u8> {
        mizar_net::punch_keepalive(connection_id)
    }

    /// Build a close packet.
    pub fn mizar_net_close_packet(&self, connection_id: u64, reason: String) -> Vec<u8> {
        mizar_net::punch_close(connection_id, &reason)
    }

    /// Parse a close packet.
    pub fn mizar_net_parse_close(&self, data: Vec<u8>) -> Option<CloseInfo> {
        mizar_net::punch_parse_close(&data)
    }

    /// Encode one signaling message as sorted-key JSON.
    pub fn mizar_net_signal_encode(&self, message: SignalMessageInfo) -> String {
        mizar_net::signal_encode(&message)
    }

    /// Decode one signaling JSON frame.
    pub fn mizar_net_signal_decode(&self, text: String) -> Result<SignalMessageInfo, FfiError> {
        mizar_net::signal_decode(&text).map_err(|_| FfiError::BadPayload)
    }

    /// Sort candidates by ICE priority, best first.
    pub fn mizar_net_sort_candidates(&self, candidates: Vec<CandidateInfo>) -> Vec<CandidateInfo> {
        mizar_net::sort_candidates(&candidates)
    }

    /// Build a twelve-byte NAT-PMP UDP mapping request.
    pub fn mizar_net_natpmp_request(
        &self,
        internal_port: u16,
        suggested: u16,
        lifetime: u32,
    ) -> Vec<u8> {
        mizar_net::natpmp_request(internal_port, suggested, lifetime)
    }

    /// Decode a NAT-PMP mapping response.
    pub fn mizar_net_natpmp_decode(&self, data: Vec<u8>) -> NatpmpDecodeInfo {
        mizar_net::natpmp_decode(&data)
    }

    /// Escape XML text for a SOAP argument.
    pub fn mizar_net_upnp_escape(&self, value: String) -> String {
        mizar_net::upnp_escape(&value)
    }

    /// Build one SOAP envelope from parallel argument lists.
    pub fn mizar_net_upnp_soap_envelope(
        &self,
        action: String,
        service_type: String,
        argument_names: Vec<String>,
        argument_values: Vec<String>,
    ) -> Result<String, FfiError> {
        mizar_net::upnp_soap(&action, &service_type, &argument_names, &argument_values)
            .map_err(|_| FfiError::BadPayload)
    }

    /// The canonical AddPortMapping SOAP body.
    pub fn mizar_net_upnp_add_port_mapping_body(
        &self,
        service_type: String,
        external_port: u16,
        internal_port: u16,
        local_address: String,
        lifetime: u32,
    ) -> String {
        mizar_net::upnp_add_body(
            &service_type,
            external_port,
            internal_port,
            &local_address,
            lifetime,
        )
    }

    /// Extract the UPnP error code from a fault document.
    pub fn mizar_net_upnp_error_code(&self, xml: String) -> String {
        mizar_net::upnp_error(&xml)
    }

    /// Parse an IGD description document into its control endpoint.
    pub fn mizar_net_upnp_parse_description(
        &self,
        xml: String,
        location: String,
    ) -> Option<UpnpDeviceInfo> {
        mizar_net::upnp_description(&xml, &location)
    }

    /// The SSDP M-SEARCH request line.
    pub fn mizar_net_upnp_ssdp_search(&self) -> String {
        mizar_net::upnp_search()
    }

    /// The LOCATION header of an SSDP reply.
    pub fn mizar_net_upnp_ssdp_location(&self, text: String) -> Option<String> {
        mizar_net::upnp_location(&text)
    }

    /// Half-lease renewal interval in milliseconds.
    pub fn mizar_net_upnp_renew_interval_ms(&self, lifetime: u32) -> u64 {
        mizar_net::upnp_renew_ms(lifetime)
    }

    /// IGD service types in preference order.
    pub fn mizar_net_upnp_service_types(&self) -> Vec<String> {
        mizar_net::upnp_service_types()
    }

    /// Apply legacy session rows additively to a stored directory index.
    pub fn session_directory_merge_legacy_json(
        &self,
        index_json: String,
        legacy_json: String,
        agent_id: Option<String>,
        at_reference_seconds: f64,
    ) -> Result<String, FfiError> {
        directory::merge_legacy_json(
            &index_json,
            &legacy_json,
            agent_id.as_deref(),
            at_reference_seconds,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Apply one legacy `session.list` response to a directory index.
    pub fn session_directory_apply_legacy_list_json(
        &self,
        index_json: String,
        legacy_json: String,
        agent_id: Option<String>,
        at_reference_seconds: f64,
    ) -> Result<String, FfiError> {
        directory::apply_legacy_list_json(
            &index_json,
            &legacy_json,
            agent_id.as_deref(),
            at_reference_seconds,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Archive one active session row into the retained historical rows.
    pub fn session_directory_archive_json(
        &self,
        session_id: String,
        index_json: String,
        at_reference_seconds: f64,
    ) -> Result<String, FfiError> {
        directory::archive_json(&session_id, &index_json, at_reference_seconds)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Apply one `session.catalog` result to a directory index.
    pub fn session_directory_apply_catalog_json(
        &self,
        result_json: String,
        index_json: String,
        agent_id: Option<String>,
        at_reference_seconds: f64,
    ) -> Result<String, FfiError> {
        directory::apply_catalog_json(
            &result_json,
            &index_json,
            agent_id.as_deref(),
            at_reference_seconds,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Keep only the session rows a connection bound to one agent may draw.
    pub fn workspace_catalog_scope_sessions_json(
        &self,
        rows_json: String,
        engine: Option<String>,
    ) -> Result<String, FfiError> {
        directory::scope_sessions_json(&rows_json, engine.as_deref())
            .map_err(|_| FfiError::BadPayload)
    }

    /// Keep only the workspace rows a connection bound to one agent may draw.
    pub fn workspace_catalog_scope_workspaces_json(
        &self,
        rows_json: String,
        engine: Option<String>,
    ) -> Result<String, FfiError> {
        directory::scope_workspaces_json(&rows_json, engine.as_deref())
            .map_err(|_| FfiError::BadPayload)
    }

    /// Preserve legacy workspace membership under the narrow complete-list rules.
    pub fn workspace_merge_legacy_membership_json(
        &self,
        fresh_json: String,
        current_json: Option<String>,
        listed_json: String,
        retained_json: String,
    ) -> Result<String, FfiError> {
        directory::merge_legacy_workspace_membership_json(
            &fresh_json,
            current_json.as_deref(),
            &listed_json,
            &retained_json,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Restore and validate the durable session outbox journal JSON.
    ///
    /// Returns an envelope `{"journal": <journal>, ...}` on success, or
    /// `{"journal": null, "error": "corruptJournal"}` when the stored text is
    /// not a valid schema-v1 journal.
    pub fn outbox_restore_json(&self, stored: Option<String>) -> String {
        match mizar_session::restore_json(stored.as_deref()) {
            Ok(journal) => format!(r#"{{"journal":{journal},"result":null}}"#),
            Err(code) => {
                let escaped = serde_json::to_string(&code)
                    .unwrap_or_else(|_| "\"corruptJournal\"".to_string());
                format!(r#"{{"journal":null,"result":null,"error":{escaped}}}"#)
            }
        }
    }

    /// Apply one command to the session outbox journal in the pure kernel.
    ///
    /// The returned envelope always includes the (possibly unchanged) journal
    /// JSON, an optional result, and an optional stable error code.
    pub fn outbox_apply_json(
        &self,
        journal_json: String,
        command_json: String,
        now_iso: String,
    ) -> String {
        mizar_session::apply_json(&journal_json, &command_json, &now_iso)
    }

    /// Flatten raw session records into `ConversationItem` JSON.
    pub fn conversation_items_json(&self, records_json: String) -> Result<String, FfiError> {
        mizar_store::conversation_items_json(&records_json).map_err(|_| FfiError::BadPayload)
    }

    /// Group a `SessionMessagesResult` JSON object's records into turns JSON.
    pub fn conversation_turns_json(&self, result_json: String) -> Result<String, FfiError> {
        mizar_store::conversation_turns_json(&result_json).map_err(|_| FfiError::BadPayload)
    }

    /// Merge two conversation item lists, fresh winning on duplicate ids.
    pub fn merge_conversations_json(
        &self,
        cached_items_json: String,
        fresh_items_json: String,
    ) -> Result<String, FfiError> {
        mizar_store::merge_conversations_json(&cached_items_json, &fresh_items_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Merge conversation turns by id, collapse continuations and repair chains.
    pub fn merge_turns_json(
        &self,
        cached_turns_json: String,
        fresh_turns_json: String,
        preserving_known_items: bool,
    ) -> Result<String, FfiError> {
        mizar_store::merge_turns_json(
            &cached_turns_json,
            &fresh_turns_json,
            preserving_known_items,
        )
        .map_err(|_| FfiError::BadPayload)
    }

    /// Merge items where the cached copy wins on duplicate ids.
    pub fn merge_unknown_echo_json(
        &self,
        cached_items_json: String,
        fresh_items_json: String,
    ) -> Result<String, FfiError> {
        mizar_store::merge_unknown_echo_json(&cached_items_json, &fresh_items_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Detect the first running turn superseded by a later turn.
    pub fn stale_running_turn_json(&self, turns_json: String) -> Result<String, FfiError> {
        mizar_store::stale_running_turn_json(&turns_json).map_err(|_| FfiError::BadPayload)
    }

    /// Settle every stale running turn at the next turn's start.
    pub fn settling_stale_runs_json(&self, turns_json: String) -> Result<String, FfiError> {
        mizar_store::settling_stale_runs_json(&turns_json).map_err(|_| FfiError::BadPayload)
    }

    /// Settle running turns when the host confirms the session stopped.
    pub fn settling_confirmed_runs_json(
        &self,
        turns_json: String,
        end_reference_seconds: f64,
    ) -> Result<String, FfiError> {
        mizar_store::settling_confirmed_runs_json(&turns_json, end_reference_seconds)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Reattach page-edge prompts to the turn they started.
    pub fn reclaim_stranded_prompts_json(&self, turns_json: String) -> Result<String, FfiError> {
        mizar_store::reclaim_stranded_prompts_json(&turns_json).map_err(|_| FfiError::BadPayload)
    }

    /// Fold prompt-less continuation turns into the turn above them.
    pub fn collapse_continuations_json(&self, turns_json: String) -> Result<String, FfiError> {
        mizar_store::collapse_continuations_json(&turns_json).map_err(|_| FfiError::BadPayload)
    }

    /// Give over-folded chains their own steps back when standalone copies exist.
    pub fn repairing_overfolded_chains_json(&self, turns_json: String) -> Result<String, FfiError> {
        mizar_store::repairing_overfolded_chains_json(&turns_json).map_err(|_| FfiError::BadPayload)
    }
}

/// File name and directory split for a git path.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct SplitPathResult {
    /// Last path component.
    pub file_name: String,
    /// Directory before the file name, when present.
    pub directory: Option<String>,
}

impl Default for CoreHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreHandle {
    fn open_link(&self, request: OpenRequest<'_>) {
        let now_ms = *lock(&self.now_ms);
        let mut slot = lock(&self.link);
        if slot.is_none() {
            let bridge = Arc::new(Mutex::new(BridgeQueue::default()));
            let queue = Arc::clone(&bridge);
            let connection = Connection::new(configuration_from(&request), move || BridgeSocket {
                queue: Arc::clone(&queue),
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
            push_pending(&mut lock(&self.pending), failed_event(&error));
        }
        self.take_outbound(link);
        self.observe_phase(link);
    }

    fn deliver_text(&self, text: &str) {
        let mut slot = lock(&self.link);
        let Some(link) = slot.as_mut() else {
            return;
        };
        let was_failed = link.connection.failure().is_some();
        link.connection.receive_text(text);
        // An error frame the host sends before the welcome fails the handshake
        // inside `receive_text`. Surface it as `LinkFailed` on this poll so the
        // shell keeps the code (for example `DEVICE_REVOKED`) instead of only
        // seeing the socket close right afterwards.
        if !was_failed {
            if let Some(error) = link.connection.failure() {
                push_pending(&mut lock(&self.pending), failed_event(error));
            }
        }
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
            let event = match item {
                BridgeOut::Dial { url, headers } => ShellEvent::Dial {
                    url,
                    headers: headers
                        .into_iter()
                        .map(|(name, value)| HeaderPair { name, value })
                        .collect(),
                },
                BridgeOut::Text(text) => ShellEvent::Outbound { text },
                BridgeOut::Close => ShellEvent::Hangup,
            };
            push_pending(&mut pending, event);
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

struct OpenRequest<'a> {
    authority: &'a str,
    base_url: &'a str,
    token: &'a str,
    app_version: &'a str,
    device_model: &'a str,
    engine: &'a str,
    account_id: &'a str,
    locale: &'a str,
    handshake_timeout_ms: u64,
    headers: &'a [HeaderPair],
    endpoint_id: &'a str,
}

fn configuration_from(request: &OpenRequest<'_>) -> Configuration {
    let mut configuration = Configuration::new(request.token);
    if !request.authority.is_empty() {
        configuration = configuration.authority(request.authority);
    }
    if !request.base_url.is_empty() {
        configuration = configuration.base_url(request.base_url);
    }
    if !request.app_version.is_empty() {
        configuration = configuration.app_version(request.app_version);
    }
    if !request.device_model.is_empty() {
        configuration = configuration.device_model(request.device_model);
    }
    if !request.engine.is_empty() {
        configuration = configuration.engine(request.engine);
    }
    if !request.account_id.is_empty() {
        configuration = configuration.account_id(request.account_id);
    }
    if !request.locale.is_empty() {
        configuration = configuration.locale(request.locale);
    }
    if request.handshake_timeout_ms > 0 {
        let timeout = i64::try_from(request.handshake_timeout_ms).unwrap_or(i64::MAX);
        configuration = configuration.handshake_timeout_ms(timeout);
    }
    for header in request.headers {
        configuration = configuration.relay_header(&header.name, &header.value);
    }
    if !request.endpoint_id.is_empty() {
        configuration = configuration.p2p(request.base_url, request.endpoint_id);
    }
    configuration
}

fn session_messages_object(query: &SessionMessagesQuery) -> JsonValue {
    let mut fields = std::collections::BTreeMap::new();
    if query.after_is_null {
        fields.insert("afterSeq".to_string(), JsonValue::Null);
    } else if query.include_after {
        fields.insert("afterSeq".to_string(), JsonValue::Integer(query.after_seq));
    }
    if query.include_before {
        fields.insert(
            "beforeSeq".to_string(),
            JsonValue::Integer(query.before_seq),
        );
    }
    fields.insert(
        "maxMessages".to_string(),
        JsonValue::Integer(query.max_messages),
    );
    if query.include_parent {
        fields.insert(
            "parentSessionId".to_string(),
            json_string(&query.parent_session_id),
        );
    }
    fields.insert("sessionId".to_string(), json_string(&query.session_id));
    if query.include_updated_at {
        fields.insert(
            "updatedAt".to_string(),
            JsonValue::Integer(query.updated_at_ms),
        );
    }
    JsonValue::Object(fields)
}

fn welcome_json(welcome: &WelcomeFrame) -> String {
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("deviceId".to_string(), json_string(&welcome.device_id));
    fields.insert("home".to_string(), json_string(&welcome.home));
    fields.insert("hostId".to_string(), json_string(&welcome.host_id));
    fields.insert("hostName".to_string(), json_string(&welcome.host_name));
    fields.insert(
        "protocolVersion".to_string(),
        JsonValue::Integer(welcome.protocol_version),
    );
    fields.insert("type".to_string(), json_string("welcome"));
    fields.insert("v".to_string(), JsonValue::Integer(1));
    JsonValue::Object(fields).to_json()
}

fn frame_json(frame: &ServerFrame) -> String {
    match frame {
        ServerFrame::Welcome(welcome) => welcome_json(welcome),
        ServerFrame::Unknown { payload, .. } => payload.to_json(),
        ServerFrame::Ok { id, result } => {
            let mut fields = std::collections::BTreeMap::new();
            fields.insert("id".to_string(), json_string(id));
            if let Some(result) = result {
                fields.insert("result".to_string(), result.clone());
            }
            fields.insert("type".to_string(), json_string("ok"));
            fields.insert("v".to_string(), JsonValue::Integer(1));
            JsonValue::Object(fields).to_json()
        }
        ServerFrame::Failure { error, id } => {
            let mut fields = std::collections::BTreeMap::new();
            fields.insert("code".to_string(), json_string(&error.code));
            if let Some(id) = id {
                fields.insert("id".to_string(), json_string(id));
            }
            fields.insert("message".to_string(), json_string(&error.message));
            if error.retryable {
                fields.insert("retryable".to_string(), JsonValue::Bool(true));
            }
            fields.insert("type".to_string(), json_string("error"));
            fields.insert("v".to_string(), JsonValue::Integer(1));
            JsonValue::Object(fields).to_json()
        }
        ServerFrame::Event { name, data } => {
            let mut fields = std::collections::BTreeMap::new();
            fields.insert("data".to_string(), data.clone());
            fields.insert("event".to_string(), json_string(name));
            fields.insert("type".to_string(), json_string("event"));
            fields.insert("v".to_string(), JsonValue::Integer(1));
            JsonValue::Object(fields).to_json()
        }
    }
}

fn json_string(value: &str) -> JsonValue {
    JsonValue::String(value.to_string())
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
    const REDACTED: &str = "<redacted>";
    match command {
        Command::PublishSnapshot { domain, revision } => {
            format!("snapshot:{domain:?}:{revision}")
        }
        Command::Connect {
            authority,
            base_url,
            endpoint_id,
            ..
        } => {
            if !endpoint_id.is_empty() {
                "connect:p2p".to_string()
            } else if authority.is_empty() {
                format!("connect:{base_url}")
            } else {
                format!("connect:{authority}")
            }
        }
        Command::Send { session_id, .. } => format!("send:{session_id}:{REDACTED}"),
        Command::Approval { id, allow } => format!("approval:{id}:{allow}"),
        Command::Question { id, .. } => format!("question:{id}:{REDACTED}"),
        Command::Stop { session_id } => format!("stop:{session_id}"),
        Command::SwitchEngine { engine_id } => format!("engine:{engine_id}"),
        Command::Archive { session_id } => format!("archive:{session_id}"),
        Command::ClearCache => "clear-cache".to_string(),
        Command::PushToken { .. } => format!("push:{REDACTED}"),
        Command::KeychainResult { id, .. } => format!("keychain:{id}:{REDACTED}"),
        Command::Bonjour { name } => format!("bonjour:{name}"),
        Command::SocketText { text } => format!("socket-text:{}", text.len()),
        Command::SocketBinary { bytes } => format!("socket-binary:{}", bytes.len()),
        Command::SocketClosed { .. } => "socket-closed".to_string(),
    }
}

fn is_edge_event(event: &ShellEvent) -> bool {
    matches!(
        event,
        ShellEvent::Approval { .. }
            | ShellEvent::Question { .. }
            | ShellEvent::PlatformRequest { .. }
    )
}

/// Append a shell event without letting the pending queue grow without bound.
///
/// Snapshots coalesce per domain and are the first thing dropped at the
/// capacity. Approval, question, and platform-request edge events are kept
/// ahead of ordinary transport events.
fn push_pending(pending: &mut Vec<ShellEvent>, event: ShellEvent) {
    if let ShellEvent::Snapshot { domain, revision } = &event {
        if let Some(existing) = pending.iter_mut().find(|queued| {
            matches!(
                queued,
                ShellEvent::Snapshot { domain: queued_domain, .. } if queued_domain == domain
            )
        }) {
            *existing = ShellEvent::Snapshot {
                domain: *domain,
                revision: *revision,
            };
            return;
        }
    }
    if pending.len() >= PENDING_CAPACITY {
        let drop_index = pending
            .iter()
            .position(|queued| matches!(queued, ShellEvent::Snapshot { .. }))
            .or_else(|| pending.iter().position(|queued| !is_edge_event(queued)))
            .unwrap_or(0);
        pending.remove(drop_index);
    }
    pending.push(event);
}

#[cfg(test)]
mod tests {
    use super::{
        BalanceClient, CallState, Command, CoreHandle, DurableCreate, EventPull, FfiError,
        HeaderPair, PushRegister, SessionMessagesQuery, SettingsApply, ShellEvent, SkillKnown,
        SnapshotDomain,
    };

    fn direct(authority: &str) -> Command {
        Command::Connect {
            authority: authority.to_string(),
            base_url: String::new(),
            token: "mz_test".to_string(),
            app_version: String::new(),
            device_model: String::new(),
            engine: String::new(),
            account_id: String::new(),
            locale: String::new(),
            handshake_timeout_ms: 0,
            headers: Vec::new(),
            endpoint_id: String::new(),
        }
    }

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
        assert_eq!(
            core.dispatch(Command::Send {
                session_id: "s".to_string(),
                text: "hi".to_string(),
            }),
            Err(FfiError::NotOpen)
        );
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
        assert!(sends.is_empty());
    }

    #[test]
    fn a_prompt_is_queued_on_the_open_link() {
        let core = CoreHandle::new();
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        let _ = core.poll(0);
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
                r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
            )
            .to_string(),
        })
        .unwrap();
        let id = core
            .send_prompt(
                "s1".to_string(),
                "hello".to_string(),
                "req-1".to_string(),
                String::new(),
            )
            .unwrap();
        let events = core.poll(1);
        let frame = events.iter().find_map(|event| match event {
            ShellEvent::Outbound { text } if text.contains("session.prompt") => Some(text),
            _ => None,
        });
        let frame = frame.expect("prompt frame");
        assert!(frame.contains(&id));
        assert!(frame.contains("\"requestId\":\"req-1\""));
        assert!(frame.contains("\"sessionId\":\"s1\""));
        assert!(frame.contains("\"text\":\"hello\""));
        assert!(!frame.contains("\"mode\""));
        assert_eq!(
            core.send_prompt(
                "s1".to_string(),
                String::new(),
                "req-2".to_string(),
                String::new()
            ),
            Err(FfiError::EmptyText)
        );
        let cancel = core.cancel_turn("s1".to_string()).unwrap();
        let archive = core.archive_session("s1".to_string()).unwrap();
        let more = core.poll(2);
        let frame_with = |needle: &str| {
            more.iter().find_map(|event| match event {
                ShellEvent::Outbound { text } if text.contains(needle) => Some(text.clone()),
                _ => None,
            })
        };
        assert!(frame_with(&cancel).unwrap().contains("session.cancel"));
        assert!(frame_with(&archive).unwrap().contains("session.archive"));
        assert_eq!(core.cancel_turn(String::new()), Err(FfiError::BadPayload));
        let closed = CoreHandle::new();
        assert_eq!(closed.cancel_turn("s1".to_string()), Err(FfiError::NotOpen));
        let answer = core
            .answer_approval("req-9".to_string(), "allowed-once".to_string())
            .unwrap();
        let answered = core.poll(3);
        let answer_frame = answered.iter().find_map(|event| match event {
            ShellEvent::Outbound { text } if text.contains(&answer) => Some(text.as_str()),
            _ => None,
        });
        let answer_frame = answer_frame.expect("approval frame");
        assert!(answer_frame.contains("approval.answer"));
        assert!(answer_frame.contains("\"outcome\":\"allowed-once\""));
        assert!(answer_frame.contains("\"requestId\":\"req-9\""));
        assert_eq!(
            core.answer_approval(String::new(), "rejected".to_string()),
            Err(FfiError::BadPayload)
        );
        let question = core
            .answer_question(
                "call-1".to_string(),
                r#"{"answers":[{"id":"q1","selected":["yes"]}]}"#.to_string(),
            )
            .unwrap();
        let questions = core.poll(4);
        let question_frame = questions.iter().find_map(|event| match event {
            ShellEvent::Outbound { text } if text.contains(&question) => Some(text.as_str()),
            _ => None,
        });
        let question_frame = question_frame.expect("question frame");
        assert!(question_frame.contains("question.answer"));
        assert!(question_frame.contains("\"callId\":\"call-1\""));
        assert!(question_frame.contains("\"id\":\"q1\""));
        assert_eq!(
            core.answer_question(String::new(), "{}".to_string()),
            Err(FfiError::BadPayload)
        );
        let attached = core
            .send_attachments(
                "s1".to_string(),
                String::new(),
                "req-att".to_string(),
                "steer".to_string(),
                vec!["a1".to_string(), "a2".to_string()],
            )
            .unwrap();
        let attachments = core.poll(5);
        let attachment_frame = attachments.iter().find_map(|event| match event {
            ShellEvent::Outbound { text } if text.contains(&attached) => Some(text.as_str()),
            _ => None,
        });
        let attachment_frame = attachment_frame.expect("attachment frame");
        assert!(attachment_frame.contains("session.prompt"));
        assert!(attachment_frame.contains("\"attachmentIds\":[\"a1\",\"a2\"]"));
        assert!(attachment_frame.contains("\"mode\":\"steer\""));
        assert!(attachment_frame.contains("\"requestId\":\"req-att\""));
        assert!(!attachment_frame.contains("\"text\""));
        assert_eq!(
            core.send_attachments(
                "s1".to_string(),
                "x".to_string(),
                "req-att-2".to_string(),
                String::new(),
                Vec::new(),
            ),
            Err(FfiError::BadPayload)
        );
        let created = core.create_session("/tmp/work".to_string()).unwrap();
        let forked = core.fork_session("s1".to_string(), 42).unwrap();
        let spawned = core.poll(6);
        let spawned_frame = |needle: &str| {
            spawned.iter().find_map(|event| match event {
                ShellEvent::Outbound { text } if text.contains(needle) => Some(text.clone()),
                _ => None,
            })
        };
        let create_frame = spawned_frame(&created).expect("create frame");
        assert!(create_frame.contains("session.create"));
        assert!(create_frame.contains("\"cwd\":\"/tmp/work\""));
        let fork_frame = spawned_frame(&forked).expect("fork frame");
        assert!(fork_frame.contains("session.fork"));
        assert!(fork_frame.contains("\"atSeq\":42"));
        assert!(fork_frame.contains("\"sessionId\":\"s1\""));
        assert_eq!(
            core.fork_session(String::new(), 1),
            Err(FfiError::BadPayload)
        );
        let present = core.report_presence(true).unwrap();
        let forgotten = core.unregister_push().unwrap();
        let push = core.poll(7);
        let push_frame = |needle: &str| {
            push.iter().find_map(|event| match event {
                ShellEvent::Outbound { text } if text.contains(needle) => Some(text.clone()),
                _ => None,
            })
        };
        let presence = push_frame(&present).expect("presence frame");
        assert!(presence.contains("push.presence"));
        assert!(presence.contains("\"foreground\":true"));
        let unregister = push_frame(&forgotten).expect("unregister frame");
        assert!(unregister.contains("push.unregister"));
        assert!(!unregister.contains("\"payload\""));
        let model = core
            .set_model(
                "s1".to_string(),
                "openai".to_string(),
                "gpt".to_string(),
                String::new(),
                false,
            )
            .unwrap();
        let permission = core
            .set_permission("s1".to_string(), "ask".to_string())
            .unwrap();
        let settings = core.poll(8);
        let settings_frame = |needle: &str| {
            settings.iter().find_map(|event| match event {
                ShellEvent::Outbound { text } if text.contains(needle) => Some(text.clone()),
                _ => None,
            })
        };
        let model_frame = settings_frame(&model).expect("model frame");
        assert!(model_frame.contains("session.model.set"));
        assert!(model_frame.contains("\"provider\":\"openai\""));
        assert!(model_frame.contains("\"model\":\"gpt\""));
        assert!(!model_frame.contains("reasoningEffort"));
        let permission_frame = settings_frame(&permission).expect("permission frame");
        assert!(permission_frame.contains("session.permission.set"));
        assert!(permission_frame.contains("\"preset\":\"ask\""));
        let apply = core.session_settings_apply_json(SettingsApply {
            operation_id: "operation-1".to_string(),
            session_id: "session-1".to_string(),
            expected_revision: "900719925474099312345".to_string(),
            provider: "provider-a".to_string(),
            model: "model-a".to_string(),
            effort: "high".to_string(),
            include_model: true,
            include_effort: true,
            permission_preset: "read-only".to_string(),
            include_permission: true,
        });
        assert!(apply.contains("\"expectedRevision\":\"900719925474099312345\""));
        assert!(apply.contains("\"operationId\":\"operation-1\""));
        assert!(apply.contains("\"reasoningEffort\":\"high\""));
        assert!(apply.contains("\"permissionPreset\":\"read-only\""));
        let cleared = core.session_settings_apply_json(SettingsApply {
            operation_id: "operation-1".to_string(),
            session_id: "session-1".to_string(),
            expected_revision: "1".to_string(),
            provider: String::new(),
            model: String::new(),
            effort: String::new(),
            include_model: false,
            include_effort: false,
            permission_preset: String::new(),
            include_permission: false,
        });
        assert!(cleared.contains("\"model\":null"));
        assert!(cleared.contains("\"permissionPreset\":null"));
        assert_eq!(
            core.session_operation_status_json(
                "operation-1".to_string(),
                String::new(),
                "codex".to_string()
            ),
            r#"{"engineId":"codex","operationId":"operation-1"}"#
        );
        assert!(core
            .session_operation_status_json("operation-1".to_string(), String::new(), String::new())
            .is_empty());
        let registered = core.push_register_json(PushRegister {
            token: "tok".to_string(),
            include_platform: false,
            environment: "production".to_string(),
            locale: "zh".to_string(),
            device_class: "phone".to_string(),
            live_activity_version: 2,
            observed_at_ms: 1_798_670_574_764,
            live_activity_token: String::new(),
            include_live_activity_token: false,
            live_activity_start_token: String::new(),
            include_start_token: false,
            muted_kinds: vec!["tool".to_string()],
        });
        assert!(registered.contains("\"liveActivityVersion\":2"));
        assert!(registered.contains("\"liveActivityTokenObservedAt\":1798670574764"));
        assert!(registered.contains("\"mutedKinds\":[\"tool\"]"));
        assert!(!registered.contains("platform"));
        assert!(!registered.contains("liveActivityToken\""));
        let monitor = core.push_register_json(PushRegister {
            token: "tok".to_string(),
            include_platform: true,
            environment: "production".to_string(),
            locale: "zh".to_string(),
            device_class: "phone".to_string(),
            live_activity_version: 2,
            observed_at_ms: 1,
            live_activity_token: "card".to_string(),
            include_live_activity_token: true,
            live_activity_start_token: String::new(),
            include_start_token: false,
            muted_kinds: Vec::new(),
        });
        assert!(monitor.contains("\"platform\":\"ios\""));
        assert!(monitor.contains("\"liveActivityToken\":\"card\""));
        assert!(!monitor.contains("mutedKinds"));
    }

    #[test]
    fn connect_queues_the_dial_and_a_welcome_does_not_dial_again() {
        let core = CoreHandle::new();
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        let events = core.poll(0);
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Dial { url, .. } if url == "ws://127.0.0.1:19390/mizar/v1/ws"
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

        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        assert_eq!(core.poll(66), Vec::<ShellEvent>::new());
    }

    #[test]
    fn an_async_error_frame_before_welcome_becomes_link_failed() {
        let core = CoreHandle::new();
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        let dialed = core.poll(0);
        assert!(dialed
            .iter()
            .any(|event| matches!(event, ShellEvent::Dial { .. })));
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"v":1,"type":"error","code":"DEVICE_REVOKED","#,
                r#""message":"this device is not paired, or was revoked","retryable":false}"#
            )
            .to_string(),
        })
        .unwrap();
        let events = core.poll(1);
        assert!(
            events.iter().any(|event| matches!(
                event,
                ShellEvent::LinkFailed { code, message }
                    if code == "DEVICE_REVOKED" && message.contains("not paired")
            )),
            "expected the host error frame to surface as LinkFailed, got {events:?}"
        );
        assert!(core.welcome_json().is_empty());
    }

    #[test]
    fn an_empty_authority_fails_without_a_dial() {
        let core = CoreHandle::new();
        core.dispatch(direct("")).unwrap();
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
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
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

    #[test]
    fn a_relay_dial_carries_upgrade_headers_and_the_welcome() {
        let core = CoreHandle::new();
        core.dispatch(Command::Connect {
            authority: String::new(),
            base_url: "https://relay.example/room".to_string(),
            token: "mz_test".to_string(),
            app_version: "1.0.4".to_string(),
            device_model: String::new(),
            engine: String::new(),
            account_id: String::new(),
            locale: String::new(),
            handshake_timeout_ms: 6_000,
            headers: vec![HeaderPair {
                name: "x-mizar-account".to_string(),
                value: "acct".to_string(),
            }],
            endpoint_id: String::new(),
        })
        .unwrap();
        let events = core.poll(0);
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Dial { url, headers }
                if url == "wss://relay.example/room/mizar/v1/ws"
                    && headers.iter().any(|header| header.name == "x-mizar-account" && header.value == "acct")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Outbound { text } if text.contains("\"appVersion\":\"1.0.4\"")
        )));
        assert!(core.welcome_json().is_empty());
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
                r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
            )
            .to_string(),
        })
        .unwrap();
        let welcome = mizar_protocol::parse_json(&core.welcome_json()).unwrap();
        assert_eq!(
            welcome.get("hostName").and_then(|value| value.as_str()),
            Some("mac")
        );
        assert_eq!(
            welcome.get("type").and_then(|value| value.as_str()),
            Some("welcome")
        );

        let subscription = core.open_events();
        core.dispatch(Command::SocketText {
            text: r#"{"data":{"n":1},"event":"session.changed","type":"event","v":1}"#.to_string(),
        })
        .unwrap();
        match core.take_event(subscription) {
            EventPull::Frame { json } => {
                assert!(json.contains("session.changed"));
                assert!(json.contains("\"n\":1"));
            }
            other => panic!("expected a frame, got {other:?}"),
        }

        core.close_link();
        assert_eq!(core.close_reason(), "disconnected");
        let closed = core.poll(90);
        assert!(closed
            .iter()
            .any(|event| matches!(event, ShellEvent::Hangup)));
    }

    #[test]
    fn a_punched_dial_is_handed_to_the_shell() {
        let core = CoreHandle::new();
        core.dispatch(Command::Connect {
            authority: String::new(),
            base_url: "https://relay.example/room".to_string(),
            token: "mz_test".to_string(),
            app_version: String::new(),
            device_model: String::new(),
            engine: String::new(),
            account_id: String::new(),
            locale: "zh".to_string(),
            handshake_timeout_ms: 5_000,
            headers: Vec::new(),
            endpoint_id: "ERERERERERERERERERERERERERERERERERERERERERE".to_string(),
        })
        .unwrap();
        let events = core.poll(0);
        let dial = events.iter().find_map(|event| match event {
            ShellEvent::Dial { url, headers } => Some((url, headers)),
            _ => None,
        });
        let (url, headers) = dial.expect("a punched dial");
        assert!(url.starts_with("mizar-net://dial?t="), "{url}");
        assert!(headers.is_empty());
        let ticket = mizar_protocol::Ticket::from_dial_url(url).expect("ticket");
        assert_eq!(
            ticket.endpoint_id,
            "ERERERERERERERERERERERERERERERERERERERERERE"
        );
        assert_eq!(
            ticket.relays,
            vec!["https://relay.example/room".to_string()]
        );
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::Outbound { text }
                if text.contains("\"type\":\"hello\"") && text.contains("\"locale\":\"zh\"")
        )));
    }

    #[test]
    fn a_state_frame_is_readable_and_then_drained() {
        let core = CoreHandle::new();
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        let _ = core.poll(0);
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
                r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
            )
            .to_string(),
        })
        .unwrap();
        let frame =
            mizar_protocol::StateFrame::begin(mizar_protocol::SessionState::Thinking, 1, "");
        let mut bytes = Vec::new();
        bytes.push(2);
        bytes.extend_from_slice(b"s1");
        bytes.extend_from_slice(&frame.encode());
        core.dispatch(Command::SocketBinary { bytes }).unwrap();
        assert_eq!(core.session_state_code("s1".to_string()), 1);
        assert_eq!(core.streamed_text("s1".to_string()), "");
        assert!(!core.state_is_stale("s1".to_string(), 0));
        let drained = core.drain_state_frames("s1".to_string());
        assert_eq!(drained.len(), 1);
        assert_eq!(
            mizar_protocol::StateFrame::decode(&drained[0])
                .unwrap()
                .state,
            mizar_protocol::SessionState::Thinking
        );
        assert!(core.drain_state_frames("s1".to_string()).is_empty());
        assert_eq!(core.session_state_code("missing".to_string()), -1);
    }

    #[test]
    fn shell_read_objects_keep_their_keys() {
        let core = CoreHandle::new();
        assert_eq!(
            core.session_id_json("session-1".to_string()),
            r#"{"sessionId":"session-1"}"#
        );
        assert_eq!(core.session_catalog_json(String::new(), false), "{}");
        assert_eq!(
            core.session_catalog_json("cursor-1".to_string(), true),
            r#"{"cursor":"cursor-1"}"#
        );
        assert_eq!(
            core.skill_catalog_json(vec![SkillKnown {
                id: "skill-a".to_string(),
                fingerprint: "finger".to_string(),
            }]),
            r#"{"known":[{"fingerprint":"finger","id":"skill-a"}]}"#
        );
        assert_eq!(core.skill_catalog_json(Vec::new()), r#"{"known":[]}"#);
        assert_eq!(
            core.relay_set_json("https://relay.example".to_string()),
            r#"{"url":"https://relay.example"}"#
        );
        assert_eq!(
            core.account_balance_json(BalanceClient {
                version: "app".to_string(),
                locale: "zh_CN".to_string(),
                timezone_offset_seconds: -28_800,
            }),
            r#"{"client":{"locale":"zh_CN","timezoneOffsetSeconds":-28800,"version":"app"}}"#
        );
        assert_eq!(
            core.durable_session_create_json(DurableCreate {
                cwd: "/tmp".to_string(),
                operation_id: "operation-1".to_string(),
                engine_id: "dsh".to_string(),
            }),
            r#"{"cwd":"/tmp","engineId":"dsh","operationId":"operation-1"}"#
        );
        assert_eq!(
            core.workspace_create_json("Projects".to_string()),
            r#"{"name":"Projects"}"#
        );
    }

    fn messages_query() -> SessionMessagesQuery {
        SessionMessagesQuery {
            session_id: "session-1".to_string(),
            parent_session_id: String::new(),
            include_parent: false,
            before_seq: 0,
            include_before: false,
            after_seq: 0,
            include_after: false,
            after_is_null: false,
            max_messages: 200,
            updated_at_ms: 0,
            include_updated_at: false,
        }
    }

    #[test]
    fn recorded_redacts_secret_fields_and_is_bounded() {
        let core = CoreHandle::new();
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        let _ = core.poll(0);
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
                r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
            )
            .to_string(),
        })
        .unwrap();
        core.dispatch(Command::PushToken {
            token: "push-secret-token".to_string(),
        })
        .unwrap();
        core.dispatch(Command::KeychainResult {
            id: "key-1".to_string(),
            payload: "keychain-secret-payload".to_string(),
        })
        .unwrap();
        core.dispatch(Command::Question {
            id: "q-1".to_string(),
            answer: "question-secret-answer".to_string(),
        })
        .unwrap();
        core.dispatch(Command::Send {
            session_id: "s1".to_string(),
            text: "send-secret-text".to_string(),
        })
        .unwrap();
        let joined = core.recorded().join("\n");
        for secret in [
            "push-secret-token",
            "keychain-secret-payload",
            "question-secret-answer",
            "send-secret-text",
        ] {
            assert!(!joined.contains(secret), "leaked {secret} in {joined}");
        }
        assert!(joined.contains("push:<redacted>"));
        assert!(joined.contains("keychain:key-1:<redacted>"));
        assert!(joined.contains("question:q-1:<redacted>"));
        assert!(joined.contains("send:s1:<redacted>"));

        for index in 0..400 {
            core.dispatch(Command::PushToken {
                token: format!("tok-{index}"),
            })
            .unwrap();
        }
        let recorded = core.recorded();
        assert_eq!(recorded.len(), 256);
        assert!(recorded.last().unwrap().starts_with("push:<redacted>"));
    }

    #[test]
    fn pending_shell_events_are_bounded() {
        let core = CoreHandle::new();
        core.dispatch(direct("127.0.0.1:19390")).unwrap();
        let _ = core.poll(0);
        core.dispatch(Command::SocketText {
            text: concat!(
                r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"host-1","#,
                r#""hostName":"mac","protocolVersion":1,"type":"welcome","v":1}"#
            )
            .to_string(),
        })
        .unwrap();
        for _ in 0..300 {
            core.begin_call("ping".to_string(), String::new()).unwrap();
        }
        let events = core.poll(1);
        let outbound = events
            .iter()
            .filter(|event| matches!(event, ShellEvent::Outbound { .. }))
            .count();
        assert!(outbound > 0);
        assert!(outbound <= 256);
    }

    #[test]
    fn message_pages_keep_large_sequences() {
        let core = CoreHandle::new();
        assert_eq!(
            core.session_messages_json(messages_query()),
            r#"{"maxMessages":200,"sessionId":"session-1"}"#
        );
        let mut empty_after = messages_query();
        empty_after.after_is_null = true;
        empty_after.max_messages = 50;
        assert_eq!(
            core.session_messages_json(empty_after),
            r#"{"afterSeq":null,"maxMessages":50,"sessionId":"session-1"}"#
        );
        let mut delta = messages_query();
        delta.include_after = true;
        delta.after_seq = 1_798_025_100_803_000_001;
        assert_eq!(
            core.session_messages_json(delta),
            r#"{"afterSeq":1798025100803000001,"maxMessages":200,"sessionId":"session-1"}"#
        );
        let mut child = messages_query();
        child.include_parent = true;
        child.parent_session_id = "parent-1".to_string();
        child.include_before = true;
        child.before_seq = 3;
        child.max_messages = 20;
        assert_eq!(
            core.session_messages_json(child.clone()),
            r#"{"beforeSeq":3,"maxMessages":20,"parentSessionId":"parent-1","sessionId":"session-1"}"#
        );
        let mut synced = messages_query();
        synced.include_updated_at = true;
        synced.updated_at_ms = 10;
        assert_eq!(
            core.session_sync_json(vec![synced], 100, 4),
            r#"{"items":[{"maxMessages":200,"sessionId":"session-1","updatedAt":10}],"maxBytes":100,"maxItems":4}"#
        );
    }
}
