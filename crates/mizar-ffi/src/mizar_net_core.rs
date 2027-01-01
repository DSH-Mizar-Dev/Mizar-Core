//! Pure punch engine and punched-session state machines for phone shells.
//!
//! These objects own the state that used to be duplicated in Swift
//! `MizarNetQUICEngine` and `MizarNetSession`. Sockets, clocks, and entropy
//! stay with the caller; every method takes `now_ms` or bytes explicitly.

use std::sync::{Mutex, MutexGuard};

use mizar_protocol::{Candidate, CandidateKind, Identity, PortMapping};
use mizar_runtime::{
    Intent, Policy, PunchEngine, PunchEngineError, PunchHealth, PunchOpen, PunchRole, PunchSession,
    SocketAddr,
};

use crate::FfiError;

/// Numbers the punch engine reads.
#[derive(uniffi::Record, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PunchPolicyInfo {
    /// Hellos sent to every remote address per punch attempt.
    pub punch_rounds: u32,
    /// Pause between rounds, in milliseconds.
    pub punch_interval_ms: u64,
    /// Plaintext bytes per session datagram. `0` selects the session default.
    pub stream_chunk_bytes: u32,
    /// Session keepalive, in milliseconds. `0` selects the session default.
    pub keepalive_ms: u64,
    /// How long `start` waits for STUN, in milliseconds.
    pub stun_budget_ms: u64,
    /// How long an acceptor punch keeps sending, in milliseconds.
    pub acceptor_punch_window_ms: u64,
    /// How long a commit waits for both session kinds, in milliseconds.
    pub punch_answer_grace_ms: u64,
    /// How long a dial waits for a remote address, in milliseconds.
    pub candidate_grace_ms: u64,
}

impl PunchPolicyInfo {
    fn to_runtime(self) -> Policy {
        Policy {
            punch_rounds: self.punch_rounds,
            punch_interval_ms: self.punch_interval_ms,
            stream_chunk_bytes: usize::try_from(self.stream_chunk_bytes).unwrap_or(usize::MAX),
            keepalive_ms: self.keepalive_ms,
            stun_budget_ms: self.stun_budget_ms,
            acceptor_punch_window_ms: self.acceptor_punch_window_ms,
            punch_answer_grace_ms: self.punch_answer_grace_ms,
            candidate_grace_ms: self.candidate_grace_ms,
        }
    }
}

/// A host name or address and a UDP port.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct HostPortInfo {
    /// Host name or numeric address.
    pub ip: String,
    /// UDP port.
    pub port: u16,
}

impl HostPortInfo {
    fn to_socket_addr(&self) -> SocketAddr {
        SocketAddr {
            host: self.ip.clone(),
            port: self.port,
        }
    }
}

/// Where a candidate address came from.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateKindInfo {
    /// An address on a local interface.
    Host,
    /// The public side of a NAT, as a STUN server observed it.
    ServerReflexive,
    /// An allocation on a relay.
    Relay,
}

impl CandidateKindInfo {
    pub(crate) fn to_runtime(self) -> CandidateKind {
        match self {
            Self::Host => CandidateKind::Host,
            Self::ServerReflexive => CandidateKind::ServerReflexive,
            Self::Relay => CandidateKind::Relay,
        }
    }

    pub(crate) fn from_runtime(kind: CandidateKind) -> Self {
        match kind {
            CandidateKind::Host => Self::Host,
            CandidateKind::ServerReflexive => Self::ServerReflexive,
            CandidateKind::Relay => Self::Relay,
        }
    }
}

/// One address a peer may answer on.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct CandidateInfo {
    /// Host, server-reflexive, or relay.
    pub kind: CandidateKindInfo,
    /// IPv4, IPv6, or a host name.
    pub address: String,
    /// UDP port.
    pub port: u16,
    /// ICE-style priority. Higher is tried first. `0` selects the default
    /// priority for the candidate kind.
    pub priority: i64,
}

impl CandidateInfo {
    pub(crate) fn to_runtime(&self) -> Candidate {
        let kind = self.kind.to_runtime();
        if self.priority == 0 {
            Candidate::new(kind, self.address.clone(), self.port, 0)
        } else {
            Candidate {
                kind,
                address: self.address.clone(),
                port: self.port,
                priority: self.priority,
            }
        }
    }

    pub(crate) fn from_runtime(candidate: &Candidate) -> Self {
        Self {
            kind: CandidateKindInfo::from_runtime(candidate.kind),
            address: candidate.address.clone(),
            port: candidate.port,
            priority: candidate.priority,
        }
    }
}

/// One datagram the engine wants on the wire.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct DatagramInfo {
    /// Far address.
    pub ip: String,
    /// Far UDP port.
    pub port: u16,
    /// `MZP1` or STUN bytes.
    pub bytes: Vec<u8>,
}

/// What the connection told the engine it is doing.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum PunchIntentInfo {
    /// This side dials. Offered candidates do not start a punch-back.
    Dial,
    /// This side waits. Offered candidates start one acceptor punch.
    Accept,
}

impl PunchIntentInfo {
    fn to_runtime(self) -> Intent {
        match self {
            Self::Dial => Intent::Dial,
            Self::Accept => Intent::Accept,
        }
    }
}

/// Why a dial ended without a session.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum DialOutcomeInfo {
    /// The dial committed to a session.
    Connected {
        /// Adopted connection id.
        connection_id: u64,
    },
    /// The dial failed.
    Failed {
        /// Human-readable reason.
        message: String,
    },
}

/// A granted forwarding from the router.
#[derive(uniffi::Record, Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortMappingInfo {
    /// The port the router forwards.
    pub external_port: u16,
    /// Seconds the router promised. Zero means permanent.
    pub lifetime_seconds: u32,
}

impl PortMappingInfo {
    fn to_runtime(self) -> PortMapping {
        PortMapping {
            external_port: self.external_port,
            lifetime_seconds: self.lifetime_seconds,
        }
    }
}

/// Session health.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum PunchHealthInfo {
    /// No round-trip sample yet.
    Unknown,
    /// Acks are arriving and the idle timer is quiet.
    Healthy {
        /// Smoothed round-trip time, in milliseconds.
        rtt_ms: i64,
    },
    /// Idle, stalled, closed, or too many packets are unacked.
    Degraded {
        /// Smoothed round-trip time, in milliseconds.
        rtt_ms: i64,
        /// Loss estimate, `0` to `100`.
        loss_percent: u8,
    },
}

impl PunchHealthInfo {
    fn from_runtime(health: PunchHealth) -> Self {
        match health {
            PunchHealth::Unknown => Self::Unknown,
            PunchHealth::Healthy { rtt_ms } => Self::Healthy { rtt_ms },
            PunchHealth::Degraded {
                rtt_ms,
                loss_percent,
            } => Self::Degraded {
                rtt_ms,
                loss_percent,
            },
        }
    }
}

/// Which side of a punched session this is.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum PunchRoleInfo {
    /// This side sent the client hello.
    Dialer,
    /// This side answered with the server hello.
    Acceptor,
}

impl PunchRoleInfo {
    fn to_runtime(self) -> PunchRole {
        match self {
            Self::Dialer => PunchRole::Dialer,
            Self::Acceptor => PunchRole::Acceptor,
        }
    }

    fn from_runtime(role: PunchRole) -> Self {
        match role {
            PunchRole::Dialer => Self::Dialer,
            PunchRole::Acceptor => Self::Acceptor,
        }
    }
}

struct EngineInner {
    engine: PunchEngine,
    bind: SocketAddr,
    stun_servers: Vec<SocketAddr>,
}

/// Scripted punch engine; the shell moves bytes and advances the clock.
#[derive(uniffi::Object)]
pub struct PunchEngineCore {
    inner: Mutex<EngineInner>,
}

pub(crate) fn engine_from_identity(
    identity: Identity,
    policy: Option<PunchPolicyInfo>,
) -> PunchEngineCore {
    let policy = policy.map(PunchPolicyInfo::to_runtime).unwrap_or_default();
    PunchEngineCore {
        inner: Mutex::new(EngineInner {
            engine: PunchEngine::new(identity, policy),
            bind: SocketAddr {
                host: String::new(),
                port: 0,
            },
            stun_servers: Vec::new(),
        }),
    }
}

#[uniffi::export]
impl PunchEngineCore {
    /// An engine that has not bound or started yet.
    ///
    /// `seed` must be a 32-byte Ed25519 seed. `policy` of `None` uses the
    /// standard phone policy.
    #[uniffi::constructor]
    pub fn new(seed: Vec<u8>, policy: Option<PunchPolicyInfo>) -> Result<Self, FfiError> {
        let seed: [u8; 32] = seed.try_into().map_err(|_| FfiError::BadPayload)?;
        let policy = policy.map(PunchPolicyInfo::to_runtime).unwrap_or_default();
        Ok(Self {
            inner: Mutex::new(EngineInner {
                engine: PunchEngine::new(Identity::from_seed(seed), policy),
                bind: SocketAddr {
                    host: String::new(),
                    port: 0,
                },
                stun_servers: Vec::new(),
            }),
        })
    }

    /// This endpoint's id.
    pub fn endpoint_id(&self) -> String {
        lock(&self.inner).engine.endpoint_id().to_string()
    }

    /// The bound address datagrams are sent from, once started.
    pub fn local_address(&self) -> HostPortInfo {
        let inner = lock(&self.inner);
        let address = inner.engine.local_address();
        HostPortInfo {
            ip: address.host.clone(),
            port: address.port,
        }
    }

    /// Address the local socket is bound to. Pass it before `start`.
    pub fn set_local_address(&self, ip: String, port: u16) {
        lock(&self.inner).bind = SocketAddr { host: ip, port };
    }

    /// STUN servers to ask when `start` or `network_changed` arms gathering.
    pub fn set_stun_servers(&self, servers: Vec<HostPortInfo>) {
        lock(&self.inner).stun_servers = servers.iter().map(HostPortInfo::to_socket_addr).collect();
    }

    /// Next dial or punch uses this connection id.
    pub fn push_connection_id(&self, id: u64) {
        lock(&self.inner).engine.push_connection_id(id);
    }

    /// Next ephemeral secret, which must be 32 bytes.
    pub fn push_ephemeral_secret(&self, secret: Vec<u8>) -> Result<(), FfiError> {
        let secret: [u8; 32] = secret.try_into().map_err(|_| FfiError::BadPayload)?;
        lock(&self.inner).engine.push_ephemeral_secret(secret);
        Ok(())
    }

    /// Next STUN transaction id, which must be 12 bytes. Empty input is ignored.
    pub fn push_stun_transaction(&self, id: Vec<u8>) -> Result<(), FfiError> {
        if id.is_empty() {
            return Ok(());
        }
        let id: [u8; 12] = id.try_into().map_err(|_| FfiError::BadPayload)?;
        lock(&self.inner).engine.push_stun_transaction(id);
        Ok(())
    }

    /// Dial or accept.
    pub fn note_intent(&self, intent: PunchIntentInfo) {
        lock(&self.inner).engine.note_intent(intent.to_runtime());
    }

    /// Bind and gather. A second call does nothing.
    pub fn start(&self, now_ms: u64, hosts: Vec<String>) -> Result<(), FfiError> {
        let mut inner = lock(&self.inner);
        let bind = inner.bind.clone();
        let stun_servers = inner.stun_servers.clone();
        inner
            .engine
            .start(now_ms, bind, &hosts, &stun_servers)
            .map_err(map_engine_error)
    }

    /// Close sessions, drop the dial, and forget candidates.
    pub fn shutdown(&self) {
        lock(&self.inner).engine.shutdown();
    }

    /// Replace host candidates and ask STUN again. Live sessions stay put.
    pub fn network_changed(&self, now_ms: u64, hosts: Vec<String>) {
        lock(&self.inner).engine.network_changed(now_ms, &hosts);
    }

    /// Candidates the peer announced.
    pub fn offer_candidates(&self, now_ms: u64, candidates: Vec<CandidateInfo>) {
        let candidates: Vec<Candidate> = candidates.iter().map(CandidateInfo::to_runtime).collect();
        lock(&self.inner)
            .engine
            .offer_candidates(now_ms, &candidates);
    }

    /// Candidates this endpoint would put in a signaling hello.
    pub fn local_candidates(&self) -> Vec<CandidateInfo> {
        lock(&self.inner)
            .engine
            .local_candidates()
            .iter()
            .map(CandidateInfo::from_runtime)
            .collect()
    }

    /// Start a dial. `Ok(Some(id))` adopts an existing session; `Ok(None)`
    /// means the dial is in flight.
    pub fn begin_dial(
        &self,
        now_ms: u64,
        endpoint_id: String,
        hints: Vec<HostPortInfo>,
        timeout_ms: u64,
    ) -> Result<Option<u64>, FfiError> {
        let hints: Vec<String> = hints
            .iter()
            .map(|hint| format!("{}:{}", hint.ip, hint.port))
            .collect();
        lock(&self.inner)
            .engine
            .begin_dial(now_ms, &endpoint_id, &hints, timeout_ms)
            .map_err(map_engine_error)
    }

    /// Feed one datagram that arrived from `ip:port`.
    pub fn push_inbound(&self, now_ms: u64, ip: String, port: u16, bytes: Vec<u8>) {
        lock(&self.inner)
            .engine
            .push_inbound(now_ms, SocketAddr { host: ip, port }, &bytes);
    }

    /// Advance punch rounds, commits, and session timers to `now_ms`.
    pub fn poll(&self, now_ms: u64) {
        lock(&self.inner).engine.poll(now_ms);
    }

    /// Datagrams produced since the last drain.
    pub fn drain_outbound(&self) -> Vec<DatagramInfo> {
        lock(&self.inner)
            .engine
            .drain_outbound()
            .into_iter()
            .map(|datagram| DatagramInfo {
                ip: datagram.destination.host,
                port: datagram.destination.port,
                bytes: datagram.bytes,
            })
            .collect()
    }

    /// The dial's outcome, if one is ready. Taking it frees the dial slot.
    pub fn take_outcome(&self) -> Option<DialOutcomeInfo> {
        lock(&self.inner)
            .engine
            .take_outcome()
            .map(|outcome| match outcome {
                Ok(connection_id) => DialOutcomeInfo::Connected { connection_id },
                Err(error) => DialOutcomeInfo::Failed {
                    message: engine_error_message(error),
                },
            })
    }

    /// Next session offered to an accepting connection.
    pub fn take_incoming(&self) -> Option<u64> {
        lock(&self.inner).engine.take_incoming()
    }

    /// Send one message on a live session.
    pub fn send(&self, connection_id: u64, bytes: Vec<u8>, now_ms: u64) -> Result<(), FfiError> {
        lock(&self.inner)
            .engine
            .send(connection_id, &bytes, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Next reassembled message on a session.
    pub fn pop_message(&self, connection_id: u64) -> Option<Vec<u8>> {
        lock(&self.inner).engine.pop_message(connection_id)
    }

    /// Health of the session that was opened last.
    pub fn health(&self) -> PunchHealthInfo {
        PunchHealthInfo::from_runtime(lock(&self.inner).engine.health())
    }

    /// Whether a STUN budget is still open and a request is unanswered.
    pub fn gathering(&self, now_ms: u64) -> bool {
        lock(&self.inner).engine.gathering(now_ms)
    }

    /// Close one session and queue its close datagram.
    pub fn close_session(&self, connection_id: u64) {
        lock(&self.inner).engine.close_session(connection_id);
    }

    /// Whether a session is closed or unknown.
    pub fn session_is_closed(&self, connection_id: u64) -> bool {
        lock(&self.inner).engine.session_is_closed(connection_id)
    }

    /// Pair the first reflexive address with a granted external port.
    /// Returns false when there is no reflexive address yet.
    pub fn note_port_mapping(&self, now_ms: u64, mapping: PortMappingInfo) -> bool {
        lock(&self.inner)
            .engine
            .note_port_mapping(now_ms, mapping.to_runtime())
    }

    /// Whether the half-lease renew should be sent.
    pub fn mapping_renew_due(&self, now_ms: u64) -> bool {
        lock(&self.inner).engine.mapping_renew_due(now_ms)
    }

    /// The router extended the lease. The original interval stays.
    pub fn note_mapping_renewed(&self, now_ms: u64, mapping: PortMappingInfo) {
        lock(&self.inner)
            .engine
            .note_mapping_renewed(now_ms, mapping.to_runtime());
    }

    /// The router forgot the mapping. Stop advertising it.
    pub fn note_mapping_failed(&self) {
        lock(&self.inner).engine.note_mapping_failed();
    }
}

/// Inputs for a session whose handshake has already been checked.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct PunchSessionOpenInfo {
    /// Dialer or acceptor. Selects the seal key.
    pub role: PunchRoleInfo,
    /// Multiplexing id. Both sides use the dialer's value.
    pub connection_id: u64,
    /// Local endpoint id, mixed into the session salt.
    pub local_endpoint_id: String,
    /// Remote endpoint id, mixed into the session salt.
    pub remote_endpoint_id: String,
    /// Local X25519 ephemeral secret, 32 bytes.
    pub local_ephemeral_secret: Vec<u8>,
    /// Remote X25519 ephemeral public key, 32 bytes.
    pub remote_ephemeral_public: Vec<u8>,
    /// Clock at construction, in milliseconds.
    pub now_ms: u64,
    /// Whether this side's punch created the connection id.
    pub from_own_punch: bool,
    /// Plaintext bytes per data packet. `0` selects 1024.
    pub chunk_bytes: u32,
    /// Keepalive period, in milliseconds. `0` selects 22 seconds.
    pub keepalive_ms: u64,
}

/// Reliable messages over punch datagrams.
#[derive(uniffi::Object)]
pub struct PunchSessionCore {
    inner: Mutex<PunchSession>,
}

#[uniffi::export]
impl PunchSessionCore {
    /// Open a session from an already verified handshake.
    #[uniffi::constructor]
    pub fn open(config: PunchSessionOpenInfo) -> Result<Self, FfiError> {
        let local_secret: [u8; 32] = config
            .local_ephemeral_secret
            .as_slice()
            .try_into()
            .map_err(|_| FfiError::BadPayload)?;
        let remote_public: [u8; 32] = config
            .remote_ephemeral_public
            .as_slice()
            .try_into()
            .map_err(|_| FfiError::BadPayload)?;
        let chunk_bytes = usize::try_from(config.chunk_bytes).map_err(|_| FfiError::BadPayload)?;
        let session = PunchSession::open(PunchOpen {
            role: config.role.to_runtime(),
            connection_id: config.connection_id,
            local_endpoint_id: &config.local_endpoint_id,
            remote_endpoint_id: &config.remote_endpoint_id,
            local_ephemeral_secret: &local_secret,
            remote_ephemeral_public: &remote_public,
            now_ms: config.now_ms,
            from_own_punch: config.from_own_punch,
            chunk_bytes,
            keepalive_ms: config.keepalive_ms,
        })
        .map_err(|_| FfiError::BadPayload)?;
        Ok(Self {
            inner: Mutex::new(session),
        })
    }

    /// Chunk, seal, and queue one message. Empty input is one empty chunk.
    pub fn send(&self, payload: Vec<u8>, now_ms: u64) -> Result<(), FfiError> {
        lock(&self.inner)
            .send(&payload, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Feed one datagram.
    pub fn receive_datagram(&self, data: Vec<u8>, now_ms: u64) {
        lock(&self.inner).receive_datagram(&data, now_ms);
    }

    /// Run every ack, retransmit, and keepalive deadline that is due.
    pub fn tick(&self, now_ms: u64) {
        lock(&self.inner).tick(now_ms);
    }

    /// Next reassembled message, if one is waiting.
    pub fn pop_message(&self) -> Option<Vec<u8>> {
        lock(&self.inner).pop_message()
    }

    /// Datagrams produced since the last drain, in send order.
    pub fn drain_outbound(&self) -> Vec<Vec<u8>> {
        lock(&self.inner).drain_outbound()
    }

    /// What this session reports to the shell.
    pub fn health(&self) -> PunchHealthInfo {
        PunchHealthInfo::from_runtime(lock(&self.inner).health())
    }

    /// Tell the peer and drop queued messages.
    ///
    /// Named `close_session` rather than `close` because UniFFI's Kotlin
    /// binding also emits an `AutoCloseable.close()` for every exported
    /// object, which otherwise produces two clashing JVM overloads.
    pub fn close_session(&self) {
        lock(&self.inner).close();
    }

    /// The session has sent or received a close.
    pub fn is_closed(&self) -> bool {
        lock(&self.inner).is_closed()
    }

    /// Packets still waiting for an ack.
    pub fn pending_count(&self) -> u32 {
        u32::try_from(lock(&self.inner).pending_count()).unwrap_or(u32::MAX)
    }

    /// Local ephemeral public key, 32 bytes.
    pub fn local_ephemeral_public(&self) -> Vec<u8> {
        lock(&self.inner).local_ephemeral_public.to_vec()
    }

    /// Connection id copied onto every packet.
    pub fn connection_id(&self) -> u64 {
        lock(&self.inner).connection_id
    }

    /// Far endpoint, as named at open.
    pub fn remote_endpoint_id(&self) -> String {
        lock(&self.inner).remote_endpoint_id.clone()
    }

    /// Whether the local punch allocated the connection id.
    pub fn from_own_punch(&self) -> bool {
        lock(&self.inner).from_own_punch
    }

    /// Dialer or acceptor.
    pub fn role(&self) -> PunchRoleInfo {
        PunchRoleInfo::from_runtime(lock(&self.inner).role())
    }
}

fn map_engine_error(error: PunchEngineError) -> FfiError {
    match error {
        PunchEngineError::NotStarted => FfiError::NotOpen,
        PunchEngineError::DialInFlight
        | PunchEngineError::PunchFailed(_)
        | PunchEngineError::DialTimeout
        | PunchEngineError::HandshakeFailed(_) => FfiError::BadPayload,
    }
}

fn engine_error_message(error: PunchEngineError) -> String {
    match error {
        PunchEngineError::NotStarted => "the punch engine is not started".to_string(),
        PunchEngineError::DialInFlight => "a dial is already in flight".to_string(),
        PunchEngineError::PunchFailed(reason) => reason.to_string(),
        PunchEngineError::DialTimeout => "the dial timed out".to_string(),
        PunchEngineError::HandshakeFailed(reason) => reason.to_string(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use mizar_protocol::{parse_header, x25519_public, PacketType, MAGIC_COOKIE};

    use super::*;

    fn policy() -> PunchPolicyInfo {
        PunchPolicyInfo {
            punch_rounds: 4,
            punch_interval_ms: 100,
            stream_chunk_bytes: 512,
            keepalive_ms: 22_000,
            stun_budget_ms: 700,
            acceptor_punch_window_ms: 400,
            punch_answer_grace_ms: 150,
            candidate_grace_ms: 200,
        }
    }

    fn secret(fill: u8) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = fill.wrapping_add(u8::try_from(index).unwrap_or(0));
        }
        out
    }

    fn engine_core(fill: u8, port: u16) -> PunchEngineCore {
        let engine = PunchEngineCore::new(vec![fill; 32], Some(policy())).expect("seed");
        engine.set_local_address("127.0.0.1".to_string(), port);
        engine
            .start(0, vec!["127.0.0.1".to_string()])
            .expect("start");
        engine
    }

    fn exchange(left: &PunchEngineCore, right: &PunchEngineCore, now_ms: u64) {
        for _ in 0..8 {
            let left_packets = left.drain_outbound();
            let right_packets = right.drain_outbound();
            if left_packets.is_empty() && right_packets.is_empty() {
                break;
            }
            let left_addr = left.local_address();
            let right_addr = right.local_address();
            for packet in left_packets {
                if packet.ip == right_addr.ip && packet.port == right_addr.port {
                    right.push_inbound(now_ms, left_addr.ip.clone(), left_addr.port, packet.bytes);
                }
            }
            for packet in right_packets {
                if packet.ip == left_addr.ip && packet.port == left_addr.port {
                    left.push_inbound(now_ms, right_addr.ip.clone(), right_addr.port, packet.bytes);
                }
            }
        }
    }

    fn deliver(from: &PunchSessionCore, to: &PunchSessionCore, now_ms: u64) {
        for packet in from.drain_outbound() {
            to.receive_datagram(packet, now_ms);
        }
    }

    #[test]
    fn punch_engine_core_refuses_bad_seed_and_reports_dial_timeout() {
        assert_eq!(
            PunchEngineCore::new(vec![1; 31], None).err(),
            Some(FfiError::BadPayload)
        );
        let engine = PunchEngineCore::new(vec![0x22; 32], Some(policy())).expect("seed");
        assert_eq!(
            engine.begin_dial(
                0,
                "peer".to_string(),
                vec![HostPortInfo {
                    ip: "127.0.0.1".to_string(),
                    port: 9,
                }],
                5_000,
            ),
            Err(FfiError::NotOpen)
        );
        engine.set_local_address("127.0.0.1".to_string(), 9001);
        engine
            .start(0, vec!["127.0.0.1".to_string()])
            .expect("start");
        engine.note_intent(PunchIntentInfo::Dial);
        assert_eq!(
            engine.begin_dial(
                0,
                "peer".to_string(),
                vec![HostPortInfo {
                    ip: "127.0.0.1".to_string(),
                    port: 9,
                }],
                5_000,
            ),
            Ok(None)
        );
        let outbound = engine.drain_outbound();
        assert!(!outbound.is_empty());
        assert_eq!(outbound[0].ip, "127.0.0.1");
        assert_eq!(outbound[0].port, 9);
        assert_eq!(
            parse_header(&outbound[0].bytes).map(|header| header.kind),
            Some(PacketType::ClientHello)
        );
        engine.poll(400);
        assert_eq!(engine.take_outcome(), None);
        engine.poll(4_999);
        assert_eq!(engine.take_outcome(), None);
        engine.poll(5_000);
        assert_eq!(
            engine.take_outcome(),
            Some(DialOutcomeInfo::Failed {
                message: "the dial timed out".to_string(),
            })
        );
    }

    #[test]
    fn punch_engine_core_forms_sessions_and_carries_messages_both_ways() {
        let desktop = engine_core(0x11, 9000);
        let phone = engine_core(0x22, 9001);
        desktop.note_intent(PunchIntentInfo::Accept);
        phone.note_intent(PunchIntentInfo::Dial);
        phone.push_connection_id(50);
        phone
            .push_ephemeral_secret(secret(0x40).to_vec())
            .expect("secret");
        desktop
            .push_ephemeral_secret(secret(0x91).to_vec())
            .expect("secret");
        let desktop_id = desktop.endpoint_id();
        assert_ne!(desktop_id, phone.endpoint_id());
        assert_eq!(
            phone.begin_dial(
                0,
                desktop_id,
                vec![HostPortInfo {
                    ip: "127.0.0.1".to_string(),
                    port: 9000,
                }],
                5_000,
            ),
            Ok(None)
        );
        exchange(&phone, &desktop, 0);
        phone.poll(150);
        desktop.poll(150);
        exchange(&phone, &desktop, 150);
        assert_eq!(
            phone.take_outcome(),
            Some(DialOutcomeInfo::Connected { connection_id: 50 })
        );
        assert_eq!(desktop.take_incoming(), Some(50));

        phone.send(50, b"hello".to_vec(), 200).expect("send hello");
        exchange(&phone, &desktop, 200);
        assert_eq!(desktop.pop_message(50), Some(b"hello".to_vec()));

        desktop.poll(225);
        exchange(&desktop, &phone, 225);
        assert_eq!(phone.health(), PunchHealthInfo::Healthy { rtt_ms: 25 });

        desktop
            .send(50, b"welcome".to_vec(), 230)
            .expect("send welcome");
        exchange(&desktop, &phone, 230);
        assert_eq!(phone.pop_message(50), Some(b"welcome".to_vec()));

        phone.close_session(50);
        exchange(&phone, &desktop, 260);
        assert_eq!(desktop.health(), PunchHealthInfo::Unknown);
        assert!(desktop.pop_message(50).is_none());
    }

    #[test]
    fn punch_engine_core_gathers_stun_and_tracks_port_mapping() {
        let engine = PunchEngineCore::new(vec![7; 32], Some(policy())).expect("seed");
        engine.set_local_address("10.0.0.5".to_string(), 9001);
        engine.set_stun_servers(vec![HostPortInfo {
            ip: "127.0.0.1".to_string(),
            port: 3478,
        }]);
        engine
            .start(0, vec!["10.0.0.5".to_string()])
            .expect("start");
        assert!(engine.gathering(0));
        let requests = engine.drain_outbound();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].ip, "127.0.0.1");
        assert_eq!(requests[0].port, 3478);
        let response = stun_success(&requests[0].bytes[8..20], [198, 51, 100, 23], 54321);
        engine.push_inbound(20, "127.0.0.1".to_string(), 3478, response);
        assert!(!engine.gathering(20));
        let candidates = engine.local_candidates();
        assert_eq!(candidates[0].kind, CandidateKindInfo::Host);
        assert_eq!(candidates[0].address, "10.0.0.5");
        let reflexive = candidates
            .iter()
            .find(|candidate| candidate.kind == CandidateKindInfo::ServerReflexive)
            .expect("reflexive candidate");
        assert_eq!(reflexive.address, "198.51.100.23");
        assert_eq!(reflexive.port, 54321);

        let mapping = PortMappingInfo {
            external_port: 40000,
            lifetime_seconds: 0,
        };
        assert!(engine.note_port_mapping(30, mapping));
        assert!(!engine.mapping_renew_due(1_000_000));
        assert!(engine
            .local_candidates()
            .iter()
            .any(
                |candidate| candidate.kind == CandidateKindInfo::ServerReflexive
                    && candidate.port == 40000
            ));
        engine.note_mapping_renewed(
            40,
            PortMappingInfo {
                external_port: 40001,
                lifetime_seconds: 0,
            },
        );
        assert!(engine
            .local_candidates()
            .iter()
            .any(|candidate| candidate.port == 40001));
        engine.note_mapping_failed();
        assert!(!engine
            .local_candidates()
            .iter()
            .any(|candidate| candidate.port == 40001));
        assert!(engine
            .local_candidates()
            .iter()
            .any(|candidate| candidate.port == 54321));

        engine.shutdown();
        assert!(!engine.gathering(20));
        assert!(engine.local_candidates().is_empty());
    }

    #[test]
    fn punch_session_core_delivers_messages_and_reports_health() {
        let dialer_secret = secret(0x40);
        let acceptor_secret = secret(0x90);
        let dialer_public = x25519_public(&dialer_secret);
        let acceptor_public = x25519_public(&acceptor_secret);
        let dialer = PunchSessionCore::open(PunchSessionOpenInfo {
            role: PunchRoleInfo::Dialer,
            connection_id: 0xfedc_ba98_7654_3210,
            local_endpoint_id: "dialer.example".to_string(),
            remote_endpoint_id: "acceptor.example".to_string(),
            local_ephemeral_secret: dialer_secret.to_vec(),
            remote_ephemeral_public: acceptor_public.to_vec(),
            now_ms: 0,
            from_own_punch: true,
            chunk_bytes: 1024,
            keepalive_ms: 22_000,
        })
        .expect("dialer");
        let acceptor = PunchSessionCore::open(PunchSessionOpenInfo {
            role: PunchRoleInfo::Acceptor,
            connection_id: 0xfedc_ba98_7654_3210,
            local_endpoint_id: "acceptor.example".to_string(),
            remote_endpoint_id: "dialer.example".to_string(),
            local_ephemeral_secret: acceptor_secret.to_vec(),
            remote_ephemeral_public: dialer_public.to_vec(),
            now_ms: 0,
            from_own_punch: false,
            chunk_bytes: 1024,
            keepalive_ms: 22_000,
        })
        .expect("acceptor");
        assert_eq!(dialer.role(), PunchRoleInfo::Dialer);
        assert_eq!(acceptor.role(), PunchRoleInfo::Acceptor);
        assert_eq!(dialer.connection_id(), 0xfedc_ba98_7654_3210);
        assert_eq!(dialer.remote_endpoint_id(), "acceptor.example");
        assert!(dialer.from_own_punch());
        assert!(!acceptor.from_own_punch());
        assert_eq!(dialer.local_ephemeral_public(), dialer_public.to_vec());
        assert!(!dialer.is_closed());

        dialer.send(b"hello mizar".to_vec(), 0).expect("send hello");
        deliver(&dialer, &acceptor, 10);
        assert_eq!(acceptor.pop_message(), Some(b"hello mizar".to_vec()));
        assert_eq!(dialer.pending_count(), 1);
        acceptor.tick(25);
        deliver(&acceptor, &dialer, 25);
        assert_eq!(dialer.pending_count(), 0);
        assert_eq!(dialer.health(), PunchHealthInfo::Healthy { rtt_ms: 25 });

        acceptor.send(b"back".to_vec(), 30).expect("send back");
        deliver(&acceptor, &dialer, 40);
        assert_eq!(dialer.pop_message(), Some(b"back".to_vec()));

        dialer.close_session();
        assert!(dialer.is_closed());
        assert_eq!(dialer.send(b"nope".to_vec(), 50), Err(FfiError::BadPayload));
        deliver(&dialer, &acceptor, 50);
        assert!(acceptor.is_closed());
    }

    #[test]
    fn punch_session_core_refuses_bad_keys() {
        let config = PunchSessionOpenInfo {
            role: PunchRoleInfo::Dialer,
            connection_id: 1,
            local_endpoint_id: "dialer.example".to_string(),
            remote_endpoint_id: "acceptor.example".to_string(),
            local_ephemeral_secret: vec![0; 31],
            remote_ephemeral_public: vec![0; 32],
            now_ms: 0,
            from_own_punch: true,
            chunk_bytes: 1024,
            keepalive_ms: 22_000,
        };
        assert_eq!(
            PunchSessionCore::open(config.clone()).err(),
            Some(FfiError::BadPayload)
        );
        let config = PunchSessionOpenInfo {
            local_ephemeral_secret: vec![0; 32],
            remote_ephemeral_public: vec![0; 33],
            ..config.clone()
        };
        assert_eq!(
            PunchSessionCore::open(config.clone()).err(),
            Some(FfiError::BadPayload)
        );
        let config = PunchSessionOpenInfo {
            local_ephemeral_secret: vec![0; 32],
            remote_ephemeral_public: vec![0; 32],
            ..config
        };
        assert_eq!(
            PunchSessionCore::open(config).err(),
            Some(FfiError::BadPayload)
        );
    }

    fn stun_success(transaction: &[u8], ip: [u8; 4], port: u16) -> Vec<u8> {
        let mut attribute = Vec::new();
        attribute.extend_from_slice(&0x0020u16.to_be_bytes());
        attribute.extend_from_slice(&8u16.to_be_bytes());
        attribute.extend_from_slice(&[0x00, 0x01]);
        let xport = port ^ u16::try_from(MAGIC_COOKIE >> 16).unwrap();
        attribute.extend_from_slice(&xport.to_be_bytes());
        let cookie = MAGIC_COOKIE.to_be_bytes();
        for (index, byte) in ip.iter().enumerate() {
            attribute.push(byte ^ cookie[index]);
        }
        let mut message = Vec::new();
        message.extend_from_slice(&0x0101u16.to_be_bytes());
        message.extend_from_slice(&u16::try_from(attribute.len()).unwrap().to_be_bytes());
        message.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        message.extend_from_slice(transaction);
        message.extend_from_slice(&attribute);
        message
    }
}
