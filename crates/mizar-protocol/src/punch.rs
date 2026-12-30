//! `MZP1` datagrams. Six types, one 15-byte big-endian header.
//!
//! Magic, type, connection id, payload length. The signature on a hello is
//! not checked here; the identity layer does that with the endpoint id this
//! parser returns. AEAD open/seal stays with the session that holds the key.

/// ASCII magic. It cannot collide with a STUN cookie.
pub const MAGIC: &[u8; 4] = b"MZP1";

pub const HEADER_LEN: usize = 15;

/// Acks carried on one data or ack packet. Extra acks are dropped at build time.
pub const MAX_ACKS: usize = 8;

/// Hard cap on a datagram, punch packets included.
pub const MAX_DATAGRAM_BYTES: usize = 1200;

/// What a datagram is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PacketType {
    ClientHello = 1,
    ServerHello = 2,
    Data = 3,
    Keepalive = 4,
    Close = 5,
    Ack = 6,
}

impl PacketType {
    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::ClientHello,
            2 => Self::ServerHello,
            3 => Self::Data,
            4 => Self::Keepalive,
            5 => Self::Close,
            6 => Self::Ack,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketHeader {
    pub kind: PacketType,
    pub connection_id: u64,
    pub payload_length: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handshake {
    pub endpoint_id: String,
    pub ephemeral_public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPacket {
    pub connection_id: u64,
    pub packet_number: u32,
    pub acks: Vec<u32>,
    pub message_length: usize,
    pub sealed: Vec<u8>,
    /// Header, packet number, and message length. The ack list is outside this.
    pub authenticated: Vec<u8>,
}

pub fn header(kind: PacketType, connection_id: u64, payload_length: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(HEADER_LEN);
    data.extend_from_slice(MAGIC);
    data.push(kind as u8);
    data.extend_from_slice(&connection_id.to_be_bytes());
    let length = u16::try_from(payload_length).unwrap_or(u16::MAX);
    data.extend_from_slice(&length.to_be_bytes());
    data
}

pub fn parse_header(data: &[u8]) -> Option<PacketHeader> {
    if data.len() < HEADER_LEN || &data[0..4] != MAGIC {
        return None;
    }
    let kind = PacketType::from_byte(data[4])?;
    let connection_id = u64::from_be_bytes(data[5..13].try_into().ok()?);
    let payload_length = usize::from(u16::from_be_bytes(data[13..15].try_into().ok()?));
    if data.len() != HEADER_LEN + payload_length {
        return None;
    }
    Some(PacketHeader {
        kind,
        connection_id,
        payload_length,
    })
}

/// Bytes a hello signs: type, connection id, ephemeral key, endpoint id.
pub fn handshake_message(
    kind: PacketType,
    connection_id: u64,
    ephemeral_public_key: &[u8],
    endpoint_id: &str,
) -> Vec<u8> {
    let mut message = Vec::with_capacity(1 + 8 + ephemeral_public_key.len() + endpoint_id.len());
    message.push(kind as u8);
    message.extend_from_slice(&connection_id.to_be_bytes());
    message.extend_from_slice(ephemeral_public_key);
    message.extend_from_slice(endpoint_id.as_bytes());
    message
}

pub fn hello(
    kind: PacketType,
    connection_id: u64,
    endpoint_id: &str,
    ephemeral_public_key: &[u8],
    signature: &[u8],
) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(ephemeral_public_key);
    let id_len = u8::try_from(endpoint_id.len()).unwrap_or(u8::MAX);
    payload.push(id_len);
    payload.extend_from_slice(&endpoint_id.as_bytes()[..usize::from(id_len)]);
    payload.extend_from_slice(signature);
    let mut packet = header(kind, connection_id, payload.len());
    packet.append(&mut payload);
    packet
}

pub fn parse_hello(data: &[u8]) -> Option<(PacketHeader, Handshake)> {
    let header = parse_header(data)?;
    if !matches!(
        header.kind,
        PacketType::ClientHello | PacketType::ServerHello
    ) {
        return None;
    }
    let payload = &data[HEADER_LEN..];
    if payload.len() < 32 + 1 + 64 {
        return None;
    }
    let ephemeral_public_key = payload[..32].to_vec();
    let id_length = usize::from(payload[32]);
    if id_length == 0 || payload.len() < 33 + id_length + 64 {
        return None;
    }
    let endpoint_id = String::from_utf8(payload[33..33 + id_length].to_vec()).unwrap_or_default();
    let signature = payload[33 + id_length..33 + id_length + 64].to_vec();
    Some((
        header,
        Handshake {
            endpoint_id,
            ephemeral_public_key,
            signature,
        },
    ))
}

pub fn data_packet(
    connection_id: u64,
    packet_number: u32,
    acks: &[u32],
    message_length: usize,
    sealed: &[u8],
) -> Vec<u8> {
    let kept = acks.iter().take(MAX_ACKS);
    let mut payload = Vec::new();
    payload.extend_from_slice(&packet_number.to_be_bytes());
    let count = u8::try_from(kept.len()).unwrap_or(0);
    payload.push(count);
    for ack in acks.iter().take(MAX_ACKS) {
        payload.extend_from_slice(&ack.to_be_bytes());
    }
    let message = u32::try_from(message_length).unwrap_or(u32::MAX);
    payload.extend_from_slice(&message.to_be_bytes());
    payload.extend_from_slice(sealed);
    let mut packet = header(PacketType::Data, connection_id, payload.len());
    packet.append(&mut payload);
    packet
}

pub fn parse_data(data: &[u8]) -> Option<DataPacket> {
    let header = parse_header(data)?;
    if header.kind != PacketType::Data {
        return None;
    }
    let payload = &data[HEADER_LEN..];
    if payload.len() < 4 + 1 + 4 {
        return None;
    }
    let packet_number = u32::from_be_bytes(payload[0..4].try_into().ok()?);
    let ack_count = usize::from(payload[4]);
    let acks_end = 5 + ack_count * 4;
    if acks_end + 4 > payload.len() {
        return None;
    }
    let mut acks = Vec::with_capacity(ack_count);
    for index in 0..ack_count {
        let start = 5 + index * 4;
        acks.push(u32::from_be_bytes(
            payload[start..start + 4].try_into().ok()?,
        ));
    }
    let message_length = usize::try_from(u32::from_be_bytes(
        payload[acks_end..acks_end + 4].try_into().ok()?,
    ))
    .unwrap_or(0);
    let sealed = payload[acks_end + 4..].to_vec();
    if sealed.is_empty() {
        return None;
    }
    let mut authenticated = data[..HEADER_LEN].to_vec();
    authenticated.extend_from_slice(&payload[..4]);
    authenticated.extend_from_slice(&payload[acks_end..acks_end + 4]);
    Some(DataPacket {
        connection_id: header.connection_id,
        packet_number,
        acks,
        message_length,
        sealed,
        authenticated,
    })
}

pub fn ack_packet(connection_id: u64, acks: &[u32]) -> Vec<u8> {
    let mut payload = Vec::new();
    let kept = acks.iter().take(MAX_ACKS).count();
    payload.push(u8::try_from(kept).unwrap_or(0));
    for ack in acks.iter().take(MAX_ACKS) {
        payload.extend_from_slice(&ack.to_be_bytes());
    }
    let mut packet = header(PacketType::Ack, connection_id, payload.len());
    packet.append(&mut payload);
    packet
}

pub fn parse_acks(data: &[u8]) -> Option<(u64, Vec<u32>)> {
    let header = parse_header(data)?;
    if header.kind != PacketType::Ack {
        return None;
    }
    let payload = &data[HEADER_LEN..];
    if payload.is_empty() {
        return None;
    }
    let ack_count = usize::from(payload[0]);
    if payload.len() < 1 + ack_count * 4 {
        return None;
    }
    let mut acks = Vec::with_capacity(ack_count);
    for index in 0..ack_count {
        let start = 1 + index * 4;
        acks.push(u32::from_be_bytes(
            payload[start..start + 4].try_into().ok()?,
        ));
    }
    Some((header.connection_id, acks))
}

pub fn keepalive(connection_id: u64) -> Vec<u8> {
    header(PacketType::Keepalive, connection_id, 0)
}

pub fn close_packet(connection_id: u64, reason: &str) -> Vec<u8> {
    let bytes = reason.as_bytes();
    let length = bytes.len().min(255);
    let mut payload = Vec::with_capacity(1 + length);
    payload.push(u8::try_from(length).unwrap_or(0));
    payload.extend_from_slice(&bytes[..length]);
    let mut packet = header(PacketType::Close, connection_id, payload.len());
    packet.append(&mut payload);
    packet
}

pub fn parse_close(data: &[u8]) -> Option<(u64, String)> {
    let header = parse_header(data)?;
    if header.kind != PacketType::Close {
        return None;
    }
    let payload = &data[HEADER_LEN..];
    if payload.is_empty() {
        return Some((header.connection_id, String::new()));
    }
    let length = usize::from(payload[0]);
    if length == 0 || payload.len() < 1 + length {
        return Some((header.connection_id, String::new()));
    }
    let reason = String::from_utf8(payload[1..1 + length].to_vec()).unwrap_or_default();
    Some((header.connection_id, reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONNECTION: u64 = 0x0123_4567_89AB_CDEF;

    #[test]
    fn header_round_trips() {
        let packet = header(PacketType::Keepalive, CONNECTION, 0);
        let parsed = parse_header(&packet).unwrap();
        assert_eq!(parsed.kind, PacketType::Keepalive);
        assert_eq!(parsed.connection_id, CONNECTION);
        assert_eq!(parsed.payload_length, 0);
        assert_eq!(packet.len(), HEADER_LEN);
    }

    #[test]
    fn length_mismatch_is_rejected() {
        let mut packet = header(PacketType::Data, CONNECTION, 4);
        packet.extend_from_slice(&[0, 0, 0, 1, 2]);
        assert!(parse_header(&packet).is_none());
        assert!(parse_header(b"nope").is_none());
        assert!(parse_header(&[0; 14]).is_none());
    }

    #[test]
    fn hello_round_trips_and_rebuilds_the_signed_bytes() {
        let key = [7u8; 32];
        let signature = [9u8; 64];
        for kind in [PacketType::ClientHello, PacketType::ServerHello] {
            let packet = hello(kind, CONNECTION, "ep-1", &key, &signature);
            let (parsed_header, handshake) = parse_hello(&packet).unwrap();
            assert_eq!(parsed_header.kind, kind);
            assert_eq!(parsed_header.connection_id, CONNECTION);
            assert_eq!(handshake.endpoint_id, "ep-1");
            assert_eq!(handshake.ephemeral_public_key, key);
            assert_eq!(handshake.signature, signature);
            let message = handshake_message(
                kind,
                CONNECTION,
                &handshake.ephemeral_public_key,
                &handshake.endpoint_id,
            );
            assert_eq!(message[0], kind as u8);
            assert_eq!(&message[1..9], &CONNECTION.to_be_bytes());
            assert_eq!(&message[9..41], &key);
            assert_eq!(&message[41..], b"ep-1");
        }
    }

    #[test]
    fn a_truncated_hello_is_not_a_hello() {
        let packet = hello(
            PacketType::ClientHello,
            CONNECTION,
            "ep-1",
            &[7u8; 32],
            &[9u8; 64],
        );
        assert!(parse_hello(&packet[..packet.len() - 10]).is_none());
    }

    #[test]
    fn data_packet_keeps_acks_outside_the_authenticated_prefix() {
        let sealed = b"sealed-chunk-tag!!";
        let acks = [3u32, 4, 5];
        let packet = data_packet(CONNECTION, 42, &acks, 9, sealed);
        let parsed = parse_data(&packet).unwrap();
        assert_eq!(parsed.connection_id, CONNECTION);
        assert_eq!(parsed.packet_number, 42);
        assert_eq!(parsed.acks, acks);
        assert_eq!(parsed.message_length, 9);
        assert_eq!(parsed.sealed, sealed);
        let header_bytes = &packet[..HEADER_LEN];
        let mut authenticated = header_bytes.to_vec();
        authenticated.extend_from_slice(&42u32.to_be_bytes());
        authenticated.extend_from_slice(&9u32.to_be_bytes());
        assert_eq!(parsed.authenticated, authenticated);
    }

    #[test]
    fn data_without_acks_parses() {
        let packet = data_packet(CONNECTION, 0, &[], 1, b"x-sealed");
        let parsed = parse_data(&packet).unwrap();
        assert!(parsed.acks.is_empty());
        assert_eq!(parsed.sealed, b"x-sealed");
    }

    #[test]
    fn control_packets_round_trip() {
        let acks = [9u32, 10];
        let (connection, parsed_acks) = parse_acks(&ack_packet(CONNECTION, &acks)).unwrap();
        assert_eq!(connection, CONNECTION);
        assert_eq!(parsed_acks, acks);
        let beat = keepalive(CONNECTION);
        assert_eq!(parse_header(&beat).unwrap().kind, PacketType::Keepalive);
        assert_eq!(beat.len(), HEADER_LEN);
        let (connection, reason) =
            parse_close(&close_packet(CONNECTION, "the network changed")).unwrap();
        assert_eq!(connection, CONNECTION);
        assert_eq!(reason, "the network changed");
        assert_eq!(parse_close(&close_packet(CONNECTION, "")).unwrap().1, "");
    }
}
