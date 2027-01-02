//! RFC 5389 Binding, the part a punch needs.
//!
//! A request is 20 bytes. A success response carries `XOR-MAPPED-ADDRESS`,
//! with plain `MAPPED-ADDRESS` kept as a fallback. Unknown attributes are
//! skipped by their padded length. No socket lives here.

/// Magic cookie, the four bytes after the type and length.
pub const MAGIC_COOKIE: u32 = 0x2112_A442;

/// Type, length, cookie, 12-byte transaction id.
pub const HEADER_LEN: usize = 20;

const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const MAPPED_ADDRESS: u16 = 0x0001;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// What a binding response says the socket looks like from outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedAddress {
    pub ip: String,
    pub port: u16,
}

/// Whether the datagram is STUN rather than an `MZP1` punch packet.
pub fn looks_like_stun(data: &[u8]) -> bool {
    data.len() >= HEADER_LEN && read_u32(data, 4) == MAGIC_COOKIE
}

/// The 12-byte transaction id, when the datagram is long enough to hold one.
pub fn transaction_id(data: &[u8]) -> Option<&[u8]> {
    if data.len() < HEADER_LEN {
        None
    } else {
        Some(&data[8..HEADER_LEN])
    }
}

/// A Binding Request with no attributes. `transaction_id` is appended as given.
pub fn binding_request(transaction_id: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(HEADER_LEN);
    push_u16(&mut message, BINDING_REQUEST);
    push_u16(&mut message, 0);
    push_u32(&mut message, MAGIC_COOKIE);
    message.extend_from_slice(transaction_id);
    message
}

/// Parse a Binding Success Response for this transaction.
///
/// `None` means the datagram is not a usable answer: short, wrong type,
/// wrong cookie, another transaction, or no address attribute.
pub fn parse_binding_response(
    data: &[u8],
    expected_transaction_id: &[u8],
) -> Option<MappedAddress> {
    if data.len() < HEADER_LEN {
        return None;
    }
    if read_u16(data, 0) != BINDING_SUCCESS || read_u32(data, 4) != MAGIC_COOKIE {
        return None;
    }
    if &data[8..HEADER_LEN] != expected_transaction_id {
        return None;
    }
    let message_length = usize::from(read_u16(data, 2));
    let end = data.len().min(HEADER_LEN + message_length);
    let mut offset = HEADER_LEN;
    let mut fallback = None;
    while offset + 4 <= end {
        let kind = read_u16(data, offset);
        let length = usize::from(read_u16(data, offset + 2));
        let value_start = offset + 4;
        if length > 0 && value_start + length <= end {
            let value = &data[value_start..value_start + length];
            match kind {
                XOR_MAPPED_ADDRESS => {
                    if let Some(address) = parse_xor_address(value) {
                        return Some(address);
                    }
                }
                MAPPED_ADDRESS => fallback = parse_plain_address(value),
                _ => {}
            }
        }
        offset = value_start + length.div_ceil(4) * 4;
    }
    fallback
}

fn parse_xor_address(value: &[u8]) -> Option<MappedAddress> {
    if value.len() < 8 || value[1] != 0x01 {
        return None;
    }
    let port = read_u16(value, 2) ^ u16::try_from(MAGIC_COOKIE >> 16).unwrap_or(0);
    let mut address = [0u8; 4];
    let cookie = MAGIC_COOKIE.to_be_bytes();
    for (index, byte) in address.iter_mut().enumerate() {
        *byte = value[4 + index] ^ cookie[index];
    }
    Some(MappedAddress {
        ip: dotted_quad(address),
        port,
    })
}

fn parse_plain_address(value: &[u8]) -> Option<MappedAddress> {
    if value.len() < 8 || value[1] != 0x01 {
        return None;
    }
    let mut address = [0u8; 4];
    address.copy_from_slice(&value[4..8]);
    Some(MappedAddress {
        ip: dotted_quad(address),
        port: read_u16(value, 2),
    })
}

fn dotted_quad(bytes: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", bytes[0], bytes[1], bytes[2], bytes[3])
}

fn read_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> [u8; 12] {
        let mut bytes = [0u8; 12];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::try_from(index).unwrap_or(0);
        }
        bytes
    }

    fn xor_attribute(ip: [u8; 4], port: u16) -> Vec<u8> {
        let mut attribute = Vec::new();
        push_u16(&mut attribute, XOR_MAPPED_ADDRESS);
        push_u16(&mut attribute, 8);
        attribute.push(0x00);
        attribute.push(0x01);
        push_u16(
            &mut attribute,
            port ^ u16::try_from(MAGIC_COOKIE >> 16).unwrap_or(0),
        );
        let cookie = [0x21, 0x12, 0xA4, 0x42];
        for (index, byte) in ip.iter().enumerate() {
            attribute.push(byte ^ cookie[index]);
        }
        attribute
    }

    fn xor_response(ip: [u8; 4], port: u16) -> Vec<u8> {
        let attribute = xor_attribute(ip, port);
        let mut message = Vec::new();
        push_u16(&mut message, BINDING_SUCCESS);
        push_u16(&mut message, u16::try_from(attribute.len()).unwrap_or(0));
        push_u32(&mut message, MAGIC_COOKIE);
        message.extend_from_slice(&id());
        message.extend_from_slice(&attribute);
        message
    }

    #[test]
    fn request_is_twenty_bytes() {
        let request = binding_request(&id());
        assert_eq!(request.len(), 20);
        assert_eq!(&request[0..2], &[0x00, 0x01]);
        assert_eq!(&request[2..4], &[0x00, 0x00]);
        assert_eq!(&request[4..8], &[0x21, 0x12, 0xA4, 0x42]);
        assert_eq!(&request[8..20], &id());
    }

    #[test]
    fn xor_mapped_response_decodes() {
        let mapped = parse_binding_response(&xor_response([198, 51, 100, 23], 54321), &id());
        let mapped = mapped.unwrap();
        assert_eq!(mapped.ip, "198.51.100.23");
        assert_eq!(mapped.port, 54321);
    }

    #[test]
    fn plain_mapped_address_is_the_fallback() {
        let mut attribute = Vec::new();
        push_u16(&mut attribute, MAPPED_ADDRESS);
        push_u16(&mut attribute, 8);
        attribute.extend_from_slice(&[0x00, 0x01]);
        push_u16(&mut attribute, 1234);
        attribute.extend_from_slice(&[192, 0, 2, 1]);
        let mut message = Vec::new();
        push_u16(&mut message, BINDING_SUCCESS);
        push_u16(&mut message, u16::try_from(attribute.len()).unwrap_or(0));
        push_u32(&mut message, MAGIC_COOKIE);
        message.extend_from_slice(&id());
        message.extend_from_slice(&attribute);
        let mapped = parse_binding_response(&message, &id()).unwrap();
        assert_eq!(mapped.ip, "192.0.2.1");
        assert_eq!(mapped.port, 1234);
    }

    #[test]
    fn another_transaction_is_rejected() {
        let response = xor_response([198, 51, 100, 23], 54321);
        let other: Vec<u8> = (100..112)
            .map(|value| u8::try_from(value).unwrap_or(0))
            .collect();
        assert!(parse_binding_response(&response, &other).is_none());
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(parse_binding_response(&[], &id()).is_none());
        assert!(parse_binding_response(&[0; 19], &id()).is_none());
        assert!(parse_binding_response(&binding_request(&id()), &id()).is_none());
        assert!(!looks_like_stun(b"MZP1"));
        assert!(looks_like_stun(&xor_response([1, 2, 3, 4], 5)));
    }

    #[test]
    fn unknown_attributes_are_skipped() {
        let mut unknown = Vec::new();
        push_u16(&mut unknown, 0x8022);
        push_u16(&mut unknown, 4);
        unknown.extend_from_slice(b"test");
        let mapped_attr = xor_attribute([203, 0, 113, 9], 40000);
        let mut response = Vec::new();
        push_u16(&mut response, BINDING_SUCCESS);
        let length = u16::try_from(unknown.len() + mapped_attr.len()).unwrap_or(0);
        push_u16(&mut response, length);
        push_u32(&mut response, MAGIC_COOKIE);
        response.extend_from_slice(&id());
        response.extend_from_slice(&unknown);
        response.extend_from_slice(&mapped_attr);
        let mapped = parse_binding_response(&response, &id()).unwrap();
        assert_eq!(mapped.ip, "203.0.113.9");
        assert_eq!(mapped.port, 40000);
    }
}
