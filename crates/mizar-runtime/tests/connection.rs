//! The client's behaviour against a scripted socket.
//!
//! Ports of `ConnectionTests.swift`. Sleeps in that suite are the injected
//! clock here: a deadline is `poll(now_ms)`, not a thread sleep.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use mizar_narrative::NarrativeEvent;
use mizar_protocol::{
    parse_json, ErrorCode, JsonValue, MizarError, ServerFrame, SessionState, StateFrame,
    CLIENT_CAPABILITIES,
};
use mizar_runtime::{
    Backoff, CallOutcome, CallRequest, Configuration, ConnectFailure, Connection, Handshake,
    Inbound, PunchFrameSocket, ScriptedSocket, StreamItem, UpgradeRefused,
};

fn direct(timeout_ms: i64) -> Configuration {
    Configuration::new("mz_test")
        .authority("127.0.0.1:19390")
        .request_timeout_ms(timeout_ms)
}

fn json_str(value: &str) -> JsonValue {
    JsonValue::String(value.to_string())
}

fn obj(fields: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn frame_type(text: &str) -> Option<String> {
    parse_json(text)
        .ok()?
        .get("type")?
        .as_str()
        .map(str::to_string)
}

fn correlation_id(text: &str) -> Option<String> {
    parse_json(text)
        .ok()?
        .get("id")?
        .as_str()
        .map(str::to_string)
}

fn welcome_frame() -> String {
    obj(vec![
        ("v", JsonValue::Integer(1)),
        ("type", json_str("welcome")),
        ("hostId", json_str("host-1")),
        ("hostName", json_str("mac")),
        ("protocolVersion", JsonValue::Integer(1)),
        ("home", json_str("/home/dsh")),
        ("deviceId", json_str("device-1")),
    ])
    .to_json()
}

fn ok_frame(id: &str, result: Option<JsonValue>) -> String {
    let mut fields = vec![
        ("v", JsonValue::Integer(1)),
        ("type", json_str("ok")),
        ("id", json_str(id)),
    ];
    if let Some(result) = result {
        fields.push(("result", result));
    }
    obj(fields).to_json()
}

fn error_frame(code: &str, message: &str, id: Option<&str>) -> String {
    let mut fields = vec![
        ("v", JsonValue::Integer(1)),
        ("type", json_str("error")),
        ("code", json_str(code)),
        ("message", json_str(message)),
        ("retryable", JsonValue::Bool(false)),
    ];
    if let Some(id) = id {
        fields.push(("id", json_str(id)));
    }
    obj(fields).to_json()
}

fn event_frame(name: &str, data: JsonValue) -> String {
    obj(vec![
        ("v", JsonValue::Integer(1)),
        ("type", json_str("event")),
        ("event", json_str(name)),
        ("data", data),
    ])
    .to_json()
}

fn envelope(frame: &StateFrame, session: &str) -> Vec<u8> {
    let id = session.as_bytes();
    let body = frame.encode();
    let mut out = Vec::with_capacity(1 + id.len() + body.len());
    out.push(u8::try_from(id.len()).unwrap());
    out.extend_from_slice(id);
    out.extend(body);
    out
}

fn mizar(error: &ConnectFailure) -> &MizarError {
    error
        .mizar()
        .unwrap_or_else(|| panic!("expected a mizar error, got {error:?}"))
}

fn expect_welcome(handshake: Handshake) -> mizar_protocol::WelcomeFrame {
    match handshake {
        Handshake::Welcome(welcome) => welcome,
        Handshake::Pending => panic!("expected the welcome"),
    }
}

type Responder = Box<dyn FnMut(&str) -> Vec<Inbound>>;

struct SocketState {
    dialed: Vec<String>,
    dialed_headers: Vec<Vec<(String, String)>>,
    sent: Vec<String>,
    did_close: bool,
    attempts: u32,
    failures_before_success: u32,
    connect_failure: Option<ConnectFailure>,
    receive_failure: Option<ConnectFailure>,
    inbound: VecDeque<Inbound>,
    responder: Option<Responder>,
}

#[derive(Clone)]
struct SharedSocket {
    inner: Rc<RefCell<SocketState>>,
}

impl SharedSocket {
    fn new() -> Self {
        Self::with(0, None)
    }

    fn responding(responder: impl FnMut(&str) -> Vec<Inbound> + 'static) -> Self {
        Self::with(0, Some(Box::new(responder)))
    }

    fn flaky(
        failures_before_success: u32,
        responder: impl FnMut(&str) -> Vec<Inbound> + 'static,
    ) -> Self {
        Self::with(failures_before_success, Some(Box::new(responder)))
    }

    fn with(failures_before_success: u32, responder: Option<Responder>) -> Self {
        Self {
            inner: Rc::new(RefCell::new(SocketState {
                dialed: Vec::new(),
                dialed_headers: Vec::new(),
                sent: Vec::new(),
                did_close: false,
                attempts: 0,
                failures_before_success,
                connect_failure: None,
                receive_failure: None,
                inbound: VecDeque::new(),
                responder,
            })),
        }
    }

    fn fail_connect(&self, error: ConnectFailure) {
        self.inner.borrow_mut().connect_failure = Some(error);
    }

    fn fail_receive(&self, error: ConnectFailure) {
        self.inner.borrow_mut().receive_failure = Some(error);
    }

    fn sent(&self) -> Vec<String> {
        self.inner.borrow().sent.clone()
    }

    fn dialed(&self) -> Vec<String> {
        self.inner.borrow().dialed.clone()
    }

    fn dialed_headers(&self) -> Vec<Vec<(String, String)>> {
        self.inner.borrow().dialed_headers.clone()
    }

    fn did_close(&self) -> bool {
        self.inner.borrow().did_close
    }

    fn attempts(&self) -> u32 {
        self.inner.borrow().attempts
    }
}

impl ScriptedSocket for SharedSocket {
    fn connect(&mut self, url: &str, headers: &[(&str, &str)]) -> Result<(), ConnectFailure> {
        let mut inner = self.inner.borrow_mut();
        inner.attempts += 1;
        inner.dialed.push(url.to_string());
        inner.dialed_headers.push(
            headers
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        );
        if inner.attempts <= inner.failures_before_success {
            return Err(ConnectFailure::Mizar(MizarError::new(
                "SOCKET_CLOSED",
                "refused",
                true,
            )));
        }
        if let Some(error) = inner.connect_failure.clone() {
            return Err(error);
        }
        Ok(())
    }

    fn send(&mut self, text: &str) -> Result<(), ConnectFailure> {
        let frames = {
            let mut inner = self.inner.borrow_mut();
            inner.sent.push(text.to_string());
            inner
                .responder
                .as_mut()
                .map(|responder| responder(text))
                .unwrap_or_default()
        };
        self.inner.borrow_mut().inbound.extend(frames);
        Ok(())
    }

    fn close(&mut self) {
        self.inner.borrow_mut().did_close = true;
    }

    fn pop_inbound(&mut self) -> Result<Option<Inbound>, ConnectFailure> {
        let mut inner = self.inner.borrow_mut();
        if let Some(error) = inner.receive_failure.take() {
            return Err(error);
        }
        Ok(inner.inbound.pop_front())
    }
}

fn welcome_on_hello(text: &str) -> Vec<Inbound> {
    if frame_type(text).as_deref() == Some("hello") {
        vec![Inbound::Text(welcome_frame())]
    } else {
        Vec::new()
    }
}

fn answering(
    mut answer: impl FnMut(&str, &str) -> Option<String> + 'static,
) -> impl FnMut(&str) -> Vec<Inbound> {
    move |text| {
        let Some(kind) = frame_type(text) else {
            return Vec::new();
        };
        if kind == "hello" {
            return vec![Inbound::Text(welcome_frame())];
        }
        let id = correlation_id(text).unwrap_or_default();
        match answer(&kind, &id) {
            Some(frame) => vec![Inbound::Text(frame)],
            None => Vec::new(),
        }
    }
}

fn connection(config: Configuration, socket: SharedSocket) -> Connection<SharedSocket> {
    Connection::new(config, move || socket.clone())
}

fn connect_ready(connection: &mut Connection<SharedSocket>) -> mizar_protocol::WelcomeFrame {
    expect_welcome(connection.connect(0).unwrap())
}

#[test]
fn handshake() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket.clone());
    let welcome = connect_ready(&mut connection);
    assert_eq!(welcome.host_id, "host-1");
    assert_eq!(welcome.host_name, "mac");
    assert!(connection.welcome().is_some());
    assert_eq!(
        socket.dialed(),
        vec!["ws://127.0.0.1:19390/mizar/v1/ws".to_string()]
    );

    // Already welcomed: the same welcome, and no second dial.
    let again = expect_welcome(connection.connect(0).unwrap());
    assert_eq!(again, welcome);
    assert_eq!(socket.dialed().len(), 1);
}

#[test]
fn sends_hello_first() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket.clone());
    connect_ready(&mut connection);

    let sent = socket.sent();
    assert_eq!(frame_type(&sent[0]).as_deref(), Some("hello"));
    let hello = parse_json(&sent[0]).unwrap();
    assert_eq!(
        hello.get("token").and_then(JsonValue::as_str),
        Some("mz_test")
    );
    assert_eq!(
        hello.get("protocolVersion").and_then(JsonValue::as_i64),
        Some(1)
    );
    let capabilities: Vec<&str> = (0..CLIENT_CAPABILITIES.len())
        .filter_map(|index| {
            hello
                .get("capabilities")
                .and_then(|value| value.get_index(index))
                .and_then(JsonValue::as_str)
        })
        .collect();
    assert_eq!(capabilities.as_slice(), CLIENT_CAPABILITIES);
    assert!(hello.get("appVersion").is_none());
    assert!(hello.get("id").is_none());
    assert!(hello.get("locale").is_none());
}

#[test]
fn skips_state_subscription_when_disabled() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let config = direct(60_000).subscribe_to_state_changes(false);
    let mut connection = connection(config, socket.clone());
    connect_ready(&mut connection);
    assert!(!socket
        .sent()
        .iter()
        .any(|frame| frame == r#"{"method":"state.subscribe"}"#));
}

#[test]
fn request_correlation() {
    let socket = SharedSocket::responding(answering(|kind, id| {
        (kind == "host.info").then(|| ok_frame(id, Some(obj(vec![("hostId", json_str("h1"))]))))
    }));
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let result = connection.request("host.info", None, 0).unwrap().unwrap();
    assert_eq!(result.get("hostId").and_then(JsonValue::as_str), Some("h1"));
}

#[test]
fn handshake_failure_keeps_its_code() {
    // DEVICE_REVOKED arrives as an error frame with no id, before the welcome.
    let socket = SharedSocket::responding(|text| {
        if frame_type(text).as_deref() == Some("hello") {
            vec![Inbound::Text(error_frame(
                "DEVICE_REVOKED",
                "this phone was removed",
                None,
            ))]
        } else {
            Vec::new()
        }
    });
    let mut connection = connection(direct(5_000), socket);
    let failure = connection.connect(0).unwrap_err();
    assert_eq!(mizar(&failure).code, "DEVICE_REVOKED");
}

#[test]
fn request_all_correlates_each_answer() {
    let socket = SharedSocket::responding(|text| {
        let Some(kind) = frame_type(text) else {
            return Vec::new();
        };
        if kind == "hello" {
            return vec![Inbound::Text(welcome_frame())];
        }
        let id = correlation_id(text).unwrap_or_default();
        let value = parse_json(text).ok();
        let session = value
            .as_ref()
            .and_then(|frame| frame.get("payload"))
            .and_then(|payload| payload.get("sessionId"))
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        if session == "session-2" {
            return vec![Inbound::Text(error_frame(
                "SESSION_GONE",
                "no such session",
                Some(&id),
            ))];
        }
        vec![Inbound::Text(ok_frame(
            &id,
            Some(obj(vec![("sessionId", json_str(session))])),
        ))]
    });
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let requests: Vec<CallRequest> = (0..8)
        .map(|index| CallRequest {
            id: format!("r{index}"),
            method: "session.messages".to_string(),
            payload: Some(obj(vec![(
                "sessionId",
                json_str(&format!("session-{index}")),
            )])),
        })
        .collect();
    let outcomes = connection.request_all(&requests, 3, false, 0);
    assert_eq!(outcomes.len(), 8);
    for index in 0..8 {
        if index == 2 {
            continue;
        }
        let session = format!("session-{index}");
        assert_eq!(
            outcomes
                .get(&format!("r{index}"))
                .and_then(CallOutcome::value)
                .and_then(|value| value.get("sessionId"))
                .and_then(JsonValue::as_str),
            Some(session.as_str())
        );
    }
    assert_eq!(
        outcomes
            .get("r2")
            .and_then(CallOutcome::error)
            .map(|error| error.code.as_str()),
        Some("SESSION_GONE")
    );
    // A missing id is absent, not a made-up success.
    assert!(!outcomes.contains_key("r99"));
}

#[test]
fn cancelled_request_all_does_not_start() {
    let socket = SharedSocket::responding(answering(|kind, id| {
        (kind == "session.messages").then(|| ok_frame(id, Some(JsonValue::Null)))
    }));
    let mut connection = connection(direct(5_000), socket.clone());
    connect_ready(&mut connection);
    let requests = [CallRequest {
        id: "one".to_string(),
        method: "session.messages".to_string(),
        payload: None,
    }];
    // No task to cancel. The flag is set before the fan-out runs.
    let outcomes = connection.request_all(&requests, 1, true, 0);
    assert!(outcomes.is_empty());
    assert!(socket
        .sent()
        .iter()
        .all(|frame| frame_type(frame).as_deref() != Some("session.messages")));
}

#[test]
fn typed_call() {
    let socket = SharedSocket::responding(answering(|kind, id| {
        (kind == "host.info").then(|| {
            ok_frame(
                id,
                Some(obj(vec![
                    ("hostId", json_str("h1")),
                    ("hostName", json_str("studio")),
                    ("home", json_str("/home/dsh")),
                    ("protocolVersion", JsonValue::Integer(1)),
                    (
                        "desktop",
                        obj(vec![("os", json_str("macOS")), ("client", json_str("DSH"))]),
                    ),
                ])),
            )
        })
    }));
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let value = connection.call_value("host.info", None, 0).unwrap();
    let info = host_info(&value);
    assert_eq!(info.host_id, "h1");
    assert_eq!(info.host_name, "studio");
    assert_eq!(
        info.desktop,
        Some(HostDesktop {
            os: "macOS".to_string(),
            client: "DSH".to_string(),
        })
    );
    assert_eq!(
        info.desktop.unwrap().labels(),
        vec!["macOS".to_string(), "DSH".to_string()]
    );
}

#[test]
fn host_failure() {
    let socket = SharedSocket::responding(answering(|kind, id| {
        (kind == "session.create").then(|| error_frame("WRITER_HELD", "busy", Some(id)))
    }));
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let error = connection
        .request("session.create", None, 0)
        .unwrap_err()
        .failed()
        .unwrap()
        .clone();
    assert_eq!(error.known(), Some(ErrorCode::WriterHeld));
    assert!(!error.requires_repairing());
    let again = connection
        .request("session.create", None, 0)
        .unwrap_err()
        .failed()
        .unwrap()
        .clone();
    assert_eq!(again.known(), Some(ErrorCode::WriterHeld));
    assert!(!again.requires_repairing());
}

#[test]
fn events() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let stream = connection.events();
    connection.receive_text(&event_frame(
        "approval.request",
        obj(vec![("requestId", json_str("ap-1"))]),
    ));
    match connection.poll_event(stream) {
        StreamItem::Frame(ServerFrame::Event { name, data }) => {
            assert_eq!(name, "approval.request");
            assert_eq!(
                data.get("requestId").and_then(JsonValue::as_str),
                Some("ap-1")
            );
        }
        other => panic!("expected an event, got {other:?}"),
    }
}

#[test]
fn subscriber_queue_keeps_the_newest_frames() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let stream = connection.events();
    for index in 0..300 {
        connection.receive_text(&event_frame(
            "session.changed",
            obj(vec![("n", JsonValue::Integer(index))]),
        ));
    }
    let mut values = Vec::new();
    while let StreamItem::Frame(ServerFrame::Event { data, .. }) = connection.poll_event(stream) {
        values.push(data.get("n").and_then(JsonValue::as_i64).unwrap());
    }
    assert_eq!(values.len(), 256);
    assert_eq!(values.first().copied(), Some(44));
    assert_eq!(values.last().copied(), Some(299));
}

#[test]
fn unknown_frames_are_not_fatal() {
    let socket = SharedSocket::responding(answering(|kind, id| {
        (kind == "host.info").then(|| ok_frame(id, Some(obj(vec![("hostId", json_str("h1"))]))))
    }));
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    connection.receive_text(
        &obj(vec![
            ("v", JsonValue::Integer(1)),
            ("type", json_str("brand.new.frame")),
            ("anything", json_str("preserved")),
        ])
        .to_json(),
    );
    let result = connection.request("host.info", None, 0).unwrap().unwrap();
    assert_eq!(result.get("hostId").and_then(JsonValue::as_str), Some("h1"));
}

#[test]
fn undecodable_frames_are_not_fatal() {
    let socket = SharedSocket::responding(answering(|kind, id| {
        (kind == "host.info").then(|| ok_frame(id, Some(obj(vec![("hostId", json_str("h1"))]))))
    }));
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    connection.receive_text("{ not json at all");
    // A binary payload that is not a state frame is the same kind of failure.
    connection.receive_binary(b"not-a-state-frame");
    // The envelope rejects a different protocol version. That is not fatal here.
    connection.receive_text(r#"{"id":"r1","type":"ok","v":2}"#);
    let result = connection.request("host.info", None, 0).unwrap().unwrap();
    assert_eq!(result.get("hostId").and_then(JsonValue::as_str), Some("h1"));
}

#[test]
fn close_fails_in_flight() {
    let socket = SharedSocket::responding(answering(|_, _| None));
    let mut connection = connection(direct(5_000), socket.clone());
    connect_ready(&mut connection);
    let pending = connection.request("never.answers", None, 0).unwrap_err();
    let id = pending.pending_id().unwrap().to_string();
    // Hello and the subscription are already on the wire before the call.
    assert!(socket.sent().len() >= 2);
    connection.receive_close(None);
    let error = connection.take_request(&id).unwrap().unwrap_err();
    assert!(error.retryable);
}

#[test]
fn request_after_close_is_retryable() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    connection.receive_close(None);
    // Close is applied here, so the welcome is already gone. The Swift test
    // polled until the read loop noticed.
    assert!(connection.welcome().is_none());
    let error = connection
        .request("host.info", None, 0)
        .unwrap_err()
        .failed()
        .unwrap()
        .clone();
    assert_eq!(error.code, "SOCKET_CLOSED");
    assert!(error.retryable);
}

#[test]
fn close_finishes_streams() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    let stream = connection.events();
    connection.receive_close(None);
    assert_eq!(connection.poll_event(stream), StreamItem::Closed);
}

#[test]
fn request_timeout() {
    let socket = SharedSocket::responding(answering(|_, _| None));
    let mut connection = connection(direct(120), socket);
    connect_ready(&mut connection);
    let pending = connection.request("never.answers", None, 0).unwrap_err();
    let id = pending.pending_id().unwrap().to_string();
    // 120ms is the request timeout. The clock moves; nothing sleeps.
    connection.poll(120).unwrap();
    let error = connection.take_request(&id).unwrap().unwrap_err();
    assert_eq!(error.code, "REQUEST_TIMEOUT");
    assert!(error.retryable);
}

#[test]
fn close_before_welcome() {
    let socket = SharedSocket::new();
    let config = direct(60_000).handshake_timeout_ms(200);
    let mut connection = connection(config, socket.clone());
    let handshake = connection.connect(0).unwrap();
    assert!(matches!(handshake, Handshake::Pending));
    assert!(!socket.sent().is_empty());
    connection.receive_close(None);
    let failure = connection.failure().cloned().unwrap();
    let error = mizar(&failure);
    assert!(error.code == "CONNECTION_CLOSED" || error.code == "REQUEST_TIMEOUT");
    assert!(error.retryable);
}

#[test]
fn dial_failure() {
    let socket = SharedSocket::responding(welcome_on_hello);
    socket.fail_connect(ConnectFailure::Mizar(MizarError::new(
        "SOCKET_CLOSED",
        "refused",
        false,
    )));
    let mut connection = connection(direct(5_000), socket);
    let error = mizar(&connection.connect(0).unwrap_err()).clone();
    assert_eq!(error.code, "SOCKET_CLOSED");
    assert_eq!(error.message, "refused");
}

#[test]
fn refused_upgrade() {
    // The dial succeeds. The status arrives on the first read and has to stay
    // a status, not a sentence about a bad response.
    let socket = SharedSocket::new();
    socket.fail_receive(ConnectFailure::UpgradeRefused(UpgradeRefused::new(404)));
    let config = direct(60_000).handshake_timeout_ms(500);
    let mut connection = connection(config, socket);
    let error = connection.connect(0).unwrap_err();
    match error {
        ConnectFailure::UpgradeRefused(refusal) => {
            assert_eq!(refusal.status, 404);
            assert!(refusal.means_computer_absent());
        }
        other => panic!("expected a refused upgrade, got {other:?}"),
    }
}

#[test]
fn bad_authority() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let calls = Rc::new(Cell::new(0));
    let calls_in_factory = calls.clone();
    let socket_in_factory = socket.clone();
    let mut connection = Connection::new(
        Configuration::new("mz_test").authority("not a host"),
        move || {
            calls_in_factory.set(calls_in_factory.get() + 1);
            socket_in_factory.clone()
        },
    );
    let failure = connection.connect(0).unwrap_err();
    let error = mizar(&failure);
    assert_eq!(error.code, "BAD_AUTHORITY");
    assert_eq!(error.message, "cannot dial not a host");
    assert!(socket.dialed().is_empty());
    assert_eq!(calls.get(), 0);
}

#[test]
fn empty_authority_has_no_address() {
    let calls = Rc::new(Cell::new(0));
    let calls_in_factory = calls.clone();
    let mut connection = Connection::new(Configuration::new("mz_test"), move || {
        calls_in_factory.set(calls_in_factory.get() + 1);
        SharedSocket::new()
    });
    let failure = connection.connect(0).unwrap_err();
    let error = mizar(&failure);
    assert_eq!(error.code, "BAD_AUTHORITY");
    assert_eq!(error.message, "no address to dial");
    assert_eq!(calls.get(), 0);
}

#[test]
fn p2p_url_is_handed_over_and_a_short_endpoint_does_not_decode() {
    let calls = Rc::new(Cell::new(0));
    let calls_in_factory = calls.clone();
    let socket = SharedSocket::new();
    socket.fail_connect(ConnectFailure::Mizar(MizarError::new(
        "P2P_TICKET_INVALID",
        "the ticket could not be used",
        false,
    )));
    let socket_in_factory = socket.clone();
    let config = Configuration::new("mz_test")
        .authority("127.0.0.1:19390")
        .p2p("https://relay.example.com/r/ROOM", "endpoint-1");
    let mut connection = Connection::new(config, move || {
        calls_in_factory.set(calls_in_factory.get() + 1);
        socket_in_factory.clone()
    });
    let error = mizar(&connection.connect(0).unwrap_err()).clone();
    assert_eq!(error.code, "P2P_TICKET_INVALID");
    assert_eq!(error.message, "the ticket could not be used");
    assert!(!error.retryable);
    assert_eq!(calls.get(), 1);
    assert_eq!(socket.sent().len(), 0);
    let url = socket.dialed().pop().unwrap();
    assert!(url.starts_with("mizar-net://dial?t="));
    assert!(mizar_protocol::Ticket::from_dial_url(&url).is_err());
}

#[test]
fn p2p_hello_rides_the_punched_session() {
    let acceptor = mizar_protocol::Identity::derived(&[2], mizar_protocol::Purpose::Host);
    let (dialer, remote) = open_punch_pair(&acceptor.endpoint_id);
    let seen = Rc::new(RefCell::new(Vec::<Vec<u8>>::new()));
    let seen_in_reply = seen.clone();
    let socket = PunchFrameSocket::pair(dialer, remote, move |bytes| {
        seen_in_reply.borrow_mut().push(bytes.to_vec());
        let is_hello = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| parse_json(text).ok())
            .and_then(|value| {
                value
                    .get("type")
                    .and_then(|item| item.as_str())
                    .map(|kind| kind == "hello")
            })
            .unwrap_or(false);
        if is_hello {
            Some(welcome_frame().into_bytes())
        } else {
            None
        }
    });
    let mut prepared = Some(socket);
    let config = Configuration::new("mz_test").p2p(
        "https://relay.example.com/r/ROOM",
        acceptor.endpoint_id.clone(),
    );
    let mut connection = Connection::new(config, move || prepared.take().unwrap());
    let welcome = expect_welcome(connection.connect(0).unwrap());
    assert_eq!(welcome.host_id, "host-1");
    let frames = seen.borrow().clone();
    assert!(frames.iter().any(|frame| {
        std::str::from_utf8(frame)
            .ok()
            .and_then(|text| parse_json(text).ok())
            .and_then(|value| {
                value
                    .get("type")
                    .and_then(|item| item.as_str())
                    .map(|kind| kind == "hello")
            })
            .unwrap_or(false)
    }));
}

fn open_punch_pair(
    acceptor_id: &str,
) -> (mizar_runtime::PunchSession, mizar_runtime::PunchSession) {
    let dialer_id = mizar_protocol::Identity::derived(&[1], mizar_protocol::Purpose::Device)
        .endpoint_id
        .clone();
    let secret = |fill: u8| -> [u8; 32] {
        let mut out = [0u8; 32];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = fill.wrapping_add(index as u8);
        }
        out
    };
    let dialer_secret = secret(0x40);
    let acceptor_secret = secret(0x90);
    let dialer = mizar_runtime::PunchSession::open(mizar_runtime::PunchOpen {
        role: mizar_runtime::PunchRole::Dialer,
        connection_id: 7,
        local_endpoint_id: &dialer_id,
        remote_endpoint_id: acceptor_id,
        local_ephemeral_secret: &dialer_secret,
        remote_ephemeral_public: &mizar_protocol::x25519_public(&acceptor_secret),
        now_ms: 0,
        from_own_punch: true,
        chunk_bytes: 1024,
        keepalive_ms: 22_000,
    })
    .expect("dialer");
    let acceptor = mizar_runtime::PunchSession::open(mizar_runtime::PunchOpen {
        role: mizar_runtime::PunchRole::Acceptor,
        connection_id: 7,
        local_endpoint_id: acceptor_id,
        remote_endpoint_id: &dialer_id,
        local_ephemeral_secret: &acceptor_secret,
        remote_ephemeral_public: &mizar_protocol::x25519_public(&dialer_secret),
        now_ms: 0,
        from_own_punch: false,
        chunk_bytes: 1024,
        keepalive_ms: 22_000,
    })
    .expect("acceptor");
    (dialer, acceptor)
}

#[test]
fn relay_url_and_headers() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let config = Configuration::new("mz_test")
        .base_url("https://relay.example.com/r/ROOM")
        .relay_header("x-mizar-client", "phone");
    let mut connection = connection(config, socket.clone());
    connect_ready(&mut connection);
    assert_eq!(
        socket.dialed(),
        vec!["wss://relay.example.com/r/ROOM/mizar/v1/ws".to_string()]
    );
    assert_eq!(
        socket.dialed_headers(),
        vec![vec![("x-mizar-client".to_string(), "phone".to_string())]]
    );
}

#[test]
fn retry_succeeds() {
    let socket = SharedSocket::flaky(1, welcome_on_hello);
    let mut connection = connection(direct(5_000), socket.clone());
    let mut backoff = Backoff::new(vec![0.01], 0.0);
    let mut now_ms = 0;
    // The Swift test slept `backoff.nextDelay()` (10ms). The clock moves that
    // delay instead of sleeping. The second dial is the one allowed to succeed.
    let welcome = connection
        .connect_with_retry(&mut backoff, &mut now_ms, false, || 0.0)
        .unwrap();
    assert_eq!(welcome.host_id, "host-1");
    assert!(connection.welcome().is_some());
    assert_eq!(socket.attempts(), 2);
    assert_eq!(now_ms, 10);
}

#[test]
fn handshake_deadline() {
    let socket = SharedSocket::new();
    let config = direct(5_000).handshake_timeout_ms(150);
    let mut connection = connection(config, socket.clone());
    let handshake = connection.connect(0).unwrap();
    assert!(matches!(handshake, Handshake::Pending));
    // The Swift test polled a real clock because `connect()` could hang.
    // Here the injected clock crosses the 150ms handshake timeout.
    let failure = connection.poll(150).unwrap_err();
    let error = mizar(&failure);
    assert_eq!(error.code, "REQUEST_TIMEOUT");
    assert!(error.retryable);
    assert!(
        socket.did_close(),
        "the socket was left open after the handshake gave up"
    );
}

#[test]
fn events_after_close_finish() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    connection.receive_close(None);
    assert!(connection.welcome().is_none());
    // The Swift test raced a 400ms sleep against the stream. Completion is
    // synchronous: a subscriber that arrives after the close is already finished.
    let stream = connection.events();
    assert_eq!(connection.poll_event(stream), StreamItem::Closed);
}

#[test]
fn state_channel() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket.clone());
    connect_ready(&mut connection);
    assert!(socket
        .sent()
        .iter()
        .any(|frame| frame == r#"{"method":"state.subscribe"}"#));

    connection.receive_binary(&envelope(
        &StateFrame::begin(SessionState::Thinking, 1, ""),
        "s-1",
    ));
    assert_eq!(
        connection.session_state("s-1"),
        Some(SessionState::Thinking)
    );
    // Thinking heartbeats. The frame landed at t=0. Stale is the injected clock,
    // strictly after STALE_AFTER_MS.
    assert!(!connection.is_state_stale("s-1", 12_000));
    assert!(connection.is_state_stale("s-1", 12_001));

    connection.receive_binary(&envelope(
        &StateFrame::begin(SessionState::StreamFinal, 2, "先说"),
        "s-1",
    ));
    assert_eq!(connection.streamed_text("s-1"), "先说");

    connection.receive_binary(&envelope(
        &StateFrame::append(SessionState::StreamFinal, 2, 6, "结论"),
        "s-1",
    ));
    assert_eq!(connection.streamed_text("s-1"), "先说结论");

    // The Swift test slept 80ms so the read loop could apply the gap. Apply is
    // synchronous. A skipped append still must not splice.
    connection.receive_binary(&envelope(
        &StateFrame::append(SessionState::StreamFinal, 2, 20, "跳"),
        "s-1",
    ));
    assert_eq!(connection.streamed_text("s-1"), "先说结论");

    connection.receive_binary(&envelope(
        &StateFrame::begin(SessionState::Completed, 3, ""),
        "s-1",
    ));
    assert_eq!(
        connection.session_state("s-1"),
        Some(SessionState::Completed)
    );

    let drained = connection.drain_state_frames("s-1");
    assert_eq!(drained.len(), 5);
    assert!(connection.drain_state_frames("s-1").is_empty());
}

#[test]
fn reconnect_resets_state_interval() {
    let first = SharedSocket::responding(welcome_on_hello);
    let second = SharedSocket::responding(welcome_on_hello);
    let queue = Rc::new(RefCell::new(vec![first.clone(), second.clone()]));
    let queued = queue.clone();
    let mut connection = Connection::new(direct(5_000), move || queued.borrow_mut().remove(0));
    connect_ready(&mut connection);

    connection.receive_binary(&envelope(
        &StateFrame::begin(SessionState::Tool, 9, ""),
        "s-1",
    ));
    assert_eq!(connection.session_state("s-1"), Some(SessionState::Tool));

    // A second connect while welcomed does not dial and does not reset the epoch.
    let _ = connect_ready(&mut connection);
    assert_eq!(queue.borrow().len(), 1);
    assert_eq!(connection.session_state("s-1"), Some(SessionState::Tool));

    connection.disconnect();
    assert!(connection.welcome().is_none());
    connect_ready(&mut connection);
    assert_eq!(second.dialed().len(), 1);
    // A rebuilt desktop can restart intervals at 1. The old 9 must not make
    // the fresh interval look stale.
    connection.receive_binary(&envelope(
        &StateFrame::begin(SessionState::Completed, 1, ""),
        "s-1",
    ));
    assert_eq!(
        connection.session_state("s-1"),
        Some(SessionState::Completed)
    );
}

#[test]
fn narrative_events_are_drained_by_session() {
    let socket = SharedSocket::responding(welcome_on_hello);
    let mut connection = connection(direct(5_000), socket);
    connect_ready(&mut connection);
    connection.receive_text(&event_frame(
        "narrative.update",
        obj(vec![
            ("sessionId", json_str("s-9")),
            ("revision", JsonValue::Integer(1)),
            (
                "segment",
                obj(vec![
                    ("segmentId", json_str("seg-1")),
                    ("phase", json_str("running")),
                    ("focus", json_str("reading")),
                ]),
            ),
        ]),
    ));
    connection.receive_text(&event_frame(
        "narrative.answer",
        obj(vec![
            ("sessionId", json_str("s-9")),
            ("segmentId", json_str("seg-1")),
            ("delta", json_str("hi")),
        ]),
    ));
    connection.receive_text(&event_frame(
        "approval.request",
        obj(vec![("requestId", json_str("ap-1"))]),
    ));
    connection.receive_text(&event_frame(
        "narrative.update",
        obj(vec![("revision", JsonValue::Integer(1))]),
    ));
    let drained = connection.drain_narrative_events("s-9");
    assert!(matches!(drained.first(), Some(NarrativeEvent::Update(_))));
    assert!(matches!(drained.get(1), Some(NarrativeEvent::Answer(_))));
    assert_eq!(drained.len(), 2);
    assert!(connection.drain_narrative_events("s-9").is_empty());
    assert!(connection.drain_narrative_events("").is_empty());
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HostDesktop {
    os: String,
    client: String,
}

impl HostDesktop {
    fn labels(&self) -> Vec<String> {
        [self.os.as_str(), self.client.as_str()]
            .into_iter()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_string)
            .collect()
    }
}

struct HostInfo {
    host_id: String,
    host_name: String,
    desktop: Option<HostDesktop>,
}

fn host_info(value: &JsonValue) -> HostInfo {
    let desktop = value.get("desktop").map(|desktop| HostDesktop {
        os: required_str(desktop, "os"),
        client: required_str(desktop, "client"),
    });
    HostInfo {
        host_id: required_str(value, "hostId"),
        host_name: required_str(value, "hostName"),
        desktop,
    }
}

fn required_str(value: &JsonValue, key: &str) -> String {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .unwrap_or_else(|| panic!("missing {key}"))
        .to_string()
}
