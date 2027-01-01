//! STUN and dial-ticket codecs for the phone shells.

use mizar_protocol::{
    ack_packet, add_port_mapping_body, binding_request, close_packet, data_packet,
    decode_natpmp_response, decode_signal, encode_natpmp_request, encode_signal, escape_xml,
    handshake_message, header, hello, keepalive, looks_like_stun, open_data, parse_acks,
    parse_binding_response, parse_close, parse_data, parse_description, parse_header, parse_hello,
    renew_interval_ms, seal_data, session_keys, session_salt, soap_envelope, sort_by_priority,
    ssdp_location, ssdp_search, transaction_id, upnp_error_code, x25519_public, x25519_shared,
    Identity, MappedAddress, NatpmpError, PacketType, Purpose, Signal, SignalError, SignalHello,
    Ticket, UPNP_SERVICE_TYPES,
};

use crate::mizar_net_core::{CandidateInfo, PunchEngineCore, PunchPolicyInfo};
use crate::FfiError;

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct StunMappedAddress {
    pub ip: String,
    pub port: u16,
}

#[derive(uniffi::Record, Clone, Eq, PartialEq)]
pub struct SessionKeysInfo {
    pub seal: Vec<u8>,
    pub open: Vec<u8>,
}

impl std::fmt::Debug for SessionKeysInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionKeysInfo")
            .field("seal", &"<redacted>")
            .field("open", &"<redacted>")
            .finish()
    }
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct MizarNetTicketInfo {
    pub v: i64,
    pub endpoint_id: String,
    pub relays: Vec<String>,
    pub direct: Vec<String>,
}

pub(crate) fn looks_like(data: &[u8]) -> bool {
    looks_like_stun(data)
}

pub(crate) fn transaction(data: &[u8]) -> Option<Vec<u8>> {
    transaction_id(data).map(|id| id.to_vec())
}

pub(crate) fn request(transaction_id: &[u8]) -> Vec<u8> {
    binding_request(transaction_id)
}

pub(crate) fn parse_response(data: &[u8], expected: &[u8]) -> Option<StunMappedAddress> {
    parse_binding_response(data, expected)
        .map(|MappedAddress { ip, port }| StunMappedAddress { ip, port })
}

pub(crate) fn ticket_encode(
    v: i64,
    endpoint_id: &str,
    relays: &[String],
    direct: &[String],
) -> String {
    Ticket {
        v,
        endpoint_id: endpoint_id.to_string(),
        relays: relays.to_vec(),
        direct: direct.to_vec(),
    }
    .encode()
}

pub(crate) fn ticket_decode(encoded: &str) -> Result<MizarNetTicketInfo, ()> {
    let ticket = Ticket::decode(encoded).map_err(|_| ())?;
    Ok(MizarNetTicketInfo {
        v: ticket.v,
        endpoint_id: ticket.endpoint_id,
        relays: ticket.relays,
        direct: ticket.direct,
    })
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct IdentityInfo {
    pub endpoint_id: String,
    pub short_id: String,
    pub public_key: Vec<u8>,
}

fn identity_info(identity: &Identity) -> IdentityInfo {
    IdentityInfo {
        endpoint_id: identity.endpoint_id.clone(),
        short_id: identity.short_id.clone(),
        public_key: identity.public_key().to_vec(),
    }
}

pub(crate) fn identity_from_seed(seed: &[u8]) -> Result<IdentityInfo, ()> {
    let seed: [u8; 32] = seed.try_into().map_err(|_| ())?;
    Ok(identity_info(&Identity::from_seed(seed)))
}

pub(crate) fn identity_derived(secret: &[u8], purpose: &str) -> Result<IdentityInfo, ()> {
    let purpose = match purpose {
        "host" => Purpose::Host,
        "device" => Purpose::Device,
        _ => return Err(()),
    };
    Ok(identity_info(&Identity::derived(secret, purpose)))
}

pub(crate) fn identity_device(token: &str) -> IdentityInfo {
    identity_info(&Identity::device(token))
}

pub(crate) fn identity_sign(seed: &[u8], message: &[u8]) -> Result<Vec<u8>, ()> {
    let seed: [u8; 32] = seed.try_into().map_err(|_| ())?;
    Ok(Identity::from_seed(seed).sign(message).to_vec())
}

pub(crate) fn identity_verify(signature: &[u8], message: &[u8], endpoint_id: &str) -> bool {
    Identity::verify(endpoint_id, message, signature)
}

pub(crate) fn crypto_session_salt(local_endpoint_id: &str, remote_endpoint_id: &str) -> Vec<u8> {
    session_salt(local_endpoint_id, remote_endpoint_id).to_vec()
}

pub(crate) fn crypto_session_keys(
    shared_secret: &[u8],
    salt: &[u8],
    local_is_dialer: bool,
) -> Result<SessionKeysInfo, ()> {
    let shared_secret: [u8; 32] = shared_secret.try_into().map_err(|_| ())?;
    if shared_secret.iter().all(|byte| *byte == 0) {
        return Err(());
    }
    let salt: [u8; 32] = salt.try_into().map_err(|_| ())?;
    let keys = session_keys(&shared_secret, &salt, local_is_dialer);
    Ok(SessionKeysInfo {
        seal: keys.seal.to_vec(),
        open: keys.open.to_vec(),
    })
}

pub(crate) fn crypto_x25519_shared(secret: &[u8], public_key: &[u8]) -> Result<Vec<u8>, ()> {
    let secret: [u8; 32] = secret.try_into().map_err(|_| ())?;
    let public_key: [u8; 32] = public_key.try_into().map_err(|_| ())?;
    Ok(x25519_shared(&secret, &public_key).ok_or(())?.to_vec())
}

pub(crate) fn crypto_x25519_public(secret: &[u8]) -> Result<Vec<u8>, ()> {
    let secret: [u8; 32] = secret.try_into().map_err(|_| ())?;
    Ok(x25519_public(&secret).to_vec())
}

pub(crate) fn crypto_seal_data(
    key: &[u8],
    packet_number: u32,
    authenticated_data: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, ()> {
    let key: [u8; 32] = key.try_into().map_err(|_| ())?;
    Ok(seal_data(
        &key,
        packet_number,
        authenticated_data,
        plaintext,
    ))
}

pub(crate) fn crypto_open_data(
    key: &[u8],
    packet_number: u32,
    authenticated_data: &[u8],
    sealed: &[u8],
) -> Option<Vec<u8>> {
    let key: [u8; 32] = key.try_into().ok()?;
    open_data(&key, packet_number, authenticated_data, sealed)
}

/// Opaque MizarNet endpoint identity; the seed stays inside the kernel.
#[derive(uniffi::Object)]
pub struct MizarNetIdentityCore {
    seed: [u8; 32],
}

#[uniffi::export]
impl MizarNetIdentityCore {
    /// From a raw 32-byte Ed25519 seed.
    #[uniffi::constructor]
    pub fn from_seed(seed: Vec<u8>) -> Result<Self, FfiError> {
        Ok(Self {
            seed: seed.try_into().map_err(|_| FfiError::BadPayload)?,
        })
    }

    /// Derived from an existing secret.
    #[uniffi::constructor]
    pub fn derived(secret: Vec<u8>, purpose: String) -> Result<Self, FfiError> {
        let purpose = match purpose.as_str() {
            "host" => Purpose::Host,
            "device" => Purpose::Device,
            _ => return Err(FfiError::BadPayload),
        };
        let mut material = Vec::with_capacity(secret.len() + purpose.as_str().len() + 1);
        material.extend_from_slice(&secret);
        material.extend_from_slice(purpose.as_str().as_bytes());
        material.push(0x01);
        Ok(Self {
            seed: sha256_seed(&material),
        })
    }

    /// This phone's identity derived from a device token.
    #[uniffi::constructor]
    pub fn device(token: String) -> Self {
        let digest = sha256_seed(token.as_bytes());
        let mut material = Vec::new();
        material.extend_from_slice(&digest);
        material.extend_from_slice(Purpose::Device.as_str().as_bytes());
        material.push(0x01);
        Self {
            seed: sha256_seed(&material),
        }
    }

    pub fn endpoint_id(&self) -> String {
        Identity::from_seed(self.seed).endpoint_id.clone()
    }

    pub fn short_id(&self) -> String {
        Identity::from_seed(self.seed).short_id.clone()
    }

    pub fn public_key(&self) -> Vec<u8> {
        Identity::from_seed(self.seed).public_key().to_vec()
    }

    pub fn sign(&self, message: Vec<u8>) -> Vec<u8> {
        Identity::from_seed(self.seed).sign(&message).to_vec()
    }
    /// Build a punch engine bound to this identity without exposing its seed.
    pub fn make_engine(
        &self,
        policy: Option<PunchPolicyInfo>,
    ) -> Result<PunchEngineCore, FfiError> {
        Ok(crate::mizar_net_core::engine_from_identity(
            Identity::from_seed(self.seed),
            policy,
        ))
    }
}

fn sha256_seed(data: &[u8]) -> [u8; 32] {
    mizar_protocol::sha256(data)
}

fn packet_type(kind: u8) -> Result<PacketType, ()> {
    match kind {
        1 => Ok(PacketType::ClientHello),
        2 => Ok(PacketType::ServerHello),
        3 => Ok(PacketType::Data),
        4 => Ok(PacketType::Keepalive),
        5 => Ok(PacketType::Close),
        6 => Ok(PacketType::Ack),
        _ => Err(()),
    }
}

fn packet_type_byte(kind: PacketType) -> u8 {
    kind as u8
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct PacketHeaderInfo {
    pub kind: u8,
    pub connection_id: u64,
    pub payload_length: u32,
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct HandshakeInfo {
    pub endpoint_id: String,
    pub ephemeral_public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct ParsedHello {
    pub header: PacketHeaderInfo,
    pub handshake: HandshakeInfo,
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct DataPacketInfo {
    pub connection_id: u64,
    pub packet_number: u32,
    pub acks: Vec<u32>,
    pub message_length: u32,
    pub sealed: Vec<u8>,
    pub authenticated: Vec<u8>,
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct AcksInfo {
    pub connection_id: u64,
    pub acks: Vec<u32>,
}

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct CloseInfo {
    pub connection_id: u64,
    pub reason: String,
}

fn header_info(header: mizar_protocol::PacketHeader) -> PacketHeaderInfo {
    PacketHeaderInfo {
        kind: packet_type_byte(header.kind),
        connection_id: header.connection_id,
        payload_length: header.payload_length as u32,
    }
}

pub(crate) fn punch_header(
    kind: u8,
    connection_id: u64,
    payload_length: u32,
) -> Result<Vec<u8>, ()> {
    Ok(header(
        packet_type(kind)?,
        connection_id,
        payload_length as usize,
    ))
}

pub(crate) fn punch_parse_header(data: &[u8]) -> Option<PacketHeaderInfo> {
    parse_header(data).map(header_info)
}

pub(crate) fn punch_handshake_message(
    kind: u8,
    connection_id: u64,
    ephemeral_public_key: &[u8],
    endpoint_id: &str,
) -> Result<Vec<u8>, ()> {
    Ok(handshake_message(
        packet_type(kind)?,
        connection_id,
        ephemeral_public_key,
        endpoint_id,
    ))
}

pub(crate) fn punch_hello(
    kind: u8,
    connection_id: u64,
    endpoint_id: &str,
    ephemeral_public_key: &[u8],
    signature: &[u8],
) -> Result<Vec<u8>, ()> {
    Ok(hello(
        packet_type(kind)?,
        connection_id,
        endpoint_id,
        ephemeral_public_key,
        signature,
    ))
}

pub(crate) fn punch_parse_hello(data: &[u8]) -> Option<ParsedHello> {
    parse_hello(data).map(|(header, handshake)| ParsedHello {
        header: header_info(header),
        handshake: HandshakeInfo {
            endpoint_id: handshake.endpoint_id,
            ephemeral_public_key: handshake.ephemeral_public_key,
            signature: handshake.signature,
        },
    })
}

pub(crate) fn punch_data(
    connection_id: u64,
    packet_number: u32,
    acks: &[u32],
    message_length: u32,
    sealed: &[u8],
) -> Vec<u8> {
    data_packet(
        connection_id,
        packet_number,
        acks,
        message_length as usize,
        sealed,
    )
}

pub(crate) fn punch_parse_data(data: &[u8]) -> Option<DataPacketInfo> {
    parse_data(data).map(|packet| DataPacketInfo {
        connection_id: packet.connection_id,
        packet_number: packet.packet_number,
        acks: packet.acks,
        message_length: packet.message_length as u32,
        sealed: packet.sealed,
        authenticated: packet.authenticated,
    })
}

pub(crate) fn punch_ack(connection_id: u64, acks: &[u32]) -> Vec<u8> {
    ack_packet(connection_id, acks)
}

pub(crate) fn punch_parse_acks(data: &[u8]) -> Option<AcksInfo> {
    parse_acks(data).map(|(connection_id, acks)| AcksInfo {
        connection_id,
        acks,
    })
}

pub(crate) fn punch_keepalive(connection_id: u64) -> Vec<u8> {
    keepalive(connection_id)
}

pub(crate) fn punch_close(connection_id: u64, reason: &str) -> Vec<u8> {
    close_packet(connection_id, reason)
}

pub(crate) fn punch_parse_close(data: &[u8]) -> Option<CloseInfo> {
    parse_close(data).map(|(connection_id, reason)| CloseInfo {
        connection_id,
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_bridge_derives_signs_and_verifies() {
        let seed = [7u8; 32];
        let info = identity_from_seed(&seed).expect("seed");
        assert_eq!(info.public_key.len(), 32);
        let signature = identity_sign(&seed, b"hello").expect("sign");
        assert!(identity_verify(&signature, b"hello", &info.endpoint_id));
        assert!(!identity_verify(&signature, b"other", &info.endpoint_id));
        let host = identity_derived(b"secret", "host").expect("derived");
        let host_again = identity_derived(b"secret", "host").expect("derived");
        assert_eq!(host, host_again);
        assert!(identity_derived(b"secret", "bogus").is_err());
        assert_ne!(
            identity_device("token").endpoint_id,
            identity_device("other").endpoint_id
        );
    }

    #[test]
    fn stun_bridge_round_trips() {
        let id = vec![7u8; 12];
        let request = request(&id);
        assert_eq!(request.len(), 20);
        assert!(looks_like(&request));
        assert_eq!(transaction(&request).as_deref(), Some(id.as_slice()));
    }

    #[test]
    fn ticket_bridge_round_trips_32_byte_key() {
        let endpoint = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let encoded = ticket_encode(
            1,
            endpoint,
            &["https://r/r/X".into()],
            &["10.0.0.1:1".into()],
        );
        let decoded = ticket_decode(&encoded).expect("decode");
        assert_eq!(decoded.endpoint_id, endpoint);
        assert!(ticket_decode("!!!!").is_err());
    }

    #[test]
    fn zero_x25519_shared_and_keys_are_refused() {
        assert!(crypto_x25519_shared(&[7u8; 32], &[0u8; 32]).is_err());
        assert!(crypto_session_keys(&[0u8; 32], &[1u8; 32], true).is_err());
        let public = crypto_x25519_public(&[7u8; 32]).expect("public");
        assert!(crypto_x25519_shared(&[7u8; 32], &public).is_ok());
    }
}

/// One signaling message for the UniFFI bridge.
#[derive(uniffi::Enum, Clone, Debug, PartialEq)]
pub enum SignalMessageInfo {
    Hello {
        endpoint_id: String,
        candidates: Vec<CandidateInfo>,
        token: Option<String>,
    },
    Candidates {
        candidates: Vec<CandidateInfo>,
    },
    Bye {
        reason: String,
    },
}

/// A control endpoint taken from a UPnP description.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct UpnpDeviceInfo {
    pub control_url: String,
    pub service_type: String,
}

/// Result of decoding one NAT-PMP response datagram.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum NatpmpDecodeInfo {
    Ok {
        external_port: u16,
        lifetime_seconds: u32,
    },
    Short,
    NotVersion0,
    UnexpectedOpcode,
    Refused {
        code: u16,
    },
}

pub(crate) fn signal_encode(message: &SignalMessageInfo) -> String {
    let signal = match message {
        SignalMessageInfo::Hello {
            endpoint_id,
            candidates,
            token,
        } => Signal::Hello(SignalHello {
            endpoint_id: endpoint_id.clone(),
            candidates: candidates.iter().map(CandidateInfo::to_runtime).collect(),
            token: token.clone(),
        }),
        SignalMessageInfo::Candidates { candidates } => {
            Signal::Candidates(candidates.iter().map(CandidateInfo::to_runtime).collect())
        }
        SignalMessageInfo::Bye { reason } => Signal::Bye {
            reason: reason.clone(),
        },
    };
    encode_signal(&signal)
}

pub(crate) fn signal_decode(text: &str) -> Result<SignalMessageInfo, SignalError> {
    Ok(match decode_signal(text)? {
        Signal::Hello(hello) => SignalMessageInfo::Hello {
            endpoint_id: hello.endpoint_id,
            candidates: hello
                .candidates
                .iter()
                .map(CandidateInfo::from_runtime)
                .collect(),
            token: hello.token,
        },
        Signal::Candidates(candidates) => SignalMessageInfo::Candidates {
            candidates: candidates.iter().map(CandidateInfo::from_runtime).collect(),
        },
        Signal::Bye { reason } => SignalMessageInfo::Bye { reason },
    })
}

pub(crate) fn sort_candidates(candidates: &[CandidateInfo]) -> Vec<CandidateInfo> {
    let mut runtime: Vec<_> = candidates.iter().map(CandidateInfo::to_runtime).collect();
    sort_by_priority(&mut runtime);
    runtime.iter().map(CandidateInfo::from_runtime).collect()
}

pub(crate) fn natpmp_request(internal_port: u16, suggested: u16, lifetime: u32) -> Vec<u8> {
    encode_natpmp_request(internal_port, suggested, lifetime).to_vec()
}

pub(crate) fn natpmp_decode(data: &[u8]) -> NatpmpDecodeInfo {
    match decode_natpmp_response(data) {
        Ok(mapping) => NatpmpDecodeInfo::Ok {
            external_port: mapping.external_port,
            lifetime_seconds: mapping.lifetime_seconds,
        },
        Err(NatpmpError::Short) => NatpmpDecodeInfo::Short,
        Err(NatpmpError::NotVersion0) => NatpmpDecodeInfo::NotVersion0,
        Err(NatpmpError::UnexpectedOpcode) => NatpmpDecodeInfo::UnexpectedOpcode,
        Err(NatpmpError::Refused(code)) => NatpmpDecodeInfo::Refused { code },
    }
}

pub(crate) fn upnp_escape(value: &str) -> String {
    escape_xml(value)
}

pub(crate) fn upnp_soap(
    action: &str,
    service_type: &str,
    names: &[String],
    values: &[String],
) -> Result<String, ()> {
    if names.len() != values.len() {
        return Err(());
    }
    let arguments: Vec<(&str, &str)> = names
        .iter()
        .zip(values.iter())
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    Ok(soap_envelope(action, service_type, &arguments))
}

pub(crate) fn upnp_add_body(
    service_type: &str,
    external_port: u16,
    internal_port: u16,
    local_address: &str,
    lifetime_seconds: u32,
) -> String {
    add_port_mapping_body(
        service_type,
        external_port,
        internal_port,
        local_address,
        lifetime_seconds,
    )
}

pub(crate) fn upnp_error(xml: &str) -> String {
    upnp_error_code(xml)
}

pub(crate) fn upnp_description(xml: &str, location: &str) -> Option<UpnpDeviceInfo> {
    parse_description(xml, location).map(|device| UpnpDeviceInfo {
        control_url: device.control_url,
        service_type: device.service_type,
    })
}

pub(crate) fn upnp_search() -> String {
    ssdp_search()
}

pub(crate) fn upnp_location(text: &str) -> Option<String> {
    ssdp_location(text)
}

pub(crate) fn upnp_renew_ms(lifetime: u32) -> u64 {
    renew_interval_ms(lifetime)
}

pub(crate) fn upnp_service_types() -> Vec<String> {
    UPNP_SERVICE_TYPES
        .iter()
        .map(|service| (*service).to_string())
        .collect()
}
