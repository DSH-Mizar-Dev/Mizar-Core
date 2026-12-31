//! STUN and dial-ticket codecs for the phone shells.

use mizar_protocol::{
    binding_request, looks_like_stun, parse_binding_response, transaction_id, MappedAddress, Ticket,
};

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct StunMappedAddress {
    pub ip: String,
    pub port: u16,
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
