//! STUN and dial-ticket codecs for the phone shells.

use mizar_protocol::{
    binding_request, looks_like_stun, parse_binding_response, transaction_id, Identity,
    MappedAddress, Purpose, Ticket,
};

use crate::FfiError;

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
        Identity::from_seed(self.seed).endpoint_id
    }

    pub fn short_id(&self) -> String {
        Identity::from_seed(self.seed).short_id
    }

    pub fn public_key(&self) -> Vec<u8> {
        Identity::from_seed(self.seed).public_key().to_vec()
    }

    pub fn sign(&self, message: Vec<u8>) -> Vec<u8> {
        Identity::from_seed(self.seed).sign(&message).to_vec()
    }
}

fn sha256_seed(data: &[u8]) -> [u8; 32] {
    mizar_protocol::sha256(data)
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
}
