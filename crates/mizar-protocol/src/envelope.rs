//! Version-1 phone frames.
//!
//! An unknown frame type or an unknown error code is preserved. A host newer
//! than this build must not make the socket fail to parse. Key order on the
//! wire does not matter; integers above `2^53` stay `i64`.

use std::collections::BTreeMap;
use std::fmt;

use crate::json::{parse_json, JsonValue};
use crate::wire::PROTOCOL_VERSION;
use crate::JsonError;

/// Failure codes this build branches on. Any other string is still a real code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    ProtocolVersionMismatch,
    MalformedFrame,
    Unauthenticated,
    PairingRequired,
    PairingCodeInvalid,
    PairingCodeExpired,
    PairingCodeUnknown,
    RateLimited,
    DeviceRevoked,
    WriterHeld,
    ModelUnavailable,
    RemoteError,
    NotImplemented,
    Internal,
    ResponseTooLarge,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProtocolVersionMismatch => "PROTOCOL_VERSION_MISMATCH",
            Self::MalformedFrame => "MALFORMED_FRAME",
            Self::Unauthenticated => "UNAUTHENTICATED",
            Self::PairingRequired => "PAIRING_REQUIRED",
            Self::PairingCodeInvalid => "PAIRING_CODE_INVALID",
            Self::PairingCodeExpired => "PAIRING_CODE_EXPIRED",
            Self::PairingCodeUnknown => "PAIRING_CODE_UNKNOWN",
            Self::RateLimited => "RATE_LIMITED",
            Self::DeviceRevoked => "DEVICE_REVOKED",
            Self::WriterHeld => "WRITER_HELD",
            Self::ModelUnavailable => "MODEL_UNAVAILABLE",
            Self::RemoteError => "REMOTE_ERROR",
            Self::NotImplemented => "NOT_IMPLEMENTED",
            Self::Internal => "INTERNAL",
            Self::ResponseTooLarge => "RESPONSE_TOO_LARGE",
        }
    }

    pub fn parse(code: &str) -> Option<Self> {
        Some(match code {
            "PROTOCOL_VERSION_MISMATCH" => Self::ProtocolVersionMismatch,
            "MALFORMED_FRAME" => Self::MalformedFrame,
            "UNAUTHENTICATED" => Self::Unauthenticated,
            "PAIRING_REQUIRED" => Self::PairingRequired,
            "PAIRING_CODE_INVALID" => Self::PairingCodeInvalid,
            "PAIRING_CODE_EXPIRED" => Self::PairingCodeExpired,
            "PAIRING_CODE_UNKNOWN" => Self::PairingCodeUnknown,
            "RATE_LIMITED" => Self::RateLimited,
            "DEVICE_REVOKED" => Self::DeviceRevoked,
            "WRITER_HELD" => Self::WriterHeld,
            "MODEL_UNAVAILABLE" => Self::ModelUnavailable,
            "REMOTE_ERROR" => Self::RemoteError,
            "NOT_IMPLEMENTED" => Self::NotImplemented,
            "INTERNAL" => Self::Internal,
            "RESPONSE_TOO_LARGE" => Self::ResponseTooLarge,
            _ => return None,
        })
    }
}

/// A failure reported by the host. `code` is the raw string, even when unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MizarError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl MizarError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable,
        }
    }

    pub fn known(&self) -> Option<ErrorCode> {
        ErrorCode::parse(&self.code)
    }

    /// Reconnecting with a fresh pairing is the only way forward.
    pub fn requires_repairing(&self) -> bool {
        matches!(
            self.known(),
            Some(ErrorCode::Unauthenticated | ErrorCode::DeviceRevoked)
        )
    }

    pub fn is_response_too_large(&self) -> bool {
        self.known() == Some(ErrorCode::ResponseTooLarge)
    }

    /// A quarter of the failed page, never below `floor`.
    ///
    /// `None` when this is not `RESPONSE_TOO_LARGE`, or when the smaller page
    /// would not be smaller than `requested`. That stops a refused caller from
    /// looping.
    pub fn smaller_page(&self, requested: i64, floor: i64) -> Option<i64> {
        if !self.is_response_too_large() {
            return None;
        }
        let next = floor.max(requested / 4);
        (next < requested).then_some(next)
    }
}

/// Why a frame was rejected. Unknown types are not an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvelopeError {
    NotJson(JsonError),
    NotAnObject,
    ProtocolVersion { found: i64 },
    Missing(&'static str),
    WrongType(&'static str),
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson(error) => write!(formatter, "{error}"),
            Self::NotAnObject => write!(formatter, "frame is not a JSON object"),
            Self::ProtocolVersion { found } => {
                write!(
                    formatter,
                    "host speaks protocol version {found}, this build speaks {PROTOCOL_VERSION}"
                )
            }
            Self::Missing(field) => write!(formatter, "frame is missing {field}"),
            Self::WrongType(field) => write!(formatter, "frame field {field} has the wrong type"),
        }
    }
}

impl std::error::Error for EnvelopeError {}

/// The host's answer to an accepted `hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WelcomeFrame {
    pub host_id: String,
    pub host_name: String,
    pub protocol_version: i64,
    pub home: String,
    pub device_id: String,
}

/// A frame sent by the host.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerFrame {
    Welcome(WelcomeFrame),
    Ok {
        id: String,
        result: Option<JsonValue>,
    },
    Failure {
        error: MizarError,
        id: Option<String>,
    },
    Event {
        name: String,
        data: JsonValue,
    },
    /// A frame type this build does not know. The payload is the whole object.
    Unknown {
        kind: String,
        payload: JsonValue,
    },
}

impl ServerFrame {
    pub fn decode(text: &str) -> Result<Self, EnvelopeError> {
        let value = parse_json(text).map_err(EnvelopeError::NotJson)?;
        Self::from_value(value)
    }

    pub fn from_value(value: JsonValue) -> Result<Self, EnvelopeError> {
        let map = expect_object(&value)?;
        expect_version(map)?;
        let kind = expect_string(map, "type")?;
        match kind.as_str() {
            "welcome" => Ok(Self::Welcome(WelcomeFrame {
                host_id: expect_string(map, "hostId")?,
                host_name: expect_string(map, "hostName")?,
                protocol_version: expect_i64(map, "protocolVersion")?,
                home: expect_string(map, "home")?,
                device_id: expect_string(map, "deviceId")?,
            })),
            "ok" => Ok(Self::Ok {
                id: expect_string(map, "id")?,
                result: optional_present(map, "result"),
            }),
            "error" => Ok(Self::Failure {
                error: MizarError {
                    code: expect_string(map, "code")?,
                    message: expect_string(map, "message")?,
                    retryable: optional_bool(map, "retryable")?.unwrap_or(false),
                },
                id: optional_string(map, "id")?,
            }),
            "event" => Ok(Self::Event {
                name: expect_string(map, "event")?,
                data: map
                    .get("data")
                    .cloned()
                    .ok_or(EnvelopeError::Missing("data"))?,
            }),
            other => Ok(Self::Unknown {
                kind: other.to_string(),
                payload: value,
            }),
        }
    }

    pub fn correlation_id(&self) -> Option<&str> {
        match self {
            Self::Ok { id, .. } => Some(id),
            Self::Failure { id, .. } => id.as_deref(),
            Self::Welcome(_) | Self::Event { .. } | Self::Unknown { .. } => None,
        }
    }
}

/// What this phone sends in `hello`. Empty capabilities are omitted, not `[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub id: Option<String>,
    pub token: String,
    pub app_version: Option<String>,
    pub device_model: Option<String>,
    pub engine: Option<String>,
    pub account_id: Option<String>,
    pub capabilities: Vec<String>,
    pub locale: Option<String>,
}

impl Hello {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            id: None,
            token: token.into(),
            app_version: None,
            device_model: None,
            engine: None,
            account_id: None,
            capabilities: Vec::new(),
            locale: None,
        }
    }
}

/// A frame sent by the phone.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientFrame {
    Hello(Hello),
    Request {
        id: String,
        name: String,
        payload: Option<JsonValue>,
    },
}

impl ClientFrame {
    pub fn to_value(&self) -> JsonValue {
        match self {
            Self::Hello(hello) => {
                let mut object = Object::new()
                    .field("v", JsonValue::Integer(i64::from(PROTOCOL_VERSION)))
                    .field("type", json_string("hello"))
                    .optional("id", hello.id.as_deref().map(json_string))
                    .field("token", json_string(&hello.token))
                    .optional("appVersion", hello.app_version.as_deref().map(json_string))
                    .optional(
                        "deviceModel",
                        hello.device_model.as_deref().map(json_string),
                    )
                    .field(
                        "protocolVersion",
                        JsonValue::Integer(i64::from(PROTOCOL_VERSION)),
                    )
                    .optional("engine", hello.engine.as_deref().map(json_string))
                    .optional("accountId", hello.account_id.as_deref().map(json_string));
                if !hello.capabilities.is_empty() {
                    object = object.field(
                        "capabilities",
                        JsonValue::Array(hello.capabilities.iter().map(json_string).collect()),
                    );
                }
                object
                    .optional("locale", hello.locale.as_deref().map(json_string))
                    .finish()
            }
            Self::Request { id, name, payload } => Object::new()
                .field("v", JsonValue::Integer(i64::from(PROTOCOL_VERSION)))
                .field("type", json_string(name))
                .field("id", json_string(id))
                .optional("payload", payload.clone())
                .finish(),
        }
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// Unauthenticated identity probe body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloResponse {
    pub host_id: String,
    pub host_name: String,
    pub protocol_version: i64,
    pub pairing_open: bool,
    pub paired: bool,
}

impl HelloResponse {
    pub fn decode(text: &str) -> Result<Self, EnvelopeError> {
        let value = parse_json(text).map_err(EnvelopeError::NotJson)?;
        let map = expect_object(&value)?;
        Ok(Self {
            host_id: expect_string(map, "hostId")?,
            host_name: expect_string(map, "hostName")?,
            protocol_version: expect_i64(map, "protocolVersion")?,
            pairing_open: expect_bool(map, "pairingOpen")?,
            paired: expect_bool(map, "paired")?,
        })
    }
}

/// Pairing request body. Nil metadata is omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairRequest {
    pub code: String,
    pub device_name: Option<String>,
    pub device_model: Option<String>,
    pub app_version: Option<String>,
}

impl PairRequest {
    pub fn to_value(&self) -> JsonValue {
        Object::new()
            .field("code", json_string(&self.code))
            .optional("deviceName", self.device_name.as_deref().map(json_string))
            .optional("deviceModel", self.device_model.as_deref().map(json_string))
            .optional("appVersion", self.app_version.as_deref().map(json_string))
            .field(
                "protocolVersion",
                JsonValue::Integer(i64::from(PROTOCOL_VERSION)),
            )
            .finish()
    }
}

/// Successful pairing response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairResponse {
    pub device_token: String,
    pub device_id: String,
    pub host_id: String,
    pub host_name: String,
    pub protocol_version: i64,
}

impl PairResponse {
    pub fn decode(text: &str) -> Result<Self, EnvelopeError> {
        let value = parse_json(text).map_err(EnvelopeError::NotJson)?;
        let map = expect_object(&value)?;
        Ok(Self {
            device_token: expect_string(map, "deviceToken")?,
            device_id: expect_string(map, "deviceId")?,
            host_id: expect_string(map, "hostId")?,
            host_name: expect_string(map, "hostName")?,
            protocol_version: expect_i64(map, "protocolVersion")?,
        })
    }
}

struct Object {
    fields: BTreeMap<String, JsonValue>,
}

impl Object {
    fn new() -> Self {
        Self {
            fields: BTreeMap::new(),
        }
    }

    fn field(mut self, key: &str, value: JsonValue) -> Self {
        self.fields.insert(key.to_string(), value);
        self
    }

    fn optional(self, key: &str, value: Option<JsonValue>) -> Self {
        match value {
            Some(value) => self.field(key, value),
            None => self,
        }
    }

    fn finish(self) -> JsonValue {
        JsonValue::Object(self.fields)
    }
}

fn json_string(value: impl AsRef<str>) -> JsonValue {
    JsonValue::String(value.as_ref().to_string())
}

fn expect_object(value: &JsonValue) -> Result<&BTreeMap<String, JsonValue>, EnvelopeError> {
    match value {
        JsonValue::Object(fields) => Ok(fields),
        _ => Err(EnvelopeError::NotAnObject),
    }
}

fn expect_version(map: &BTreeMap<String, JsonValue>) -> Result<(), EnvelopeError> {
    match map.get("v") {
        Some(JsonValue::Integer(found)) if *found == i64::from(PROTOCOL_VERSION) => Ok(()),
        Some(JsonValue::Integer(found)) => Err(EnvelopeError::ProtocolVersion { found: *found }),
        Some(_) => Err(EnvelopeError::WrongType("v")),
        None => Err(EnvelopeError::Missing("v")),
    }
}

fn expect_string(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<String, EnvelopeError> {
    match map.get(key) {
        Some(JsonValue::String(value)) => Ok(value.clone()),
        Some(_) => Err(EnvelopeError::WrongType(key)),
        None => Err(EnvelopeError::Missing(key)),
    }
}

fn expect_i64(map: &BTreeMap<String, JsonValue>, key: &'static str) -> Result<i64, EnvelopeError> {
    match map.get(key) {
        Some(JsonValue::Integer(value)) => Ok(*value),
        Some(_) => Err(EnvelopeError::WrongType(key)),
        None => Err(EnvelopeError::Missing(key)),
    }
}

fn expect_bool(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<bool, EnvelopeError> {
    match map.get(key) {
        Some(JsonValue::Bool(value)) => Ok(*value),
        Some(_) => Err(EnvelopeError::WrongType(key)),
        None => Err(EnvelopeError::Missing(key)),
    }
}

fn optional_string(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<String>, EnvelopeError> {
    match map.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(EnvelopeError::WrongType(key)),
    }
}

fn optional_bool(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<bool>, EnvelopeError> {
    match map.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(EnvelopeError::WrongType(key)),
    }
}

/// `decodeIfPresent`: a missing key and JSON null are both absent.
fn optional_present(map: &BTreeMap<String, JsonValue>, key: &str) -> Option<JsonValue> {
    match map.get(key) {
        None | Some(JsonValue::Null) => None,
        Some(value) => Some(value.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn welcome() -> &'static str {
        r#"{"deviceId":"device-1","home":"/home/dsh","hostId":"h1","hostName":"studio","protocolVersion":1,"type":"welcome","v":1}"#
    }

    #[test]
    fn decodes_a_welcome() {
        let ServerFrame::Welcome(frame) = ServerFrame::decode(welcome()).unwrap() else {
            panic!("expected a welcome");
        };
        assert_eq!(frame.host_id, "h1");
        assert_eq!(frame.host_name, "studio");
        assert_eq!(frame.protocol_version, i64::from(PROTOCOL_VERSION));
        assert_eq!(frame.device_id, "device-1");
        assert_eq!(frame.home, "/home/dsh");
    }

    #[test]
    fn decodes_ok_with_and_without_a_result() {
        let text = r#"{"id":"r1","result":{"a":1},"type":"ok","v":1}"#;
        let ServerFrame::Ok { id, result } = ServerFrame::decode(text).unwrap() else {
            panic!("expected ok");
        };
        assert_eq!(id, "r1");
        assert_eq!(
            result.unwrap().get("a").and_then(JsonValue::as_i64),
            Some(1)
        );

        let bare = r#"{"id":"r2","type":"ok","v":1}"#;
        let ServerFrame::Ok { id, result } = ServerFrame::decode(bare).unwrap() else {
            panic!("expected ok");
        };
        assert_eq!(id, "r2");
        assert!(result.is_none());
    }

    #[test]
    fn ok_keeps_an_opencode_seq() {
        let text = r#"{"id":"r","result":{"seq":1798025100803000001},"type":"ok","v":1}"#;
        let ServerFrame::Ok { result, .. } = ServerFrame::decode(text).unwrap() else {
            panic!("expected ok");
        };
        assert_eq!(
            result.unwrap().get("seq").and_then(JsonValue::as_i64),
            Some(1_798_025_100_803_000_001)
        );
    }

    #[test]
    fn decodes_errors_with_and_without_an_id() {
        let text = r#"{"code":"WRITER_HELD","id":"r1","message":"nope","retryable":false,"type":"error","v":1}"#;
        let ServerFrame::Failure { error, id } = ServerFrame::decode(text).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(error.code, "WRITER_HELD");
        assert_eq!(error.known(), Some(ErrorCode::WriterHeld));
        assert_eq!(id.as_deref(), Some("r1"));

        let unsolicited = r#"{"code":"INTERNAL","message":"nope","type":"error","v":1}"#;
        let ServerFrame::Failure { id, error } = ServerFrame::decode(unsolicited).unwrap() else {
            panic!("expected failure");
        };
        assert!(id.is_none());
        assert!(!error.retryable);
    }

    #[test]
    fn response_too_large_is_a_known_code() {
        let text = r#"{"code":"RESPONSE_TOO_LARGE","id":"r9","message":"the answer to r9 is 1400KB, too large to deliver","type":"error","v":1}"#;
        let ServerFrame::Failure { error, id } = ServerFrame::decode(text).unwrap() else {
            panic!("expected failure");
        };
        assert_eq!(error.known(), Some(ErrorCode::ResponseTooLarge));
        assert_eq!(id.as_deref(), Some("r9"));
        assert!(!error.requires_repairing());
    }

    #[test]
    fn decodes_an_event() {
        let text =
            r#"{"data":{"requestId":"ap-1"},"event":"approval.request","type":"event","v":1}"#;
        let ServerFrame::Event { name, data } = ServerFrame::decode(text).unwrap() else {
            panic!("expected event");
        };
        assert_eq!(name, "approval.request");
        assert_eq!(
            data.get("requestId").and_then(JsonValue::as_str),
            Some("ap-1")
        );
    }

    #[test]
    fn preserves_an_unknown_frame_type() {
        let text = r#"{"payload":"kept","type":"something.new","v":1}"#;
        let ServerFrame::Unknown { kind, payload } = ServerFrame::decode(text).unwrap() else {
            panic!("expected unknown");
        };
        assert_eq!(kind, "something.new");
        assert_eq!(
            payload.get("payload").and_then(JsonValue::as_str),
            Some("kept")
        );
    }

    #[test]
    fn rejects_an_incompatible_protocol_version() {
        let text = r#"{"id":"r1","type":"ok","v":2}"#;
        assert_eq!(
            ServerFrame::decode(text),
            Err(EnvelopeError::ProtocolVersion { found: 2 })
        );
    }

    #[test]
    fn correlation_id_only_where_one_exists() {
        assert_eq!(
            ServerFrame::decode(r#"{"id":"r1","type":"ok","v":1}"#)
                .unwrap()
                .correlation_id(),
            Some("r1")
        );
        assert_eq!(
            ServerFrame::decode(
                r#"{"code":"INTERNAL","id":"r2","message":"nope","type":"error","v":1}"#
            )
            .unwrap()
            .correlation_id(),
            Some("r2")
        );
        assert_eq!(
            ServerFrame::decode(welcome()).unwrap().correlation_id(),
            None
        );
        assert_eq!(
            ServerFrame::decode(r#"{"data":null,"event":"x","type":"event","v":1}"#)
                .unwrap()
                .correlation_id(),
            None
        );
    }

    #[test]
    fn hello_encodes_optional_metadata_and_omits_nulls() {
        let mut hello = Hello::new("mz_x");
        hello.app_version = Some("0.1.0".to_string());
        hello.device_model = Some("iPhone 18 Pro".to_string());
        let value = ClientFrame::Hello(hello).to_value();
        assert_eq!(value.get("v").and_then(JsonValue::as_i64), Some(1));
        assert_eq!(value.get("type").and_then(JsonValue::as_str), Some("hello"));
        assert_eq!(value.get("token").and_then(JsonValue::as_str), Some("mz_x"));
        assert_eq!(
            value.get("appVersion").and_then(JsonValue::as_str),
            Some("0.1.0")
        );
        assert_eq!(
            value.get("deviceModel").and_then(JsonValue::as_str),
            Some("iPhone 18 Pro")
        );
        assert_eq!(
            value.get("protocolVersion").and_then(JsonValue::as_i64),
            Some(1)
        );

        let bare = ClientFrame::Hello(Hello::new("mz_x")).to_value();
        assert!(bare.get("appVersion").is_none());
        assert!(bare.get("deviceModel").is_none());
        assert!(bare.get("id").is_none());
        assert!(bare.get("capabilities").is_none());
        assert!(bare.get("locale").is_none());
        assert!(bare.get("engine").is_none());
    }

    #[test]
    fn hello_advertises_capabilities_only_when_present() {
        let mut hello = Hello::new("mz_x");
        hello.capabilities = vec!["stash.v1".to_string()];
        hello.locale = Some("zh".to_string());
        hello.engine = Some("codex".to_string());
        let value = ClientFrame::Hello(hello).to_value();
        assert_eq!(
            value
                .get("capabilities")
                .and_then(|item| item.get_index(0))
                .and_then(JsonValue::as_str),
            Some("stash.v1")
        );
        assert_eq!(value.get("locale").and_then(JsonValue::as_str), Some("zh"));
        assert_eq!(
            value.get("engine").and_then(JsonValue::as_str),
            Some("codex")
        );
    }

    #[test]
    fn request_encodes_with_and_without_a_payload() {
        let with_payload = ClientFrame::Request {
            id: "r1".to_string(),
            name: "session.stats".to_string(),
            payload: Some(JsonValue::Object(BTreeMap::from([(
                "sessionId".to_string(),
                json_string("s1"),
            )]))),
        }
        .to_value();
        assert_eq!(
            with_payload.get("id").and_then(JsonValue::as_str),
            Some("r1")
        );
        assert_eq!(
            with_payload.get("type").and_then(JsonValue::as_str),
            Some("session.stats")
        );
        assert_eq!(
            with_payload
                .get("payload")
                .and_then(|payload| payload.get("sessionId"))
                .and_then(JsonValue::as_str),
            Some("s1")
        );

        let bare = ClientFrame::Request {
            id: "r2".to_string(),
            name: "ping".to_string(),
            payload: None,
        }
        .to_value();
        assert_eq!(bare.get("id").and_then(JsonValue::as_str), Some("r2"));
        assert!(bare.get("payload").is_none());
    }

    #[test]
    fn known_and_unknown_error_codes() {
        assert_eq!(
            MizarError::new("WRITER_HELD", "", false).known(),
            Some(ErrorCode::WriterHeld)
        );
        assert_eq!(
            MizarError::new("MODEL_UNAVAILABLE", "", false).known(),
            Some(ErrorCode::ModelUnavailable)
        );
        assert_eq!(
            MizarError::new("INTERNAL", "", false).known(),
            Some(ErrorCode::Internal)
        );
        let future = MizarError::new("SOMETHING_NEW", "from the future", false);
        assert!(future.known().is_none());
        assert_eq!(future.code, "SOMETHING_NEW");
        assert_eq!(future.message, "from the future");
    }

    #[test]
    fn smaller_page_after_too_large() {
        let too_large = MizarError::new(ErrorCode::ResponseTooLarge.as_str(), "1400KB", false);
        assert_eq!(too_large.smaller_page(200, 25), Some(50));
        assert_eq!(too_large.smaller_page(60, 25), Some(25));
        assert_eq!(too_large.smaller_page(25, 25), None);
        assert_eq!(too_large.smaller_page(10, 25), None);
        assert_eq!(
            MizarError::new("INTERNAL", "", false).smaller_page(200, 25),
            None
        );
        assert_eq!(
            MizarError::new("REQUEST_TIMEOUT", "", false).smaller_page(200, 25),
            None
        );
    }

    #[test]
    fn repairing_is_required_only_for_auth_failures() {
        assert!(MizarError::new("UNAUTHENTICATED", "", false).requires_repairing());
        assert!(MizarError::new("DEVICE_REVOKED", "", false).requires_repairing());
        assert!(!MizarError::new("WRITER_HELD", "", false).requires_repairing());
        assert!(!MizarError::new("REQUEST_TIMEOUT", "", false).requires_repairing());
    }

    #[test]
    fn http_identity_and_pairing_bodies() {
        let hello = HelloResponse::decode(
            r#"{"hostId":"h1","hostName":"studio","pairingOpen":true,"paired":false,"protocolVersion":1}"#,
        )
        .unwrap();
        assert!(hello.pairing_open);
        assert!(!hello.paired);
        let pair = PairRequest {
            code: "123456".to_string(),
            device_name: Some("Phone".to_string()),
            device_model: None,
            app_version: None,
        }
        .to_value();
        assert_eq!(pair.get("code").and_then(JsonValue::as_str), Some("123456"));
        assert!(pair.get("deviceModel").is_none());
        assert_eq!(
            pair.get("protocolVersion").and_then(JsonValue::as_i64),
            Some(1)
        );
        let response = PairResponse::decode(
            r#"{"deviceId":"d1","deviceToken":"mz_x","hostId":"h1","hostName":"studio","protocolVersion":1}"#,
        )
        .unwrap();
        assert_eq!(response.device_token, "mz_x");
    }
}
