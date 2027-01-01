//! Phone-side wire contract for DSH Mizar.
//!
//! This crate performs no I/O. It is the codec and the state-channel rules the
//! desktop host and the 1.0.4 phone already agree on. Business orchestration
//! lives in `mizar-runtime`.

mod aead;
mod client_rules;
mod curve;
mod dial;
mod envelope;
mod error;
mod hash;
mod identity;
mod json;
mod port_map;
mod punch;
mod secret;
mod signal;
mod stash;
mod state;
mod state_frame;
mod stun;
mod ticket;
mod wire;

pub use client_rules::{
    account_app_store_sync_body, account_app_store_sync_validation,
    account_app_store_transaction_body, account_apple_body, account_avatar_kind_wire,
    account_bootstrap_read_body, account_bootstrap_read_validation,
    account_cancelled_transport_error, account_connect_body, account_delete_body,
    account_desktop_directory_validation, account_desktop_is_member, account_desktop_is_mobile,
    account_device_is_mobile, account_device_removal_validation, account_display_initials,
    account_email_body, account_error_info, account_is_host, account_local_error,
    account_login_body, account_malformed_response_error, account_notice_is_device_limit,
    account_paid_via_app_store, account_paid_via_invite, account_plan_wire, account_redeem_body,
    account_register_body, account_request_base_url, account_request_url,
    account_requires_reauthentication, account_reset_complete_body, account_status_is_success,
    account_survey_submit_body, account_transport_error, account_unreadable_response_error,
    account_uuid_valid, append_path_component, base64_encode,
    canonical_origin as account_canonical_origin, developer_relay_normalized,
    pairing_describe_status, pairing_failure, pairing_hello_failure, pairing_plan_empty_error,
    pairing_routes_plan, pairing_should_fall_through, pairing_single_route,
    pairing_single_route_error, pairing_unreachable_error, AccountDevicePayload, AccountErrorInfo,
    AttachmentKind, AttachmentRef, PairingRoute, UploadCall, UploadSequencer, UploadStep,
    ACCOUNT_HOST, ACCOUNT_LIVE_DESKTOP_PATHS, ACCOUNT_PRODUCTION_BASE_URL,
    DEVELOPER_RELAY_DEFAULT_BASE_URL, UPLOAD_CHUNK_BYTES,
};
pub use curve::{x25519, x25519_public, x25519_shared};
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
