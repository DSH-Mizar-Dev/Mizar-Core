//! Punch engine without a socket.
//!
//! This is the decision half of `MizarNetQUICEngine`: one in-flight dial,
//! candidate grace, repeated hellos, signature checks, and the rule that the
//! smaller connection id survives a simultaneous open. The caller supplies
//! datagrams and `now_ms`. A granted port mapping is paired with the first
//! reflexive address when the caller reports it. Nothing here binds a port
//! or sleeps.
//!
//! An acceptor punch clears its dial slot when the round loop ends, so a later
//! hello can start another attempt. The phone engine leaves that slot set; the
//! retry the comments describe would otherwise stay blocked.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use mizar_protocol::{
    binding_request, handshake_message, looks_like_stun, parse_binding_response, parse_header,
    parse_hello, sort_by_priority, transaction_id, x25519_public, Candidate, CandidateKind,
    Identity, PacketType, PortMapping,
};

use crate::port_map::MappingLease;

use crate::punch_session::{
    signed_hello, PunchHealth, PunchOpen, PunchRole, PunchSession, SessionClosed,
};

const NO_CANDIDATES: &str = "no candidate addresses to dial";
const BAD_SIGNATURE: &str = "the far signature did not verify";
const BAD_KEY: &str = "the far key did not agree";
const MAX_OFFERED: usize = 32;
const MAX_REMOTE: usize = 16;

/// Where a datagram is going, or where one came from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SocketAddr {
    /// Host name or numeric address.
    pub host: String,
    /// UDP port.
    pub port: u16,
}

/// One datagram the engine wants on the wire.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Datagram {
    /// Far address.
    pub destination: SocketAddr,
    /// `MZP1` or STUN bytes.
    pub bytes: Vec<u8>,
}

/// What the connection told the engine it is doing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Intent {
    /// This side dials. Offered candidates do not start a punch-back.
    Dial,
    /// This side waits. Offered candidates start one acceptor punch.
    Accept,
}

/// Numbers the engine reads. Connection-level backoff stays above this type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Policy {
    /// Hellos sent to every remote address. One round is one hello each.
    pub punch_rounds: u32,
    /// Pause between rounds.
    pub punch_interval_ms: u64,
    /// Plaintext bytes per session datagram. `0` selects the session default.
    pub stream_chunk_bytes: usize,
    /// Session keepalive. `0` selects the session default.
    pub keepalive_ms: u64,
    /// How long `start` waits for STUN before the caller should stop polling it.
    pub stun_budget_ms: u64,
    /// How long an acceptor punch keeps sending.
    pub acceptor_punch_window_ms: u64,
    /// How long a commit waits for both session kinds.
    pub punch_answer_grace_ms: u64,
    /// How long a dial waits for a remote address.
    pub candidate_grace_ms: u64,
}

impl Policy {
    /// The phone's standard policy, in milliseconds.
    pub fn standard() -> Self {
        Self {
            punch_rounds: 8,
            punch_interval_ms: 120,
            stream_chunk_bytes: 1024,
            keepalive_ms: 22_000,
            stun_budget_ms: 700,
            acceptor_punch_window_ms: 4_000,
            punch_answer_grace_ms: 150,
            candidate_grace_ms: 1_000,
        }
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self::standard()
    }
}

/// Why a dial did not return a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PunchEngineError {
    /// `start` has not succeeded, or the engine was shut down.
    NotStarted,
    /// A dial is already waiting on this engine.
    DialInFlight,
    /// The punch had nowhere to send.
    PunchFailed(&'static str),
    /// The dial budget ended without a committed session.
    DialTimeout,
    /// A server hello parsed and its signature did not verify.
    HandshakeFailed(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PunchKind {
    Dialer,
    AcceptorPunch,
}

struct Punching {
    kind: PunchKind,
    connection_id: u64,
    remote_endpoint_id: String,
    ephemeral_secret: [u8; 32],
    remote: Vec<SocketAddr>,
    deadline_ms: u64,
    hello: Vec<u8>,
    rounds_sent: u32,
    next_round_ms: u64,
    loop_settled: bool,
}

struct Waiting {
    endpoint_id: String,
    hints: Vec<String>,
    deadline_ms: u64,
    grace_deadline_ms: u64,
}

enum Active {
    Waiting(Waiting),
    Punching(Punching),
}

struct Live {
    session: PunchSession,
    remote: SocketAddr,
}

struct PunchView {
    stopped: bool,
    rounds_sent: u32,
    next_round_ms: u64,
    deadline_ms: u64,
}

struct OpenedSession<'a> {
    now_ms: u64,
    role: PunchRole,
    connection_id: u64,
    remote_endpoint_id: &'a str,
    local_secret: &'a [u8; 32],
    remote_public: &'a [u8; 32],
    from_own_punch: bool,
    remote: SocketAddr,
}

/// Scripted punch engine. Entropy queues are consumed before the counters.
pub struct PunchEngine {
    identity: Identity,
    policy: Policy,
    started: bool,
    local: SocketAddr,
    now_ms: u64,
    host_candidates: Vec<Candidate>,
    reflexive: Vec<Candidate>,
    mapped: Option<Candidate>,
    lease: Option<MappingLease>,
    offered: Vec<Candidate>,
    sessions: BTreeMap<u64, Live>,
    session_order: Vec<u64>,
    active: Option<Active>,
    outcome: Option<Result<u64, PunchEngineError>>,
    commits: BTreeMap<String, u64>,
    yielded: BTreeSet<String>,
    incoming: VecDeque<u64>,
    outbound: VecDeque<Datagram>,
    intent: Option<Intent>,
    acceptor_punch_started: bool,
    stun_servers: Vec<SocketAddr>,
    pending_stun: BTreeMap<[u8; 12], String>,
    stun_deadline_ms: u64,
    connection_ids: VecDeque<u64>,
    secrets: VecDeque<[u8; 32]>,
    stun_ids: VecDeque<[u8; 12]>,
    connection_counter: u64,
    secret_counter: u8,
    stun_counter: u8,
}

impl PunchEngine {
    /// An engine that has not bound a port yet.
    pub fn new(identity: Identity, policy: Policy) -> Self {
        Self {
            identity,
            policy,
            started: false,
            local: SocketAddr {
                host: String::new(),
                port: 0,
            },
            now_ms: 0,
            host_candidates: Vec::new(),
            reflexive: Vec::new(),
            mapped: None,
            lease: None,
            offered: Vec::new(),
            sessions: BTreeMap::new(),
            session_order: Vec::new(),
            active: None,
            outcome: None,
            commits: BTreeMap::new(),
            yielded: BTreeSet::new(),
            incoming: VecDeque::new(),
            outbound: VecDeque::new(),
            intent: None,
            acceptor_punch_started: false,
            stun_servers: Vec::new(),
            pending_stun: BTreeMap::new(),
            stun_deadline_ms: 0,
            connection_ids: VecDeque::new(),
            secrets: VecDeque::new(),
            stun_ids: VecDeque::new(),
            connection_counter: 0,
            secret_counter: 0,
            stun_counter: 0,
        }
    }

    /// This endpoint's id.
    pub fn endpoint_id(&self) -> &str {
        &self.identity.endpoint_id
    }

    /// Address datagrams from this engine are sent from.
    pub fn local_address(&self) -> &SocketAddr {
        &self.local
    }

    /// Next dial or punch uses this connection id.
    pub fn push_connection_id(&mut self, id: u64) {
        self.connection_ids.push_back(id);
    }

    /// Next ephemeral secret, for a dial or for answering a client hello.
    pub fn push_ephemeral_secret(&mut self, secret: [u8; 32]) {
        self.secrets.push_back(secret);
    }

    /// Next STUN transaction id. Empty input is ignored.
    pub fn push_stun_transaction(&mut self, id: [u8; 12]) {
        self.stun_ids.push_back(id);
    }

    /// Bind and gather. A second call does nothing.
    ///
    /// `hosts` are the local interface addresses. STUN requests are queued;
    /// the mapped address appears when `push_inbound` delivers a success.
    pub fn start(
        &mut self,
        now_ms: u64,
        bind: SocketAddr,
        hosts: &[String],
        stun_servers: &[SocketAddr],
    ) -> Result<(), PunchEngineError> {
        if self.started {
            return Ok(());
        }
        self.started = true;
        self.now_ms = now_ms;
        self.local = bind;
        self.install_hosts(hosts);
        self.arm_stun(now_ms, stun_servers);
        Ok(())
    }

    /// Close sessions, drop the dial, and forget candidates.
    pub fn shutdown(&mut self) {
        let ids = self.session_order.clone();
        for id in ids {
            self.close_session(id);
        }
        self.started = false;
        self.active = None;
        self.outcome = None;
        self.commits.clear();
        self.yielded.clear();
        self.incoming.clear();
        self.host_candidates.clear();
        self.reflexive.clear();
        self.mapped = None;
        self.lease = None;
        self.offered.clear();
        self.acceptor_punch_started = false;
        self.pending_stun.clear();
        self.stun_servers.clear();
        self.intent = None;
    }

    /// Dial or accept. Unset does not by itself mean "do not punch": the phone
    /// guard is `intent != .dial`, and an unset intent passes it.
    pub fn note_intent(&mut self, intent: Intent) {
        self.intent = Some(intent);
    }

    /// Replace host candidates and ask STUN again. Live sessions stay put.
    pub fn network_changed(&mut self, now_ms: u64, hosts: &[String]) {
        if !self.started {
            return;
        }
        self.now_ms = now_ms;
        self.reflexive.clear();
        self.install_hosts(hosts);
        let servers = self.stun_servers.clone();
        self.pending_stun.clear();
        self.arm_stun(now_ms, &servers);
    }

    /// Pair the first reflexive address with a granted external port.
    ///
    /// Returns false when there is no reflexive address yet. The caller then
    /// removes the mapping instead of advertising a port with no address.
    pub fn note_port_mapping(&mut self, now_ms: u64, mapping: PortMapping) -> bool {
        if !self.started {
            return false;
        }
        self.now_ms = now_ms;
        let mapped = self.mapped.clone();
        let Some(address) = self
            .reflexive
            .iter()
            .find(|candidate| mapped.as_ref() != Some(*candidate))
            .map(|candidate| candidate.address.clone())
        else {
            return false;
        };
        let lease = MappingLease::adopt(now_ms, &address, mapping);
        self.install_mapped(lease.candidate());
        self.lease = Some(lease);
        true
    }

    /// Whether the half-lease renew should be sent.
    pub fn mapping_renew_due(&self, now_ms: u64) -> bool {
        self.lease
            .as_ref()
            .is_some_and(|lease| lease.renew_due(now_ms))
    }

    /// The router extended the lease. The original interval stays.
    pub fn note_mapping_renewed(&mut self, now_ms: u64, mapping: PortMapping) {
        let candidate = {
            let Some(lease) = self.lease.as_mut() else {
                return;
            };
            lease.renewed(now_ms, mapping);
            lease.candidate()
        };
        self.install_mapped(candidate);
    }

    /// The router forgot the mapping. Stop advertising it.
    pub fn note_mapping_failed(&mut self) {
        self.clear_mapped();
        self.lease = None;
    }

    fn install_mapped(&mut self, candidate: Candidate) {
        self.clear_mapped();
        if !self.reflexive.contains(&candidate) {
            self.reflexive.push(candidate.clone());
        }
        self.mapped = Some(candidate);
    }

    fn clear_mapped(&mut self) {
        if let Some(previous) = self.mapped.take() {
            self.reflexive.retain(|existing| existing != &previous);
        }
    }

    /// Candidates this endpoint would put in a signaling hello.
    pub fn local_candidates(&self) -> Vec<Candidate> {
        let mut combined = self.host_candidates.clone();
        combined.extend(self.reflexive.iter().cloned());
        sort_by_priority(&mut combined);
        combined
    }

    /// Candidates the peer announced. Unique entries stop at 32.
    pub fn offer_candidates(&mut self, now_ms: u64, candidates: &[Candidate]) {
        self.now_ms = now_ms;
        for candidate in candidates {
            if self.offered.len() >= MAX_OFFERED {
                break;
            }
            if !self.offered.contains(candidate) {
                self.offered.push(candidate.clone());
            }
        }
        self.start_acceptor_punch_if_needed(now_ms);
    }

    /// How many peer candidates are stored.
    pub fn offered_count(&self) -> usize {
        self.offered.len()
    }

    /// Health of the session that was opened last.
    pub fn health(&self) -> PunchHealth {
        let Some(id) = self.session_order.last() else {
            return PunchHealth::Unknown;
        };
        self.sessions
            .get(id)
            .map(|live| live.session.health())
            .unwrap_or(PunchHealth::Unknown)
    }

    /// `true` while a STUN budget is still open and a request is unanswered.
    pub fn gathering(&self, now_ms: u64) -> bool {
        !self.pending_stun.is_empty() && now_ms < self.stun_deadline_ms
    }

    /// Start a dial.
    ///
    /// `Ok(Some(id))` adopts a session that already exists. `Ok(None)` means
    /// the dial is in flight; `poll` and `push_inbound` finish it.
    /// The slot is taken for the whole wait, including candidate grace.
    pub fn begin_dial(
        &mut self,
        now_ms: u64,
        endpoint_id: &str,
        hints: &[String],
        timeout_ms: u64,
    ) -> Result<Option<u64>, PunchEngineError> {
        if !self.started {
            return Err(PunchEngineError::NotStarted);
        }
        if self.active.is_some() {
            return Err(PunchEngineError::DialInFlight);
        }
        self.now_ms = now_ms;
        if self.has_session(endpoint_id) {
            return Ok(self.reconcile(endpoint_id));
        }
        let remote = self.remote_addresses(hints);
        let deadline_ms = now_ms.saturating_add(timeout_ms);
        if remote.is_empty() {
            let grace_deadline_ms =
                deadline_ms.min(now_ms.saturating_add(self.policy.candidate_grace_ms));
            if now_ms >= grace_deadline_ms {
                return Err(PunchEngineError::PunchFailed(NO_CANDIDATES));
            }
            self.active = Some(Active::Waiting(Waiting {
                endpoint_id: endpoint_id.to_string(),
                hints: hints.to_vec(),
                deadline_ms,
                grace_deadline_ms,
            }));
            return Ok(None);
        }
        self.launch_punch(
            PunchKind::Dialer,
            endpoint_id.to_string(),
            remote,
            deadline_ms,
            now_ms,
        );
        if self.has_session(endpoint_id) {
            self.schedule_commit(endpoint_id, now_ms);
        }
        Ok(None)
    }

    /// Advance punch rounds, commits, and session timers to `now_ms`.
    pub fn poll(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.tick_sessions(now_ms);
        self.pump_candidate_wait(now_ms);
        self.pump_punches(now_ms);
        self.pump_commits(now_ms);
        self.pump_dial_deadline(now_ms);
    }

    /// Feed one datagram that arrived from `source`.
    pub fn push_inbound(&mut self, now_ms: u64, source: SocketAddr, bytes: &[u8]) {
        self.now_ms = now_ms;
        self.handle_datagram(now_ms, source, bytes);
        self.pump_commits(now_ms);
    }

    /// Datagrams produced since the last drain.
    pub fn drain_outbound(&mut self) -> Vec<Datagram> {
        self.outbound.drain(..).collect()
    }

    /// The dial's outcome, if one is ready. Taking it frees the dial slot.
    pub fn take_outcome(&mut self) -> Option<Result<u64, PunchEngineError>> {
        let outcome = self.outcome.take()?;
        let user_dial = match &self.active {
            Some(Active::Punching(punch)) => punch.kind == PunchKind::Dialer,
            Some(Active::Waiting(_)) => true,
            None => false,
        };
        if user_dial {
            self.active = None;
        }
        Some(outcome)
    }

    /// Next session offered to an accepting connection.
    pub fn take_incoming(&mut self) -> Option<u64> {
        self.incoming.pop_front()
    }

    /// Send one message on a live session.
    pub fn send(
        &mut self,
        connection_id: u64,
        data: &[u8],
        now_ms: u64,
    ) -> Result<(), SessionClosed> {
        self.now_ms = now_ms;
        let Some(live) = self.sessions.get_mut(&connection_id) else {
            return Err(SessionClosed);
        };
        live.session.send(data, now_ms)?;
        self.flush_session(connection_id);
        Ok(())
    }

    /// Next reassembled message on a session.
    pub fn pop_message(&mut self, connection_id: u64) -> Option<Vec<u8>> {
        self.sessions
            .get_mut(&connection_id)
            .and_then(|live| live.session.pop_message())
    }

    /// Whether the named session is closed or no longer present.
    pub fn session_is_closed(&self, connection_id: u64) -> bool {
        match self.sessions.get(&connection_id) {
            Some(live) => live.session.is_closed(),
            None => true,
        }
    }

    /// Close one session and queue its close datagram.
    pub fn close_session(&mut self, connection_id: u64) {
        if let Some(live) = self.sessions.get_mut(&connection_id) {
            live.session.close();
        }
        self.flush_session(connection_id);
    }

    fn install_hosts(&mut self, hosts: &[String]) {
        let port = self.local.port;
        self.host_candidates = hosts
            .iter()
            .map(|host| Candidate::new(CandidateKind::Host, host.clone(), port, 0))
            .collect();
    }

    fn arm_stun(&mut self, now_ms: u64, servers: &[SocketAddr]) {
        self.stun_servers = servers.to_vec();
        self.stun_deadline_ms = now_ms.saturating_add(self.policy.stun_budget_ms);
        for server in servers {
            let id = self.take_stun_id();
            let request = binding_request(&id);
            self.pending_stun
                .insert(id, format!("{}:{}", server.host, server.port));
            self.enqueue(server.clone(), request);
        }
    }

    fn start_acceptor_punch_if_needed(&mut self, now_ms: u64) {
        if !self.started
            || self.intent == Some(Intent::Dial)
            || self.acceptor_punch_started
            || self.active.is_some()
            || !self.sessions.is_empty()
            || self.offered.is_empty()
        {
            return;
        }
        self.acceptor_punch_started = true;
        let remote = self.remote_addresses(&[]);
        if remote.is_empty() {
            return;
        }
        let deadline_ms = now_ms.saturating_add(self.policy.acceptor_punch_window_ms);
        self.launch_punch(
            PunchKind::AcceptorPunch,
            String::new(),
            remote,
            deadline_ms,
            now_ms,
        );
    }

    fn launch_punch(
        &mut self,
        kind: PunchKind,
        remote_endpoint_id: String,
        remote: Vec<SocketAddr>,
        deadline_ms: u64,
        now_ms: u64,
    ) {
        let connection_id = self.take_connection_id();
        let ephemeral_secret = self.take_secret();
        let public = x25519_public(&ephemeral_secret);
        let hello = signed_hello(
            &self.identity,
            PacketType::ClientHello,
            connection_id,
            &public,
        );
        self.active = Some(Active::Punching(Punching {
            kind,
            connection_id,
            remote_endpoint_id,
            ephemeral_secret,
            remote,
            deadline_ms,
            hello,
            rounds_sent: 0,
            next_round_ms: now_ms,
            loop_settled: false,
        }));
        self.pump_punches(now_ms);
    }

    fn pump_candidate_wait(&mut self, now_ms: u64) {
        if !matches!(self.active, Some(Active::Waiting(_))) {
            return;
        }
        let Some(Active::Waiting(waiting)) = self.active.take() else {
            return;
        };
        if self.outcome.is_some() {
            self.active = Some(Active::Waiting(waiting));
            return;
        }
        let remote = self.remote_addresses(&waiting.hints);
        if remote.is_empty() {
            if now_ms >= waiting.grace_deadline_ms && self.outcome.is_none() {
                self.outcome = Some(Err(PunchEngineError::PunchFailed(NO_CANDIDATES)));
            }
            self.active = Some(Active::Waiting(waiting));
            return;
        }
        let endpoint_id = waiting.endpoint_id.clone();
        self.launch_punch(
            PunchKind::Dialer,
            waiting.endpoint_id,
            remote,
            waiting.deadline_ms,
            now_ms,
        );
        if self.has_session(&endpoint_id) {
            self.schedule_commit(&endpoint_id, now_ms);
        }
    }

    fn pump_punches(&mut self, now_ms: u64) {
        if self.punch_view().is_none() {
            return;
        }
        let mut stopped = false;
        for _ in 0..64 {
            let Some(view) = self.punch_view() else {
                return;
            };
            if view.stopped {
                stopped = true;
                break;
            }
            let rounds_left = view.rounds_sent < self.policy.punch_rounds;
            let before_deadline = view.next_round_ms < view.deadline_ms;
            let due = view.next_round_ms <= now_ms;
            if !rounds_left || !before_deadline || !due {
                break;
            }
            self.send_current_hello();
        }
        if self.should_settle_punch(now_ms, stopped) {
            self.finish_punch_loop();
        }
    }

    fn should_settle_punch(&self, now_ms: u64, stopped: bool) -> bool {
        let Some(view) = self.punch_view() else {
            return false;
        };
        if stopped || now_ms >= view.deadline_ms {
            return true;
        }
        view.rounds_sent >= self.policy.punch_rounds && now_ms >= view.next_round_ms
    }

    fn punch_view(&self) -> Option<PunchView> {
        let Active::Punching(punch) = self.active.as_ref()? else {
            return None;
        };
        if punch.loop_settled {
            return None;
        }
        Some(PunchView {
            stopped: self.punch_stopped(punch),
            rounds_sent: punch.rounds_sent,
            next_round_ms: punch.next_round_ms,
            deadline_ms: punch.deadline_ms,
        })
    }

    fn punch_stopped(&self, punch: &Punching) -> bool {
        match punch.kind {
            PunchKind::AcceptorPunch => !self.sessions.is_empty(),
            PunchKind::Dialer => self.has_session(&punch.remote_endpoint_id),
        }
    }

    fn send_current_hello(&mut self) {
        let Some((sent_at, deadline_ms, hello, remote)) = (match &self.active {
            Some(Active::Punching(punch)) => Some((
                punch.next_round_ms,
                punch.deadline_ms,
                punch.hello.clone(),
                punch.remote.clone(),
            )),
            _ => None,
        }) else {
            return;
        };
        let pause = self
            .policy
            .punch_interval_ms
            .min(deadline_ms.saturating_sub(sent_at));
        for address in remote {
            self.enqueue(address, hello.clone());
        }
        if let Some(Active::Punching(punch)) = &mut self.active {
            punch.rounds_sent = punch.rounds_sent.saturating_add(1);
            punch.next_round_ms = sent_at.saturating_add(pause);
        }
    }

    fn finish_punch_loop(&mut self) {
        let extracted = match &mut self.active {
            Some(Active::Punching(punch)) if !punch.loop_settled => {
                punch.loop_settled = true;
                Some((punch.kind, punch.remote_endpoint_id.clone()))
            }
            _ => None,
        };
        let Some((kind, endpoint)) = extracted else {
            return;
        };
        if self.outcome.is_some() || self.commits.contains_key(&endpoint) {
            return;
        }
        if kind == PunchKind::AcceptorPunch {
            self.acceptor_punch_started = false;
            self.active = None;
        }
        // Dialer hello rounds are exhausted. Keep the slot and accept a late
        // server hello until `pump_dial_deadline` reaches the caller's budget.
    }

    fn pump_commits(&mut self, now_ms: u64) {
        let due: Vec<String> = self
            .commits
            .iter()
            .filter(|(endpoint, deadline)| self.has_both_kinds(endpoint) || now_ms >= **deadline)
            .map(|(endpoint, _)| endpoint.clone())
            .collect();
        for endpoint in due {
            self.commit(&endpoint);
        }
    }

    fn pump_dial_deadline(&mut self, now_ms: u64) {
        if self.outcome.is_some() {
            return;
        }
        let Some((endpoint, deadline_ms, connection_id)) = self.dialer_deadline() else {
            return;
        };
        if now_ms < deadline_ms {
            return;
        }
        if self.has_session(&endpoint) {
            if !self.commits.contains_key(&endpoint) {
                self.schedule_commit(&endpoint, now_ms);
            }
            if let Some(commit_at) = self.commits.get(&endpoint).copied() {
                if now_ms < commit_at {
                    return;
                }
            }
            if self.outcome.is_some() {
                return;
            }
        }
        if self.outcome.is_none() {
            self.fail_dial(connection_id, PunchEngineError::DialTimeout);
        }
    }

    fn dialer_deadline(&self) -> Option<(String, u64, u64)> {
        match &self.active {
            Some(Active::Punching(punch)) if punch.kind == PunchKind::Dialer => Some((
                punch.remote_endpoint_id.clone(),
                punch.deadline_ms,
                punch.connection_id,
            )),
            _ => None,
        }
    }

    fn handle_datagram(&mut self, now_ms: u64, source: SocketAddr, bytes: &[u8]) {
        if looks_like_stun(bytes) {
            self.handle_stun(bytes);
            return;
        }
        let Some(header) = parse_header(bytes) else {
            return;
        };
        match header.kind {
            PacketType::ClientHello => self.handle_client_hello(now_ms, source, bytes),
            PacketType::ServerHello => self.handle_server_hello(now_ms, source, bytes),
            PacketType::Data | PacketType::Ack | PacketType::Keepalive | PacketType::Close => {
                if let Some(live) = self.sessions.get_mut(&header.connection_id) {
                    live.session.receive_datagram(bytes, now_ms);
                }
                self.flush_session(header.connection_id);
            }
        }
    }

    fn handle_stun(&mut self, bytes: &[u8]) {
        let Some(id) = transaction_id(bytes) else {
            return;
        };
        let Ok(id) = <[u8; 12]>::try_from(id) else {
            return;
        };
        if self.pending_stun.remove(&id).is_none() {
            return;
        }
        let Some(mapped) = parse_binding_response(bytes, &id) else {
            return;
        };
        let candidate = Candidate::new(CandidateKind::ServerReflexive, mapped.ip, mapped.port, 0);
        if !self.reflexive.contains(&candidate) {
            self.reflexive.push(candidate);
        }
    }

    fn handle_client_hello(&mut self, now_ms: u64, source: SocketAddr, bytes: &[u8]) {
        let Some((header, handshake)) = parse_hello(bytes) else {
            return;
        };
        if header.kind != PacketType::ClientHello {
            return;
        }
        let Ok(remote_public) = <[u8; 32]>::try_from(handshake.ephemeral_public_key) else {
            return;
        };
        let message = handshake_message(
            PacketType::ClientHello,
            header.connection_id,
            &remote_public,
            &handshake.endpoint_id,
        );
        if !Identity::verify(&handshake.endpoint_id, &message, &handshake.signature) {
            return;
        }
        if self.sessions.contains_key(&header.connection_id) {
            self.answer_hello(header.connection_id, source);
            return;
        }
        let secret = self.take_secret();
        let endpoint_id = handshake.endpoint_id;
        if !self.insert_session(OpenedSession {
            now_ms,
            role: PunchRole::Acceptor,
            connection_id: header.connection_id,
            remote_endpoint_id: &endpoint_id,
            local_secret: &secret,
            remote_public: &remote_public,
            from_own_punch: false,
            remote: source.clone(),
        }) {
            return;
        }
        self.answer_hello(header.connection_id, source);
        self.schedule_commit(&endpoint_id, now_ms);
    }

    fn handle_server_hello(&mut self, now_ms: u64, source: SocketAddr, bytes: &[u8]) {
        let (connection_id, deadline_ms) = match &self.active {
            Some(Active::Punching(punch)) => (punch.connection_id, punch.deadline_ms),
            _ => return,
        };
        let Some(header) = parse_header(bytes) else {
            return;
        };
        if header.kind != PacketType::ServerHello || header.connection_id != connection_id {
            return;
        }
        if now_ms >= deadline_ms {
            self.fail_dial(connection_id, PunchEngineError::DialTimeout);
            return;
        }
        if self.sessions.contains_key(&header.connection_id) {
            return;
        }
        let Some((_, handshake)) = parse_hello(bytes) else {
            return;
        };
        let Ok(remote_public) = <[u8; 32]>::try_from(handshake.ephemeral_public_key) else {
            return;
        };
        let message = handshake_message(
            PacketType::ServerHello,
            header.connection_id,
            &remote_public,
            &handshake.endpoint_id,
        );
        if !Identity::verify(&handshake.endpoint_id, &message, &handshake.signature) {
            self.fail_dial(
                header.connection_id,
                PunchEngineError::HandshakeFailed(BAD_SIGNATURE),
            );
            return;
        }
        let Some(secret) = self.dial_secret() else {
            return;
        };
        let endpoint_id = handshake.endpoint_id;
        if !self.insert_session(OpenedSession {
            now_ms,
            role: PunchRole::Dialer,
            connection_id: header.connection_id,
            remote_endpoint_id: &endpoint_id,
            local_secret: &secret,
            remote_public: &remote_public,
            from_own_punch: true,
            remote: source,
        }) {
            self.fail_dial(
                header.connection_id,
                PunchEngineError::HandshakeFailed(BAD_KEY),
            );
            return;
        }
        self.schedule_commit(&endpoint_id, now_ms);
    }

    fn dial_secret(&self) -> Option<[u8; 32]> {
        match &self.active {
            Some(Active::Punching(punch)) => Some(punch.ephemeral_secret),
            _ => None,
        }
    }

    fn answer_hello(&mut self, connection_id: u64, destination: SocketAddr) {
        let Some(public) = self
            .sessions
            .get(&connection_id)
            .map(|live| live.session.local_ephemeral_public)
        else {
            return;
        };
        let packet = signed_hello(
            &self.identity,
            PacketType::ServerHello,
            connection_id,
            &public,
        );
        self.enqueue(destination, packet);
    }

    fn insert_session(&mut self, opened: OpenedSession<'_>) -> bool {
        let Ok(session) = PunchSession::open(PunchOpen {
            role: opened.role,
            connection_id: opened.connection_id,
            local_endpoint_id: &self.identity.endpoint_id,
            remote_endpoint_id: opened.remote_endpoint_id,
            local_ephemeral_secret: opened.local_secret,
            remote_ephemeral_public: opened.remote_public,
            now_ms: opened.now_ms,
            from_own_punch: opened.from_own_punch,
            chunk_bytes: self.policy.stream_chunk_bytes,
            keepalive_ms: self.policy.keepalive_ms,
        }) else {
            return false;
        };
        self.session_order.push(opened.connection_id);
        self.sessions.insert(
            opened.connection_id,
            Live {
                session,
                remote: opened.remote,
            },
        );
        true
    }

    fn schedule_commit(&mut self, endpoint_id: &str, now_ms: u64) {
        if endpoint_id.is_empty() || self.commits.contains_key(endpoint_id) {
            return;
        }
        if self.has_both_kinds(endpoint_id) {
            self.commit(endpoint_id);
            return;
        }
        let deadline = now_ms.saturating_add(self.policy.punch_answer_grace_ms);
        self.commits.insert(endpoint_id.to_string(), deadline);
    }

    fn commit(&mut self, endpoint_id: &str) {
        self.commits.remove(endpoint_id);
        let Some(keeper) = self.reconcile(endpoint_id) else {
            return;
        };
        if self.succeed_dial(endpoint_id, keeper) {
            return;
        }
        if self.intent != Some(Intent::Dial) && self.yielded.insert(endpoint_id.to_string()) {
            self.incoming.push_back(keeper);
        }
    }

    fn succeed_dial(&mut self, endpoint_id: &str, keeper: u64) -> bool {
        let matches = match &self.active {
            Some(Active::Punching(punch)) => {
                punch.kind == PunchKind::Dialer && punch.remote_endpoint_id == endpoint_id
            }
            _ => false,
        };
        if matches && self.outcome.is_none() {
            self.outcome = Some(Ok(keeper));
            return true;
        }
        false
    }

    fn fail_dial(&mut self, connection_id: u64, error: PunchEngineError) {
        let matches = matches!(
            &self.active,
            Some(Active::Punching(punch))
                if punch.kind == PunchKind::Dialer && punch.connection_id == connection_id
        );
        if matches && self.outcome.is_none() {
            self.outcome = Some(Err(error));
        }
    }

    fn has_session(&self, endpoint_id: &str) -> bool {
        self.sessions
            .values()
            .any(|live| live.session.remote_endpoint_id == endpoint_id)
    }

    fn has_both_kinds(&self, endpoint_id: &str) -> bool {
        let mut own = false;
        let mut other = false;
        for live in self.sessions.values() {
            if live.session.remote_endpoint_id != endpoint_id {
                continue;
            }
            if live.session.from_own_punch {
                own = true;
            } else {
                other = true;
            }
        }
        own && other
    }

    fn reconcile(&mut self, endpoint_id: &str) -> Option<u64> {
        let mut ids: Vec<u64> = self
            .sessions
            .values()
            .filter(|live| live.session.remote_endpoint_id == endpoint_id)
            .map(|live| live.session.connection_id)
            .collect();
        ids.sort_unstable();
        let keeper = *ids.first()?;
        for id in ids.into_iter().skip(1) {
            self.close_session(id);
        }
        Some(keeper)
    }

    fn tick_sessions(&mut self, now_ms: u64) {
        let ids = self.session_order.clone();
        for id in ids {
            if let Some(live) = self.sessions.get_mut(&id) {
                live.session.tick(now_ms);
            }
            self.flush_session(id);
        }
    }

    fn flush_session(&mut self, connection_id: u64) {
        let Some(remote) = self
            .sessions
            .get(&connection_id)
            .map(|live| live.remote.clone())
        else {
            return;
        };
        let packets = self
            .sessions
            .get_mut(&connection_id)
            .map(|live| live.session.drain_outbound())
            .unwrap_or_default();
        for bytes in packets {
            self.enqueue(remote.clone(), bytes);
        }
        let closed = self
            .sessions
            .get(&connection_id)
            .is_some_and(|live| live.session.is_closed());
        if closed {
            self.remove_session(connection_id);
        }
    }

    fn remove_session(&mut self, connection_id: u64) {
        self.sessions.remove(&connection_id);
        self.session_order.retain(|id| *id != connection_id);
    }

    fn remote_addresses(&self, hints: &[String]) -> Vec<SocketAddr> {
        let mut candidates = self.offered.clone();
        for hint in hints {
            let Some((host, port)) = split_hint(hint) else {
                continue;
            };
            candidates.push(Candidate::new(CandidateKind::Host, host, port, 0));
        }
        sort_by_priority(&mut candidates);
        let mut seen = BTreeSet::new();
        let mut addresses = Vec::new();
        for candidate in candidates {
            let key = format!(
                "{}|{}|{}",
                kind_name(candidate.kind),
                candidate.address,
                candidate.port
            );
            if !seen.insert(key) {
                continue;
            }
            addresses.push(SocketAddr {
                host: candidate.address,
                port: candidate.port,
            });
            if addresses.len() == MAX_REMOTE {
                break;
            }
        }
        addresses
    }

    fn enqueue(&mut self, destination: SocketAddr, bytes: Vec<u8>) {
        self.outbound.push_back(Datagram { destination, bytes });
    }

    fn take_connection_id(&mut self) -> u64 {
        if let Some(id) = self.connection_ids.pop_front() {
            return id;
        }
        self.connection_counter = self.connection_counter.wrapping_add(1);
        self.connection_counter
    }

    fn take_secret(&mut self) -> [u8; 32] {
        if let Some(secret) = self.secrets.pop_front() {
            return secret;
        }
        self.secret_counter = self.secret_counter.wrapping_add(1);
        [self.secret_counter; 32]
    }

    fn take_stun_id(&mut self) -> [u8; 12] {
        if let Some(id) = self.stun_ids.pop_front() {
            return id;
        }
        self.stun_counter = self.stun_counter.wrapping_add(1);
        let mut id = [0u8; 12];
        id[11] = self.stun_counter;
        id
    }
}

fn split_hint(hint: &str) -> Option<(&str, u16)> {
    let (host, port) = hint.split_once(':')?;
    if host.is_empty() {
        return None;
    }
    Some((host, port.parse().ok()?))
}

fn kind_name(kind: CandidateKind) -> &'static str {
    match kind {
        CandidateKind::Host => "host",
        CandidateKind::ServerReflexive => "srflx",
        CandidateKind::Relay => "relay",
    }
}
