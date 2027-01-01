//! MizarNet endpoint identity and the session keys hung off it.
//!
//! Derivation matches `MizarNetIdentity` and `MizarNetCrypto`: SHA-256 of
//! `secret ‖ purpose ‖ 0x01`, then an Ed25519 seed. A device token is hashed
//! once before that, so the token itself is not the seed. Session salt sorts
//! the two endpoint ids. HKDF-SHA256 splits the X25519 secret into one key
//! per direction.

use crate::aead::{open_packet, seal_packet};
use crate::curve::{ed25519_public_key, ed25519_sign, ed25519_verify};
use crate::hash::{hkdf_sha256, sha256};
use crate::secret::{wipe, wipe_string};

/// What a derived endpoint key is for. The text is part of the hash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// Desktop host key, from the host secret.
    Host,
    /// Phone key, from the device token's digest.
    Device,
}

impl Purpose {
    /// The domain string mixed into the seed.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Host => "mizar-net/host/v1",
            Self::Device => "mizar-net/device/v1",
        }
    }
}

/// One endpoint. The seed stays private; the id is the public key.
#[derive(Clone, Eq, PartialEq)]
pub struct Identity {
    seed: [u8; 32],
    /// Base64url of the 32-byte Ed25519 public key, without padding.
    pub endpoint_id: String,
    /// First eight Crockford base32 characters of that public key.
    pub short_id: String,
}

impl Identity {
    /// An identity whose seed is already the Ed25519 seed.
    pub fn from_seed(mut seed: [u8; 32]) -> Self {
        let public = ed25519_public_key(&seed);
        let identity = Self {
            seed,
            endpoint_id: base64url_encode(&public),
            short_id: crockford(&public, 8),
        };
        wipe(&mut seed);
        identity
    }

    /// `SHA-256(secret ‖ purpose ‖ 0x01)`.
    pub fn derived(secret: &[u8], purpose: Purpose) -> Self {
        let mut material = Vec::with_capacity(secret.len() + purpose.as_str().len() + 1);
        material.extend_from_slice(secret);
        material.extend_from_slice(purpose.as_str().as_bytes());
        material.push(0x01);
        let mut digest = sha256(&material);
        wipe(&mut material);
        let identity = Self::from_seed(digest);
        wipe(&mut digest);
        identity
    }

    /// This phone's identity. The token is hashed before the purpose mix.
    pub fn device(token: &str) -> Self {
        let mut digest = sha256(token.as_bytes());
        let identity = Self::derived(&digest, Purpose::Device);
        wipe(&mut digest);
        identity
    }

    /// 32-byte public key.
    pub fn public_key(&self) -> [u8; 32] {
        ed25519_public_key(&self.seed)
    }

    /// Deterministic RFC 8032 signature. A CryptoKit signature of the same
    /// message is different and still verifies.
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        ed25519_sign(&self.seed, message)
    }

    /// Verify `signature` against the endpoint id's public key.
    pub fn verify(endpoint_id: &str, message: &[u8], signature: &[u8]) -> bool {
        let Ok(public) = base64url_decode(endpoint_id) else {
            return false;
        };
        let Ok(public) = <[u8; 32]>::try_from(public) else {
            return false;
        };
        let Ok(signature) = <[u8; 64]>::try_from(signature) else {
            return false;
        };
        ed25519_verify(&public, message, &signature)
    }
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Identity")
            .field("endpoint_id", &self.endpoint_id)
            .field("short_id", &self.short_id)
            .finish()
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        wipe(&mut self.seed);
        wipe_string(&mut self.endpoint_id);
        wipe_string(&mut self.short_id);
    }
}

/// The two directional keys, already swapped for the local role.
#[derive(Clone, Eq, PartialEq)]
pub struct SessionKeys {
    /// Key this side seals with.
    pub seal: [u8; 32],
    /// Key this side opens with.
    pub open: [u8; 32],
}

impl std::fmt::Debug for SessionKeys {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionKeys")
            .field("seal", &"<redacted>")
            .field("open", &"<redacted>")
            .finish()
    }
}

impl Drop for SessionKeys {
    fn drop(&mut self) {
        wipe(&mut self.seal);
        wipe(&mut self.open);
    }
}

/// SHA-256 of the domain, then the two endpoint ids in lexicographic order,
/// each followed by a zero byte.
pub fn session_salt(local_endpoint_id: &str, remote_endpoint_id: &str) -> [u8; 32] {
    let mut ordered = [local_endpoint_id, remote_endpoint_id];
    ordered.sort_unstable();
    let mut material = Vec::new();
    material.extend_from_slice(b"mizar-net/session/v1");
    for id in ordered {
        material.extend_from_slice(id.as_bytes());
        material.push(0);
    }
    sha256(&material)
}

/// HKDF-SHA256 of the X25519 shared secret. The dialer seals with
/// `mizar-net/dialer-to-acceptor/v1` and opens the other direction.
pub fn session_keys(
    shared_secret: &[u8; 32],
    salt: &[u8; 32],
    local_is_dialer: bool,
) -> SessionKeys {
    let mut dialer_to_acceptor = [0u8; 32];
    let mut acceptor_to_dialer = [0u8; 32];
    hkdf_sha256(
        shared_secret,
        salt,
        b"mizar-net/dialer-to-acceptor/v1",
        &mut dialer_to_acceptor,
    );
    hkdf_sha256(
        shared_secret,
        salt,
        b"mizar-net/acceptor-to-dialer/v1",
        &mut acceptor_to_dialer,
    );
    let keys = if local_is_dialer {
        SessionKeys {
            seal: dialer_to_acceptor,
            open: acceptor_to_dialer,
        }
    } else {
        SessionKeys {
            seal: acceptor_to_dialer,
            open: dialer_to_acceptor,
        }
    };
    wipe(&mut dialer_to_acceptor);
    wipe(&mut acceptor_to_dialer);
    keys
}

/// Seal a data-packet body. The nonce is the packet number and stays off the wire.
pub fn seal_data(key: &[u8; 32], packet_number: u32, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    seal_packet(key, packet_number, aad, plaintext)
}

/// Open a data-packet body. A bad tag returns `None` and does not tear the path down.
pub fn open_data(key: &[u8; 32], packet_number: u32, aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    open_packet(key, packet_number, aad, sealed)
}

pub(crate) fn base64url_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let mut index = 0;
    while index + 3 <= data.len() {
        let n = (u32::from(data[index]) << 16)
            | (u32::from(data[index + 1]) << 8)
            | u32::from(data[index + 2]);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        index += 3;
    }
    if index < data.len() {
        let mut n = u32::from(data[index]) << 16;
        if index + 1 < data.len() {
            n |= u32::from(data[index + 1]) << 8;
        }
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if index + 1 < data.len() {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
    }
    out
}

fn base64url_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'-' | b'+' => Some(62),
        b'_' | b'/' => Some(63),
        _ => None,
    }
}

pub(crate) fn base64url_decode(text: &str) -> Result<Vec<u8>, ()> {
    let filtered: Vec<u8> = text
        .bytes()
        .filter(|byte| *byte != b'=')
        .map(|byte| base64url_value(byte).ok_or(()))
        .collect::<Result<_, _>>()?;
    if filtered.len() % 4 == 1 {
        return Err(());
    }
    let mut out = Vec::with_capacity(filtered.len() / 4 * 3);
    let mut index = 0;
    while index + 4 <= filtered.len() {
        let n = (u32::from(filtered[index]) << 18)
            | (u32::from(filtered[index + 1]) << 12)
            | (u32::from(filtered[index + 2]) << 6)
            | u32::from(filtered[index + 3]);
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
        index += 4;
    }
    let rest = filtered.len() - index;
    if rest == 2 {
        let n = (u32::from(filtered[index]) << 18) | (u32::from(filtered[index + 1]) << 12);
        out.push((n >> 16) as u8);
    } else if rest == 3 {
        let n = (u32::from(filtered[index]) << 18)
            | (u32::from(filtered[index + 1]) << 12)
            | (u32::from(filtered[index + 2]) << 6);
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
    }
    Ok(out)
}

fn crockford(data: &[u8], length: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut value = 0u32;
    let mut bits = 0i32;
    let mut out = String::new();
    for &byte in data {
        value = (value << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 && out.len() < length {
            bits -= 5;
            out.push(ALPHABET[((value >> bits) & 0x1f) as usize] as char);
        }
        if out.len() >= length {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{session_keys, Identity, Purpose, SessionKeys};

    #[test]
    fn debug_hides_session_key_bytes() {
        let keys = session_keys(&[0x11; 32], &[0x22; 32], true);
        let rendered = format!("{keys:?}");
        assert!(rendered.contains("redacted"));
        assert!(!rendered.contains("17, 17"));
        assert!(!rendered.contains("key_bytes"));
        let identity = Identity::derived(b"secret", Purpose::Host);
        let identity_debug = format!("{identity:?}");
        assert!(identity_debug.contains(&identity.endpoint_id));
        assert!(!identity_debug.contains("secret"));
    }

    #[test]
    fn session_keys_keep_directional_values() {
        let keys: SessionKeys = session_keys(&[0x11; 32], &[0x22; 32], true);
        let swapped = session_keys(&[0x11; 32], &[0x22; 32], false);
        assert_eq!(keys.seal, swapped.open);
        assert_eq!(keys.open, swapped.seal);
    }
}
