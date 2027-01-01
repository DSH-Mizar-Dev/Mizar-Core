//! Synchronous client pump.
//!
//! One injected socket carries unary calls and unsolicited events. The caller
//! advances `now_ms`; this type does not sleep and does not read the network.
//! Inbound bytes are pushed in. A frame that will not decode, and a frame type
//! this build does not know, leave the socket up.

use std::collections::{BTreeMap, VecDeque};

use mizar_narrative::{NarrativeEvent, NarrativeReducer};
use mizar_protocol::{
    is_usable_base_url, relay_web_socket_url, web_socket_url, ClientFrame, Hello, JsonValue,
    MizarError, ServerFrame, SessionState, StateChannel, StateFrame, Ticket, WelcomeFrame,
    CLIENT_CAPABILITIES, HEADER_LEN,
};

/// Exact text of the state-channel subscription. A host that has no channel ignores it.
const STATE_SUBSCRIBE: &str = r#"{"method":"state.subscribe"}"#;

/// Frames kept per session for a screen that has not drained yet.
const BUFFERED_FRAMES: usize = 256;

/// Frames kept per event subscription for a shell that has not drained yet.
const SUBSCRIPTION_QUEUE_CAPACITY: usize = 256;

/// Live event subscriptions kept at once. Older subscriptions are dropped.
const MAX_SUBSCRIBERS: usize = 256;

/// Requests kept pending before old settled entries are evicted.
const MAX_PENDING_REQUESTS: usize = 1024;

const REQUEST_TIMEOUT_MS: i64 = 60_000;
const HANDSHAKE_TIMEOUT_MS: i64 = 20_000;

/// What a punched route names. The pump hands the socket a `mizar-net://` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pRoute {
    pub relay_base_url: String,
    pub endpoint_id: String,
}

/// How to reach the host, and how long to wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Configuration {
    pub authority: Option<String>,
    pub base_url: Option<String>,
    pub token: String,
    pub secure: bool,
    pub app_version: Option<String>,
    pub device_model: Option<String>,
    pub engine: Option<String>,
    pub account_id: Option<String>,
    pub locale: Option<String>,
    pub subscribe_to_state_changes: bool,
    pub request_timeout_ms: i64,
    pub handshake_timeout_ms: i64,
    pub relay_headers: Vec<(String, String)>,
    pub p2p: Option<P2pRoute>,
}

impl Configuration {
    /// Direct or relay fields start empty. Token is required; timeouts match the phone.
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            authority: None,
            base_url: None,
            token: token.into(),
            secure: false,
            app_version: None,
            device_model: None,
            engine: None,
            account_id: None,
            locale: None,
            subscribe_to_state_changes: true,
            request_timeout_ms: REQUEST_TIMEOUT_MS,
            handshake_timeout_ms: HANDSHAKE_TIMEOUT_MS,
            relay_headers: Vec::new(),
            p2p: None,
        }
    }

    pub fn authority(mut self, authority: impl Into<String>) -> Self {
        self.authority = Some(authority.into());
        self
    }

    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    pub fn secure(mut self, secure: bool) -> Self {
        self.secure = secure;
        self
    }

    pub fn subscribe_to_state_changes(mut self, enabled: bool) -> Self {
        self.subscribe_to_state_changes = enabled;
        self
    }

    pub fn request_timeout_ms(mut self, timeout_ms: i64) -> Self {
        self.request_timeout_ms = timeout_ms;
        self
    }

    pub fn handshake_timeout_ms(mut self, timeout_ms: i64) -> Self {
        self.handshake_timeout_ms = timeout_ms;
        self
    }

    pub fn relay_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.relay_headers.push((name.into(), value.into()));
        self
    }

    pub fn app_version(mut self, app_version: impl Into<String>) -> Self {
        self.app_version = Some(app_version.into());
        self
    }

    pub fn device_model(mut self, device_model: impl Into<String>) -> Self {
        self.device_model = Some(device_model.into());
        self
    }

    pub fn engine(mut self, engine: impl Into<String>) -> Self {
        self.engine = Some(engine.into());
        self
    }

    pub fn account_id(mut self, account_id: impl Into<String>) -> Self {
        self.account_id = Some(account_id.into());
        self
    }

    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    pub fn p2p(
        mut self,
        relay_base_url: impl Into<String>,
        endpoint_id: impl Into<String>,
    ) -> Self {
        self.p2p = Some(P2pRoute {
            relay_base_url: relay_base_url.into(),
            endpoint_id: endpoint_id.into(),
        });
        self
    }
}

/// An upgrade the far end answered with a status instead of `101`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeRefused {
    pub status: u16,
    pub url: Option<String>,
}

impl UpgradeRefused {
    pub fn new(status: u16) -> Self {
        Self { status, url: None }
    }

    /// `404` and `410` both mean the room has no computer behind it.
    pub fn means_computer_absent(&self) -> bool {
        self.status == 404 || self.status == 410
    }
}

/// Why a dial, a read, or a handshake failed.
///
/// A refused upgrade keeps its HTTP status. Replacing it with a sentence makes
/// "no computer in this room" look like "the server cannot be reached".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectFailure {
    Mizar(MizarError),
    UpgradeRefused(UpgradeRefused),
}

impl ConnectFailure {
    pub fn mizar(&self) -> Option<&MizarError> {
        match self {
            Self::Mizar(error) => Some(error),
            Self::UpgradeRefused(_) => None,
        }
    }

    fn display_message(&self) -> String {
        match self {
            Self::Mizar(error) => error.message.clone(),
            Self::UpgradeRefused(refusal) => {
                format!("The connection was refused with HTTP {}.", refusal.status)
            }
        }
    }
}

/// One frame the socket has already accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound {
    Text(String),
    Binary(Vec<u8>),
    /// `None` is a close that carried no reason.
    Close(Option<String>),
}

/// The socket the pump dials. Tests script it. There is no TCP here.
pub trait ScriptedSocket {
    fn connect(&mut self, url: &str, headers: &[(&str, &str)]) -> Result<(), ConnectFailure>;
    fn send(&mut self, text: &str) -> Result<(), ConnectFailure>;
    fn close(&mut self);

    /// The next frame the socket already has, if the test queued one during `send`.
    fn pop_inbound(&mut self) -> Result<Option<Inbound>, ConnectFailure> {
        let _ = self;
        Ok(None)
    }
}

/// Result of `connect` when the call itself did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handshake {
    Welcome(WelcomeFrame),
    /// Hello was sent. The welcome has not arrived, and the deadline has not passed.
    Pending,
}

/// A unary call that has not settled yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    Failed(MizarError),
    Pending(String),
}

impl RequestError {
    pub fn failed(&self) -> Option<&MizarError> {
        match self {
            Self::Failed(error) => Some(error),
            Self::Pending(_) => None,
        }
    }

    pub fn pending_id(&self) -> Option<&str> {
        match self {
            Self::Pending(id) => Some(id),
            Self::Failed(_) => None,
        }
    }
}

/// One call in a fan-out. `id` is the wire id its answer carries.
#[derive(Debug, Clone, PartialEq)]
pub struct CallRequest {
    pub id: String,
    pub method: String,
    pub payload: Option<JsonValue>,
}

/// One answer from a fan-out. A failure is a value so the other answers survive.
#[derive(Debug, Clone, PartialEq)]
pub enum CallOutcome {
    Value(Option<JsonValue>),
    Failure(MizarError),
}

impl CallOutcome {
    pub fn value(&self) -> Option<&JsonValue> {
        match self {
            Self::Value(value) => value.as_ref(),
            Self::Failure(_) => None,
        }
    }

    pub fn error(&self) -> Option<&MizarError> {
        match self {
            Self::Failure(error) => Some(error),
            Self::Value(_) => None,
        }
    }

    fn from_result(result: Result<Option<JsonValue>, MizarError>) -> Self {
        match result {
            Ok(value) => Self::Value(value),
            Err(error) => Self::Failure(error),
        }
    }
}

/// What `poll_event` found.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamItem {
    Pending,
    Frame(ServerFrame),
    Closed,
}

#[derive(Debug, Clone, PartialEq)]
struct PendingRequest {
    method: String,
    started_ms: i64,
    outcome: Option<Result<Option<JsonValue>, MizarError>>,
}

#[derive(Debug, Clone, PartialEq)]
struct Subscription {
    queue: VecDeque<ServerFrame>,
    closed: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Idle,
    Connecting { started_ms: i64 },
    Ready(WelcomeFrame),
    Failed(ConnectFailure),
}

enum Route<'a> {
    Direct(&'a str),
    Relay(&'a str),
    P2p(&'a P2pRoute),
}

/// The authenticated client, driven by the caller.
pub struct Connection<S> {
    configuration: Configuration,
    make_socket: Box<dyn FnMut() -> S>,
    socket: Option<S>,
    phase: Phase,
    now_ms: i64,
    next_request: u64,
    next_subscription: u64,
    pending: BTreeMap<String, PendingRequest>,
    subscribers: BTreeMap<u64, Subscription>,
    state_channels: BTreeMap<String, StateChannel>,
    state_frames: BTreeMap<String, Vec<StateFrame>>,
    narrative_events: BTreeMap<String, Vec<NarrativeEvent>>,
    latest_session: Option<String>,
    last_close_reason: Option<String>,
}

impl<S: ScriptedSocket> Connection<S> {
    pub fn new(configuration: Configuration, make_socket: impl FnMut() -> S + 'static) -> Self {
        Self {
            configuration,
            make_socket: Box::new(make_socket),
            socket: None,
            phase: Phase::Idle,
            now_ms: 0,
            next_request: 1,
            next_subscription: 1,
            pending: BTreeMap::new(),
            subscribers: BTreeMap::new(),
            state_channels: BTreeMap::new(),
            state_frames: BTreeMap::new(),
            narrative_events: BTreeMap::new(),
            latest_session: None,
            last_close_reason: None,
        }
    }

    pub fn welcome(&self) -> Option<&WelcomeFrame> {
        match &self.phase {
            Phase::Ready(welcome) => Some(welcome),
            _ => None,
        }
    }

    pub fn failure(&self) -> Option<&ConnectFailure> {
        match &self.phase {
            Phase::Failed(error) => Some(error),
            _ => None,
        }
    }

    pub fn close_reason(&self) -> Option<&str> {
        self.last_close_reason.as_deref()
    }

    /// Open the socket and send hello.
    ///
    /// A connection that already has a welcome returns it and does not dial.
    /// A new attempt clears the state-channel epoch before the dial, so a host
    /// that restarts its interval at 1 is not treated as stale.
    pub fn connect(&mut self, now_ms: i64) -> Result<Handshake, ConnectFailure> {
        self.now_ms = now_ms;
        if let Phase::Ready(welcome) = &self.phase {
            return Ok(Handshake::Welcome(welcome.clone()));
        }

        self.begin_attempt(now_ms);
        let url = match self.dial_url() {
            Ok(url) => url,
            Err(error) => {
                let error = ConnectFailure::Mizar(error);
                self.phase = Phase::Failed(error.clone());
                return Err(error);
            }
        };
        if let Err(error) = self.open_socket(&url) {
            self.phase = Phase::Failed(error.clone());
            return Err(error);
        }

        // Accept inbound before hello. A welcome or a refusal already queued
        // must complete the handshake, not sit unread until the caller waits.
        self.drain();
        if !self.is_failed() {
            let hello = self.hello_frame();
            if let Err(error) = self.send_frame(&hello) {
                return self.abandon_attempt(error);
            }
            self.drain();
        }
        if self.configuration.subscribe_to_state_changes && !self.is_failed() {
            // The subscription is not a client frame. The bytes are fixed.
            let _ = self.send_frame(STATE_SUBSCRIBE);
            self.drain();
        }

        if let Some(welcome) = self.welcome().cloned() {
            return Ok(Handshake::Welcome(welcome));
        }
        if let Some(error) = self.failure().cloned() {
            return self.abandon_attempt(error);
        }
        Ok(Handshake::Pending)
    }

    /// Retry until a welcome arrives or `cancelled` is set.
    ///
    /// Failures advance `now_ms` by the backoff delay. A hello that nobody
    /// answers advances `now_ms` to the handshake deadline. Neither path sleeps.
    pub fn connect_with_retry(
        &mut self,
        backoff: &mut crate::Backoff,
        now_ms: &mut i64,
        cancelled: bool,
        mut random: impl FnMut() -> f64,
    ) -> Result<WelcomeFrame, ConnectFailure> {
        loop {
            if cancelled {
                return Err(ConnectFailure::Mizar(MizarError::new(
                    "CANCELLED",
                    "the connection attempt was cancelled",
                    true,
                )));
            }
            match self.connect(*now_ms) {
                Ok(Handshake::Welcome(welcome)) => return Ok(welcome),
                Ok(Handshake::Pending) => {
                    *now_ms = now_ms.saturating_add(self.configuration.handshake_timeout_ms);
                    let _ = self.poll(*now_ms);
                    if let Some(welcome) = self.welcome().cloned() {
                        return Ok(welcome);
                    }
                }
                Err(_) => {}
            }
            let delay_ms = delay_ms(backoff.next_delay(&mut random));
            *now_ms = now_ms.saturating_add(delay_ms);
        }
    }

    /// Apply handshake and request deadlines at `now_ms`.
    ///
    /// A handshake that just expired is the error. A request timeout is stored
    /// on that call and does not fail the socket.
    pub fn poll(&mut self, now_ms: i64) -> Result<(), ConnectFailure> {
        self.now_ms = now_ms;
        let was_connecting = matches!(self.phase, Phase::Connecting { .. });
        self.expire_handshake();
        self.expire_requests();
        if was_connecting {
            if let Phase::Failed(error) = &self.phase {
                return Err(error.clone());
            }
        }
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.close_and_drop_socket();
        let error = connection_closed("disconnected");
        self.fail_open_requests(error.clone());
        self.finish_subscribers();
        self.last_close_reason = Some(error.message.clone());
        self.phase = Phase::Failed(ConnectFailure::Mizar(error));
    }

    /// Send one request. The id is generated. The answer is taken when it is already queued.
    pub fn request(
        &mut self,
        method: &str,
        payload: Option<JsonValue>,
        now_ms: i64,
    ) -> Result<Option<JsonValue>, RequestError> {
        let id = self
            .begin_request(method, payload, now_ms)
            .map_err(RequestError::Failed)?;
        self.settle_taken(&id)
    }

    /// Send one request and keep it pending until a frame, a close, or `poll` settles it.
    pub fn begin_request(
        &mut self,
        method: &str,
        payload: Option<JsonValue>,
        now_ms: i64,
    ) -> Result<String, MizarError> {
        self.now_ms = now_ms;
        let id = self.alloc_id();
        self.start_request(id.clone(), method, payload, now_ms)?;
        Ok(id)
    }

    /// The outcome, once. `None` while the call is still open.
    pub fn take_request(&mut self, id: &str) -> Option<Result<Option<JsonValue>, MizarError>> {
        let outcome = self
            .pending
            .get(id)
            .and_then(|pending| pending.outcome.clone());
        if outcome.is_some() {
            self.pending.remove(id);
        }
        outcome
    }

    /// `request` that rejects a missing or null result.
    pub fn call_value(
        &mut self,
        method: &str,
        payload: Option<JsonValue>,
        now_ms: i64,
    ) -> Result<JsonValue, RequestError> {
        match self.request(method, payload, now_ms)? {
            Some(value) if !matches!(value, JsonValue::Null) => Ok(value),
            _ => Err(RequestError::Failed(MizarError::new(
                "EMPTY_RESULT",
                format!("{method} answered without a result"),
                false,
            ))),
        }
    }

    /// Send several calls, at most `concurrency` at once.
    ///
    /// `cancelled` is read before each send. A fan-out that is already cancelled
    /// sends nothing. One settled failure does not drop the other settled answers.
    /// A call that is still open stays pending for `take_request` and is absent
    /// from the map.
    pub fn request_all(
        &mut self,
        requests: &[CallRequest],
        concurrency: usize,
        cancelled: bool,
        now_ms: i64,
    ) -> BTreeMap<String, CallOutcome> {
        self.now_ms = now_ms;
        let mut outcomes = BTreeMap::new();
        if requests.is_empty() {
            return outcomes;
        }
        let limit = concurrency.max(1);
        let mut next = 0;
        // An answer queued by `send` settles before the next call is started, so
        // the slot is free again. A call that stays open is left pending; this
        // function does not wait. `cancelled` stops the loop before that send.
        while !cancelled && next < requests.len() {
            let in_flight = self
                .pending
                .values()
                .filter(|pending| pending.outcome.is_none())
                .count();
            if in_flight >= limit {
                break;
            }
            let call = requests[next].clone();
            next += 1;
            match self.start_request(call.id.clone(), &call.method, call.payload, now_ms) {
                Ok(()) => {
                    if let Some(result) = self.take_request(&call.id) {
                        outcomes.insert(call.id, CallOutcome::from_result(result));
                    }
                }
                Err(error) => {
                    outcomes.insert(call.id, CallOutcome::Failure(error));
                }
            }
        }
        outcomes
    }

    /// A stream id. A socket that is already failed returns a stream that is closed.
    pub fn events(&mut self) -> u64 {
        let id = self.next_subscription;
        self.next_subscription = self.next_subscription.saturating_add(1);
        let closed = self.is_failed();
        if self.subscribers.len() >= MAX_SUBSCRIBERS {
            if let Some(oldest) = self.subscribers.keys().next().copied() {
                self.subscribers.remove(&oldest);
            }
        }
        self.subscribers.insert(
            id,
            Subscription {
                queue: VecDeque::new(),
                closed,
            },
        );
        id
    }

    pub fn poll_event(&mut self, id: u64) -> StreamItem {
        let Some(subscription) = self.subscribers.get_mut(&id) else {
            return StreamItem::Closed;
        };
        if let Some(frame) = subscription.queue.pop_front() {
            return StreamItem::Frame(frame);
        }
        if subscription.closed {
            StreamItem::Closed
        } else {
            StreamItem::Pending
        }
    }

    pub fn receive_text(&mut self, text: &str) {
        self.apply_text(text);
    }

    pub fn receive_binary(&mut self, bytes: &[u8]) {
        self.apply_binary(bytes);
    }

    pub fn receive_close(&mut self, reason: Option<&str>) {
        if !self.accepts_inbound() {
            return;
        }
        self.peer_closed(reason.map(str::to_string));
    }

    /// A read error, including a refused upgrade. The status is kept.
    pub fn receive_failure(&mut self, error: ConnectFailure) {
        if !self.accepts_inbound() {
            return;
        }
        self.note_receive_error(error);
    }

    pub fn drain_state_frames(&mut self, session_id: &str) -> Vec<StateFrame> {
        self.state_frames.remove(session_id).unwrap_or_default()
    }

    pub fn drain_narrative_events(&mut self, session_id: &str) -> Vec<NarrativeEvent> {
        self.narrative_events.remove(session_id).unwrap_or_default()
    }

    pub fn session_state(&self, session_id: &str) -> Option<SessionState> {
        self.state_channels
            .get(session_id)
            .and_then(StateChannel::state)
    }

    pub fn streamed_text(&self, session_id: &str) -> String {
        self.state_channels
            .get(session_id)
            .map(|channel| channel.text().to_string())
            .unwrap_or_default()
    }

    pub fn is_state_stale(&self, session_id: &str, now_ms: i64) -> bool {
        self.state_channels
            .get(session_id)
            .is_some_and(|channel| channel.is_stale(now_ms))
    }

    pub fn latest_session_state(&self) -> Option<SessionState> {
        self.latest_session
            .as_deref()
            .and_then(|session_id| self.session_state(session_id))
    }

    fn begin_attempt(&mut self, now_ms: i64) {
        self.state_channels.clear();
        self.state_frames.clear();
        self.narrative_events.clear();
        self.latest_session = None;
        self.pending.clear();
        self.last_close_reason = None;
        self.phase = Phase::Connecting { started_ms: now_ms };
    }

    fn dial_url(&self) -> Result<String, MizarError> {
        match self.route() {
            None => Err(MizarError::new(
                "BAD_AUTHORITY",
                "no address to dial",
                false,
            )),
            Some(Route::P2p(route)) => {
                let relays = if route.relay_base_url.is_empty() {
                    Vec::new()
                } else {
                    vec![route.relay_base_url.clone()]
                };
                Ok(Ticket::issue(route.endpoint_id.clone(), relays, Vec::new()).dial_url())
            }
            Some(Route::Direct(authority)) => web_socket_url(authority, self.configuration.secure)
                .ok_or_else(|| {
                    MizarError::new("BAD_AUTHORITY", format!("cannot dial {authority}"), false)
                }),
            Some(Route::Relay(base)) => relay_web_socket_url(base).ok_or_else(|| {
                MizarError::new("BAD_AUTHORITY", format!("cannot dial {base}"), false)
            }),
        }
    }

    fn route(&self) -> Option<Route<'_>> {
        let configuration = &self.configuration;
        if let Some(route) = configuration.p2p.as_ref() {
            return Some(Route::P2p(route));
        }
        if let Some(authority) = configuration.authority.as_deref() {
            if !authority.is_empty() {
                return Some(Route::Direct(authority));
            }
        }
        if let Some(base) = configuration.base_url.as_deref() {
            if !base.is_empty() && is_usable_base_url(base) {
                return Some(Route::Relay(base));
            }
        }
        None
    }

    fn open_socket(&mut self, url: &str) -> Result<(), ConnectFailure> {
        let headers = self.configuration.relay_headers.clone();
        let mut socket = (self.make_socket)();
        let pairs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        socket.connect(url, &pairs)?;
        self.socket = Some(socket);
        Ok(())
    }

    fn hello_frame(&self) -> String {
        let configuration = &self.configuration;
        let mut hello = Hello::new(configuration.token.clone());
        hello.app_version = configuration.app_version.clone();
        hello.device_model = configuration.device_model.clone();
        hello.engine = configuration.engine.clone();
        hello.account_id = configuration.account_id.clone();
        hello.locale = configuration.locale.clone();
        hello.capabilities = CLIENT_CAPABILITIES
            .iter()
            .map(|capability| (*capability).to_string())
            .collect();
        ClientFrame::Hello(hello).to_json()
    }

    fn abandon_attempt(&mut self, error: ConnectFailure) -> Result<Handshake, ConnectFailure> {
        self.close_and_drop_socket();
        self.fail_open_requests(connection_closed("disconnected"));
        self.finish_subscribers();
        if self.last_close_reason.is_none() {
            self.last_close_reason = Some("disconnected".to_string());
        }
        self.phase = Phase::Failed(error.clone());
        Err(error)
    }

    fn expire_handshake(&mut self) {
        let Phase::Connecting { started_ms } = self.phase else {
            return;
        };
        if self.now_ms < started_ms.saturating_add(self.configuration.handshake_timeout_ms) {
            return;
        }
        self.close_and_drop_socket();
        self.fail_open_requests(connection_closed("disconnected"));
        self.finish_subscribers();
        let error = MizarError::new(
            "REQUEST_TIMEOUT",
            "the host did not say hello in time",
            true,
        );
        self.last_close_reason = Some("disconnected".to_string());
        self.phase = Phase::Failed(ConnectFailure::Mizar(error));
    }

    fn expire_requests(&mut self) {
        let timeout_ms = self.configuration.request_timeout_ms;
        let now_ms = self.now_ms;
        let expired: Vec<(String, String)> = self
            .pending
            .iter()
            .filter_map(|(id, pending)| {
                if pending.outcome.is_none()
                    && now_ms >= pending.started_ms.saturating_add(timeout_ms)
                {
                    Some((id.clone(), pending.method.clone()))
                } else {
                    None
                }
            })
            .collect();
        for (id, method) in expired {
            let error = MizarError::new(
                "REQUEST_TIMEOUT",
                format!("{method} did not answer in time"),
                true,
            );
            let _ = self.settle(&id, Err(error));
        }
    }

    fn start_request(
        &mut self,
        id: String,
        method: &str,
        payload: Option<JsonValue>,
        now_ms: i64,
    ) -> Result<(), MizarError> {
        if self.socket.is_none() || self.is_failed() {
            return Err(socket_closed());
        }
        if self.pending.len() >= MAX_PENDING_REQUESTS {
            let oldest_settled = self
                .pending
                .iter()
                .filter(|(_, pending)| pending.outcome.is_some())
                .min_by_key(|(_, pending)| pending.started_ms)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest_settled {
                self.pending.remove(&oldest);
            } else {
                return Err(MizarError::new(
                    "TOO_MANY_REQUESTS",
                    "too many requests are waiting for an answer",
                    true,
                ));
            }
        }
        let text = ClientFrame::Request {
            id: id.clone(),
            name: method.to_string(),
            payload,
        }
        .to_json();
        self.pending.insert(
            id.clone(),
            PendingRequest {
                method: method.to_string(),
                started_ms: now_ms,
                outcome: None,
            },
        );
        if let Err(error) = self.send_frame(&text) {
            self.pending.remove(&id);
            return Err(as_request_error(error));
        }
        self.drain();
        Ok(())
    }

    fn settle_taken(&mut self, id: &str) -> Result<Option<JsonValue>, RequestError> {
        match self.take_request(id) {
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(RequestError::Failed(error)),
            None => Err(RequestError::Pending(id.to_string())),
        }
    }

    fn send_frame(&mut self, text: &str) -> Result<(), ConnectFailure> {
        let socket = self
            .socket
            .as_mut()
            .ok_or_else(|| ConnectFailure::Mizar(socket_closed()))?;
        socket.send(text)?;
        Ok(())
    }

    fn drain(&mut self) {
        loop {
            if !self.accepts_inbound() {
                return;
            }
            let next = {
                let Some(socket) = self.socket.as_mut() else {
                    return;
                };
                socket.pop_inbound()
            };
            match next {
                Ok(None) => return,
                Ok(Some(inbound)) => self.apply_inbound(inbound),
                Err(error) => {
                    self.note_receive_error(error);
                    return;
                }
            }
        }
    }

    fn apply_inbound(&mut self, inbound: Inbound) {
        match inbound {
            Inbound::Text(text) => self.apply_text(&text),
            Inbound::Binary(bytes) => self.apply_binary(&bytes),
            Inbound::Close(reason) => {
                if self.accepts_inbound() {
                    self.peer_closed(reason);
                }
            }
        }
    }

    fn apply_text(&mut self, text: &str) {
        if !self.accepts_inbound() {
            return;
        }
        let frame = match ServerFrame::decode(text) {
            Ok(frame) => frame,
            Err(_) => return,
        };
        self.apply_frame(frame);
    }

    fn apply_frame(&mut self, frame: ServerFrame) {
        match frame {
            ServerFrame::Welcome(welcome) => {
                self.phase = Phase::Ready(welcome);
            }
            ServerFrame::Ok { id, result } => {
                let _ = self.settle(&id, Ok(result));
            }
            ServerFrame::Failure { error, id } => {
                if let Some(id) = id.as_deref() {
                    if self.settle(id, Err(error.clone())) {
                        return;
                    }
                }
                // A rejection before the welcome has no call to attach to.
                // Keeping it on the handshake is what preserves DEVICE_REVOKED.
                if matches!(self.phase, Phase::Connecting { .. }) {
                    self.phase = Phase::Failed(ConnectFailure::Mizar(error));
                    return;
                }
                self.publish(ServerFrame::Failure { error, id });
            }
            ServerFrame::Event { name, data } => {
                self.buffer_narrative(&name, &data);
                self.publish(ServerFrame::Event { name, data });
            }
            ServerFrame::Unknown { kind, payload } => {
                self.publish(ServerFrame::Unknown { kind, payload });
            }
        }
    }

    fn apply_binary(&mut self, bytes: &[u8]) {
        if !self.accepts_inbound() {
            return;
        }
        let Some((session_id, frame)) = split_state_frame(bytes) else {
            return;
        };
        self.state_channels
            .entry(session_id.clone())
            .or_default()
            .apply(&frame, self.now_ms);
        push_bounded(
            self.state_frames.entry(session_id.clone()).or_default(),
            frame,
        );
        self.latest_session = Some(session_id);
    }

    fn buffer_narrative(&mut self, name: &str, data: &JsonValue) {
        let Some(event) = NarrativeReducer::decode(name, data) else {
            return;
        };
        let session_id = narrative_session(&event);
        if session_id.is_empty() {
            return;
        }
        let session_id = session_id.to_string();
        push_bounded(self.narrative_events.entry(session_id).or_default(), event);
    }

    fn note_receive_error(&mut self, error: ConnectFailure) {
        if self.is_failed() {
            return;
        }
        let message = error.display_message();
        self.fail_open_requests(connection_closed(message.clone()));
        self.finish_subscribers();
        self.last_close_reason = Some(message);
        self.phase = Phase::Failed(error);
    }

    fn peer_closed(&mut self, reason: Option<String>) {
        self.socket.take();
        let message = reason.unwrap_or_else(|| "the host closed the connection".to_string());
        let error = connection_closed(message.clone());
        self.fail_open_requests(error.clone());
        self.finish_subscribers();
        self.last_close_reason = Some(message);
        self.phase = Phase::Failed(ConnectFailure::Mizar(error));
    }

    fn close_and_drop_socket(&mut self) {
        if let Some(mut socket) = self.socket.take() {
            socket.close();
        }
    }

    fn fail_open_requests(&mut self, error: MizarError) {
        for pending in self.pending.values_mut() {
            if pending.outcome.is_none() {
                pending.outcome = Some(Err(error.clone()));
            }
        }
    }

    fn finish_subscribers(&mut self) {
        for subscription in self.subscribers.values_mut() {
            subscription.closed = true;
        }
    }

    fn publish(&mut self, frame: ServerFrame) {
        for subscription in self.subscribers.values_mut() {
            if !subscription.closed {
                if subscription.queue.len() >= SUBSCRIPTION_QUEUE_CAPACITY {
                    subscription.queue.pop_front();
                }
                subscription.queue.push_back(frame.clone());
            }
        }
    }

    fn settle(&mut self, id: &str, result: Result<Option<JsonValue>, MizarError>) -> bool {
        let Some(pending) = self.pending.get_mut(id) else {
            return false;
        };
        if pending.outcome.is_some() {
            return false;
        }
        pending.outcome = Some(result);
        true
    }

    fn alloc_id(&mut self) -> String {
        let id = format!("c{}", self.next_request);
        self.next_request = self.next_request.saturating_add(1);
        id
    }

    fn is_failed(&self) -> bool {
        matches!(self.phase, Phase::Failed(_))
    }

    fn accepts_inbound(&self) -> bool {
        matches!(self.phase, Phase::Connecting { .. } | Phase::Ready(_))
    }
}

fn split_state_frame(bytes: &[u8]) -> Option<(String, StateFrame)> {
    let length = usize::from(*bytes.first()?);
    let start = 1 + length;
    if bytes.len() < start + HEADER_LEN {
        return None;
    }
    let session_id = std::str::from_utf8(bytes.get(1..start)?).ok()?.to_string();
    let frame = StateFrame::decode(bytes.get(start..)?).ok()?;
    Some((session_id, frame))
}

fn narrative_session(event: &NarrativeEvent) -> &str {
    match event {
        NarrativeEvent::Update(update) => &update.session_id,
        NarrativeEvent::Answer(answer) => &answer.session_id,
        NarrativeEvent::Snapshot(snapshot) => &snapshot.session_id,
    }
}

fn push_bounded<T>(bucket: &mut Vec<T>, item: T) {
    bucket.push(item);
    let overflow = bucket.len().saturating_sub(BUFFERED_FRAMES);
    if overflow > 0 {
        bucket.drain(0..overflow);
    }
}

fn socket_closed() -> MizarError {
    MizarError::new("SOCKET_CLOSED", "the socket is not open", true)
}

fn connection_closed(message: impl Into<String>) -> MizarError {
    MizarError::new("CONNECTION_CLOSED", message, true)
}

fn as_request_error(error: ConnectFailure) -> MizarError {
    match error {
        ConnectFailure::Mizar(error) => error,
        ConnectFailure::UpgradeRefused(refusal) => MizarError::new(
            "REQUEST_FAILED",
            format!("The connection was refused with HTTP {}.", refusal.status),
            true,
        ),
    }
}

fn delay_ms(seconds: f64) -> i64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    let millis = seconds * 1000.0;
    if millis >= i64::MAX as f64 {
        i64::MAX
    } else {
        millis.round() as i64
    }
}
