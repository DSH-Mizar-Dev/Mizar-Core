//! Phone-side wire contract for DSH Mizar.
//!
//! This crate performs no I/O. It is the codec and the state-channel rules the
//! desktop host and the 1.0.4 phone already agree on. Business orchestration
//! lives in `mizar-runtime`.

mod aead;
mod curve;
mod dial;
mod envelope;
mod error;
mod hash;
mod identity;
mod json;
mod port_map;
mod punch;
mod signal;
mod stash;
mod state;
mod state_frame;
mod stun;
mod ticket;
mod wire;

pub use curve::{x25519, x25519_public};
pub use dial::{
    http_url, is_usable_base_url, relay_http_url, relay_signal_web_socket_url,
    relay_web_socket_url, web_socket_url,
};
pub use envelope::{
    ClientFrame, EnvelopeError, ErrorCode, Hello, HelloResponse, MizarError, PairRequest,
    PairResponse, ServerFrame, WelcomeFrame,
};
pub use error::{FrameError, JsonError};
pub use hash::sha256;
pub use identity::{
    open_data, seal_data, session_keys, session_salt, Identity, Purpose, SessionKeys,
};
pub use json::{parse_json, JsonValue};
pub use port_map::{
    add_port_mapping_body, decode_natpmp_response, encode_natpmp_request, escape_xml,
    parse_description, renew_interval_ms, resolve_control_url, soap_envelope, ssdp_location,
    ssdp_search, upnp_error_code, NatpmpError, PortMapping, UpnpDevice, NATPMP_ATTEMPTS,
    NATPMP_PORT, NATPMP_RETRY_MS, SSDP_WINDOW_MS, UPNP_SERVICE_TYPES,
};
pub use punch::{
    ack_packet, close_packet, data_packet, handshake_message, header, hello, keepalive, parse_acks,
    parse_close, parse_data, parse_header, parse_hello, DataPacket, Handshake, PacketHeader,
    PacketType, HEADER_LEN as PUNCH_HEADER_LEN, MAGIC as PUNCH_MAGIC, MAX_ACKS, MAX_DATAGRAM_BYTES,
};
pub use signal::{
    decode_signal, encode_signal, sort_by_priority, Candidate, CandidateKind, Signal, SignalError,
    SignalHello,
};
pub use stash::{
    ack_body_json, envelope_aad, open_envelope, parse_pull_response, room_from_relay_base_url,
    seal_envelope, sha256_hex, PulledEnvelope, StashCredentials, StashError, STASH_CRED_PREFIX,
    STASH_ENVELOPE_VERSION, STASH_HEADER_BYTES, STASH_KEY_INFO, STASH_NONCE_BYTES, STASH_TAG_BYTES,
};
pub use state::{SessionState, StateKind, Tone};
pub use state_frame::{
    Applied, Flags, StateChannel, StateFrame, HEADER_LEN, HEARTBEAT_MS, MAGIC, STALE_AFTER_MS,
};
pub use stun::{
    binding_request, looks_like_stun, parse_binding_response, transaction_id, MappedAddress,
    HEADER_LEN as STUN_HEADER_LEN, MAGIC_COOKIE,
};
pub use ticket::{dial_url_ticket, Ticket, TicketError};
pub use wire::{
    CLIENT_CAPABILITIES, HTTP_PREFIX, KNOWN_ERROR_CODES, NET_SIGNAL_PATH, PROTOCOL_VERSION,
    WEB_SOCKET_PATH,
};
