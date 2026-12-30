//! Phone-side wire contract for DSH Mizar.
//!
//! This crate performs no I/O. It is the codec and the state-channel rules the
//! desktop host and the 1.0.4 phone already agree on. Business orchestration
//! lives in `mizar-runtime`.

mod dial;
mod envelope;
mod error;
mod json;
mod state;
mod state_frame;
mod wire;

pub use dial::{
    http_url, is_usable_base_url, relay_http_url, relay_signal_web_socket_url,
    relay_web_socket_url, web_socket_url,
};
pub use envelope::{
    ClientFrame, EnvelopeError, ErrorCode, Hello, HelloResponse, MizarError, PairRequest,
    PairResponse, ServerFrame, WelcomeFrame,
};
pub use error::{FrameError, JsonError};
pub use json::{parse_json, JsonValue};
pub use state::{SessionState, StateKind, Tone};
pub use state_frame::{
    Applied, Flags, StateChannel, StateFrame, HEADER_LEN, HEARTBEAT_MS, MAGIC, STALE_AFTER_MS,
};
pub use wire::{
    CLIENT_CAPABILITIES, HTTP_PREFIX, KNOWN_ERROR_CODES, NET_SIGNAL_PATH, PROTOCOL_VERSION,
    WEB_SOCKET_PATH,
};
