//! Constants the phone advertises. They match iOS `Frames.swift` at 1.0.4.

/// Protocol version this build speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// Capabilities advertised in `hello` beyond the version-1 baseline.
pub const CLIENT_CAPABILITIES: &[&str] = &["stash.v1", "narrative.v1", "delegation.portal.v1"];

/// Authenticated WebSocket path.
pub const WEB_SOCKET_PATH: &str = "/mizar/v1/ws";

/// Plain-HTTP prefix.
pub const HTTP_PREFIX: &str = "/mizar/v1";

/// Signaling path relative to a relay room.
pub const NET_SIGNAL_PATH: &str = "/mizar-net/signal";

/// Failure codes the phone branches on. Unknown codes are still preserved by the envelope.
pub const KNOWN_ERROR_CODES: &[&str] = &[
    "PROTOCOL_VERSION_MISMATCH",
    "MALFORMED_FRAME",
    "UNAUTHENTICATED",
    "PAIRING_REQUIRED",
    "PAIRING_CODE_INVALID",
    "PAIRING_CODE_EXPIRED",
    "PAIRING_CODE_UNKNOWN",
    "RATE_LIMITED",
    "DEVICE_REVOKED",
    "WRITER_HELD",
    "MODEL_UNAVAILABLE",
    "REMOTE_ERROR",
    "NOT_IMPLEMENTED",
    "INTERNAL",
    "RESPONSE_TOO_LARGE",
];
